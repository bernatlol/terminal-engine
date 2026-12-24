//! Numbers, sizes and strings that no sensible script passes: none may panic, hang or take the
//! machine's memory.

mod common;

use std::time::{Duration, Instant};

use common::{engine, headless};
use te_api::config::RunArgs;
use te_api::draw::{self, ImageOptions};
use te_api::image::{Image, SpriteSheet};
use te_api::math::{Rect, Vector, color, funcs, noise};
use te_api::mock::MockHost;
use te_api::session::{self, Callbacks};
use te_api::text::{self, Border, TextStyle};
use te_api::{Arg, DVec2, Error, ErrorKind, Rgba, Shared, input, screen, time};

const NUMBERS: [f64; 14] = [
    0.0,
    -0.0,
    1.0,
    -1.0,
    0.5,
    1.0e-300,
    1.0e9,
    -1.0e9,
    1.0e18,
    -1.0e300,
    f64::MAX,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
];

#[test]
fn drawing_with_any_numbers() {
    let shared = engine(1);
    let image = Image::new(7, 5, Rgba::new(10, 200, 30, 128)).unwrap();
    let sheet = SpriteSheet::new(image.clone(), 3, 2).unwrap();
    let start = Instant::now();
    let c = Rgba::new(255, 0, 0, 100);
    for (i, &a) in NUMBERS.iter().enumerate() {
        for (j, &b) in NUMBERS.iter().enumerate() {
            let d = NUMBERS[(i + j) % NUMBERS.len()];
            let e = NUMBERS[(i * 3 + j) % NUMBERS.len()];
            let (p, q) = (DVec2::new(a, b), DVec2::new(d, e));
            draw::pset(&shared, a, b, c);
            draw::pget(&shared, a, b);
            draw::line(&shared, p, q, c, false);
            draw::line(&shared, p, q, c, true);
            draw::rect(&shared, a, b, d, e, c);
            draw::rectfill(&shared, a, b, d, e, c);
            draw::circ(&shared, a, b, d, c);
            draw::circfill(&shared, a, b, d, c);
            draw::ellipse(&shared, a, b, d, e, c);
            draw::tri(&shared, [p, q, DVec2::new(b, a)], c);
            draw::trifill(&shared, [p, q, DVec2::new(e, d)], c);
            draw::poly(
                &shared,
                &[p, q, DVec2::new(e, a), DVec2::new(1.0, 1.0)],
                c,
                true,
            )
            .unwrap();
            draw::clip(&shared, Some(Rect::new(a, b, d, e)));
            draw::camera2d(&shared, a, b);
            let options = ImageOptions {
                w: (i % 3 != 0).then_some(d),
                h: (j % 3 != 0).then_some(e),
                rot: a,
                alpha: b,
                flip_x: i % 2 == 0,
                flip_y: j % 2 == 0,
                src: (i % 4 == 0).then(|| Rect::new(a, b, d, e)),
            };
            draw::image(&shared, &image, d, e, &options);
            draw::sprite(&shared, &sheet, 0, a, b, &options).unwrap();
            let _ = draw::pixel_text(&shared, a, b, "hostile\ntext", c, None, 64);
            text::text(
                &shared,
                a,
                b,
                "漢字 e\u{301} text\nmore",
                TextStyle::default(),
            );
            text::boxed(
                &shared,
                a,
                b,
                d,
                e,
                Border::Round,
                c,
                Some(c),
                Some("title"),
            );
            text::fill_cells(&shared, a, b, d, e, "漢", TextStyle::default()).unwrap();
            draw::clip(&shared, None);
            draw::camera2d(&shared, 0.0, 0.0);
        }
    }
    assert!(
        start.elapsed() < Duration::from_secs(60),
        "{:?}",
        start.elapsed()
    );
    let many = vec![DVec2::new(3.0, 3.0); 100_001];
    assert!(draw::poly(&shared, &many, c, false).is_err());
    for scale in [i64::MIN, -1, 0, 65, i64::MAX] {
        assert!(draw::pixel_text(&shared, 0.0, 0.0, "x", c, None, scale).is_err());
    }
}

#[test]
fn images_with_any_sizes_and_places() {
    let image = Image::new(4, 4, Rgba::WHITE).unwrap();
    let extremes = [i64::MIN, -5, -1, 0, 1, 3, 4, 70_000, i64::MAX];
    for x in extremes {
        for y in extremes {
            image.get(x, y);
            image.set(x, y, Rgba::BLACK);
            image.crop(x, y, 2, 2).unwrap();
            if !(1..=4).contains(&x) {
                assert!(SpriteSheet::new(image.clone(), x, 1).is_err());
                assert!(Image::new(x, 100_000, Rgba::BLACK).is_err());
            }
        }
    }
    let sheet = SpriteSheet::new(image, 2, 2).unwrap();
    for index in extremes {
        assert_eq!(sheet.frame(index).is_ok(), (0..4).contains(&index));
    }
}

