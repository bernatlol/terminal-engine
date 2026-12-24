//! The pictures of pages: fetched a few at a time, kept decoded within a budget, and turned into cells for
//! the size they are shown at.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use te_core::cell::CellGrid;
use te_core::color::Rgba;
use te_gfx::Framebuffer;
use te_gfx::encode::{ColorDepth, EncodeOptions, Encoder, Mode};
use te_gfx::resample::{self, Filter};
use url::Url;

use crate::address::How;
use crate::job::Job;
use crate::net::{Client, Kind, Origin, Request};
use crate::style::Rgb;

/// Pictures fetched at once.
const AT_ONCE: usize = 4;
/// Largest picture kept: what the widest page can show at eight pixels a column.
const KEEP_WIDTH: u32 = 1000;
const KEEP_HEIGHT: u32 = 960;
/// Encoded pictures kept.
const KEPT_CELLS: usize = 256;

/// The size of each picture in pixels, as it came; (0, 0) for one that cannot be shown.
pub(crate) type Sizes = Arc<HashMap<Url, (u32, u32)>>;

/// How pictures are drawn with characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Drawing {
    pub(crate) mode: Mode,
    pub(crate) depth: ColorDepth,
    pub(crate) sextants: bool,
    pub(crate) octants: bool,
}

enum State {
    Waiting,
    Ready {
        picture: Arc<Framebuffer>,
        used: u64,
    },
    Failed,
    /// Not fetched: the pictures on screen already take all the room there is.
    Skipped,
}

type Loaded = Option<(Framebuffer, (u32, u32))>;
type CellKey = (Url, u16, u16, Drawing, Rgb);

/// The pictures of a browser.
pub(crate) struct Images {
    client: Arc<Client>,
    entries: HashMap<Url, State>,
    sizes: Sizes,
    queue: VecDeque<(Url, Origin, bool)>,
    jobs: Vec<(Url, Job<Loaded>)>,
    cells: HashMap<CellKey, Arc<CellGrid>>,
    encoder: Encoder,
    bytes: usize,
    round: u64,
}

fn bytes_of(picture: &Framebuffer) -> usize {
    picture.width() as usize * picture.height() as usize * 4
}

