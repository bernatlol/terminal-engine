//! The 3D nodes, meshes, materials and the raycaster, seen in headless frames. The reference pictures
//! are in `tests/golden/`; after a deliberate change, regenerate them with `TE_UPDATE_GOLDEN=1` and
//! look at them before committing.

mod common;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use common::{Folder, Frames, golden};
use te_api::config::{ModeChoice, RunArgs};
use te_api::engine::Launch;
use te_api::image::Image;
use te_api::math::{Field, Vector};
use te_api::mesh::{self, Cells, Material, MaterialArgs, Mesh, Surface};
use te_api::mock::MockHost;
use te_api::node::{self, NodeHandle};
use te_api::node3d::{self, FogValue, Kind3D, Property, PropertyValue, SkyValue};
use te_api::project::Project;
use te_api::session;
use te_api::{Arg, DMat4, DQuat, DVec2, DVec3, ErrorKind, Obj, Rgba, Shared, Virtual, app, debug};
use te_term::CellGrid;

/// An app whose tree is built by the test and then run for some frames.
struct World {
    shared: Shared,
    host: MockHost,
    root_object: Obj,
    root: Rc<NodeHandle>,
    app: app::AppId,
    frames: Frames,
    kept: Vec<Rc<NodeHandle>>,
}

impl World {
    fn new(frames: u64) -> World {
        Self::in_project(frames, Project::bare(std::env::temp_dir()))
    }

    fn in_project(frames: u64, project: Project) -> World {
        let mut launch = Launch::headless(project);
        launch.options.frames = Some(frames);
        let seen = Frames::default();
        launch.hooks = Some(Box::new(seen.clone()));
        let shared = Shared::new(launch);
        let mut host = MockHost::new();
        let root_object = MockHost::object("root");
        let root = host.node(&shared, &root_object, te_scene::Plain);
        let args = RunArgs {
            size: Some((80, 30)),
            mode: Some(ModeChoice::parse("half").unwrap()),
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
            kept: Vec::new(),
        }
    }

    fn adopt(&mut self, handle: Rc<NodeHandle>) -> te_api::node::NodeId {
        let id = handle.id();
        let object = MockHost::object("node");
        let root = (self.root.id(), &self.root_object);
        node::add(&self.shared, &mut self.host, root, (id, &object)).unwrap();
        self.kept.push(handle);
        id
    }

    fn add(&mut self, kind: Kind3D) -> te_api::node::NodeId {
        let handle = node3d::create(&self.shared, kind, kind.name(), None);
        self.adopt(handle)
    }

    fn mesh(&mut self, mesh: Mesh, color: Rgba) -> te_api::node::NodeId {
        let id = self.add(Kind3D::MeshInstance);
        node3d::set_mesh(&self.shared, id, Some(mesh)).unwrap();
        let material = Material::new(MaterialArgs {
            color: Some(color),
            ..MaterialArgs::default()
        });
        node3d::set_material(&self.shared, id, Some(material.unwrap())).unwrap();
        id
    }

    fn place(&self, id: te_api::node::NodeId, field: Field, x: f64, y: f64, z: f64) {
        let value = Vector::V3(DVec3::new(x, y, z));
        node::set_vector(&self.shared, id, field, value).unwrap();
    }

    fn set(&self, id: te_api::node::NodeId, property: Property, value: PropertyValue) {
        node3d::set(&self.shared, id, property, value).unwrap();
    }

    /// A camera above and behind the origin, looking at it.
    fn camera(&mut self) -> te_api::node::NodeId {
        let id = self.add(Kind3D::Camera3D);
        self.place(id, Field::Position, 2.5, 2.2, 3.5);
        node3d::look_at(&self.shared, id, DVec3::new(0.0, 0.3, 0.0)).unwrap();
        id
    }

    fn run(&mut self) -> CellGrid {
        let object = self.root_object.clone();
        session::run_app(&self.shared, &mut self.host, self.app, object).unwrap();
        self.frames.last()
    }
}

/// The picture of the pixels of a grid drawn in half blocks: two colors per cell.
fn colors(grid: &CellGrid) -> usize {
    let mut seen = std::collections::BTreeSet::new();
    for cell in grid.cells() {
        seen.insert(format!("{:?}", (cell.style.fg, cell.style.bg)));
    }
    seen.len()
}

const ORANGE: Rgba = Rgba::rgb(230, 130, 40);
const GREEN: Rgba = Rgba::rgb(60, 160, 80);
const BLUE: Rgba = Rgba::rgb(60, 110, 220);
const NUMBER: fn(f64) -> PropertyValue = PropertyValue::Number;

/// A checked board of two colors.
fn checker(a: Rgba, b: Rgba) -> Image {
    let image = Image::new(8, 8, a).unwrap();
    for y in 0..8 {
        for x in 0..8 {
            if (x / 2 + y / 2) % 2 == 1 {
                image.set(x, y, b);
            }
        }
    }
    image
}

/// A tree: a round crown with a trunk, on a clear ground.
fn tree_picture() -> Image {
    let image = Image::new(12, 16, Rgba::TRANSPARENT).unwrap();
    for y in 0..16 {
        for x in 0..12 {
            let crown = (x - 6) * (x - 6) + (y - 5) * (y - 5) <= 30;
            if crown {
                image.set(x, y, Rgba::rgb(40, 200, 90));
            } else if y >= 10 && (5..7).contains(&x) {
                image.set(x, y, Rgba::rgb(150, 90, 40));
            }
        }
    }
    image
}

