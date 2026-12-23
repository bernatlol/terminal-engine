//! Reference images of what each encoder draws, in `tests/golden/` at the root of the repository.
//!
//! After a deliberate change, regenerate them with `TE_UPDATE_GOLDEN=1` and look at them before
//! committing.

mod common;

use std::path::PathBuf;

use te_core::cell::CellGrid;
use te_gfx::dither::Dither;
use te_gfx::encode::{ColorDepth, EncodeOptions, Encoder, Mode};
use te_gfx::resample::{Filter, resize};
use te_gfx::{Framebuffer, io, raster};

/// Size in cells of the reference images.
const COLS: u16 = 40;
const ROWS: u16 = 16;

/// The scene encoded in `mode` and drawn back as a picture.
fn drawn(mode: Mode, options: &EncodeOptions) -> Framebuffer {
    let (w, h) = mode.cell_pixels();
    let source = resize(
        &common::scene(),
        u32::from(COLS) * w,
        u32::from(ROWS) * h,
        Filter::Smooth,
    );
    let mut grid = CellGrid::new(COLS, ROWS);
    Encoder::new().encode(&source, mode, options, &mut grid);
    raster::render(&grid)
}

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Problems found comparing `image` with the reference called `name`.
fn check(name: &str, image: &Framebuffer) -> Option<String> {
    let path = repository().join(format!("tests/golden/{name}.png"));
    if std::env::var_os("TE_UPDATE_GOLDEN").is_some() {
        io::save_png(image, &path).unwrap();
        return None;
    }
    let reference = match io::load(&path) {
        Ok(reference) => reference,
        Err(e) => return Some(e.to_string()),
    };
    if reference == *image {
        return None;
    }
    let actual = repository().join(format!("out/golden/{name}.png"));
    io::save_png(image, &actual).unwrap();
    Some(format!(
        "{name} differs from the reference; see {}",
        actual.display()
    ))
}

#[test]
fn every_encoder_matches_its_reference() {
    let mut problems = Vec::new();
    for mode in Mode::ALL {
        let image = drawn(mode, &EncodeOptions::default());
        problems.extend(check(mode.name(), &image));
    }
    problems.extend(check(
        "half-256-fs",
        &drawn(
            Mode::Half,
            &EncodeOptions {
                colors: ColorDepth::Palette256,
                dither: Dither::FloydSteinberg,
                ..EncodeOptions::default()
            },
        ),
    ));
    problems.extend(check(
        "mosaic-16-bayer4",
        &drawn(
            Mode::Mosaic,
            &EncodeOptions {
                colors: ColorDepth::Ansi16,
                dither: Dither::Bayer4,
                ..EncodeOptions::default()
            },
        ),
    ));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// How far the drawn cells are from the original, as the mean squared difference per channel.
fn error(mode: Mode) -> f64 {
    let image = drawn(mode, &EncodeOptions::default());
    let original = resize(
        &common::scene(),
        image.width(),
        image.height(),
        Filter::Smooth,
    );
    let total: f64 = image
        .pixels()
        .iter()
        .zip(original.pixels())
        .map(|(a, b)| {
            let d = |x: u8, y: u8| f64::from(x.abs_diff(y)).powi(2);
            d(a.r, b.r) + d(a.g, b.g) + d(a.b, b.b)
        })
        .sum();
    total / (image.pixels().len() as f64 * 3.0)
}

#[test]
fn finer_modes_are_closer_to_the_original() {
    let half = error(Mode::Half);
    let quadrant = error(Mode::Quadrant);
    let sextant = error(Mode::Sextant);
    let octant = error(Mode::Octant);
    let mosaic = error(Mode::Mosaic);
    println!(
        "half {half:.0}, quadrant {quadrant:.0}, sextant {sextant:.0}, octant {octant:.0}, \
         mosaic {mosaic:.0}"
    );
    assert!(quadrant < half);
    assert!(sextant < quadrant);
    assert!(octant < quadrant);
    assert!(mosaic < quadrant);
}