/// The bytes of a `data:` address written in base 64, up to `limit`.
fn data_bytes(url: &Url, limit: usize) -> Option<Vec<u8>> {
    let (head, data) = url.path().split_once(',')?;
    let base64 = head
        .rsplit(';')
        .next()
        .is_some_and(|last| last.trim().eq_ignore_ascii_case("base64"));
    if !base64 || data.len() / 4 * 3 > limit {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    let mut bytes = data.bytes();
    while let Some(mut c) = bytes.next() {
        // Line breaks and padding in addresses come percent encoded.
        if c == b'%' {
            let hex = |b: Option<u8>| char::from(b.unwrap_or(0)).to_digit(16);
            c = (hex(bytes.next())? * 16 + hex(bytes.next())?) as u8;
        }
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

/// Fetches and decodes one picture.
fn load(client: &Client, url: Url, from: Origin, reload: bool, cancel: &AtomicBool) -> Loaded {
    let limits = &client.limits;
    let bytes = if url.scheme() == "data" {
        data_bytes(&url, limits.image_bytes)?
    } else {
        let request = Request {
            url,
            how: How::Resource,
            kind: Kind::Image,
            from: Some(from),
            reload,
            post: None,
            restricted: false,
            cross_site: false,
        };
        let deadline = Instant::now() + limits.page_timeout;
        match client.fetch(&request, cancel, deadline) {
            Ok(response) if response.status == 200 && !response.truncated => response.body,
            Ok(_) => return None,
            Err(error) => {
                tracing::debug!(%error, "picture not loaded");
                return None;
            }
        }
    };
    let picture = te_gfx::io::load_bytes_within(&bytes, "picture", limits.image_pixels).ok()?;
    let natural = (picture.width(), picture.height());
    if natural.0 == 0 || natural.1 == 0 {
        return None;
    }
    let scale = (f64::from(KEEP_WIDTH) / f64::from(natural.0))
        .min(f64::from(KEEP_HEIGHT) / f64::from(natural.1));
    let picture = if scale < 1.0 {
        let side = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
        resample::resize(&picture, side(natural.0), side(natural.1), Filter::Smooth)
    } else {
        picture
    };
    Some((picture, natural))
}

/// `picture` stretched to `width` by `height` pixels over `background`.
pub(crate) fn scaled(
    picture: &Framebuffer,
    width: u32,
    height: u32,
    background: Rgb,
) -> Framebuffer {
    // Small pixel art stays sharp; everything else is smoothed.
    let filter = if picture.width() <= 64 && width >= picture.width() * 2 {
        Filter::Nearest
    } else {
        Filter::Smooth
    };
    let resized = resample::resize(picture, width, height, filter);
    let (r, g, b) = background;
    let mut canvas = Framebuffer::filled(width, height, Rgba::rgb(r, g, b));
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            if let Some(pixel) = resized.get(x, y) {
                canvas.blend(x, y, pixel);
            }
        }
    }
    canvas
}

/// Draws `picture` on the whole of a grid of `cols` by `rows` cells.
pub(crate) fn encode(
    encoder: &mut Encoder,
    picture: &Framebuffer,
    (cols, rows): (u16, u16),
    drawing: Drawing,
    background: Rgb,
) -> CellGrid {
    let mut grid = CellGrid::new(cols, rows);
    let (pw, ph) = drawing.mode.cell_pixels();
    let canvas = scaled(
        picture,
        u32::from(cols) * pw,
        u32::from(rows) * ph,
        background,
    );
    let options = EncodeOptions {
        colors: drawing.depth,
        mosaic_sextants: drawing.sextants,
        mosaic_octants: drawing.octants,
        ..EncodeOptions::default()
    };
    encoder.encode(&canvas, drawing.mode, &options, &mut grid);
    grid
}

impl Images {
    pub(crate) fn new(client: Arc<Client>) -> Images {
        Images {
            client,
            entries: HashMap::new(),
            sizes: Sizes::default(),
            queue: VecDeque::new(),
            jobs: Vec::new(),
            cells: HashMap::new(),
            encoder: Encoder::new(),
            bytes: 0,
            round: 0,
        }
    }

    pub(crate) fn sizes(&self) -> Sizes {
        self.sizes.clone()
    }

    /// Whether pictures asked for are still on their way.
    pub(crate) fn busy(&self) -> bool {
        !self.queue.is_empty() || !self.jobs.is_empty()
    }

    /// Starts a new round of asking: what is asked for in it is not dropped to make room.
    pub(crate) fn next_round(&mut self) {
        self.round += 1;
    }

    /// Asks for a picture, unless it is here or on its way.
    pub(crate) fn want(&mut self, url: &Url, from: &Origin, reload: bool) {
        match self.entries.get_mut(url) {
            Some(State::Ready { used, .. }) => *used = self.round,
            Some(_) => {}
            None => {
                self.entries.insert(url.clone(), State::Waiting);
                self.queue.push_back((url.clone(), from.clone(), reload));
            }
        }
    }

    /// Forgets what was asked for and not yet started, and what there was no room for.
    pub(crate) fn drop_queue(&mut self) {
        for (url, ..) in self.queue.drain(..) {
            self.entries.remove(&url);
        }
        self.entries
            .retain(|_, state| !matches!(state, State::Skipped));
    }

    /// Lets the pictures that could not be had be asked for again.
    pub(crate) fn forget_failed(&mut self) {
        let sizes = Arc::make_mut(&mut self.sizes);
        self.entries.retain(|url, state| {
            let failed = matches!(state, State::Failed);
            if failed {
                sizes.remove(url);
            }
            !failed
        });
    }

    /// Takes in the pictures that arrived and starts fetching more. Gives the addresses that became known.
    pub(crate) fn poll(&mut self) -> Vec<Url> {
        let mut known = Vec::new();
        let mut i = 0;
        while i < self.jobs.len() {
            let Some(result) = self.jobs[i].1.poll() else {
                i += 1;
                continue;
            };
            let (url, _) = self.jobs.swap_remove(i);
            let size = match result.flatten() {
                Some((picture, natural)) => {
                    self.bytes += bytes_of(&picture);
                    let state = State::Ready {
                        picture: Arc::new(picture),
                        used: self.round,
                    };
                    self.entries.insert(url.clone(), state);
                    natural
                }
                None => {
                    self.entries.insert(url.clone(), State::Failed);
                    (0, 0)
                }
            };
            Arc::make_mut(&mut self.sizes).insert(url.clone(), size);
            known.push(url);
        }
        self.trim();
        self.start();
        known
    }

    /// Starts fetching what waits, a few at a time, while there is room to keep it.
    pub(crate) fn start(&mut self) {
        while self.jobs.len() < AT_ONCE {
            let Some((url, from, reload)) = self.queue.pop_front() else {
                break;
            };
            if self.bytes >= self.client.limits.image_memory {
                self.entries.insert(url, State::Skipped);
                continue;
            }
            let client = self.client.clone();
            let asked = url.clone();
            match Job::start(move |cancel| load(&client, asked, from, reload, cancel)) {
                Some(job) => self.jobs.push((url, job)),
                None => {
                    self.entries.insert(url, State::Failed);
                }
            }
        }
    }

    /// Drops the pictures not asked for lately, the oldest first, until the rest fit the budget. Their
    /// sizes stay.
    fn trim(&mut self) {
        while self.bytes > self.client.limits.image_memory {
            let oldest = self
                .entries
                .iter()
                .filter_map(|(url, state)| match state {
                    State::Ready { used, .. } if *used < self.round => Some((*used, url.clone())),
                    _ => None,
                })
                .min_by_key(|(used, _)| *used);
            let Some((_, url)) = oldest else { break };
            if let Some(State::Ready { picture, .. }) = self.entries.remove(&url) {
                self.bytes -= bytes_of(&picture);
            }
        }
    }

    /// The picture at `url`, if it is here.
    pub(crate) fn get(&mut self, url: &Url) -> Option<Arc<Framebuffer>> {
        match self.entries.get_mut(url)? {
            State::Ready { picture, used } => {
                *used = self.round;
                Some(picture.clone())
            }
            _ => None,
        }
    }

    /// The picture as cells of this size, if it is here.
    pub(crate) fn cells(
        &mut self,
        url: &Url,
        size: (u16, u16),
        drawing: Drawing,
        background: Rgb,
    ) -> Option<Arc<CellGrid>> {
        let key = (url.clone(), size.0, size.1, drawing, background);
        if let Some(found) = self.cells.get(&key) {
            return Some(found.clone());
        }
        let picture = self.get(url)?;
        if self.cells.len() >= KEPT_CELLS {
            self.cells.clear();
        }
        let grid = Arc::new(encode(
            &mut self.encoder,
            &picture,
            size,
            drawing,
            background,
        ));
        self.cells.insert(key, grid.clone());
        Some(grid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_addresses() {
        let of = |text: &str| data_bytes(&Url::parse(text).unwrap(), 100);
        assert_eq!(
            of("data:image/png;base64,aGVsbG8="),
            Some(b"hello".to_vec())
        );
        assert_eq!(of("data:;base64,aGVs%0AbG8%3D"), Some(b"hello".to_vec()));
        assert_eq!(of("data:image/svg+xml,<svg/>"), None);
        assert_eq!(of("data:image/png;base64,!!"), None);
        let long = format!("data:x;base64,{}", "a".repeat(200));
        assert_eq!(of(&long), None);
    }
}