#[test]
fn a_lit_world_with_shapes() {
    let mut world = World::new(2);
    world.camera();
    let ground = world.mesh(Mesh::plane(Some(6.0)).unwrap(), GREEN);
    world.place(ground, Field::Position, 0.0, 0.0, 0.0);
    let cube = world.mesh(Mesh::cube(None).unwrap(), ORANGE);
    world.place(cube, Field::Position, 0.0, 0.5, 0.0);
    world.place(cube, Field::Rotation, 0.0, 0.5, 0.0);
    let ball = world.mesh(Mesh::sphere(Some(0.5), Some(24)).unwrap(), BLUE);
    world.place(ball, Field::Position, -1.4, 0.5, 0.2);
    let post = world.mesh(
        Mesh::cylinder(Some(0.25), Some(1.6)).unwrap(),
        Rgba::rgb(210, 60, 60),
    );
    world.place(post, Field::Position, 1.3, 0.8, -0.4);
    let sun = world.add(Kind3D::DirectionalLight);
    let down = Vector::V3(DVec3::new(-1.0, -2.0, -0.5));
    node::set_vector(&world.shared, sun, Field::Direction, down).unwrap();
    let grid = world.run();
    assert!(colors(&grid) > 6);
    golden("api-3d-shapes", &grid);
}

#[test]
fn sky_fog_textures_and_a_billboard() {
    let mut world = World::new(2);
    let camera = world.add(Kind3D::Camera3D);
    world.place(camera, Field::Position, 0.0, 1.5, 4.0);
    let environment = world.add(Kind3D::Environment);
    let sky = SkyValue::Gradient {
        top: Rgba::rgb(20, 40, 120),
        horizon: Rgba::rgb(200, 180, 160),
        bottom: Rgba::rgb(40, 30, 20),
    };
    node3d::set_sky(&world.shared, environment, sky).unwrap();
    let fog = node3d::fog_from(&[
        ("color", FogValue::Color(Rgba::rgb(200, 180, 160))),
        ("start", FogValue::Number(3.0)),
        ("end", FogValue::Number(16.0)),
    ])
    .unwrap();
    node3d::set_fog(&world.shared, environment, Some(fog)).unwrap();
    assert_eq!(node3d::fog(&world.shared, environment).unwrap(), Some(fog));

    let ground = world.mesh(Mesh::plane(Some(30.0)).unwrap(), Rgba::WHITE);
    let material = node3d::material(&world.shared, ground).unwrap().unwrap();
    material.set_texture(Some(checker(
        Rgba::rgb(230, 230, 230),
        Rgba::rgb(60, 60, 70),
    )));
    material.set_shading("unlit").unwrap();
    let cube = world.mesh(Mesh::cube(Some(1.2)).unwrap(), Rgba::WHITE);
    world.place(cube, Field::Position, -1.4, 0.6, 0.0);
    world.place(cube, Field::Rotation, 0.0, 0.6, 0.0);
    let material = node3d::material(&world.shared, cube).unwrap().unwrap();
    material.set_texture(Some(checker(ORANGE, Rgba::WHITE)));
    let board = world.add(Kind3D::Billboard);
    world.place(board, Field::Position, 1.2, 0.9, 0.0);
    let size = Vector::V2(DVec2::new(1.35, 1.8));
    node::set_vector(&world.shared, board, Field::Size, size).unwrap();
    node3d::set_texture(&world.shared, board, Some(tree_picture())).unwrap();
    // A billboard with no picture is a square of its tint.
    let square = world.add(Kind3D::Billboard);
    world.place(square, Field::Position, 0.0, 2.4, -2.0);
    world.set(square, Property::Tint, PropertyValue::Color(BLUE));
    let grid = world.run();
    golden("api-3d-sky", &grid);
}

#[test]
fn a_maze_seen_by_the_raycaster() {
    let mut world = World::new(2);
    let camera = world.add(Kind3D::Camera3D);
    world.place(camera, Field::Position, 1.5, 0.5, 4.5);
    world.place(camera, Field::Rotation, 0.0, -0.35, 0.0);
    node3d::set_renderer(&world.shared, camera, "raycaster").unwrap();
    assert_eq!(
        node3d::renderer(&world.shared, camera).unwrap(),
        "raycaster"
    );
    let rows: Vec<String> = [
        "1111111", "1.....1", "1..22.1", "1.....1", "1.....1", "1111111",
    ]
    .map(String::from)
    .to_vec();
    let walls = [
        Surface::Image(checker(Rgba::rgb(180, 60, 50), Rgba::rgb(120, 40, 30))),
        Surface::Color(BLUE),
    ];
    let handle = mesh::create_grid_map(
        &world.shared,
        "GridMap",
        None,
        Cells::Text(&rows),
        &walls,
        Some(Surface::Color(Rgba::rgb(60, 60, 50))),
        Some(Surface::Color(Rgba::rgb(30, 30, 45))),
    )
    .unwrap();
    let map = world.adopt(handle);
    let board = world.add(Kind3D::Billboard);
    world.place(board, Field::Position, 2.3, 0.4, 2.8);
    let size = Vector::V2(DVec2::new(0.6, 0.8));
    node::set_vector(&world.shared, board, Field::Size, size).unwrap();
    node3d::set_texture(&world.shared, board, Some(tree_picture())).unwrap();
    // Meshes are not for the raycaster.
    world.mesh(Mesh::cube(Some(9.0)).unwrap(), GREEN);
    let grid = world.run();
    golden("api-3d-raycaster", &grid);
    assert_eq!(mesh::grid_get(&world.shared, map, 3, 2).unwrap(), 2);
}

