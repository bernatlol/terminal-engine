//! The 2D nodes and the game nodes: their properties, what they draw and in what order, their
//! signals, and what hostile values do.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{Folder, Frames, golden};
use te_api::config::{ModeChoice, RunArgs};
use te_api::image::{Image, SpriteSheet};
use te_api::math::{Field, VecRef, Vector};
use te_api::mock::MockHost;
use te_api::node::{self, NodeHandle};
use te_api::node2d::{self, AnimationValue, Kind2D, PixelFont, Property, PropertyValue as V};
use te_api::project::Project;
use te_api::session;
use te_api::text::{self, TextStyle};
use te_api::{Arg, DVec2, ErrorKind, Launch, Obj, Rgba, Shared, Virtual, app, audio, draw, time};
use te_gfx::encode::Mode;

const RED: Rgba = Rgba::rgb(220, 40, 40);
const GREEN: Rgba = Rgba::rgb(40, 200, 80);
const BLUE: Rgba = Rgba::rgb(40, 80, 220);
const YELLOW: Rgba = Rgba::rgb(240, 210, 60);

struct World {
    shared: Shared,
    host: MockHost,
    root_object: Obj,
    root: Rc<NodeHandle>,
    app: app::AppId,
    frames: Frames,
}

impl World {
    fn new(frames: u64) -> World {
        World::in_project(Project::bare(std::env::temp_dir()), frames)
    }

    fn in_project(project: Project, frames: u64) -> World {
        let mut launch = Launch::headless(project);
        launch.options.frames = Some(frames);
        let seen = Frames::default();
        launch.hooks = Some(Box::new(seen.clone()));
        let shared = Shared::new(launch);
        let mut host = MockHost::new();
        let root_object = MockHost::object("root");
        let root = host.node(&shared, &root_object, te_scene::Plain);
        let args = RunArgs {
            size: Some((48, 16)),
            mode: Some(ModeChoice::Fixed(Mode::Half)),
            ..RunArgs::default()
        };
        let app = app::new_app(&shared, root.id(), args);
        World {
            shared,
            host,
            root_object,
            root,
            app,
            frames: seen,
        }
    }

    fn adopt(&mut self, name: &str, handle: Rc<NodeHandle>) -> (Obj, Rc<NodeHandle>) {
        let object = MockHost::object(name);
        self.host.adopt(&self.shared, &object, handle.clone());
        (object, handle)
    }

    /// A node of a kind, added to `parent` (the root without one).
    fn add(
        &mut self,
        kind: Kind2D,
        name: &str,
        parent: Option<&NodeHandle>,
    ) -> (Obj, Rc<NodeHandle>) {
        let handle = node2d::create(&self.shared, kind, kind.name(), Some(name));
        let (object, handle) = self.adopt(name, handle);
        let parent = parent.map_or(self.root.id(), NodeHandle::id);
        self.host.add(&self.shared, parent, handle.id()).unwrap();
        (object, handle)
    }

    fn set(&self, node: &NodeHandle, property: Property, value: V) {
        node2d::set(&self.shared, node.id(), property, value).unwrap();
    }

    fn get(&self, node: &NodeHandle, property: Property) -> V {
        node2d::get(&self.shared, node.id(), property).unwrap()
    }

    fn place(&self, node: &NodeHandle, x: f64, y: f64) {
        let at = Vector::V2(DVec2::new(x, y));
        node::set_vector(&self.shared, node.id(), Field::Position, at).unwrap();
    }

    fn position(&self, node: &NodeHandle) -> DVec2 {
        match node::vector(&self.shared, node.id(), Field::GlobalPosition).unwrap() {
            Vector::V2(v) => v,
            other => panic!("{other:?}"),
        }
    }

    fn run(&mut self) {
        let object = self.root_object.clone();
        session::run_app(&self.shared, &mut self.host, self.app, object).unwrap();
    }

