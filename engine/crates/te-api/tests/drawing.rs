//! What the drawing calls put on the screen, against the references in `tests/golden/`.
//!
//! After a deliberate change, regenerate them with `TE_UPDATE_GOLDEN=1` and look at them before
//! committing.

mod common;

use std::cell::Cell;
use std::path::PathBuf;

use common::{Folder, Frames, headless};
use te_api::config::RunArgs;
use te_api::image::{Image, SpriteSheet};
use te_api::math::Rect;
use te_api::mock::MockHost;
use te_api::session::{self, Callbacks};
use te_api::text::{self, Border, TextStyle};
use te_api::{Arg, DVec2, Rgba, Shared, draw, screen};
use te_term::{Attrs, CellGrid, Color};

/// One frame of `size` cells drawn by `paint`.
fn frame(size: (u16, u16), mode: &str, paint: impl Fn(&Shared) + 'static) -> CellGrid {
    let mut launch = headless(1);
    let frames = Frames::default();
    launch.hooks = Some(Box::new(frames.clone()));
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let painted = Cell::new(false);
    let drawer = MockHost::function("draw", move |_, _| {
        paint(&engine);
        painted.set(true);
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: None,
        draw: Some(drawer),
    };
    let args = RunArgs {
        size: Some(size),
        mode: Some(te_api::config::ModeChoice::parse(mode).unwrap()),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, callbacks, args).unwrap();
    frames.last()
}

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Compares the text and the picture of a grid with the references called `name`.
fn check(name: &str, grid: &CellGrid) {
    let golden = repository().join("tests/golden");
    let (text_path, png_path) = (
        golden.join(format!("{name}.txt")),
        golden.join(format!("{name}.png")),
    );
    let text = te_gfx::raster::to_text(grid);
    let picture = te_gfx::raster::render(grid);
    if std::env::var_os("TE_UPDATE_GOLDEN").is_some() {
        std::fs::write(&text_path, &text).unwrap();
        te_gfx::io::save_png(&picture, &png_path).unwrap();
        return;
    }
    let out = repository().join("out/golden");
    let wanted = std::fs::read_to_string(&text_path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    let reference = te_gfx::io::load(&png_path).ok();
    if wanted != text || reference.as_ref() != Some(&picture) {
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join(format!("{name}.txt")), &text).unwrap();
        te_gfx::io::save_png(&picture, out.join(format!("{name}.png"))).unwrap();
        panic!(
            "{name} differs from the reference; see {}\n{text}",
            out.display()
        );
    }
}

const RED: Rgba = Rgba::rgb(220, 50, 47);
const GREEN: Rgba = Rgba::rgb(40, 180, 90);
const BLUE: Rgba = Rgba::rgb(38, 110, 210);
const GOLD: Rgba = Rgba::rgb(255, 215, 0);

fn p(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

/// A little two-color picture: a ring on a square, asymmetric to show flips and turns.
fn badge() -> Image {
    let image = Image::new(12, 12, BLUE).unwrap();
    for y in 0..12 {
        for x in 0..12 {
            let d = (x - 6) * (x - 6) + (y - 6) * (y - 6);
            if (9..=20).contains(&d) {
                image.set(x, y, Rgba::WHITE);
            }
            if x < 4 && y < 3 {
                image.set(x, y, RED);
            }
        }
    }
    image
}

fn shapes(shared: &Shared) {
    draw::cls(shared, Rgba::rgb(16, 18, 26));
    draw::rectfill(shared, 2.0, 2.0, 18.0, 10.0, RED);
    draw::rect(shared, 22.0, 2.0, 18.0, 10.0, GOLD);
    draw::circfill(shared, 50.0, 7.0, 6.0, GREEN);
    draw::circ(shared, 66.0, 7.0, 6.0, Rgba::WHITE);
    draw::ellipse(shared, 84.0, 7.0, 9.0, 5.0, BLUE);
    draw::line(shared, p(0.0, 15.0), p(95.0, 22.0), Rgba::WHITE, false);
    draw::line(shared, p(0.0, 19.0), p(95.0, 26.0), Rgba::WHITE, true);
    draw::trifill(shared, [p(3.0, 45.0), p(14.0, 27.0), p(25.0, 45.0)], GOLD);
    draw::tri(shared, [p(28.0, 45.0), p(39.0, 27.0), p(50.0, 45.0)], RED);
    let star: Vec<DVec2> = [
        (64.0, 27.0),
        (68.0, 45.0),
        (56.0, 33.0),
        (74.0, 33.0),
        (60.0, 45.0),
    ]
    .iter()
    .map(|&(x, y)| p(x, y))
    .collect();
    draw::poly(shared, &star, GREEN, true).unwrap();
    // Translucent over the line and the triangle.
    draw::rectfill(shared, 10.0, 14.0, 30.0, 18.0, Rgba::new(255, 255, 255, 90));
    draw::clip(shared, Some(Rect::new(78.0, 28.0, 14.0, 12.0)));
    draw::circfill(shared, 78.0, 28.0, 14.0, BLUE);
    draw::clip(shared, None);
    draw::pset(shared, 93.0, 45.0, Rgba::WHITE);
    assert_eq!(draw::pget(shared, 93.0, 45.0), Rgba::WHITE);
    assert_eq!(draw::pget(shared, -1.0, 0.0), Rgba::TRANSPARENT);
    // Nothing from numbers that are not numbers, or negative sizes.
    draw::rectfill(shared, f64::NAN, 0.0, 9.0, 9.0, Rgba::WHITE);
    draw::rectfill(shared, 0.0, 0.0, -5.0, 9.0, Rgba::WHITE);
    draw::circfill(shared, 0.0, f64::INFINITY, 9.0, Rgba::WHITE);
    draw::line(shared, p(0.0, 0.0), p(f64::NAN, 1.0), Rgba::WHITE, false);
    // Huge ones are clipped, not a hang.
    draw::rect(shared, -1.0e12, -1.0e12, 3.0e12, 3.0e12, Rgba::WHITE);
    draw::circ(shared, 0.0, 0.0, 1.0e12, Rgba::WHITE);
}

#[test]
fn shapes_match_their_reference() {
    let grid = frame((96, 24), "half", shapes);
    check("api-shapes", &grid);
}

#[test]
fn pictures_and_the_camera_match_their_reference() {
    let grid = frame((96, 24), "half", |shared| {
        draw::cls(shared, Rgba::rgb(16, 18, 26));
        let image = badge();
        let mut options = draw::ImageOptions::default();
        draw::image(shared, &image, 1.0, 1.0, &options);
        options.flip_x = true;
        draw::image(shared, &image, 15.0, 1.0, &options);
        options.flip_y = true;
        options.alpha = 0.5;
        draw::image(shared, &image, 29.0, 1.0, &options);
        let big = draw::ImageOptions {
            w: Some(24.0),
            ..Default::default()
        };
        draw::image(shared, &image, 43.0, 1.0, &big);
        let turned = draw::ImageOptions {
            rot: std::f64::consts::FRAC_PI_2,
            ..Default::default()
        };
        draw::image(shared, &image, 70.0, 1.0, &turned);
        let part = draw::ImageOptions {
            src: Some(Rect::new(0.0, 0.0, 6.0, 6.0)),
            w: Some(12.0),
            h: Some(12.0),
            ..Default::default()
        };
        draw::image(shared, &image, 83.0, 1.0, &part);
        let sheet = SpriteSheet::new(image, 6, 6).unwrap();
        for index in 0..4 {
            let at = 2.0 + 9.0 * index as f64;
            draw::sprite(shared, &sheet, index, at, 27.0, &Default::default()).unwrap();
        }
        assert!(draw::sprite(shared, &sheet, 4, 0.0, 0.0, &Default::default()).is_err());
        draw::camera2d(shared, -40.0, -28.0);
        draw::pixel_text(shared, 0.0, 0.0, "Tern", GOLD, None, 1).unwrap();
        draw::pixel_text(shared, 0.0, 10.0, "x2", GREEN, None, 2).unwrap();
        assert!(draw::pixel_text(shared, 0.0, 0.0, "x", GOLD, None, 0).is_err());
        draw::rectfill(shared, -38.0, 10.0, 4.0, 4.0, RED);
        assert_eq!(draw::pget(shared, -38.0, 10.0), RED);
        draw::camera2d(shared, 0.0, 0.0);
    });
    check("api-pictures", &grid);
}

#[test]
fn text_matches_its_reference() {
    let grid = frame((40, 12), "quadrant", |shared| {
        draw::cls(shared, Rgba::rgb(10, 40, 70));
        draw::rectfill(shared, 0.0, 12.0, 80.0, 12.0, Rgba::rgb(90, 30, 30));
        let plain = TextStyle::default();
        text::text(shared, 1.0, 0.0, "Terminal Engine", plain);
        text::text(shared, -3.0, 1.0, "cut at the left", plain);
        text::text(shared, 30.0, 1.0, "cut at the right edge", plain);
        text::text(shared, -1.0, 2.0, "漢字 and e\u{301} 👩‍👩‍👧 ok", plain);
        text::text(shared, 2.0, 3.0, "two\nlines", plain);
        let loud = TextStyle {
            fg: GOLD,
            bg: Some(Rgba::rgb(0, 0, 0)),
            bold: true,
            ..plain
        };
        text::text(shared, 12.0, 3.0, "bold on black", loud);
        text::text(shared, 1.0, 5.5, "over \u{1b}[31m two colors", plain);
        text::boxed(
            shared,
            1.0,
            6.0,
            12.0,
            4.0,
            Border::Single,
            GOLD,
            None,
            Some("single"),
        );
        text::boxed(
            shared,
            14.0,
            6.0,
            12.0,
            4.0,
            Border::Double,
            Rgba::WHITE,
            Some(Rgba::rgb(20, 20, 20)),
            Some("a title that does not fit"),
        );
        text::boxed(
            shared,
            27.0,
            6.0,
            6.0,
            4.0,
            Border::Round,
            GREEN,
            None,
            None,
        );
        text::boxed(shared, 34.0, 6.0, 20.0, 9.0, Border::Heavy, RED, None, None);
        text::boxed(shared, 0.0, 0.0, 1.0, 9.0, Border::Heavy, RED, None, None);
        text::fill_cells(shared, -2.0, 10.0, 12.0, 2.0, "·", plain).unwrap();
        text::fill_cells(shared, 11.0, 10.0, 8.0, 1.0, "漢", plain).unwrap();
        assert!(text::fill_cells(shared, 0.0, 0.0, 1.0, 1.0, "ab", plain).is_err());
        assert!(text::fill_cells(shared, 0.0, 0.0, 1.0, 1.0, "", plain).is_err());
        text::text(shared, f64::NAN, 0.0, "nowhere", plain);
        text::text(shared, 1.0e18, -1.0e18, "nowhere", plain);
    });
    let attrs = grid.get(12, 3).unwrap().style;
    assert!(attrs.attrs.contains(Attrs::BOLD));
    assert_eq!(attrs.bg, Color::Rgb(0, 0, 0));
    check("api-text", &grid);
    assert_eq!(text::text_width("漢字 ok"), 7);
    assert_eq!(text::text_width("e\u{301}👩‍👩‍👧\nab"), 3);
}

#[test]
fn text_takes_the_colors_of_the_terminal() {
    let grid = frame((8, 2), "half", |shared| {
        screen::set_colors(shared, "16").unwrap();
        let style = TextStyle {
            fg: RED,
            bg: Some(Rgba::rgb(0, 0, 250)),
            ..Default::default()
        };
        text::text(shared, 0.0, 0.0, "x", style);
    });
    let style = grid.get(0, 0).unwrap().style;
    assert!(matches!(style.fg, Color::Indexed(_)), "{style:?}");
    assert!(matches!(style.bg, Color::Indexed(_)), "{style:?}");
}

#[test]
fn cls_forgets_text_and_the_canvas_is_kept() {
    let mut launch = headless(3);
    let frames = Frames::default();
    launch.hooks = Some(Box::new(frames.clone()));
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let drawer = MockHost::function("draw", move |_, _| {
        match te_api::time::frame(&engine) {
            0 => {
                draw::pset(&engine, 0.0, 0.0, Rgba::WHITE);
                text::text(&engine, 2.0, 0.0, "gone", Default::default());
                draw::cls(&engine, Rgba::BLACK);
                draw::pset(&engine, 1.0, 0.0, Rgba::WHITE);
            }
            1 => text::text(&engine, 2.0, 0.0, "once", Default::default()),
            _ => {}
        }
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: None,
        draw: Some(drawer),
    };
    let args = RunArgs {
        size: Some((8, 2)),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, callbacks, args).unwrap();
    let text = |at: usize| te_gfx::raster::to_text(&frames.0.borrow()[at]);
    assert!(!text(0).contains("gone"), "{}", text(0));
    assert!(text(1).contains("once"));
    assert!(!text(2).contains("once"));
    // The pixel drawn in the first frame is still there.
    assert!(text(2).starts_with(" ▀"), "{:?}", text(2));
}

#[test]
fn what_a_script_set_before_the_window_stays_unless_the_window_asks() {
    for (mode, wanted) in [("auto", "braille"), ("quadrant", "quadrant")] {
        let shared = Shared::new(headless(1));
        screen::set_mode(&shared, "braille").unwrap();
        screen::set_colors(&shared, "256").unwrap();
        let mut host = MockHost::new();
        let args = RunArgs {
            mode: Some(te_api::config::ModeChoice::parse(mode).unwrap()),
            ..RunArgs::default()
        };
        session::run(&shared, &mut host, Callbacks::default(), args).unwrap();
        assert_eq!(screen::mode(&shared), wanted);
        assert_eq!(screen::colors(&shared), "256");
    }
}

/// A terminal with Sixel, in pixel mode: a fixed screen too big for it cannot be a picture.
#[test]
fn a_fixed_screen_bigger_than_the_terminal_is_drawn_with_characters() {
    for (size, wanted) in [((20, 8), "pixel"), ((40, 8), "mosaic")] {
        let mut launch = headless(100);
        launch.options.headless = false;
        launch.options.frames = None;
        launch.open_terminal = Box::new(|| {
            let mut backend = te_term::HeadlessBackend::new(30, 10);
            backend.set_graphics(Some(te_term::Graphics {
                protocol: te_term::Protocol::Sixel,
                cell: (6, 12),
                colors: 256,
                max_size: None,
            }));
            Ok((
                Box::new(backend) as Box<dyn te_api::Backend>,
                screen::headless_caps(),
            ))
        });
        let shared = Shared::new(launch);
        let mut host = MockHost::new();
        let engine = shared.clone();
        let drawer = MockHost::function("draw", move |host, _| {
            host.log.push(screen::mode(&engine).to_string());
            te_api::app::quit(&engine);
            Ok(Arg::None)
        });
        let callbacks = Callbacks {
            update: None,
            draw: Some(drawer),
        };
        let args = RunArgs {
            mode: Some(te_api::config::ModeChoice::parse("pixel").unwrap()),
            size: Some(size),
            ..RunArgs::default()
        };
        session::run(&shared, &mut host, callbacks, args).unwrap();
        assert_eq!(
            host.take_log(),
            ["terminal taken", wanted, "terminal given back"]
        );
    }
}

#[test]
fn a_saved_capture_holds_the_pixels() {
    let folder = Folder::new("capture");
    let mut launch = headless(1);
    launch.options.allow_files = vec![folder.path().to_path_buf()];
    let shared = Shared::new(launch);
    draw::cls(&shared, RED);
    let capture = Image::from_frame(&shared);
    draw::cls(&shared, BLUE);
    assert_eq!(capture.get(0, 0), RED);
    let file = folder.path().join("shot.png");
    capture.save(&shared, file.to_str().unwrap()).unwrap();
    assert_eq!(te_gfx::io::load(file).unwrap().get(5, 5), Some(RED));
    screen::set_mode(&shared, "braille").unwrap();
    assert_eq!(
        (screen::width(&shared), screen::height(&shared)),
        (240, 160)
    );
    assert_eq!(draw::pget(&shared, 0.0, 0.0), Rgba::BLACK);
    assert_eq!(screen::mode(&shared), "braille");
    assert!(screen::set_mode(&shared, "hd").is_err());
    screen::set_mode(&shared, "pixel").unwrap();
    assert_eq!(screen::mode(&shared), "mosaic");
    screen::set_mode(&shared, "octant").unwrap();
    assert_eq!(screen::mode(&shared), "sextant");
}