#[test]
fn the_last_camera_made_current_is_the_one_that_sees() {
    let picture = |choose: &[usize]| {
        let mut world = World::new(1);
        let front = world.camera();
        let top = world.add(Kind3D::Camera3D);
        world.place(top, Field::Position, 0.0, 4.0, 0.0);
        world.place(top, Field::Rotation, -std::f64::consts::FRAC_PI_2, 0.0, 0.0);
        world.mesh(Mesh::cube(None).unwrap(), ORANGE);
        for &i in choose {
            let id = [front, top][i];
            world.set(id, Property::Current, PropertyValue::Bool(true));
        }
        let grid = world.run();
        te_gfx::raster::render(&grid)
    };
    let (front, top) = (picture(&[]), picture(&[1]));
    assert_ne!(front, top);
    assert_eq!(picture(&[1, 0]), front);
    assert_eq!(picture(&[0, 1]), top);

    let mut world = World::new(1);
    let a = world.camera();
    let b = world.add(Kind3D::Camera3D);
    let current = |world: &World, id| {
        node3d::get(&world.shared, id, Property::Current).unwrap() == PropertyValue::Bool(true)
    };
    world.set(a, Property::Current, PropertyValue::Bool(true));
    world.set(b, Property::Current, PropertyValue::Bool(true));
    // Each reads what it was given; the one given last sees.
    assert!(current(&world, a) && current(&world, b));
    world.set(b, Property::Current, PropertyValue::Bool(false));
    assert!(current(&world, a) && !current(&world, b));
}

#[test]
fn each_kind_of_light_changes_what_is_seen() {
    let picture = |kind: Option<Kind3D>, color: Rgba| {
        let mut world = World::new(1);
        world.camera();
        world.mesh(Mesh::plane(Some(4.0)).unwrap(), Rgba::WHITE);
        world.mesh(Mesh::sphere(Some(0.6), None).unwrap(), Rgba::WHITE);
        if let Some(kind) = kind {
            let light = world.add(kind);
            world.set(light, Property::Color, PropertyValue::Color(color));
            // An ambient light as strong as white shows everything as with no light at all.
            if kind == Kind3D::AmbientLight {
                world.set(light, Property::Energy, NUMBER(0.3));
            }
            world.place(light, Field::Position, 0.5, 2.0, 0.5);
            // Spot and directional lights point down.
            if node3d::vector_field(&world.shared, light, "direction").is_some() {
                let down = Vector::V3(DVec3::NEG_Y);
                node::set_vector(&world.shared, light, Field::Direction, down).unwrap();
            }
        }
        te_gfx::raster::render(&world.run())
    };
    let kinds = [
        Kind3D::AmbientLight,
        Kind3D::DirectionalLight,
        Kind3D::PointLight,
        Kind3D::SpotLight,
    ];
    // Without lights everything is at full brightness; each light changes that, in its color.
    let unlit = picture(None, Rgba::WHITE);
    for kind in kinds {
        let lit = picture(Some(kind), Rgba::WHITE);
        assert_ne!(lit, unlit, "{kind:?}");
        assert_ne!(picture(Some(kind), BLUE), lit, "{kind:?}");
    }
}

#[test]
fn what_a_material_is_shows_in_every_mesh_that_has_it() {
    let material = Material::new(MaterialArgs {
        color: Some(ORANGE),
        shading: Some("unlit"),
        ..MaterialArgs::default()
    })
    .unwrap();
    let mut world = World::new(2);
    world.camera();
    let cube = world.add(Kind3D::MeshInstance);
    node3d::set_mesh(&world.shared, cube, Some(Mesh::cube(None).unwrap())).unwrap();
    node3d::set_material(&world.shared, cube, Some(material.clone())).unwrap();
    let changed = material.clone();
    let step = Cell::new(0);
    MockHost::method(&world.root_object, Virtual::Update, move |_, _| {
        step.set(step.get() + 1);
        if step.get() == 2 {
            changed.set_color(BLUE);
        }
        Ok(Arg::None)
    });
    world.run();
    let has = |grid: &CellGrid, c: Rgba| {
        let wanted = te_term::Color::Rgb(c.r, c.g, c.b);
        grid.cells()
            .iter()
            .any(|cell| cell.style.fg == wanted || cell.style.bg == wanted)
    };
    let frames = world.frames.0.borrow();
    assert!(has(&frames[0], ORANGE) && !has(&frames[0], BLUE));
    assert!(has(&frames[1], BLUE) && !has(&frames[1], ORANGE));

    assert_eq!(material.color(), BLUE);
    assert_eq!(material.shading(), "unlit");
    material.set_emissive(GREEN);
    material.set_double_sided(true);
    material.set_wireframe(true);
    assert_eq!(material.emissive(), GREEN);
    assert!(material.double_sided() && material.wireframe());
    assert!(material.texture().is_none());
    let error = material.set_shading("shiny").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Value);
    let wrong = MaterialArgs {
        shading: Some("Phong"),
        ..MaterialArgs::default()
    };
    assert_eq!(Material::new(wrong).unwrap_err().kind, ErrorKind::Value);
    for name in ["unlit", "flat", "gouraud", "phong"] {
        material.set_shading(name).unwrap();
        assert_eq!(material.shading(), name);
    }
}