    /// The color of a pixel of the last frame: in half mode, a cell is two pixels, one above the
    /// other.
    fn pixel(&self, x: u16, y: u16) -> Rgba {
        let grid = self.frames.last();
        let picture = te_gfx::raster::render(&grid);
        let (w, h) = (picture.width() / 48, picture.height() / 32);
        picture.pget(
            (u32::from(x) * w + w / 2) as i32,
            (u32::from(y) * h + h / 2) as i32,
        )
    }
}

/// A sheet of four 4 x 4 frames: red, green, blue and yellow with a black dot in the corner.
fn sheet() -> SpriteSheet {
    let image = Image::new(16, 4, Rgba::TRANSPARENT).unwrap();
    for (frame, color) in [RED, GREEN, BLUE, YELLOW].into_iter().enumerate() {
        for y in 0..4 {
            for x in 0..4 {
                image.set(frame as i64 * 4 + x, y, color);
            }
        }
        image.set(frame as i64 * 4, 0, Rgba::BLACK);
    }
    SpriteSheet::new(image, 4, 4).unwrap()
}

fn kind_of<T>(result: te_api::ApiResult<T>) -> ErrorKind {
    match result {
        Ok(_) => panic!("no error"),
        Err(e) => e.kind,
    }
}

#[test]
fn z_orders_the_built_in_pictures_and_the_draw_methods_together() {
    let mut world = World::new(2);
    let shared = world.shared.clone();
    // A node with a draw method under the sprite (z 0) and one over it (z 2).
    for (name, z, color, x) in [("under", 0.0, GREEN, 4.0), ("over", 2.0, BLUE, 12.0)] {
        let (object, handle) = world.add(Kind2D::Node2D, name, None);
        node::set_z(&shared, handle.id(), z).unwrap();
        let engine = shared.clone();
        MockHost::method(&object, Virtual::Draw, move |_, _| {
            draw::rectfill(&engine, x, 4.0, 10.0, 8.0, color);
            Ok(Arg::None)
        });
        node::bind(&shared, &mut world.host, handle.id(), &object);
    }
    let (_, sprite) = world.add(Kind2D::Sprite, "sprite", None);
    node::set_z(&shared, sprite.id(), 1.0).unwrap();
    let image = Image::new(8, 8, RED).unwrap();
    node2d::set_image(
        &shared,
        sprite.id(),
        Some(node2d::SpriteImage::Image(image.clone())),
    )
    .unwrap();
    world.place(&sprite, 12.0, 8.0);
    world.run();
    // The sprite covers what "under" drew and is covered by what "over" drew.
    assert_eq!(world.pixel(5, 8), GREEN);
    assert_eq!(world.pixel(9, 8), RED);
    assert_eq!(world.pixel(14, 8), BLUE);
}

#[test]
fn a_node_draws_its_own_picture_before_its_draw_method() {
    let mut world = World::new(1);
    let (object, sprite) = world.add(Kind2D::Sprite, "sprite", None);
    let shared = world.shared.clone();
    node2d::set_image(
        &shared,
        sprite.id(),
        Some(node2d::SpriteImage::Image(Image::new(8, 8, RED).unwrap())),
    )
    .unwrap();
    world.set(&sprite, Property::Centered, V::Bool(false));
    let engine = shared.clone();
    MockHost::method(&object, Virtual::Draw, move |_, _| {
        draw::rectfill(&engine, 0.0, 0.0, 4.0, 4.0, BLUE);
        Ok(Arg::None)
    });
    node::bind(&shared, &mut world.host, sprite.id(), &object);
    world.run();
    assert_eq!(world.pixel(1, 1), BLUE);
    assert_eq!(world.pixel(6, 6), RED);
}

#[test]
fn a_draw_method_that_hides_a_later_node_stops_it_in_the_same_frame() {
    let mut world = World::new(1);
    let (first, first_node) = world.add(Kind2D::Node2D, "first", None);
    let (_, sprite) = world.add(Kind2D::Sprite, "sprite", None);
    let shared = world.shared.clone();
    node2d::set_image(
        &shared,
        sprite.id(),
        Some(node2d::SpriteImage::Image(Image::new(8, 8, RED).unwrap())),
    )
    .unwrap();
    world.place(&sprite, 8.0, 8.0);
    let (engine, id) = (shared.clone(), sprite.id());
    MockHost::method(&first, Virtual::Draw, move |_, _| {
        node::set_visible(&engine, id, false);
        Ok(Arg::None)
    });
    node::bind(&shared, &mut world.host, first_node.id(), &first);
    world.run();
    assert_eq!(world.pixel(8, 8), Rgba::BLACK);
}

