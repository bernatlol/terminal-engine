//! Speed target of the encoders: the mosaic encoder takes 4 ms or less for a screen of 200 x 60 cells.
//!
//! Only meaningful in release, so it is ignored by default: run it with `scripts\bench.ps1`.

mod common;

use std::time::Instant;

use te_core::cell::CellGrid;
use te_core::graphics::Protocol;
use te_gfx::dither::Dither;
use te_gfx::encode::{ColorDepth, EncodeOptions, Encoder, Mode};
use te_gfx::pixel::{self, PictureOptions};
use te_gfx::resample::{Filter, resize};

/// Median milliseconds to encode a 200 x 60 screen: other programs running do not move it much.
fn milliseconds(mode: Mode, options: &EncodeOptions) -> f64 {
    let (w, h) = mode.cell_pixels();
    let source = resize(&common::scene(), 200 * w, 60 * h, Filter::Smooth);
    let mut grid = CellGrid::new(200, 60);
    let mut encoder = Encoder::new();
    // The first call builds the color tables.
    encoder.encode(&source, mode, options, &mut grid);
    let mut times: Vec<f64> = (0..101)
        .map(|_| {
            let start = Instant::now();
            encoder.encode(&source, mode, options, &mut grid);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn mosaic_takes_at_most_4_ms() {
    for mode in Mode::ALL {
        let ms = milliseconds(mode, &EncodeOptions::default());
        println!("{:<10}{ms:6.2} ms", mode.name());
    }
    let reduced = EncodeOptions {
        colors: ColorDepth::Palette256,
        dither: Dither::Bayer4,
        ..EncodeOptions::default()
    };
    println!("mosaic 256{:6.2} ms", milliseconds(Mode::Mosaic, &reduced));
    let ms = milliseconds(Mode::Mosaic, &EncodeOptions::default());
    assert!(ms <= 4.0, "mosaic took {ms:.2} ms, the target is 4 ms");
}

/// Times of the real-picture encoders on a picture of 1200 x 798 pixels (120 x 40 cells of
/// 10 x 20), which has many more than 256 colors: the hardest case for Sixel.
#[test]
#[ignore = "timing: run in release with scripts\\bench.ps1"]
fn a_screen_sized_picture_is_encoded_in_time() {
    let source = resize(&common::scene(), 1200, 798, Filter::Smooth);
    let options = PictureOptions {
        cells: (120, 40),
        colors: 256,
        dither: Dither::None,
    };
    for protocol in Protocol::ALL {
        let mut out = Vec::new();
        let mut times: Vec<f64> = (0..31)
            .map(|_| {
                out.clear();
                let start = Instant::now();
                pixel::encode(protocol, &source, &options, &mut out);
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        let ms = times[times.len() / 2];
        println!(
            "{:<8}{ms:6.2} ms {:6} KB",
            protocol.name(),
            out.len() / 1024
        );
        // One frame in three at 60 fps: enough for a viewer and for menus, which is what
        // `docs/DESIGN.md` expects of this mode.
        assert!(ms <= 50.0, "{} took {ms:.2} ms", protocol.name());
    }
}