#[test]
fn lines_for_debugging_last_one_step() {
    let mut world = World::new(3);
    let camera = world.add(Kind3D::Camera3D);
    world.place(camera, Field::Position, 0.0, 0.0, 4.0);
    let shared = world.shared.clone();
    let step = Cell::new(0);
    MockHost::method(&world.root_object, Virtual::Update, move |_, _| {
        step.set(step.get() + 1);
        if step.get() == 2 {
            let red = Rgba::rgb(255, 0, 0);
            debug::draw_line3d(&shared, DVec3::NEG_X, DVec3::X, red).unwrap();
        }
        Ok(Arg::None)
    });
    world.run();
    let red = te_term::Color::Rgb(255, 0, 0);
    let lit: Vec<bool> = world
        .frames
        .0
        .borrow()
        .iter()
        .map(|g| {
            g.cells()
                .iter()
                .any(|c| c.style.fg == red || c.style.bg == red)
        })
        .collect();
    assert_eq!(lit, [false, true, false]);
    let far = DVec3::splat(f64::NAN);
    let error = debug::draw_line3d(&world.shared, far, DVec3::X, ORANGE).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Value);
}

#[test]
fn a_node_turns_and_tells_where_it_looks() {
    let mut world = World::new(1);
    let id = world.add(Kind3D::Node3D);
    let shared = world.shared.clone();
    let close = |a: DVec3, b: DVec3| (a - b).length() < 1e-9;
    assert!(close(node3d::forward(&shared, id).unwrap(), DVec3::NEG_Z));
    assert!(close(node3d::right(&shared, id).unwrap(), DVec3::X));
    assert!(close(node3d::up(&shared, id).unwrap(), DVec3::Y));
    assert_eq!(node3d::basis(&shared, id).unwrap(), DMat4::IDENTITY);

    let quarter = std::f64::consts::FRAC_PI_2;
    world.place(id, Field::Rotation, 0.0, quarter, 0.0);
    assert!(close(node3d::forward(&shared, id).unwrap(), DVec3::NEG_X));
    let turned = node3d::basis(&shared, id)
        .unwrap()
        .transform_point3(DVec3::NEG_Z);
    assert!(close(turned, DVec3::NEG_X));
    let q = node3d::quaternion(&shared, id).unwrap();
    assert!(q.angle_between(DQuat::from_rotation_y(quarter)) < 1e-9);
    node3d::set_quaternion(&shared, id, DQuat::from_rotation_x(0.5)).unwrap();
    let rotation = node::vector(&shared, id, Field::Rotation).unwrap();
    let Vector::V3(rotation) = rotation else {
        panic!("{rotation:?}")
    };
    assert!(close(rotation, DVec3::new(0.5, 0.0, 0.0)), "{rotation}");

    world.place(id, Field::Position, 1.0, 2.0, 3.0);
    node3d::look_at(&shared, id, DVec3::new(1.0, 2.0, -5.0)).unwrap();
    assert!(close(node3d::forward(&shared, id).unwrap(), DVec3::NEG_Z));
    let nan = DVec3::splat(f64::NAN);
    node3d::look_at(&shared, id, nan).unwrap();
    assert!(close(node3d::forward(&shared, id).unwrap(), DVec3::NEG_Z));
    let error = node3d::set_quaternion(&shared, id, DQuat::from_xyzw(f64::NAN, 0.0, 0.0, 1.0));
    assert_eq!(error.unwrap_err().kind, ErrorKind::Value);

    // A child is placed in its parent's space; `global_position` is in the world's.
    let child = node3d::create(&shared, Kind3D::Node3D, "Node3D", None);
    let object = MockHost::object("child");
    let parent_object = MockHost::object("parent");
    node::add(
        &shared,
        &mut world.host,
        (id, &parent_object),
        (child.id(), &object),
    )
    .unwrap();
    world.place(child.id(), Field::Position, 0.0, 1.0, 0.0);
    let global = |id| match node::vector(&shared, id, Field::GlobalPosition).unwrap() {
        Vector::V3(v) => v,
        other => panic!("{other:?}"),
    };
    assert!(close(global(child.id()), DVec3::new(1.0, 3.0, 3.0)));
    world.place(child.id(), Field::GlobalPosition, 0.0, 0.0, 0.0);
    assert!(close(global(child.id()), DVec3::ZERO));

    for name in ["position", "rotation", "scale", "global_position"] {
        assert!(node3d::vector_field(&shared, id, name).is_some(), "{name}");
    }
    assert_eq!(node3d::vector_field(&shared, id, "direction"), None);
    assert_eq!(node3d::vector_field(&shared, id, "size"), None);
    let error = node::vector(&shared, id, Field::Direction).unwrap_err();
    assert_eq!(error.message, "a Node3D has no direction");
}