/// Sprites, a tile map, labels and particles seen through a camera.
#[test]
fn pictures_of_the_2d_nodes() {
    let mut world = World::new(20);
    let shared = world.shared.clone();
    let sheet = sheet();

    let (_, map) = world.add(Kind2D::TileMap, "map", None);
    node2d::set_tileset(&shared, map.id(), Some(sheet.clone())).unwrap();
    for x in 0..12 {
        node2d::set_tile(&shared, map.id(), x, 6, Some(1)).unwrap();
    }
    node2d::set_tile(&shared, map.id(), 3, 5, Some(2)).unwrap();
    node2d::set_tile(&shared, map.id(), 4, 5, Some(2)).unwrap();
    node2d::set_tile(&shared, map.id(), 4, 5, None).unwrap();

    // Plain, flipped, tinted, turned and scaled sprites.
    let (_, parent) = world.add(Kind2D::Node2D, "row", None);
    world.place(&parent, 0.0, 4.0);
    for (at, name) in ["plain", "flipped", "tinted", "turned", "scaled"]
        .iter()
        .enumerate()
    {
        let (_, sprite) = world.add(Kind2D::Sprite, name, Some(&parent));
        node2d::set_image(
            &shared,
            sprite.id(),
            Some(node2d::SpriteImage::Sheet(sheet.clone())),
        )
        .unwrap();
        world.set(&sprite, Property::Frame, V::Int(3));
        world.place(&sprite, 4.0 + 8.0 * at as f64, 2.0);
        match *name {
            "flipped" => {
                world.set(&sprite, Property::FlipX, V::Bool(true));
                world.set(&sprite, Property::FlipY, V::Bool(true));
            }
            "tinted" => world.set(&sprite, Property::Tint, V::Color(Rgba::rgb(80, 255, 255))),
            "turned" => world.set(
                &sprite,
                Property::Rotation,
                V::Number(std::f64::consts::PI / 2.0),
            ),
            "scaled" => {
                let twice = Vector::V2(DVec2::splat(2.0));
                node::set_vector(&shared, sprite.id(), Field::Scale, twice).unwrap();
            }
            _ => {}
        }
    }

    // Labels: in cells, aligned around their position, and with the pixel font.
    for (name, text, y, align) in [
        ("left", "left 中", 16.0, "left"),
        ("center", "center", 18.0, "center"),
        ("right", "right", 20.0, "right"),
    ] {
        let (_, label) = world.add(Kind2D::Label, name, None);
        world.set(&label, Property::Text, V::Str(text.to_string()));
        world.set(&label, Property::Align, V::Str(align.to_string()));
        world.set(&label, Property::Fg, V::Color(YELLOW));
        world.place(&label, 24.0, y);
    }
    let (_, pixels) = world.add(Kind2D::Label, "pixels", None);
    world.set(&pixels, Property::Text, V::Str("Hi!".into()));
    world.set(&pixels, Property::Bg, V::Color(BLUE));
    node2d::set_pixel_font(&shared, pixels.id(), PixelFont::BuiltIn).unwrap();
    world.place(&pixels, 2.0, 14.0);

    let (_, particles) = world.add(Kind2D::Particles, "particles", None);
    world.place(&particles, 40.0, 20.0);
    world.set(&particles, Property::Emitting, V::Bool(false));
    node2d::set_color_ramp(&shared, particles.id(), &[Rgba::WHITE, RED]).unwrap();
    node2d::burst(&shared, particles.id(), 12).unwrap();

    world.run();
    golden("api-2d-nodes", &world.frames.last());
    let text = world.frames.text();
    assert!(
        text.contains("left 中") && text.contains("center") && text.contains("right"),
        "{text}"
    );
}

