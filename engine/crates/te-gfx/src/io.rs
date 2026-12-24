//! Reading and writing image files: PNG, JPEG, GIF (also animated), BMP and WebP.

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek};
use std::path::Path;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
};
use te_core::color::Rgba;

use crate::framebuffer::{Framebuffer, MAX_SIDE};

/// Most frames read from an animation.
const MAX_FRAMES: usize = 2000;
/// Most pixels read from all the frames of an animation together.
const MAX_ANIMATION_PIXELS: u64 = 256 * 1024 * 1024;

/// An error while reading or writing an image.
#[derive(Debug)]
pub struct ImageError(String);

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ImageError {}

fn fail(path: &Path, what: impl std::fmt::Display) -> ImageError {
    ImageError(format!("{}: {what}", path.display()))
}

/// One frame of an animation and how long it stays on screen.
#[derive(Debug, Clone)]
pub struct Frame {
    /// The picture.
    pub image: Framebuffer,
    /// Time before the next frame.
    pub delay: Duration,
}

fn to_framebuffer(path: &Path, img: &RgbaImage) -> Result<Framebuffer, ImageError> {
    let pixels = img
        .pixels()
        .map(|p| Rgba::new(p[0], p[1], p[2], p[3]))
        .collect();
    Framebuffer::from_pixels(img.width(), img.height(), pixels)
        .ok_or_else(|| fail(path, format!("larger than {MAX_SIDE} pixels on a side")))
}

/// What a file may ask for: a small file can declare an enormous picture.
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits
}

fn open(path: &Path) -> Result<ImageReader<BufReader<File>>, ImageError> {
    let mut reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| fail(path, e))?;
    reader.limits(limits());
    Ok(reader)
}

/// Loads an image, turned the way up its EXIF data says. An animated file gives its first frame.
pub fn load(path: impl AsRef<Path>) -> Result<Framebuffer, ImageError> {
    let path = path.as_ref();
    decode(path, open(path)?, u64::MAX)
}

/// Like [`load`], for the contents of an image file that is already in memory, from an archive for
/// instance. `name` is what error messages call it.
pub fn load_bytes(bytes: &[u8], name: &str) -> Result<Framebuffer, ImageError> {
    let path = Path::new(name);
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| fail(path, e))?;
    reader.limits(limits());
    decode(path, reader, u64::MAX)
}

/// Like [`load_bytes`], refusing pictures of more than `max_pixels` before decoding them, for data that
/// is not trusted.
pub fn load_bytes_within(
    bytes: &[u8],
    name: &str,
    max_pixels: u64,
) -> Result<Framebuffer, ImageError> {
    let path = Path::new(name);
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| fail(path, e))?;
    reader.limits(limits());
    decode(path, reader, max_pixels)
}

fn decode<R: BufRead + Seek>(
    path: &Path,
    reader: ImageReader<R>,
    max_pixels: u64,
) -> Result<Framebuffer, ImageError> {
    let mut decoder = reader.into_decoder().map_err(|e| fail(path, e))?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > max_pixels {
        return Err(fail(path, "the picture is too large"));
    }
    limits()
        .reserve(decoder.total_bytes())
        .map_err(|e| fail(path, e))?;
    // Phones store a photo as the sensor saw it, plus a note of which way up it goes. A picture with a
    // note that cannot be read is shown as stored.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| fail(path, e))?;
    img.apply_orientation(orientation);
    to_framebuffer(path, &img.to_rgba8())
}

/// Whether the file holds a picture of a kind this crate reads, by its first bytes.
pub fn is_picture(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    // Not a pipe or a device: reading one could wait for ever.
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut start = Vec::new();
    File::open(path).is_ok_and(|file| file.take(64).read_to_end(&mut start).is_ok())
        && image::guess_format(&start).is_ok_and(|format| format.reading_enabled())
}

/// Loads all the frames of an animated GIF or PNG (APNG). Other files give a single frame.
pub fn load_frames(path: impl AsRef<Path>) -> Result<Vec<Frame>, ImageError> {
    let path = path.as_ref();
    let format = open(path)?.format();
    let file = || {
        File::open(path)
            .map(BufReader::new)
            .map_err(|e| fail(path, e))
    };
    match format {
        Some(ImageFormat::Gif) => {
            let mut decoder = GifDecoder::new(file()?).map_err(|e| fail(path, e))?;
            decoder.set_limits(limits()).map_err(|e| fail(path, e))?;
            return animation(path, decoder);
        }
        Some(ImageFormat::Png) => {
            let decoder = PngDecoder::with_limits(file()?, limits()).map_err(|e| fail(path, e))?;
            if decoder.is_apng().map_err(|e| fail(path, e))? {
                // Its canvas is made before the first frame: refused here if it is too large.
                limits()
                    .reserve(decoder.total_bytes())
                    .map_err(|e| fail(path, e))?;
                return animation(path, decoder.apng().map_err(|e| fail(path, e))?);
            }
        }
        _ => {}
    }
    Ok(vec![Frame {
        image: load(path)?,
        delay: Duration::ZERO,
    }])
}