#[test]
fn text_of_any_kind() {
    let shared = engine(1);
    let odd = [
        "",
        "\0\u{1}\u{7f}\u{9b}31m",
        "\u{200d}\u{200d}\u{301}",
        "\r\n\r\n",
        "\t\t\t",
        "👩‍👩‍👧‍👦🇪🇸",
        &"漢".repeat(100_000),
        &"\n".repeat(100_000),
    ];
    let mut host = MockHost::new();
    for text in odd {
        for col in [-200_000.0, -3.0, 0.0, 119.0, 120.0] {
            text::text(&shared, col, 0.0, text, TextStyle::default());
            text::boxed(
                &shared,
                col,
                1.0,
                9.0,
                4.0,
                Border::Heavy,
                Rgba::WHITE,
                None,
                Some(text),
            );
        }
        text::text_width(text);
    }
    session::run(&shared, &mut host, Callbacks::default(), RunArgs::default()).unwrap();
}

#[test]
fn a_window_of_an_impossible_size_is_refused() {
    let cases = [
        RunArgs {
            size: Some((0, 10)),
            ..RunArgs::default()
        },
        RunArgs {
            size: Some((u16::MAX, u16::MAX)),
            ..RunArgs::default()
        },
        RunArgs {
            fixed_hz: Some(0),
            ..RunArgs::default()
        },
        RunArgs {
            fixed_hz: Some(u32::MAX),
            ..RunArgs::default()
        },
        RunArgs {
            fps: Some(u32::MAX),
            ..RunArgs::default()
        },
    ];
    let mut host = MockHost::new();
    for args in cases {
        let shared = engine(1);
        let result = session::run(&shared, &mut host, Callbacks::default(), args.clone());
        match result {
            Err(Error::Api(e)) => assert_eq!(e.kind, ErrorKind::Value, "{args:?}"),
            other => panic!("{args:?}: {other:?}"),
        }
        assert!(!te_api::app::running(&shared));
    }
    // The command line too, which is read before any window.
    let mut launch = headless(1);
    launch.options.size = Some((u16::MAX, u16::MAX));
    let shared = Shared::new(launch);
    assert!(screen::cols(&shared) <= te_api::config::MAX_COLS);
    let result = session::run(&shared, &mut host, Callbacks::default(), RunArgs::default());
    assert!(result.is_err());
}

#[test]
fn times_of_any_length() {
    let shared = engine(5);
    let mut host = MockHost::new();
    for seconds in NUMBERS {
        let after = time::after(&shared, seconds, MockHost::logger("after"));
        assert_eq!(after.is_err(), seconds.is_nan());
        let every = time::every(&shared, seconds, MockHost::logger("every"));
        assert_eq!(every.is_ok(), seconds > 0.0, "{seconds}");
    }
    let args = RunArgs {
        fixed_hz: Some(1000),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, Callbacks::default(), args).unwrap();
    let thing = MockHost::object("thing");
    MockHost::put(&thing, "x", Arg::Float(0.0));
    for duration in [0.0, 1.0e300, f64::MAX] {
        time::tween(
            &shared,
            &mut host,
            thing.clone(),
            "x",
            Arg::Float(1.0),
            duration,
            "linear",
        )
        .unwrap();
    }
    for duration in [f64::NAN, f64::INFINITY, -1.0] {
        let tween = time::tween(
            &shared,
            &mut host,
            thing.clone(),
            "x",
            Arg::Float(1.0),
            duration,
            "linear",
        );
        assert!(tween.is_err());
    }
}

#[test]
fn math_with_any_numbers() {
    for a in NUMBERS {
        for b in NUMBERS {
            noise::noise(a, b, a);
            let _ = noise::fbm(a, b, 0.0, 32, b, a.abs());
            let _ = funcs::clamp(1.0, a, b);
            let _ = funcs::remap(a, b, 1.0, a, b);
            funcs::smoothstep(a, b, a);
            funcs::float_repr(a * b);
            color::color_lerp(Rgba::BLACK, Rgba::WHITE, a);
            let v = Vector::from_slice(&[a, b, a]).unwrap();
            v.normalized();
            v.length();
            v.repr();
            let r = Rect::new(a, b, a, b);
            r.contains(DVec2::new(b, a));
            r.intersects(r);
        }
    }
    for name in ["", "漢", &"q".repeat(100_000), "_in", "quad_in_in"] {
        assert!(te_api::math::ease::ease(name, 0.5).is_err());
        assert!(color::color_from_name(name).is_err());
    }
}

#[test]
fn names_of_keys_and_actions() {
    let shared = engine(1);
    for name in ["", "nokey", "f99", "pad:", "mouse:side", "pad:zz+", "漢字"] {
        assert!(input::key_down(&shared, name).is_err(), "{name}");
        assert!(input::axis(&shared, name, "a").is_err(), "{name}");
        assert!(
            input::bind(&shared, "x", &[name.to_string()]).is_err(),
            "{name}"
        );
        assert!(!input::action_down(&shared, name));
    }
    for keys in ["", ",,,", "0:a,0:a,0:a", "18446744073709551615:a"] {
        assert!(te_api::headless::parse_keys(keys).is_ok(), "{keys}");
    }
    for keys in [
        ":",
        "1:",
        "-1:a",
        "1:+nokey",
        "99999999999999999999:a",
        "1:click@,",
    ] {
        let parsed = te_api::headless::parse_keys(keys);
        assert!(parsed.is_err(), "{keys}: {parsed:?}");
    }
}