#[test]
fn a_camera_follows_zooms_and_shakes() {
    let mut world = World::new(3);
    let shared = world.shared.clone();
    let (_, target) = world.add(Kind2D::Sprite, "target", None);
    node2d::set_image(
        &shared,
        target.id(),
        Some(node2d::SpriteImage::Image(Image::new(4, 4, RED).unwrap())),
    )
    .unwrap();
    world.place(&target, 500.0, 300.0);
    let (_, camera) = world.add(Kind2D::Camera2D, "camera", None);
    node2d::follow(&shared, camera.id(), Some(target.id()), 0.0).unwrap();
    world.set(&camera, Property::Zoom, V::Int(2));
    world.run();
    // The target is in the middle of the screen, twice its size.
    assert_eq!(world.position(&camera), DVec2::new(500.0, 300.0));
    assert_eq!(world.pixel(24, 16), RED);
    assert_eq!(world.pixel(27, 19), RED);
    assert_eq!(world.pixel(30, 16), Rgba::BLACK);

    assert_eq!(
        kind_of(node2d::follow(&shared, camera.id(), None, -1.0)),
        ErrorKind::Value
    );
    node2d::follow(&shared, camera.id(), None, 0.0).unwrap();
    node2d::shake(&shared, camera.id(), 5.0, 1.0).unwrap();
    for bad in [(f64::NAN, 1.0), (1.0, f64::INFINITY)] {
        assert_eq!(
            kind_of(node2d::shake(&shared, camera.id(), bad.0, bad.1)),
            ErrorKind::Value
        );
    }
    for zoom in [0.0, -1.0, f64::NAN] {
        let refused = node2d::set(&shared, camera.id(), Property::Zoom, V::Number(zoom));
        assert_eq!(kind_of(refused), ErrorKind::Value);
    }
}

#[test]
fn animations_play_and_say_when_they_finish() {
    let mut world = World::new(31);
    let shared = world.shared.clone();
    let (object, sprite) = world.add(Kind2D::AnimatedSprite, "runner", None);
    let run = AnimationValue {
        sheet: sheet(),
        frames: vec![0, 1, 2],
        fps: 10.0,
    };
    let idle = AnimationValue {
        frames: vec![3],
        fps: 0.0,
        ..run.clone()
    };
    node2d::set_animations(
        &shared,
        sprite.id(),
        vec![("run".into(), run.clone()), ("idle".into(), idle)],
    )
    .unwrap();
    assert_eq!(node2d::animations(&shared, sprite.id()).unwrap().len(), 2);
    world.place(&sprite, 8.0, 8.0);
    node2d::play_animation(&shared, sprite.id(), "run").unwrap();
    assert_eq!(
        kind_of(node2d::play_animation(&shared, sprite.id(), "jump")),
        ErrorKind::Value
    );
    let finished = Rc::new(RefCell::new(Vec::new()));
    let (seen, engine) = (finished.clone(), shared.clone());
    MockHost::connect(&object, "finished", move |_, _| {
        seen.borrow_mut().push(time::frame(&engine));
        Ok(Arg::None)
    });
    world.run();
    // Three frames at ten a second are 18 steps of 1/60.
    assert_eq!(*finished.borrow(), [17]);

    let bad = |frames: Vec<i64>, fps: f64| {
        let value = AnimationValue {
            frames,
            fps,
            ..run.clone()
        };
        node2d::set_animations(&shared, sprite.id(), vec![("x".into(), value)])
    };
    assert_eq!(kind_of(bad(vec![4], 1.0)), ErrorKind::Index);
    assert_eq!(kind_of(bad(vec![-1], 1.0)), ErrorKind::Index);
    assert_eq!(kind_of(bad(vec![0], f64::NAN)), ErrorKind::Value);
    assert_eq!(kind_of(bad(vec![0; 5000], 1.0)), ErrorKind::Value);
    bad(Vec::new(), 1.0).unwrap();
}