#[test]
fn lights_point_where_their_direction_says() {
    let mut world = World::new(1);
    for kind in [Kind3D::DirectionalLight, Kind3D::SpotLight] {
        let id = world.add(kind);
        let shared = &world.shared;
        assert_eq!(
            node3d::vector_field(shared, id, "direction"),
            Some(Field::Direction)
        );
        let read = || match node::vector(shared, id, Field::Direction).unwrap() {
            Vector::V3(v) => v,
            other => panic!("{other:?}"),
        };
        assert!((read() - DVec3::NEG_Z).length() < 1e-9);
        for wanted in [
            DVec3::new(-1.0, -2.0, -1.0),
            DVec3::Y,
            DVec3::NEG_Y,
            DVec3::Z,
            DVec3::new(1e300, 0.0, 1e300),
        ] {
            node::set_vector(shared, id, Field::Direction, Vector::V3(wanted)).unwrap();
            let unit = (wanted / wanted.abs().max_element()).normalize();
            assert!((read() - unit).length() < 1e-9, "{wanted}: {}", read());
        }
        for wrong in [DVec3::ZERO, DVec3::splat(f64::INFINITY)] {
            let error = node::set_vector(shared, id, Field::Direction, Vector::V3(wrong));
            assert_eq!(error.unwrap_err().kind, ErrorKind::Value);
        }
        let flat = Vector::V2(DVec2::ONE);
        let error = node::set_vector(shared, id, Field::Direction, flat).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Type);
    }
}

#[test]
fn properties_have_defaults_and_refuse_what_does_not_suit_them() {
    use PropertyValue::{Bool, Color, Number};
    let mut world = World::new(1);
    let defaults: &[(Kind3D, &[(Property, PropertyValue)])] = &[
        (
            Kind3D::Camera3D,
            &[
                (Property::Fov, Number(60f64.to_radians())),
                (Property::Near, Number(0.1)),
                (Property::Far, Number(100.0)),
                (Property::Current, Bool(false)),
                (Property::Orthographic, Bool(false)),
                (Property::Size, Number(10.0)),
            ],
        ),
        (
            Kind3D::AmbientLight,
            &[
                (Property::Color, Color(Rgba::WHITE)),
                (Property::Energy, Number(1.0)),
            ],
        ),
        (Kind3D::DirectionalLight, &[(Property::Energy, Number(1.0))]),
        (Kind3D::PointLight, &[(Property::Range, Number(10.0))]),
        (
            Kind3D::SpotLight,
            &[
                (Property::Range, Number(10.0)),
                (Property::Angle, Number(std::f64::consts::FRAC_PI_6)),
            ],
        ),
        (
            Kind3D::Billboard,
            &[
                (Property::Upright, Bool(true)),
                (Property::Tint, Color(Rgba::WHITE)),
            ],
        ),
        (Kind3D::MeshInstance, &[(Property::CastShadow, Bool(true))]),
        (
            Kind3D::Environment,
            &[(Property::Ambient, Color(Rgba::rgb(56, 56, 64)))],
        ),
        (Kind3D::Node3D, &[]),
    ];
    for &(kind, values) in defaults {
        let id = world.add(kind);
        let shared = &world.shared;
        assert_eq!(node::name(shared, id), kind.name());
        for property in Property::ALL {
            assert_eq!(Property::from_name(property.name()), Some(property));
            let has = node3d::get(shared, id, property);
            let listed = values.iter().find(|(p, _)| *p == property);
            match (listed, &has) {
                (Some((_, value)), Ok(got)) => assert_eq!(got, value, "{kind:?} {property:?}"),
                (Some(_), Err(e)) => panic!("{kind:?} {property:?}: {e}"),
                (None, Err(e)) => {
                    assert_eq!(e.kind, ErrorKind::Type);
                    let written = node3d::set(shared, id, property, Number(1.0));
                    assert_eq!(written.unwrap_err().kind, ErrorKind::Type);
                }
                // Lights of one kind are only partly listed.
                (None, Ok(_)) => {}
            }
        }
        for &(property, value) in values {
            node3d::set(shared, id, property, value).unwrap();
            let wrong = match value {
                Number(_) => Bool(true),
                Bool(_) => Number(1.0),
                Color(_) => Number(1.0),
            };
            let error = node3d::set(shared, id, property, wrong).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Type, "{property:?}");
            if matches!(value, Number(_)) {
                for bad in [f64::NAN, f64::INFINITY] {
                    let error = node3d::set(shared, id, property, Number(bad)).unwrap_err();
                    assert_eq!(error.kind, ErrorKind::Value);
                }
                node3d::set(shared, id, property, Number(1e300)).unwrap();
            }
        }
    }
    let camera = world.add(Kind3D::Camera3D);
    let shared = &world.shared;
    for (name, kind) in [
        ("voxel", ErrorKind::NotImplemented),
        ("gpu", ErrorKind::NotImplemented),
        ("Raster", ErrorKind::Value),
    ] {
        let error = node3d::set_renderer(shared, camera, name).unwrap_err();
        assert_eq!(error.kind, kind);
    }
    node3d::set_renderer(shared, camera, "raster").unwrap();
    assert_eq!(node3d::renderer(shared, camera).unwrap(), "raster");
    // What belongs to other classes.
    assert_eq!(
        node3d::mesh(shared, camera).unwrap_err().kind,
        ErrorKind::Type
    );
    assert!(node3d::material(shared, camera).is_err());
    assert!(node3d::texture(shared, camera).is_err());
    assert!(node3d::sky(shared, camera).is_err());
    assert!(node3d::set_fog(shared, camera, None).is_err());
    let cube = Mesh::cube(None).unwrap();
    assert!(node3d::set_mesh(shared, camera, Some(cube)).is_err());
    let mesh = world.add(Kind3D::MeshInstance);
    assert!(node3d::mesh(&world.shared, mesh).unwrap().is_none());
    assert!(node3d::renderer(&world.shared, mesh).is_err());
    assert!(node3d::set_renderer(&world.shared, mesh, "raster").is_err());
}

