//! Reference images of fixed scenes, in `tests/golden/3d-*.png` at the root of the repository.
//!
//! Each scene is drawn on pools of 1, 2 and 7 threads and the pictures must be identical, byte for
//! byte, before any of them is compared with the file. After a deliberate change, regenerate the
//! files with `TE_UPDATE_GOLDEN=1` and look at them before committing.

mod common;

use std::path::PathBuf;

use te_gfx::{Framebuffer, io};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The picture drawn on pools of several sizes, which must all give the same one.
fn same_on_every_pool(draw: impl Fn() -> Framebuffer + Sync) -> Framebuffer {
    let one = common::on_threads(1, &draw);
    for threads in [2, 7] {
        let other = common::on_threads(threads, &draw);
        assert!(
            one == other,
            "the picture on {threads} threads differs from the one on 1 thread"
        );
    }
    one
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
        Err(e) => return Some(format!("{name}: {e}")),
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
fn the_fixed_scenes_match_their_references() {
    let (w, h) = (common::WIDTH, common::HEIGHT);
    let pictures = [
        (
            "3d-cube",
            same_on_every_pool(|| common::draw(&common::spinning_cube(), w, h, 1.0)),
        ),
        (
            "3d-solids",
            same_on_every_pool(|| common::draw(&common::solids(), w, h, 1.0)),
        ),
        (
            "3d-wireframe",
            same_on_every_pool(|| common::draw(&common::wireframes(), w, h, 0.5)),
        ),
        (
            "3d-maze",
            same_on_every_pool(|| common::draw_maze(w, h, 0.75)),
        ),
    ];
    let problems: Vec<String> = pictures
        .iter()
        .filter_map(|(name, picture)| check(name, picture))
        .collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn drawing_twice_gives_the_same_picture() {
    // The renderer keeps its buffers from one picture to the next: they must not leak into it.
    let scene = common::solids();
    let mut renderer = te_3d::Renderer::new();
    let mut first = Framebuffer::filled(common::WIDTH, common::HEIGHT, te_gfx::Rgba::BLACK);
    let mut second = first.clone();
    renderer.render(&scene, &mut first, 1.0);
    let other = common::spinning_cube();
    let mut scratch = first.clone();
    renderer.render(&other, &mut scratch, 1.0);
    renderer.render(&scene, &mut second, 1.0);
    assert!(first == second);
}