#[test]
fn a_sprite_shows_what_its_image_holds_now() {
    let mut world = World::new(3);
    let shared = world.shared.clone();
    let (object, sprite) = world.add(Kind2D::Sprite, "sprite", None);
    let image = Image::new(8, 8, RED).unwrap();
    node2d::set_image(
        &shared,
        sprite.id(),
        Some(node2d::SpriteImage::Image(image.clone())),
    )
    .unwrap();
    world.place(&sprite, 8.0, 8.0);
    let painted = image.clone();
    MockHost::method(&object, Virtual::Update, move |_, _| {
        for x in 0..8 {
            for y in 0..8 {
                painted.set(x, y, GREEN);
            }
        }
        Ok(Arg::None)
    });
    node::bind(&shared, &mut world.host, sprite.id(), &object);
    world.run();
    assert_eq!(world.pixel(8, 8), GREEN);
    assert!(matches!(
        node2d::image(&shared, sprite.id()).unwrap(),
        Some(node2d::SpriteImage::Image(i)) if i.id() == image.id()
    ));
    node2d::set_image(&shared, sprite.id(), None).unwrap();
    assert!(node2d::image(&shared, sprite.id()).unwrap().is_none());
}

#[test]
fn properties_read_back_and_refuse_what_does_not_suit() {
    let mut world = World::new(1);
    let shared = world.shared.clone();
    for kind in Kind2D::ALL {
        let (_, handle) = world.add(kind, kind.name(), None);
        // Every property a node has reads back and can be written with its own value.
        for property in Property::ALL {
            match node2d::get(&shared, handle.id(), property) {
                Ok(value) => world.set(&handle, property, value),
                Err(e) => assert_eq!(e.kind, ErrorKind::Type, "{} {}", kind.name(), e),
            }
        }
    }
    let (_, sprite) = world.add(Kind2D::Sprite, "s", None);
    node2d::set_image(
        &shared,
        sprite.id(),
        Some(node2d::SpriteImage::Sheet(sheet())),
    )
    .unwrap();
    let set = |p, v| node2d::set(&shared, sprite.id(), p, v);
    assert_eq!(kind_of(set(Property::Frame, V::Int(4))), ErrorKind::Index);
    assert_eq!(kind_of(set(Property::Frame, V::Int(-1))), ErrorKind::Index);
    assert_eq!(
        kind_of(set(Property::Frame, V::Number(1.0))),
        ErrorKind::Type
    );
    assert_eq!(kind_of(set(Property::Tint, V::Int(3))), ErrorKind::Type);
    assert_eq!(
        kind_of(set(Property::Rotation, V::Number(f64::NAN))),
        ErrorKind::Value
    );
    assert_eq!(kind_of(set(Property::Zoom, V::Int(1))), ErrorKind::Type);

    let (_, label) = world.add(Kind2D::Label, "l", None);
    let align = node2d::set(&shared, label.id(), Property::Align, V::Str("top".into()));
    assert_eq!(kind_of(align), ErrorKind::Value);
    let (_, timer) = world.add(Kind2D::Timer, "t", None);
    for seconds in [0.0, -1.0, f64::NAN] {
        let refused = node2d::set(&shared, timer.id(), Property::WaitTime, V::Number(seconds));
        assert_eq!(kind_of(refused), ErrorKind::Value);
    }
    let (_, particles) = world.add(Kind2D::Particles, "p", None);
    let amount = |n| node2d::set(&shared, particles.id(), Property::Amount, V::Int(n));
    assert_eq!(kind_of(amount(1_000_000_000_000)), ErrorKind::Value);
    assert_eq!(
        kind_of(node2d::burst(&shared, particles.id(), -1)),
        ErrorKind::Value
    );
    node2d::burst(&shared, particles.id(), i64::MAX).unwrap();
    world.set(&particles, Property::Lifetime, V::Number(1.0e300));
    let (_, audio_source) = world.add(Kind2D::AudioSource, "a", None);
    world.set(&audio_source, Property::Volume, V::Number(f64::NAN));
    assert_eq!(world.get(&audio_source, Property::Volume), V::Number(0.0));
    world.set(&audio_source, Property::Pitch, V::Number(1.0e9));
    assert_eq!(world.get(&audio_source, Property::Pitch), V::Number(100.0));
    let velocity = node2d::vector_field(&shared, particles.id(), "velocity").unwrap();
    let up = Vector::V2(DVec2::new(1.0, -2.0));
    node::set_vector(&shared, particles.id(), velocity, up).unwrap();
    assert_eq!(node::vector(&shared, particles.id(), velocity).unwrap(), up);
    // The vectors of particles are views of the node.
    let field = node2d::vector_field(&shared, particles.id(), "gravity").unwrap();
    let view = VecRef::Node {
        node: particles.clone(),
        field,
    };
    view.set_component(&shared, 1, 12.0).unwrap();
    assert_eq!(
        view.get(&shared).unwrap(),
        Vector::V2(DVec2::new(0.0, 12.0))
    );
    let huge = Vector::V2(DVec2::splat(f64::INFINITY));
    assert_eq!(kind_of(view.set(&shared, huge)), ErrorKind::Value);
    assert_eq!(node2d::vector_field(&shared, sprite.id(), "gravity"), None);
    world.run();
}

