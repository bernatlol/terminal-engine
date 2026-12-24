//! `te.Image`, `te.SpriteSheet` and fonts (`docs/API.md` §3).

use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use te_gfx::font::Font;
use te_gfx::resample::{Filter, resize};
use te_gfx::{Framebuffer, Rgba};

use crate::assets::{self, Loaded};
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::permissions::{self, Access};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Image", Group::Base),
    ("Image.load", Group::Base),
    ("Image.new", Group::Base),
    ("Image.width", Group::Base),
    ("Image.height", Group::Base),
    ("Image.get", Group::Base),
    ("Image.set", Group::Base),
    ("Image.crop", Group::Base),
    ("Image.scaled", Group::Base),
    ("Image.save", Group::Base),
    ("Image.from_frame", Group::Base),
    ("te.SpriteSheet", Group::Base),
];

/// Most pixels of an image that a script makes: 8192 x 8192.
const MOST_PIXELS: u64 = 1 << 26;

/// The fonts that were loaded.
#[derive(Default)]
pub(crate) struct State {
    fonts: HashMap<String, (Loaded<Vec<u8>>, u64, Font)>,
}

enum Pixels {
    /// From a file, and replaced when the file changes.
    Loaded(Loaded<Framebuffer>),
    /// The script's own, after `new` or a first write.
    Own(Arc<Framebuffer>),
}

struct Data {
    pixels: Pixels,
    /// Writes made, on top of the version of the file.
    writes: u64,
}

/// A `te.Image`. Clones are the same image.
#[derive(Clone)]
pub struct Image {
    id: u64,
    data: Rc<RefCell<Data>>,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Image({}x{})", self.width(), self.height())
    }
}

/// The pixels of an image as they are now.
pub enum PixelRef<'a> {
    /// Shared with the file's asset.
    Shared(Arc<Framebuffer>),
    /// Borrowed from the image.
    Own(Ref<'a, Framebuffer>),
}

impl std::ops::Deref for PixelRef<'_> {
    type Target = Framebuffer;

    fn deref(&self) -> &Framebuffer {
        match self {
            PixelRef::Shared(p) => p,
            PixelRef::Own(p) => p,
        }
    }
}

/// The sides of a new image.
fn sides(function: &str, w: i64, h: i64) -> ApiResult<(u32, u32)> {
    let max = i64::from(te_gfx::framebuffer::MAX_SIDE);
    let fits =
        (1..=max).contains(&w) && (1..=max).contains(&h) && (w as u64) * (h as u64) <= MOST_PIXELS;
    if !fits {
        return Err(ApiError::value(format!(
            "{function}: {w} x {h} is not a size of image (1 to {max} a side, at most 64 million \
             pixels)"
        )));
    }
    Ok((w as u32, h as u32))
}

impl Image {
    fn make(pixels: Pixels) -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        Image {
            id: MADE.fetch_add(1, Ordering::Relaxed),
            data: Rc::new(RefCell::new(Data { pixels, writes: 0 })),
        }
    }

    /// An image with these pixels.
    pub fn from_pixels(pixels: Framebuffer) -> Self {
        Image::make(Pixels::Own(Arc::new(pixels)))
    }

    /// `Image.load(path)`.
    pub fn load(shared: &Shared, path: &str) -> ApiResult<Self> {
        let loaded = assets::image(shared, "Image.load", path)?;
        Ok(Image::make(Pixels::Loaded(loaded)))
    }

    /// `Image.new(w, h, c)`.
    pub fn new(w: i64, h: i64, color: Rgba) -> ApiResult<Self> {
        let (w, h) = sides("Image.new", w, h)?;
        Ok(Image::from_pixels(Framebuffer::filled(w, h, color)))
    }

    /// `Image.from_frame()`: a copy of the pixels of the screen (without the text).
    pub fn from_frame(shared: &Shared) -> Self {
        let mut pixels = shared.with(|e| e.screen.screen.canvas.clone());
        pixels.set_clip(None);
        Image::from_pixels(pixels)
    }

    /// The pixels.
    pub fn pixels(&self) -> PixelRef<'_> {
        let data = self.data.borrow();
        match &data.pixels {
            Pixels::Loaded(loaded) => PixelRef::Shared(loaded.get()),
            Pixels::Own(_) => PixelRef::Own(Ref::map(data, |d| match &d.pixels {
                Pixels::Own(p) => p.as_ref(),
                Pixels::Loaded(_) => unreachable!("checked above"),
            })),
        }
    }

    /// The bytes of the pixels that this image keeps in memory and, for the pixels of a file, what
    /// tells one copy of them from another: images loaded from one file share one.
    pub fn memory(&self) -> (usize, Option<usize>) {
        let size = |pixels: &Framebuffer| size_of_val(pixels.pixels());
        match &self.data.borrow().pixels {
            Pixels::Own(pixels) => (size(pixels), None),
            Pixels::Loaded(loaded) => {
                let pixels = loaded.get();
                (size(&pixels), Some(Arc::as_ptr(&pixels) as usize))
            }
        }
    }

    /// Tells images apart, for caches of what was made from one.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Changes each time the pixels do (a write, or the file of an image that is reloaded).
    pub fn version(&self) -> u64 {
        let data = self.data.borrow();
        let file = match &data.pixels {
            Pixels::Loaded(loaded) => loaded.version(),
            Pixels::Own(_) => 0,
        };
        data.writes + file
    }

    /// `.width`.
    pub fn width(&self) -> u32 {
        self.pixels().width()
    }

    /// `.height`.
    pub fn height(&self) -> u32 {
        self.pixels().height()
    }

    /// `.get(x, y)`: transparent outside.
    pub fn get(&self, x: i64, y: i64) -> Rgba {
        let at = i32::try_from(x).ok().zip(i32::try_from(y).ok());
        at.map_or(Rgba::TRANSPARENT, |(x, y)| self.pixels().pget(x, y))
    }

    /// `.set(x, y, c)`: ignored outside. The first write of a loaded image makes it the script's own,
    /// which the file no longer changes.
    pub fn set(&self, x: i64, y: i64, color: Rgba) {
        let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
            return;
        };
        let mut data = self.data.borrow_mut();
        if let Pixels::Loaded(loaded) = &data.pixels {
            let (copy, version) = (loaded.get(), loaded.version());
            data.writes += version;
            data.pixels = Pixels::Own(copy);
        }
        data.writes += 1;
        if let Pixels::Own(pixels) = &mut data.pixels
            && pixels.get(x, y).is_some()
        {
            let pixels = Arc::make_mut(pixels);
            let at = y as usize * pixels.width() as usize + x as usize;
            pixels.pixels_mut()[at] = color;
        }
    }

    /// `.crop(x, y, w, h)`: a new image of that part; what falls outside is transparent.
    pub fn crop(&self, x: i64, y: i64, w: i64, h: i64) -> ApiResult<Image> {
        let (w, h) = sides("Image.crop", w, h)?;
        let source = self.pixels();
        let mut out = Framebuffer::new(w, h);
        let width = w as usize;
        for (at, pixel) in out.pixels_mut().iter_mut().enumerate() {
            let sx = x.saturating_add((at % width) as i64);
            let sy = y.saturating_add((at / width) as i64);
            if let (Ok(sx), Ok(sy)) = (i32::try_from(sx), i32::try_from(sy)) {
                *pixel = source.pget(sx, sy);
            }
        }
        Ok(Image::from_pixels(out))
    }

    /// `.scaled(w, h, smooth=True)`: a new image of that size.
    pub fn scaled(&self, w: i64, h: i64, smooth: bool) -> ApiResult<Image> {
        let (w, h) = sides("Image.scaled", w, h)?;
        let filter = if smooth {
            Filter::Smooth
        } else {
            Filter::Nearest
        };
        Ok(Image::from_pixels(resize(&self.pixels(), w, h, filter)))
    }

    /// `.save(path)`: a PNG file, where the permissions allow writing.
    pub fn save(&self, shared: &Shared, path: &str) -> ApiResult<()> {
        let file = permissions::check(shared, "Image.save", path, Access::Write)?;
        if shared.with(|e| e.ledger.discards_writes()) {
            return Ok(());
        }
        te_gfx::io::save_png(&self.pixels(), &file)
            .map_err(|e| ApiError::os(format!("Image.save: {e}")))
    }
}