#[test]
fn the_sky_and_the_fog() {
    let mut world = World::new(1);
    world.camera();
    let environment = world.add(Kind3D::Environment);
    let shared = world.shared.clone();
    assert!(matches!(
        node3d::sky(&shared, environment).unwrap(),
        SkyValue::None
    ));
    let face = |v: u8| Image::new(2, 2, Rgba::rgb(v, v, 200)).unwrap();
    let faces = [40, 60, 80, 100, 120, 140].map(face);
    node3d::set_sky(&shared, environment, SkyValue::Images(Box::new(faces))).unwrap();
    let grid = world.run();
    assert!(colors(&grid) >= 2, "the faces show");

    node3d::set_sky(&shared, environment, SkyValue::Color(GREEN)).unwrap();
    let grid = world.run();
    let cell = grid.get(0, 0).unwrap();
    assert_eq!(cell.style.bg, te_term::Color::Rgb(60, 160, 80));

    assert_eq!(node3d::fog(&shared, environment).unwrap(), None);
    let fog = node3d::fog_from(&[("density", FogValue::Number(0.2))]).unwrap();
    assert_eq!((fog.density, fog.start, fog.end), (0.2, 0.0, 100.0));
    for (entries, kind) in [
        (("colour", FogValue::Number(1.0)), ErrorKind::Value),
        (("start", FogValue::Number(f64::NAN)), ErrorKind::Value),
        (("end", FogValue::Color(GREEN)), ErrorKind::Type),
        (("color", FogValue::Number(1.0)), ErrorKind::Type),
    ] {
        assert_eq!(node3d::fog_from(&[entries]).unwrap_err().kind, kind);
    }
}

#[test]
fn a_ray_through_the_middle_of_the_screen_goes_forward() {
    let mut world = World::new(1);
    let camera = world.camera();
    let shared = &world.shared;
    let (w, h) = (
        te_api::screen::width(shared),
        te_api::screen::height(shared),
    );
    for orthographic in [false, true] {
        world.set(
            camera,
            Property::Orthographic,
            PropertyValue::Bool(orthographic),
        );
        let ray =
            node3d::screen_to_ray(shared, camera, f64::from(w) / 2.0, f64::from(h) / 2.0).unwrap();
        let forward = node3d::forward(shared, camera).unwrap();
        assert!((ray.direction - forward).length() < 1e-5);
        assert!((ray.origin - DVec3::new(2.5, 2.2, 3.5)).length() < 1e-5);
        assert!((ray.at(2.0) - ray.origin - ray.direction * 2.0).length() < 1e-9);
    }
    let error = node3d::screen_to_ray(shared, camera, f64::NAN, 0.0).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Value);
    // Huge numbers give a ray or an error, not a crash.
    let _ = node3d::screen_to_ray(shared, camera, 1e300, -1e300);
    let node = world.add(Kind3D::Node3D);
    let error = node3d::screen_to_ray(&world.shared, node, 0.0, 0.0).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Type);
}

#[test]
fn shapes_from_arrays() {
    let vertices = [DVec3::NEG_X, DVec3::X, DVec3::Y];
    let uvs = [DVec2::ZERO, DVec2::X, DVec2::Y];
    let normals = [DVec3::Z; 3];
    let colors = [ORANGE; 3];
    let mesh = Mesh::from_arrays(&vertices, &[0, 1, 2], &uvs, &normals, &colors).unwrap();
    assert_eq!(mesh.triangles(), 1);
    assert_eq!(
        Mesh::from_arrays(&vertices, &[0, 1, 2], &[], &[], &[])
            .unwrap()
            .triangles(),
        1
    );
    let bad = |vertices: &[DVec3], indices: &[i64], uvs: &[DVec2]| {
        let error = Mesh::from_arrays(vertices, indices, uvs, &[], &[]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Value);
        error.message
    };
    bad(&vertices, &[0, 1], &[]);
    bad(&vertices, &[0, 1, 3], &[]);
    bad(&vertices, &[0, 1, -1], &[]);
    bad(&[DVec3::splat(f64::NAN); 3], &[0, 1, 2], &[]);
    bad(&[DVec3::splat(1e300); 3], &[0, 1, 2], &[]);
    bad(&vertices, &[0, 1, 2], &uvs[..2]);
    bad(&vertices, &[0, 1, 2], &[DVec2::splat(f64::INFINITY); 3]);

    assert_eq!(Mesh::cube(None).unwrap().triangles(), 12);
    assert_eq!(Mesh::plane(None).unwrap().triangles(), 2);
    assert!(Mesh::sphere(None, None).unwrap().triangles() > 100);
    assert!(Mesh::sphere(Some(1.0), Some(-5)).unwrap().triangles() > 0);
    assert!(Mesh::sphere(Some(1.0), Some(i64::MAX)).is_ok());
    assert!(Mesh::cylinder(None, None).unwrap().triangles() > 10);
    for bad in [-1.0, f64::NAN, f64::INFINITY, 1e300] {
        for result in [
            Mesh::cube(Some(bad)),
            Mesh::plane(Some(bad)),
            Mesh::sphere(Some(bad), None),
            Mesh::cylinder(Some(bad), None),
            Mesh::cylinder(None, Some(bad)),
        ] {
            assert_eq!(result.unwrap_err().kind, ErrorKind::Value);
        }
    }
}