#[test]
fn hostile_places_and_maps_draw_nothing_wrong() {
    let mut world = World::new(3);
    let shared = world.shared.clone();
    let (_, map) = world.add(Kind2D::TileMap, "map", None);
    // Without a tileset the cells are kept and nothing is drawn.
    node2d::set_tile(&shared, map.id(), 0, 0, Some(7)).unwrap();
    assert_eq!(node2d::tile(&shared, map.id(), 0, 0).unwrap(), Some(7));
    node2d::set_tileset(&shared, map.id(), Some(sheet())).unwrap();
    let set = |x, y, id| node2d::set_tile(&shared, map.id(), x, y, id);
    assert_eq!(kind_of(set(0, 0, Some(4))), ErrorKind::Index);
    assert_eq!(kind_of(set(0, 0, Some(-1))), ErrorKind::Index);
    assert_eq!(kind_of(set(1 << 40, 0, Some(0))), ErrorKind::Value);
    set(i64::from(i32::MIN), i64::from(i32::MIN), Some(0)).unwrap();
    set(i64::from(i32::MAX), i64::from(i32::MAX), Some(0)).unwrap();
    assert_eq!(node2d::tile(&shared, map.id(), 1 << 40, 0).unwrap(), None);
    node2d::set_solid_ids(&shared, map.id(), &[0, 2]).unwrap();
    assert_eq!(node2d::solid_ids(&shared, map.id()).unwrap(), [0, 2]);
    assert_eq!(
        kind_of(node2d::set_solid_ids(&shared, map.id(), &[-3])),
        ErrorKind::Index
    );

    let (_, plain) = world.add(Kind2D::Node2D, "plain", None);
    for x in [f64::NAN, f64::INFINITY] {
        let at = Vector::V2(DVec2::splat(x));
        let refused = node::set_vector(&shared, plain.id(), Field::Position, at);
        assert_eq!(kind_of(refused), ErrorKind::Value);
    }
    for (at, x) in [-1.0e300, 1.0e300].into_iter().enumerate() {
        for kind in [
            Kind2D::Sprite,
            Kind2D::Label,
            Kind2D::Particles,
            Kind2D::TileMap,
        ] {
            let (_, handle) = world.add(kind, &format!("{}{at}", kind.name()), None);
            world.place(&handle, x, x);
            match kind {
                Kind2D::Sprite => {
                    let image = Image::new(4, 4, RED).unwrap();
                    node2d::set_image(
                        &shared,
                        handle.id(),
                        Some(node2d::SpriteImage::Image(image)),
                    )
                    .unwrap();
                    let huge = Vector::V2(DVec2::splat(x));
                    node::set_vector(&shared, handle.id(), Field::Scale, huge).unwrap();
                }
                Kind2D::Label => world.set(&handle, Property::Text, V::Str("x\ny".repeat(1000))),
                Kind2D::TileMap => {
                    node2d::set_tileset(&shared, handle.id(), Some(sheet())).unwrap();
                    node2d::set_tile(&shared, handle.id(), 0, 0, Some(1)).unwrap();
                }
                _ => node2d::burst(&shared, handle.id(), 100).unwrap(),
            }
        }
    }
    let (_, camera) = world.add(Kind2D::Camera2D, "camera", None);
    world.place(&camera, 1.0e300, -1.0e300);
    world.run();
}