/// A `te.SpriteSheet`: a grid of frames of one size, read from left to right and top to bottom.
#[derive(Debug, Clone)]
pub struct SpriteSheet {
    image: Image,
    frame_width: u32,
    frame_height: u32,
}

impl SpriteSheet {
    /// `SpriteSheet(img, frame_w, frame_h)`. The image must hold at least one frame.
    pub fn new(image: Image, frame_w: i64, frame_h: i64) -> ApiResult<Self> {
        let fits = |frame: i64, of: u32| (1..=i64::from(of)).contains(&frame);
        if !(fits(frame_w, image.width()) && fits(frame_h, image.height())) {
            return Err(ApiError::value(format!(
                "SpriteSheet: frames of {frame_w} x {frame_h} do not fit an image of {} x {}",
                image.width(),
                image.height()
            )));
        }
        Ok(SpriteSheet {
            image,
            frame_width: frame_w as u32,
            frame_height: frame_h as u32,
        })
    }

    /// The picture.
    pub fn image(&self) -> &Image {
        &self.image
    }

    /// Width and height of a frame.
    pub fn frame_size(&self) -> (u32, u32) {
        (self.frame_width, self.frame_height)
    }

    /// How many whole frames there are (the image may have changed since the sheet was made).
    pub fn frame_count(&self) -> i64 {
        i64::from(self.image.width() / self.frame_width)
            * i64::from(self.image.height() / self.frame_height)
    }

    /// Where a frame is in the picture.
    pub fn frame(&self, index: i64) -> ApiResult<te_gfx::Rect> {
        if !(0..self.frame_count()).contains(&index) {
            return Err(ApiError::index(format!(
                "sprite index {index} is out of range (the sheet has {} frames)",
                self.frame_count()
            )));
        }
        let columns = i64::from(self.image.width() / self.frame_width);
        let (col, row) = (index % columns, index / columns);
        Ok(te_gfx::Rect::new(
            (col * i64::from(self.frame_width)) as i32,
            (row * i64::from(self.frame_height)) as i32,
            self.frame_width,
            self.frame_height,
        ))
    }
}

/// The built-in font, or the BDF file of a path (read once, and again when it changes).
pub(crate) fn font(shared: &Shared, path: Option<&str>) -> ApiResult<Font> {
    let Some(path) = path else {
        return Ok(Font::builtin());
    };
    let cached = shared.with(|e| {
        let (file, version, font) = e.image.fonts.get(path)?;
        (file.version() == *version).then(|| font.clone())
    });
    if let Some(font) = cached {
        return Ok(font);
    }
    let file = assets::bytes(shared, "te.pixel_text", path)?;
    let version = file.version();
    let font = Font::from_bdf(&file.get())
        .map_err(|e| ApiError::value(format!("te.pixel_text: {path}: {e}")))?;
    let old = shared.with(|e| {
        e.image
            .fonts
            .insert(path.to_string(), (file, version, font.clone()))
    });
    drop(old);
    Ok(font)
}