/// The frames of an animation, as many as fit in the limits.
fn animation<'a>(
    path: &Path,
    decoder: impl AnimationDecoder<'a>,
) -> Result<Vec<Frame>, ImageError> {
    let mut frames = Vec::new();
    let mut total = 0u64;
    for frame in decoder.into_frames().take(MAX_FRAMES) {
        let frame = match frame {
            Ok(frame) => frame,
            // A file cut short still shows what came whole.
            Err(_) if !frames.is_empty() => break,
            Err(e) => return Err(fail(path, e)),
        };
        let (ms, per) = frame.delay().numer_denom_ms();
        let mut delay = Duration::from_millis(u64::from(ms / per.max(1)));
        // Browsers show very small delays as 100 ms; many animations rely on it.
        if delay < Duration::from_millis(20) {
            delay = Duration::from_millis(100);
        }
        let image = to_framebuffer(path, frame.buffer())?;
        total += u64::from(image.width()) * u64::from(image.height());
        if total > MAX_ANIMATION_PIXELS {
            break;
        }
        frames.push(Frame { image, delay });
    }
    if frames.is_empty() {
        return Err(fail(path, "the file has no pictures"));
    }
    Ok(frames)
}

/// Saves as PNG, creating the folders that are missing.
pub fn save_png(image: &Framebuffer, path: impl AsRef<Path>) -> Result<(), ImageError> {
    let path = path.as_ref();
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| fail(path, e))?;
    }
    let mut out = RgbaImage::new(image.width(), image.height());
    for (dst, src) in out.pixels_mut().zip(image.pixels()) {
        dst.0 = [src.r, src.g, src.b, src.a];
    }
    out.save_with_format(path, ImageFormat::Png)
        .map_err(|e| fail(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("te-gfx-io-{}-{name}", std::process::id()))
    }

    #[test]
    fn png_round_trip_keeps_alpha() {
        let pixels = vec![
            Rgba::rgb(1, 2, 3),
            Rgba::new(4, 5, 6, 7),
            Rgba::WHITE,
            Rgba::TRANSPARENT,
        ];
        let img = Framebuffer::from_pixels(2, 2, pixels).unwrap();
        let path = temp("round.png");
        save_png(&img, &path).unwrap();
        assert_eq!(load(&path).unwrap(), img);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(load_bytes(&bytes, "in memory").unwrap(), img);
        assert_eq!(load_bytes_within(&bytes, "in memory", 4).unwrap(), img);
        assert!(load_bytes_within(&bytes, "in memory", 3).is_err());
        let error = load_bytes(b"not an image", "in memory").unwrap_err();
        assert!(error.to_string().contains("in memory"), "{error}");
        assert_eq!(load_frames(&path).unwrap().len(), 1);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn animated_gifs_give_every_frame_and_its_delay() {
        let path = temp("anim.gif");
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut encoder = image::codecs::gif::GifEncoder::new(file);
            for (color, ms) in [([255, 0, 0, 255], 250), ([0, 0, 255, 255], 0)] {
                let picture = RgbaImage::from_pixel(3, 2, image::Rgba(color));
                let delay = image::Delay::from_numer_denom_ms(ms, 1);
                encoder
                    .encode_frame(image::Frame::from_parts(picture, 0, 0, delay))
                    .unwrap();
            }
        }
        let frames = load_frames(&path).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].image.get(2, 1), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(frames[1].image.get(0, 0), Some(Rgba::rgb(0, 0, 255)));
        assert_eq!(frames[0].delay, Duration::from_millis(250));
        // A zero delay means "as fast as browsers do": 100 ms.
        assert_eq!(frames[1].delay, Duration::from_millis(100));
        assert_eq!(load(&path).unwrap(), frames[0].image);
        std::fs::remove_file(path).unwrap();
    }

    /// A 2 x 1 APNG of two frames, red for 250 ms and then blue, written byte by byte: the `image`
    /// crate reads them and does not write them.
    fn apng(width: u32) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            !bytes.iter().fold(!0u32, |mut crc, &b| {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
                }
                crc
            })
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend(kind);
            out.extend(data);
            let sum = crc(&out[start..]);
            out.extend(sum.to_be_bytes());
        }
        /// One line of a 2 x 1 RGB picture, as a zlib stream of one stored block.
        fn pixels(color: [u8; 3]) -> Vec<u8> {
            let mut line = vec![0];
            line.extend(color);
            line.extend(color);
            let (mut a, mut b) = (1u32, 0u32);
            for &byte in &line {
                a = (a + u32::from(byte)) % 65521;
                b = (b + a) % 65521;
            }
            let mut out = vec![0x78, 0x01, 1, 7, 0, 0xf8, 0xff];
            out.extend(&line);
            out.extend(((b << 16) | a).to_be_bytes());
            out
        }
        let control = |number: u32, delay: u16| {
            let mut data = number.to_be_bytes().to_vec();
            for value in [2u32, 1, 0, 0] {
                data.extend(value.to_be_bytes());
            }
            data.extend(delay.to_be_bytes());
            data.extend(1000u16.to_be_bytes());
            data.extend([0, 0]);
            data
        };
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = width.to_be_bytes().to_vec();
        header.extend(1u32.to_be_bytes());
        header.extend([8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &header);
        chunk(&mut out, b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]);
        chunk(&mut out, b"fcTL", &control(0, 250));
        chunk(&mut out, b"IDAT", &pixels([255, 0, 0]));
        chunk(&mut out, b"fcTL", &control(1, 400));
        let mut second = 2u32.to_be_bytes().to_vec();
        second.extend(pixels([0, 0, 255]));
        chunk(&mut out, b"fdAT", &second);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn animated_pngs_give_every_frame_and_its_delay() {
        let path = temp("anim.png");
        std::fs::write(&path, apng(2)).unwrap();
        assert!(is_picture(&path));
        let frames = load_frames(&path).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].image.get(1, 0), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(frames[1].image.get(0, 0), Some(Rgba::rgb(0, 0, 255)));
        assert_eq!(frames[0].delay, Duration::from_millis(250));
        assert_eq!(frames[1].delay, Duration::from_millis(400));
        // Loaded as one picture, it is the first.
        assert_eq!(load(&path).unwrap(), frames[0].image);
        // Cut after the first frame: that one still shows.
        let whole = apng(2);
        std::fs::write(&path, &whole[..whole.len() - 30]).unwrap();
        assert_eq!(load_frames(&path).unwrap().len(), 1);
        // One that declares an enormous canvas is refused.
        std::fs::write(&path, apng(1_000_000)).unwrap();
        assert!(load_frames(&path).is_err());
        std::fs::write(&path, b"not a picture at all").unwrap();
        assert!(!is_picture(&path));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_tiny_gif_declaring_a_huge_picture_is_refused() {
        // Header for 65535 x 65535, a one-bit palette and one 1 x 1 frame: 35 bytes, 17 GB of pixels.
        let mut gif = b"GIF89a".to_vec();
        gif.extend([0xff, 0xff, 0xff, 0xff, 0x80, 0, 0]);
        gif.extend([0, 0, 0, 255, 255, 255]);
        gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
        gif.extend([2, 2, 0x44, 1, 0, 0x3b]);
        assert_eq!(gif.len(), 35);
        let path = temp("huge.gif");
        std::fs::write(&path, gif).unwrap();
        assert!(load(&path).is_err());
        assert!(load_frames(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn photos_are_turned_the_way_their_exif_data_says() {
        // A JPEG stored 8 wide and 4 tall, marked "rotate 90 degrees to the right to see it".
        let picture = image::RgbImage::from_fn(8, 4, |x, _| {
            image::Rgb(if x < 4 { [255, 0, 0] } else { [0, 0, 255] })
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100)
            .encode_image(&picture)
            .unwrap();
        // APP1 segment holding a TIFF block with one tag: orientation (0x0112) = 6.
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend(*b"II*\0");
        exif.extend([8, 0, 0, 0, 1, 0]);
        exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
        exif.extend([0, 0, 0, 0]);
        let mut file = vec![0xff, 0xd8, 0xff, 0xe1];
        file.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
        file.extend(&exif);
        file.extend(&jpeg[2..]);
        let path = temp("turned.jpg");
        std::fs::write(&path, file).unwrap();
        let shown = load(&path).unwrap();
        assert_eq!((shown.width(), shown.height()), (4, 8));
        // The left half of the stored picture is now the top.
        let top = shown.get(2, 1).unwrap();
        let bottom = shown.get(2, 6).unwrap();
        assert!(top.r > 200 && top.b < 60, "{top:?}");
        assert!(bottom.b > 200 && bottom.r < 60, "{bottom:?}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn errors_name_the_file() {
        let error = load("does-not-exist.png").unwrap_err().to_string();
        assert!(error.contains("does-not-exist.png"), "{error}");
        let path = temp("broken.png");
        std::fs::write(&path, b"this is not an image").unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