#[test]
fn a_timer_node_emits_timeout() {
    let mut world = World::new(40);
    let shared = world.shared.clone();
    let (object, timer) = world.add(Kind2D::Timer, "timer", None);
    world.set(&timer, Property::WaitTime, V::Number(0.25));
    node2d::start_timer(&shared, timer.id()).unwrap();
    let times = Rc::new(RefCell::new(Vec::new()));
    let (seen, engine, id) = (times.clone(), shared.clone(), timer.id());
    MockHost::connect(&object, "timeout", move |_, _| {
        seen.borrow_mut().push(time::frame(&engine));
        if seen.borrow().len() == 2 {
            node2d::stop_timer(&engine, id)?;
        }
        Ok(Arg::None)
    });
    world.run();
    assert_eq!(*times.borrow(), [14, 29]);
}

/// A short, silent-enough WAV file.
fn wav() -> Vec<u8> {
    let samples = 8000u32;
    let data = samples * 2;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&8000u32.to_le_bytes());
    out.extend_from_slice(&16000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out.resize(out.len() + data as usize, 0);
    out
}

#[test]
fn an_audio_source_plays_its_sound() {
    let folder = Folder::new("source");
    folder.write("boom.wav", wav());
    let mut world = World::in_project(Project::bare(folder.path()), 8);
    let shared = world.shared.clone();
    let (object, source) = world.add(Kind2D::AudioSource, "source", None);
    // Without a sound there is nothing to hear.
    node2d::play_source(&shared, source.id()).unwrap();
    let sound = audio::Sound::load(&shared, "boom.wav").unwrap();
    node2d::set_sound(&shared, source.id(), Some(sound)).unwrap();
    assert_eq!(
        node2d::sound(&shared, source.id()).unwrap().unwrap().path(),
        "boom.wav"
    );
    world.set(&source, Property::Loop, V::Bool(true));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let (seen, engine, id) = (heard.clone(), shared.clone(), source.id());
    MockHost::method(&object, Virtual::Update, move |_, _| {
        seen.borrow_mut().push(audio::voices(&engine));
        match time::frame(&engine) {
            1 => node2d::play_source(&engine, id)?,
            4 => node2d::stop_source(&engine, id)?,
            _ => {}
        }
        Ok(Arg::None)
    });
    node::bind(&shared, &mut world.host, source.id(), &object);
    text::text(&shared, 0.0, 0.0, "", TextStyle::default());
    world.run();
    assert_eq!(*heard.borrow(), [0, 0, 1, 1, 1, 0, 0, 0]);
}

#[test]
fn z_is_a_finite_number() {
    let mut world = World::new(1);
    let (_, node) = world.add(Kind2D::Node2D, "n", None);
    let shared = world.shared.clone();
    node::set_z(&shared, node.id(), 3.0).unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let refused = node::set_z(&shared, node.id(), bad);
        assert_eq!(kind_of(refused), ErrorKind::Value, "{bad}");
    }
    assert_eq!(node::z(&shared, node.id()), Some(3.0));
}

/// A label on a body that rests a hair above the floor is on the same row as a sprite there.
#[test]
fn a_label_a_hair_above_a_row_is_written_on_that_row() {
    let mut world = World::new(1);
    let (_, cells) = world.add(Kind2D::Label, "cells", None);
    world.set(&cells, Property::Text, V::Str("on the floor".to_string()));
    // In half mode a cell is two pixels high: row 5 starts at pixel 10.
    world.place(&cells, 3.999, 9.99);
    world.run();
    let text = te_gfx::raster::to_text(&world.frames.last());
    let row = text.lines().position(|line| line.contains("on the floor"));
    assert_eq!(row, Some(5), "{text}");
    let line = text.lines().nth(5).unwrap();
    assert_eq!(line.chars().position(|c| c == 'o'), Some(4), "{text}");
}