#[test]
fn models_are_loaded_under_the_permissions_of_the_project() {
    let folder = Folder::new("models");
    let outside = Folder::new("models-outside");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../examples/assets");
    for name in ["crate.obj", "crate.mtl", "crate.png"] {
        folder.write(
            &format!("assets/{name}"),
            std::fs::read(assets.join(name)).unwrap(),
        );
    }
    outside.write("away.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    // A model of the project that names materials outside it.
    let secret = outside.write("secret.mtl", "newmtl m\nKd 1 0 0\n");
    folder.write(
        "sly.obj",
        format!(
            "mtllib {}\nusemtl m\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
            secret.display()
        ),
    );
    folder.write("empty.obj", "");
    folder.write("house.gltf", "{}");

    let mut world = World::in_project(2, Project::bare(folder.path()));
    let shared = world.shared.clone();
    let crate_mesh = Mesh::load(&shared, "assets/crate.obj").unwrap();
    assert_eq!(crate_mesh.triangles(), 12);
    let kind = |path: &str| Mesh::load(&shared, path).unwrap_err().kind;
    assert_eq!(kind("assets/none.obj"), ErrorKind::FileNotFound);
    assert_eq!(kind("res://none.obj"), ErrorKind::FileNotFound);
    assert_eq!(kind("assets"), ErrorKind::FileNotFound);
    assert_eq!(kind("empty.obj"), ErrorKind::Value);
    assert_eq!(kind("house.gltf"), ErrorKind::Value);
    assert_eq!(kind(""), ErrorKind::Value);
    let away = outside.path().join("away.obj");
    assert_eq!(kind(away.to_str().unwrap()), ErrorKind::Permission);
    let sly = Mesh::load(&shared, "sly.obj").unwrap();
    assert_eq!(sly.triangles(), 1);

    let camera = world.add(Kind3D::Camera3D);
    world.place(camera, Field::Position, 1.6, 1.4, 2.2);
    node3d::look_at(&shared, camera, DVec3::ZERO).unwrap();
    let id = world.add(Kind3D::MeshInstance);
    node3d::set_mesh(&shared, id, Some(crate_mesh)).unwrap();
    let grid = world.run();
    assert!(colors(&grid) > 3, "the texture of the model shows");
}

#[test]
fn a_grid_map_is_read_changed_and_walked() {
    let mut world = World::new(1);
    let shared = world.shared.clone();
    let numbers = vec![
        vec![1, 1, 1, 1],
        vec![1, 0, 0, 1],
        vec![1, 0, 7],
        vec![1, 1, 1, 1],
    ];
    let handle = mesh::create_grid_map(
        &shared,
        "Level",
        None,
        Cells::Numbers(&numbers),
        &[],
        None,
        None,
    )
    .unwrap();
    let map = world.adopt(handle);
    assert_eq!(node::name(&shared, map), "Level");
    assert_eq!(mesh::grid_get(&shared, map, 1, 1).unwrap(), 0);
    assert_eq!(mesh::grid_get(&shared, map, 2, 2).unwrap(), 7);
    assert_eq!(
        mesh::grid_get(&shared, map, 3, 2).unwrap(),
        0,
        "a short row"
    );
    for (x, z) in [(-1, 0), (0, 99), (i64::MAX, i64::MIN)] {
        assert_eq!(mesh::grid_get(&shared, map, x, z).unwrap(), 1);
        mesh::grid_set(&shared, map, x, z, 3).unwrap();
    }
    mesh::grid_set(&shared, map, 2, 1, 4).unwrap();
    assert_eq!(mesh::grid_get(&shared, map, 2, 1).unwrap(), 4);
    for bad in [-1, 256] {
        let error = mesh::grid_set(&shared, map, 1, 1, bad).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Value);
    }

    // Free movement is exact; walls stop an axis and let the other go on.
    let from = DVec3::new(1.5, 0.5, 1.5);
    let free = mesh::grid_slide(&shared, map, from, DVec3::new(0.0, 0.1, 0.4), 0.2).unwrap();
    assert_eq!(free, DVec3::new(1.5, 0.6, 1.9));
    let stopped = mesh::grid_slide(&shared, map, from, DVec3::new(-3.0, 0.0, 0.5), 0.2).unwrap();
    assert!((stopped.x - 1.2).abs() < 0.01, "{stopped}");
    assert_eq!(stopped.z, 2.0);
    let far = mesh::grid_slide(&shared, map, from, DVec3::new(1e9, 0.0, -1e9), 5.0).unwrap();
    assert!(far.is_finite() && far.x < 2.0 && far.z >= 1.0, "{far}");
    // Height never shortens the walk.
    let deep = mesh::grid_slide(&shared, map, from, DVec3::new(0.0, -1000.0, 0.4), 0.2).unwrap();
    assert!((deep.z - 1.9).abs() < 1.0e-6, "{deep}");

    // Many tiny steps against a wall stop at it, never creep through.
    let mut at = DVec3::new(1.5, 0.5, 1.5);
    for _ in 0..20_000 {
        at = mesh::grid_slide(&shared, map, at, DVec3::new(-0.000_09, 0.0, 0.0), 0.2).unwrap();
    }
    assert!((at.x - 1.2).abs() < 0.01, "{at}");

    // Pushing at a shallow angle never leaves it stuck: it still moves along the wall.
    for nudge in 0..200 {
        let mut at = DVec3::new(1.3 + f64::from(nudge) * 0.000_37, 0.5, 1.3);
        for _ in 0..12 {
            at = mesh::grid_slide(&shared, map, at, DVec3::new(-0.05, 0.0, 0.004), 0.2).unwrap();
        }
        let along = mesh::grid_slide(&shared, map, at, DVec3::new(0.0, 0.0, 0.05), 0.2).unwrap();
        assert!(along.z > at.z + 0.01, "stuck at {at} from nudge {nudge}");
    }

    for (from, step, radius) in [
        (DVec3::splat(f64::NAN), DVec3::X, 0.2),
        (from, DVec3::splat(1e300), 0.2),
        (from, DVec3::X, f64::NAN),
    ] {
        let error = mesh::grid_slide(&shared, map, from, step, radius).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Value);
    }
    let other = world.add(Kind3D::Node3D);
    let error = mesh::grid_get(&world.shared, other, 0, 0).unwrap_err();
    assert_eq!(error.message, "a Node3D has no get");

    let strings = |rows: &[&str]| rows.iter().map(|r| r.to_string()).collect::<Vec<_>>();
    let make = |cells: Cells<'_>| {
        mesh::create_grid_map(&shared, "GridMap", None, cells, &[], None, None).map(|_| ())
    };
    assert!(make(Cells::Text(&strings(&[]))).is_ok());
    assert!(make(Cells::Text(&strings(&["0 .9"]))).is_ok());
    for wrong in [
        make(Cells::Text(&strings(&["1x"]))),
        make(Cells::Numbers(&[vec![300]])),
        make(Cells::Numbers(&[vec![-1]])),
        make(Cells::Text(&["1".repeat(5000)])),
        make(Cells::Numbers(&[vec![0; 5000]])),
        make(Cells::Numbers(&vec![Vec::new(); 5000])),
    ] {
        assert_eq!(wrong.unwrap_err().kind, ErrorKind::Value);
    }
}

#[test]
fn hostile_worlds_do_not_crash_the_renderers() {
    for renderer in ["raster", "raycaster"] {
        for bad in [f64::NAN, f64::INFINITY, -1e300, 1e30, 0.0, 1e-300] {
            let mut world = World::new(3);
            let camera = world.add(Kind3D::Camera3D);
            node3d::set_renderer(&world.shared, camera, renderer).unwrap();
            let rows = vec!["111".to_string(), "1.1".to_string(), "111".to_string()];
            let map = mesh::create_grid_map(
                &world.shared,
                "GridMap",
                None,
                Cells::Text(&rows),
                &[],
                None,
                None,
            )
            .unwrap();
            world.adopt(map);
            let mut ids = vec![camera];
            for kind in Kind3D::ALL {
                if kind != Kind3D::Environment {
                    ids.push(world.add(kind));
                }
            }
            let cube = world.mesh(Mesh::cube(Some(1e9)).unwrap(), ORANGE);
            ids.push(cube);
            let wires = world.mesh(Mesh::sphere(Some(1.0), Some(8)).unwrap(), GREEN);
            let material = node3d::material(&world.shared, wires).unwrap().unwrap();
            material.set_wireframe(true);
            material.set_double_sided(true);
            material.set_shading("phong").unwrap();
            ids.push(wires);
            let shared = world.shared.clone();
            MockHost::method(&world.root_object, Virtual::Update, move |_, _| {
                for far in [1e9, 1e-9, 0.0] {
                    let end = DVec3::splat(far);
                    debug::draw_line3d(&shared, -end, end, GREEN).unwrap();
                    debug::draw_line3d(&shared, DVec3::ZERO, end, GREEN).unwrap();
                }
                Ok(Arg::None)
            });
            let environment = world.add(Kind3D::Environment);
            let fog = node3d::fog_from(&[
                ("start", FogValue::Number(5.0)),
                ("end", FogValue::Number(1.0)),
            ]);
            node3d::set_fog(&world.shared, environment, Some(fog.unwrap())).unwrap();
            for &id in &ids {
                if node3d::vector_field(&world.shared, id, "position").is_some() {
                    // A place that is not a number is refused; any finite one is drawn or left out.
                    for (field, x, y, z) in [
                        (Field::Position, bad, 0.0, bad),
                        (Field::Scale, bad, bad, 1.0),
                        (Field::Rotation, bad, 0.0, 0.0),
                    ] {
                        let value = Vector::V3(DVec3::new(x, y, z));
                        let set = node::set_vector(&world.shared, id, field, value);
                        assert_eq!(set.is_ok(), bad.is_finite(), "{bad}: {set:?}");
                    }
                }
                for property in [
                    Property::Fov,
                    Property::Near,
                    Property::Far,
                    Property::Size,
                    Property::Energy,
                    Property::Range,
                    Property::Angle,
                ] {
                    let _ = node3d::set(&world.shared, id, property, NUMBER(bad));
                }
                if node3d::vector_field(&world.shared, id, "size").is_some() {
                    let size = Vector::V2(DVec2::new(bad, 1e300));
                    let _ = node::set_vector(&world.shared, id, Field::Size, size);
                }
            }
            world.run();
            // And each thing on its own in front of a sane camera.
            world.place(camera, Field::Position, 1.5, 0.5, 1.5);
            world.place(camera, Field::Scale, 1.0, 1.0, 1.0);
            world.place(camera, Field::Rotation, 0.0, 0.0, 0.0);
            world.set(camera, Property::Fov, NUMBER(1.0));
            world.set(camera, Property::Near, NUMBER(0.1));
            world.set(camera, Property::Far, NUMBER(100.0));
            world.run();
        }
    }
}
