//! Collision tests, with the awkward cases: high speed, corners, seams, slopes and steps.

use te_physics::{
    CharacterConfig, Collider, DVec2, DVec3, Filter, MoveResult, Shape, Tile, TileGrid, World,
    move_and_slide,
};

fn v(x: f64, y: f64) -> DVec3 {
    DVec3::new(x, y, 0.0)
}

fn d3(x: f64, y: f64, z: f64) -> DVec3 {
    DVec3::new(x, y, z)
}

fn add(world: &mut World, shape: Shape, at: DVec3) {
    world.insert(Collider::new(shape, at));
}

/// A character that keeps its state between moves.
struct Body {
    shape: Shape,
    position: DVec3,
    velocity: DVec3,
    on_floor: bool,
    config: CharacterConfig,
}

impl Body {
    fn new(world: &World, shape: Shape, position: DVec3) -> Self {
        let config = if world.is_2d() {
            CharacterConfig::new_2d()
        } else {
            CharacterConfig::new_3d()
        };
        Self {
            shape,
            position,
            velocity: DVec3::ZERO,
            on_floor: false,
            config,
        }
    }

    fn step(&mut self, world: &World, dt: f64) -> MoveResult {
        let result = move_and_slide(
            world,
            &self.shape,
            self.position,
            self.velocity,
            dt,
            self.on_floor,
            &self.config,
            &Filter::default(),
        );
        self.position = result.position;
        self.velocity = result.velocity;
        self.on_floor = result.on_floor;
        result
    }

    /// Walks with `speed` along the ground under gravity for `steps` steps of 1/60 s.
    fn walk(&mut self, world: &World, speed: DVec3, gravity: f64, steps: u32) {
        let up = self.config.up;
        for _ in 0..steps {
            let fall = self.velocity.dot(up) - gravity / 60.0;
            self.velocity = speed + up * fall;
            self.step(world, 1.0 / 60.0);
            self.assert_free(world);
        }
    }

    fn assert_free(&self, world: &World) {
        let deepest = world.deepest(&self.shape, self.position, &Filter::default());
        assert!(
            deepest.is_none_or(|(depth, _)| depth < 1.0e-6),
            "inside something at {}: {deepest:?}",
            self.position
        );
    }
}

#[test]
fn nothing_tunnels_through_a_thin_wall_at_any_speed() {
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(1.0, 1000.0), v(100.0, 0.0));
    for speed in [1.0e3, 1.0e5, 1.0e7, 1.0e9] {
        for shape in [Shape::circle(0.5), Shape::rect(8.0, 8.0), Shape::point()] {
            let mut body = Body::new(&world, shape, v(0.0, 0.0));
            body.velocity = v(speed, speed * 0.001);
            let result = body.step(&world, 1.0);
            assert!(body.position.x < 100.0, "{speed}: {}", body.position);
            assert!(result.on_wall);
            body.assert_free(&world);
        }
    }
}

#[test]
fn a_fast_fall_lands_on_a_thin_floor_in_3d() {
    let mut world = World::new_3d();
    add(
        &mut world,
        Shape::cuboid(d3(50.0, 0.01, 50.0)),
        d3(0.0, 0.0, 0.0),
    );
    let mut body = Body::new(&world, Shape::capsule(0.4, 1.8), d3(0.0, 500.0, 0.0));
    body.velocity = d3(0.0, -1.0e6, 0.0);
    let result = body.step(&world, 1.0);
    assert!(result.on_floor);
    assert!((body.position.y - (0.9 + 0.005 + 0.001)).abs() < 1.0e-6);
    assert_eq!(body.velocity.y, 0.0);
}

#[test]
fn an_inner_corner_holds_and_an_outer_corner_lets_go() {
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(20.0, 200.0), v(100.0, 0.0));
    add(&mut world, Shape::rect(200.0, 20.0), v(0.0, 100.0));
    for shape in [Shape::circle(5.0), Shape::rect(10.0, 10.0)] {
        // Into the corner, again and again.
        let mut body = Body::new(&world, shape, v(60.0, 60.0));
        for _ in 0..100 {
            body.velocity = v(300.0, 300.0);
            body.step(&world, 1.0 / 60.0);
            body.assert_free(&world);
        }
        assert!(
            (body.position - v(84.99, 84.99)).length() < 0.05,
            "{}",
            body.position
        );
    }
    // Past the end of the wall: slides off the corner and goes on.
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(20.0, 20.0), v(50.0, 0.0));
    let mut body = Body::new(&world, Shape::circle(5.0), v(0.0, 13.0));
    for _ in 0..120 {
        body.velocity = v(120.0, 0.0);
        body.step(&world, 1.0 / 60.0);
        body.assert_free(&world);
    }
    assert!(body.position.x > 100.0, "{}", body.position);
    assert!(body.position.y >= 14.9, "{}", body.position);
}

#[test]
fn a_shape_aimed_exactly_at_a_corner_does_not_go_through() {
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(10.0, 10.0), v(0.0, 0.0));
    for shape in [Shape::circle(2.0), Shape::rect(4.0, 4.0), Shape::point()] {
        let hit = world.sweep(&shape, v(-20.0, -20.0), v(40.0, 40.0), &Filter::default());
        let hit = hit.expect("the diagonal meets the corner");
        assert!(hit.point.x < -4.9 && hit.point.y < -4.9, "{hit:?}");
    }
    // Sliding exactly along a face, touching it, is not a hit.
    let along = world.sweep(
        &Shape::rect(4.0, 4.0),
        v(-20.0, -7.0),
        v(40.0, 0.0),
        &Filter::default(),
    );
    assert_eq!(along, None);
}

#[test]
fn rays_meet_each_shape_where_they_should() {
    let mut world = World::new_3d();
    let shapes = [
        (Shape::cuboid(d3(2.0, 2.0, 2.0)), 9.0),
        (Shape::sphere(1.5), 8.5),
        (Shape::capsule(0.5, 3.0), 9.5),
    ];
    for (shape, distance) in shapes {
        let id = world.insert(Collider::new(shape, d3(10.0, 0.0, 0.0)));
        let hit = world
            .raycast(DVec3::ZERO, DVec3::X, 100.0, &Filter::default())
            .unwrap();
        assert!(
            (hit.distance - distance).abs() < 1.0e-9,
            "{shape:?} {hit:?}"
        );
        assert!((hit.normal - DVec3::NEG_X).length() < 1.0e-9);
        assert_eq!(hit.collider, Some(id));
        // Too short, the wrong way, and from inside.
        assert_eq!(
            world.raycast(DVec3::ZERO, DVec3::X, 5.0, &Filter::default()),
            None
        );
        assert_eq!(
            world.raycast(DVec3::ZERO, DVec3::NEG_X, 100.0, &Filter::default()),
            None
        );
        assert_eq!(
            world.raycast(d3(10.0, 0.0, 0.0), DVec3::X, 100.0, &Filter::default()),
            None
        );
        world.remove(id);
        assert_eq!(world.get(id), None);
    }
    // The round end of a capsule, off its axis.
    add(&mut world, Shape::capsule(1.0, 4.0), d3(10.0, 0.0, 0.0));
    let hit = world
        .raycast(d3(0.0, 1.6, 0.0), DVec3::X, 100.0, &Filter::default())
        .unwrap();
    assert!((hit.distance - (10.0 - 0.8)).abs() < 1.0e-9, "{hit:?}");
    assert!(hit.normal.y > 0.5);
    assert_eq!(
        world.raycast(d3(0.0, 2.1, 0.0), DVec3::X, 100.0, &Filter::default()),
        None
    );
}

#[test]
fn layers_masks_sensors_and_exclusion() {
    let mut world = World::new_2d();
    let mut wall = Collider::new(Shape::rect(2.0, 2.0), v(10.0, 0.0));
    wall.layer = 0b10;
    let wall = world.insert(wall);
    let mut zone = Collider::new(Shape::circle(1.0), v(5.0, 0.0));
    zone.sensor = true;
    let zone = world.insert(zone);
    let ray = |filter: &Filter| world.raycast(DVec3::ZERO, DVec3::X, 50.0, filter);
    assert_eq!(ray(&Filter::default()).unwrap().collider, Some(wall));
    assert_eq!(ray(&Filter::mask(0b01)), None);
    assert_eq!(ray(&Filter::mask(0b10)).unwrap().collider, Some(wall));
    let sensors = Filter {
        sensors: true,
        ..Filter::default()
    };
    assert_eq!(ray(&sensors).unwrap().collider, Some(zone));
    assert_eq!(
        world.overlap(&Shape::circle(10.0), v(5.0, 0.0), &sensors),
        [wall, zone]
    );
    let without = Filter {
        exclude: Some(wall),
        ..Filter::default()
    };
    assert_eq!(ray(&without), None);
    // Touching is not overlapping.
    assert!(
        world
            .overlap(&Shape::rect(2.0, 2.0), v(8.0, 0.0), &Filter::default())
            .is_empty()
    );
}

#[test]
fn a_box_walks_up_a_ramp_over_the_top_and_down_again_in_2d() {
    let mut world = World::new_2d();
    // Floor at y = 100, a ramp up to a platform 20 higher, and a ramp down.
    add(&mut world, Shape::rect(1000.0, 20.0), v(0.0, 110.0));
    let ramp = DVec3::new(40.0, 20.0, 0.0);
    add(
        &mut world,
        Shape::ramp(ramp, DVec3::NEG_Y, DVec3::X),
        v(60.0, 90.0),
    );
    add(&mut world, Shape::rect(40.0, 20.0), v(100.0, 90.0));
    add(
        &mut world,
        Shape::ramp(ramp, DVec3::NEG_Y, DVec3::NEG_X),
        v(140.0, 90.0),
    );
    for shape in [
        Shape::rect(8.0, 12.0),
        Shape::circle(6.0),
        Shape::capsule_2d(4.0, 12.0),
    ] {
        let mut body = Body::new(&world, shape, v(20.0, 93.0));
        body.walk(&world, DVec3::ZERO, 900.0, 30);
        assert!(body.on_floor);
        let mut top: f64 = 200.0;
        let mut airborne = 0;
        for _ in 0..180 {
            body.walk(&world, v(60.0, 0.0), 900.0, 1);
            top = top.min(body.position.y);
            airborne += u32::from(!body.on_floor);
        }
        // Three seconds at 60 px/s is 180 px: slopes do not slow the walk down.
        assert!(body.position.x > 195.0, "{shape:?} {}", body.position);
        assert!(top < 75.0, "climbed: {top}");
        assert!(
            (body.position.y - 94.0).abs() < 0.6,
            "{shape:?} {}",
            body.position
        );
        assert!(airborne <= 2, "{shape:?} left the floor {airborne} times");
    }
}

#[test]
fn standing_on_a_slope_does_not_creep() {
    let mut world = World::new_3d();
    let slope = Shape::ramp(d3(10.0, 4.0, 10.0), DVec3::Y, DVec3::X);
    add(&mut world, slope, d3(0.0, 0.0, 0.0));
    for shape in [Shape::capsule(0.4, 1.8), Shape::cuboid(d3(0.6, 1.8, 0.6))] {
        let mut body = Body::new(&world, shape, d3(1.0, 3.0, 0.0));
        body.walk(&world, DVec3::ZERO, 20.0, 60);
        let rest = body.position;
        body.walk(&world, DVec3::ZERO, 20.0, 600);
        assert!(body.on_floor);
        assert!(
            (body.position - rest).length() < 1.0e-6,
            "{rest} {}",
            body.position
        );
    }
}

#[test]
fn a_steep_slope_is_a_wall() {
    let mut world = World::new_3d();
    add(
        &mut world,
        Shape::cuboid(d3(100.0, 2.0, 100.0)),
        d3(0.0, -1.0, 0.0),
    );
    // 63 degrees.
    let steep = Shape::ramp(d3(2.0, 4.0, 10.0), DVec3::Y, DVec3::X);
    add(&mut world, steep, d3(5.0, 2.0, 0.0));
    let mut body = Body::new(&world, Shape::capsule(0.4, 1.8), d3(0.0, 0.95, 0.0));
    body.walk(&world, d3(4.0, 0.0, 0.0), 20.0, 180);
    assert!(body.position.x < 4.5, "{}", body.position);
    assert!(body.position.y < 1.6, "{}", body.position);
}

#[test]
fn low_steps_are_climbed_and_high_ones_are_not() {
    for (height, climbs) in [(0.1, true), (0.28, true), (0.5, false)] {
        for shape in [Shape::capsule(0.4, 1.8), Shape::cuboid(d3(0.6, 1.8, 0.6))] {
            let mut world = World::new_3d();
            add(
                &mut world,
                Shape::cuboid(d3(100.0, 2.0, 100.0)),
                d3(0.0, -1.0, 0.0),
            );
            add(
                &mut world,
                Shape::cuboid(d3(4.0, height, 4.0)),
                d3(5.0, height / 2.0, 0.0),
            );
            let mut body = Body::new(&world, shape, d3(0.0, 0.95, 0.0));
            body.walk(&world, d3(3.0, 0.0, 0.0), 20.0, 90);
            if climbs {
                assert!(
                    body.position.x > 4.0,
                    "{height} {shape:?} {}",
                    body.position
                );
                assert!(
                    (body.position.y - (0.9 + height)).abs() < 0.02,
                    "{height} {shape:?} {}",
                    body.position
                );
                // And down the other side, staying on the ground.
                body.walk(&world, d3(3.0, 0.0, 0.0), 20.0, 90);
                assert!(body.position.x > 8.0);
                assert!((body.position.y - 0.9).abs() < 0.02, "{}", body.position);
            } else {
                assert!(
                    body.position.x < 3.0,
                    "{height} {shape:?} {}",
                    body.position
                );
            }
        }
    }
}

#[test]
fn jumping_leaves_the_floor_and_a_ceiling_stops_it() {
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(200.0, 10.0), v(0.0, 5.0));
    add(&mut world, Shape::rect(200.0, 10.0), v(0.0, -40.0));
    let mut body = Body::new(&world, Shape::rect(8.0, 10.0), v(0.0, -5.5));
    body.walk(&world, DVec3::ZERO, 900.0, 10);
    assert!(body.on_floor);
    body.velocity = v(0.0, -400.0);
    let mut bumped = false;
    for _ in 0..90 {
        body.velocity.y += 900.0 / 60.0;
        bumped |= body.step(&world, 1.0 / 60.0).on_ceiling;
        body.assert_free(&world);
    }
    assert!(bumped);
    assert!(body.on_floor);
    assert!((body.position.y - -5.01).abs() < 0.02, "{}", body.position);
}

/// A tile map drawn with characters: `#` solid, `/` and `\` slopes.
fn level(rows: &[&str]) -> World {
    let mut map = TileGrid::new(rows[0].len() as u32, rows.len() as u32, DVec2::splat(8.0));
    for (cy, row) in rows.iter().enumerate() {
        for (cx, c) in row.chars().enumerate() {
            let tile = match c {
                '#' => Tile::Solid,
                '/' => Tile::RampRight,
                '\\' => Tile::RampLeft,
                _ => Tile::Empty,
            };
            map.set(cx as i32, cy as i32, tile);
        }
    }
    let mut world = World::new_2d();
    world.add_tiles(map);
    world
}

#[test]
fn the_seams_between_tiles_do_not_snag() {
    let world = level(&[
        "                    ",
        "                    ",
        "####################",
    ]);
    for shape in [
        Shape::rect(6.0, 8.0),
        Shape::circle(4.0),
        Shape::capsule_2d(3.0, 10.0),
    ] {
        let mut body = Body::new(&world, shape, v(8.0, 8.0));
        body.walk(&world, DVec3::ZERO, 900.0, 30);
        for step in 0..120 {
            let before = body.position.x;
            body.walk(&world, v(60.0, 0.0), 900.0, 1);
            assert!(
                body.position.x - before > 0.99,
                "{shape:?} stuck at {before} (step {step})"
            );
        }
    }
}

#[test]
fn tile_slopes_are_walked_up_and_down() {
    let world = level(&[
        "                  ",
        "      /##\\        ",
        "     /####\\       ",
        "##################",
    ]);
    for shape in [Shape::rect(6.0, 8.0), Shape::circle(4.0)] {
        let mut body = Body::new(&world, shape, v(12.0, 19.0));
        body.walk(&world, DVec3::ZERO, 900.0, 30);
        let mut top: f64 = 100.0;
        for _ in 0..150 {
            body.walk(&world, v(50.0, 0.0), 900.0, 1);
            top = top.min(body.position.y);
        }
        assert!(body.position.x > 130.0, "{shape:?} {}", body.position);
        assert!(top < 5.0, "{shape:?} climbed to {top}");
        assert!(
            (body.position.y - 20.0).abs() < 0.6,
            "{shape:?} {}",
            body.position
        );
    }
}

#[test]
fn a_ray_over_tiles_reports_the_cell() {
    let world = level(&["    ", "  # ", "    "]);
    let hit = world
        .raycast(v(0.0, 12.0), DVec3::X, 100.0, &Filter::default())
        .unwrap();
    assert_eq!((hit.point.x, hit.collider), (16.0, None));
    assert_eq!(hit.tile.map(|(_, x, y)| (x, y)), Some((2, 1)));
    // Far outside the map there is nothing, and nothing takes forever.
    assert_eq!(
        world.raycast(
            v(-1.0e9, 500.0),
            DVec3::X,
            f64::INFINITY,
            &Filter::default()
        ),
        None
    );
}

#[test]
fn a_body_that_starts_inside_is_pushed_out() {
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(20.0, 20.0), v(0.0, 0.0));
    let mut body = Body::new(&world, Shape::rect(4.0, 4.0), v(11.0, 0.0));
    body.step(&world, 1.0 / 60.0);
    assert!(
        (body.position.x - 12.01).abs() < 1.0e-6,
        "{}",
        body.position
    );
    body.assert_free(&world);
}

#[test]
fn numbers_that_are_none_move_nothing_and_do_not_panic() {
    let mut world = World::new_3d();
    add(
        &mut world,
        Shape::sphere(f64::NAN),
        d3(f64::NAN, 0.0, f64::INFINITY),
    );
    add(
        &mut world,
        Shape::cuboid(DVec3::splat(1.0e300)),
        DVec3::splat(1.0e300),
    );
    let mut body = Body::new(&world, Shape::sphere(1.0), d3(0.0, 0.0, 0.0));
    body.velocity = d3(f64::NAN, f64::INFINITY, 0.0);
    body.step(&world, f64::NAN);
    assert!(body.position.is_finite());
    assert_eq!(
        world.raycast(DVec3::ZERO, DVec3::ZERO, 10.0, &Filter::default()),
        None
    );
    assert_eq!(
        world.raycast(DVec3::ZERO, DVec3::X, f64::NAN, &Filter::default()),
        None
    );
}

/// The same "random" numbers every time.
struct Dice(u64);

impl Dice {
    fn next(&mut self, low: f64, high: f64) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        low + (high - low) * ((self.0 >> 11) as f64 / (1u64 << 53) as f64)
    }
}

#[test]
fn a_thousand_random_moves_never_end_inside_anything() {
    let mut dice = Dice(7);
    for planar in [true, false] {
        for round in 0..20 {
            let mut world = if planar {
                World::new_2d()
            } else {
                World::new_3d()
            };
            let place = |dice: &mut Dice, size: f64| {
                let z = if planar { 0.0 } else { dice.next(-size, size) };
                d3(dice.next(-size, size), dice.next(-size, size), z)
            };
            for _ in 0..25 {
                let at = place(&mut dice, 20.0);
                let (a, b) = (dice.next(0.5, 6.0), dice.next(0.5, 6.0));
                let kind = dice.next(0.0, 3.0) as u32;
                let shape = match (planar, kind) {
                    (true, 0) => Shape::circle(a / 2.0),
                    (true, 1) => Shape::ramp(d3(a, b, 0.0), DVec3::NEG_Y, DVec3::X),
                    (true, _) => Shape::rect(a, b),
                    (false, 0) => Shape::sphere(a / 2.0),
                    (false, 1) => Shape::ramp(d3(a, b, a), DVec3::Y, DVec3::Z),
                    (false, _) => Shape::cuboid(d3(a, b, a)),
                };
                add(&mut world, shape, at);
            }
            let shape = match (planar, round % 3) {
                (true, 0) => Shape::circle(0.7),
                (true, 1) => Shape::rect(1.0, 1.4),
                (true, _) => Shape::capsule_2d(0.5, 2.0),
                (false, 0) => Shape::sphere(0.7),
                (false, 1) => Shape::cuboid(d3(1.0, 1.4, 1.0)),
                (false, _) => Shape::capsule(0.5, 2.0),
            };
            // Start somewhere free.
            let mut start = place(&mut dice, 22.0);
            while world.deepest(&shape, start, &Filter::default()).is_some() {
                start = place(&mut dice, 22.0);
            }
            let mut body = Body::new(&world, shape, start);
            body.config.skin = 0.001;
            for step in 0..50 {
                body.velocity = place(&mut dice, 400.0);
                let before = body.position;
                body.step(&world, 1.0 / 60.0);
                let deepest = world.deepest(&shape, body.position, &Filter::default());
                // A wedge of two surfaces may leave it a hair inside; never more than that.
                assert!(
                    deepest.is_none_or(|(depth, _)| depth < 0.01),
                    "planar {planar} round {round} step {step}: {deepest:?} from {before} to {}",
                    body.position
                );
            }
        }
    }
}

#[test]
fn long_rays_over_a_large_level_meet_the_first_thing() {
    let mut map = TileGrid::new(2000, 2000, DVec2::splat(8.0));
    map.set(1500, 1500, Tile::Solid);
    map.set(1700, 1700, Tile::Solid);
    let mut world = World::new_2d();
    world.add_tiles(map);
    let wall = world.insert(Collider::new(
        Shape::rect(16.0, 16.0),
        v(14_000.0, 14_000.0),
    ));
    let diagonal = DVec3::new(1.0, 1.0, 0.0);
    let start = std::time::Instant::now();
    for _ in 0..200 {
        let hit = world
            .raycast(DVec3::ZERO, diagonal, 1.0e6, &Filter::default())
            .unwrap();
        assert_eq!(hit.tile.map(|(_, x, y)| (x, y)), Some((1500, 1500)));
        assert!((hit.point - v(12_000.0, 12_000.0)).length() < 1.0e-6);
    }
    // Looking at all four million tiles each time would take minutes.
    assert!(start.elapsed().as_secs() < 30);
    // From the other end, the collider comes before the tiles.
    let hit = world
        .raycast(v(14_100.0, 14_100.0), -diagonal, 1.0e6, &Filter::default())
        .unwrap();
    assert_eq!(hit.collider, Some(wall));
}

#[test]
fn long_rays_agree_with_looking_at_everything() {
    let mut dice = Dice(11);
    for planar in [true, false] {
        let mut world = if planar {
            World::new_2d()
        } else {
            World::new_3d()
        };
        let span = if planar { 3000.0 } else { 200.0 };
        let mut solids = Vec::new();
        for _ in 0..200 {
            let z = if planar { 0.0 } else { dice.next(-span, span) };
            let at = d3(dice.next(-span, span), dice.next(-span, span), z);
            let side = dice.next(span / 100.0, span / 10.0);
            let shape = if planar {
                Shape::circle(side)
            } else {
                Shape::sphere(side)
            };
            add(&mut world, shape, at);
            solids.push((at, side));
        }
        for _ in 0..300 {
            let z = if planar { 0.0 } else { dice.next(-span, span) };
            let from = d3(dice.next(-span, span), dice.next(-span, span), z);
            let z = if planar { 0.0 } else { dice.next(-span, span) };
            let to = d3(dice.next(-span, span), dice.next(-span, span), z);
            let length = (to - from).length();
            let direction = (to - from) / length;
            // The nearest of all the balls, one by one.
            let nearest = solids
                .iter()
                .filter_map(|&(center, radius)| {
                    let oc = from - center;
                    let b = oc.dot(direction);
                    let room = b * b - (oc.length_squared() - radius * radius);
                    let t = -b - room.sqrt();
                    (room > 0.0 && t > 0.0 && t < length).then_some(t)
                })
                .min_by(f64::total_cmp);
            let inside = solids.iter().any(|&(c, r)| (from - c).length() < r);
            if inside {
                continue;
            }
            let hit = world.raycast(from, direction, length, &Filter::default());
            match (nearest, hit) {
                (None, None) => {}
                (Some(t), Some(hit)) => assert!((hit.distance - t).abs() < 1.0e-6, "{t} {hit:?}"),
                other => panic!("planar {planar}: {other:?}"),
            }
        }
    }
}

/// Walks a 3D shape at `velocity` over a flat floor with a 0.25 step at x = 1, and returns the
/// steps spent off the floor and the largest drop in one step.
fn over_a_step(shape: Shape, half_height: f64, velocity: DVec3) -> (Body, u32, f64) {
    let mut world = World::new_3d();
    add(
        &mut world,
        Shape::cuboid(d3(400.0, 1.0, 400.0)),
        d3(0.0, -0.5, 0.0),
    );
    add(
        &mut world,
        Shape::cuboid(d3(20.0, 0.25, 400.0)),
        d3(11.0, 0.125, 0.0),
    );
    let mut body = Body::new(&world, shape, d3(0.0, half_height + 0.001, 0.0));
    body.on_floor = true;
    let mut air = 0;
    let mut drop: f64 = 0.0;
    let steps = (2.0 / velocity.x / (1.0 / 60.0)) as u32;
    for _ in 0..steps {
        let before = body.position.y;
        body.walk(&world, velocity, 20.0, 1);
        air += u32::from(!body.on_floor);
        drop = drop.max(before - body.position.y);
    }
    (body, air, drop)
}

#[test]
fn round_shapes_climb_a_step_slowly_and_at_a_glance() {
    let shapes = [
        ("capsule", Shape::capsule(0.35, 1.8), 0.9),
        ("sphere", Shape::sphere(0.5), 0.5),
        ("box", Shape::cuboid(d3(0.6, 1.8, 0.6)), 0.9),
    ];
    // Slow, and mostly along the step.
    let glance = 75f64.to_radians();
    let velocities = [
        d3(0.05, 0.0, 0.0),
        d3(0.2, 0.0, 0.0),
        d3(0.6, 0.0, 0.0),
        d3(4.0 * glance.cos(), 0.0, 4.0 * glance.sin()),
    ];
    for (name, shape, half_height) in shapes {
        for velocity in velocities {
            let (body, air, drop) = over_a_step(shape, half_height, velocity);
            let at = body.position;
            assert!(
                at.x > 1.5 && (at.y - half_height - 0.25).abs() < 0.01,
                "{name} {velocity}: {at}"
            );
            assert_eq!(air, 0, "{name} {velocity} left the floor");
            assert!(drop < 0.01, "{name} {velocity} bounced by {drop}");
        }
    }
}

#[test]
fn round_shapes_climb_a_small_step_slowly_in_2d() {
    for (name, shape, half_height) in [
        ("circle", Shape::circle(5.0), 5.0),
        ("capsule", Shape::capsule_2d(4.0, 14.0), 7.0),
        ("rect", Shape::rect(8.0, 12.0), 6.0),
    ] {
        for speed in [0.5, 5.0, 30.0] {
            let mut world = World::new_2d();
            add(&mut world, Shape::rect(4000.0, 16.0), v(0.0, 8.0));
            add(&mut world, Shape::rect(500.0, 2.0), v(260.0, -1.0));
            let mut body = Body::new(&world, shape, v(0.0, -half_height - 0.01));
            body.on_floor = true;
            let mut air = 0;
            for _ in 0..(30.0 / speed * 60.0) as u32 {
                body.walk(&world, v(speed, 0.0), 900.0, 1);
                air += u32::from(!body.on_floor);
            }
            let at = body.position;
            assert!(
                at.x > 20.0 && (at.y + half_height + 2.0).abs() < 0.1,
                "{name} at {speed}: {at}"
            );
            assert_eq!(air, 0, "{name} at {speed} left the floor");
        }
    }
}

#[test]
fn round_shapes_stay_on_the_floor_going_down_stairs() {
    let mut world = World::new_3d();
    add(
        &mut world,
        Shape::cuboid(d3(100.0, 1.0, 10.0)),
        d3(0.0, -0.5, 0.0),
    );
    for i in 0..5 {
        let top = 0.25 * f64::from(i + 1);
        let x = 1.0 + 0.5 * f64::from(i);
        let wide = if i == 4 { 10.0 } else { 0.5 };
        add(
            &mut world,
            Shape::cuboid(d3(wide, top, 10.0)),
            d3(x + wide * 0.5, top * 0.5, 0.0),
        );
    }
    for speed in [0.3, 1.0, 3.0, 6.0] {
        let start = d3(5.0, 0.9 + 1.251, 0.0);
        let mut body = Body::new(&world, Shape::capsule(0.35, 1.8), start);
        body.on_floor = true;
        let mut air = 0;
        for _ in 0..(5.0 / speed * 60.0) as u32 {
            body.walk(&world, d3(-speed, 0.0, 0.0), 20.0, 1);
            air += u32::from(!body.on_floor);
        }
        assert!(body.position.y < 0.95, "at {speed}: {}", body.position);
        assert_eq!(air, 0, "at {speed} left the floor");
    }
}

#[test]
fn a_round_shape_rests_on_an_edge_but_not_on_a_steep_slope_or_a_ball() {
    let mut world = World::new_3d();
    add(
        &mut world,
        Shape::cuboid(d3(2.0, 4.0, 2.0)),
        d3(0.0, 2.0, 0.0),
    );
    // Its center is past the edge at x = 1, but not by its whole radius.
    let mut body = Body::new(&world, Shape::sphere(0.5), d3(1.45, 4.3, 0.0));
    body.walk(&world, DVec3::ZERO, 20.0, 60);
    assert!(body.on_floor, "slid off the edge: {}", body.position);
    assert_eq!(body.position.x, 1.45);

    let mut world = World::new_3d();
    add(&mut world, Shape::sphere(2.0), DVec3::ZERO);
    let mut body = Body::new(&world, Shape::sphere(0.5), d3(2.3, 1.0, 0.0));
    body.walk(&world, DVec3::ZERO, 20.0, 30);
    assert!(!body.on_floor && body.position.x > 2.3, "{}", body.position);
}

#[test]
fn a_sphere_climbs_stairs_with_treads_as_short_as_its_radius_and_no_higher_wall() {
    let stairs = |height: f64| {
        let mut world = World::new_3d();
        add(
            &mut world,
            Shape::cuboid(d3(100.0, 1.0, 10.0)),
            d3(0.0, -0.5, 0.0),
        );
        for i in 0..5 {
            let top = height * f64::from(i + 1);
            let x = 1.0 + 0.5 * f64::from(i);
            let wide = if i == 4 { 10.0 } else { 0.5 };
            add(
                &mut world,
                Shape::cuboid(d3(wide, top, 10.0)),
                d3(x + wide * 0.5, top * 0.5, 0.0),
            );
        }
        world
    };
    for speed in [0.3, 3.0] {
        for (height, climbs) in [(0.25, true), (0.29, true), (0.32, false), (0.5, false)] {
            let world = stairs(height);
            let mut body = Body::new(&world, Shape::sphere(0.5), d3(0.0, 0.501, 0.0));
            body.on_floor = true;
            body.walk(
                &world,
                d3(speed, 0.0, 0.0),
                20.0,
                (6.0 / speed * 60.0) as u32,
            );
            let at = body.position;
            if climbs {
                assert!(at.x > 4.0, "{height} at {speed}: {at}");
                assert!((at.y - 0.5 - 5.0 * height).abs() < 0.02, "{height}: {at}");
            } else {
                assert!(at.x < 1.0 && at.y < 0.6, "{height} at {speed}: {at}");
            }
        }
    }
}

#[test]
fn an_endless_ray_that_meets_nothing_is_quick_in_a_large_level() {
    let mut world = World::new_3d();
    for i in 0..3000 {
        let at = d3(f64::from(i % 60) * 3.0, 0.0, f64::from(i / 60) * 3.0);
        add(&mut world, Shape::cuboid(DVec3::ONE), at);
    }
    let start = std::time::Instant::now();
    for (from, towards) in [
        (d3(0.0, 5.0, 0.0), d3(1.0, 0.0, 1.0)),
        (d3(0.0, 5.0, 0.0), d3(-1.0, -1.0, -1.0)),
        (d3(-50.0, 0.0, -50.0), d3(1.0, 1.0, 1.0)),
    ] {
        for length in [1.0e4, f64::INFINITY] {
            assert_eq!(
                world.raycast(from, towards, length, &Filter::default()),
                None
            );
        }
    }
    let hit = world
        .raycast(
            d3(-5.0, 0.0, 0.0),
            DVec3::X,
            f64::INFINITY,
            &Filter::default(),
        )
        .expect("the first box");
    assert!((hit.distance - 4.5).abs() < 1.0e-9, "{}", hit.distance);
    // It took seconds for each ray: this is far from the time either way.
    assert!(start.elapsed().as_secs() < 2, "{:?}", start.elapsed());
}

#[test]
fn a_ray_meets_a_box_of_no_thickness() {
    let mut world = World::new_3d();
    add(&mut world, Shape::cuboid(d3(50.0, 0.0, 50.0)), DVec3::ZERO);
    for (from, towards) in [(5.0, -1.0), (-5.0, 1.0)] {
        let hit = world
            .raycast(
                d3(1.0, from, 2.0),
                d3(0.0, towards, 0.0),
                100.0,
                &Filter::default(),
            )
            .expect("the floor");
        assert_eq!(hit.distance, 5.0);
        assert_eq!(hit.normal, d3(0.0, -towards, 0.0));
    }
}

#[test]
fn a_character_with_a_position_that_is_none_is_not_moved() {
    let mut world = World::new_3d();
    add(&mut world, Shape::sphere(1.0), DVec3::ZERO);
    let mut body = Body::new(&world, Shape::sphere(1.0), d3(5.0, f64::NAN, 0.0));
    body.velocity = d3(1.0, 0.0, 0.0);
    body.step(&world, 1.0 / 60.0);
    assert_eq!(body.position.x, 5.0);
    assert!(body.position.y.is_nan() && !body.on_floor);
}

#[test]
fn pushing_long_against_an_edge_too_high_to_step_never_creeps_over_it() {
    for (name, shape, radius, half_height) in [
        ("sphere", Shape::sphere(0.5), 0.5, 0.5),
        ("wide capsule", Shape::capsule(1.0, 3.0), 1.0, 1.5),
    ] {
        for height in [0.32, 0.4, 0.45] {
            for (speed, max_slope) in [(0.01, 46.0f64), (0.3, 46.0), (3.0, 46.0), (0.01, 25.0)] {
                let mut world = World::new_3d();
                add(
                    &mut world,
                    Shape::cuboid(d3(100.0, 1.0, 10.0)),
                    d3(0.0, -0.5, 0.0),
                );
                add(
                    &mut world,
                    Shape::cuboid(d3(20.0, height, 10.0)),
                    d3(11.0, height * 0.5, 0.0),
                );
                let start = d3(1.0 - radius - 0.01, half_height + 0.001, 0.0);
                let mut body = Body::new(&world, shape, start);
                body.config.max_slope = max_slope.to_radians();
                body.on_floor = true;
                body.walk(&world, d3(speed, 0.0, 0.0), 20.0, 6000);
                let at = body.position;
                assert!(
                    at.x < 1.0 && at.y - half_height < 0.1,
                    "{name} at {speed} over {height}: {at}"
                );
            }
        }
    }
}

/// The distance of a ray of 500 along `direction`, if it meets anything.
fn ray(world: &World, from: DVec3, direction: DVec3) -> Option<f64> {
    world
        .raycast(from, direction, 500.0, &Filter::default())
        .map(|h| h.distance)
}

#[test]
fn a_ray_does_not_get_through_the_seam_between_two_boxes_or_tiles() {
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(8.0, 8.0), v(4.0, 100.0));
    add(&mut world, Shape::rect(8.0, 8.0), v(12.0, 100.0));
    for x in [7.9, 8.0, 8.1] {
        assert_eq!(ray(&world, v(x, 0.0), DVec3::Y), Some(96.0), "x {x}");
        assert_eq!(ray(&world, v(x, 200.0), DVec3::NEG_Y), Some(96.0), "x {x}");
    }

    let mut tiles = TileGrid::new(10, 3, DVec2::splat(8.0));
    for x in 0..10 {
        for y in 0..3 {
            tiles.set(x, y, Tile::Solid);
        }
    }
    tiles.origin = DVec2::new(0.0, 100.0);
    let mut world = World::new_2d();
    world.add_tiles(tiles);
    for x in [12.0, 16.0, 40.0] {
        assert_eq!(ray(&world, v(x, 0.0), DVec3::Y), Some(100.0), "x {x}");
    }
    assert_eq!(ray(&world, v(-50.0, 108.0), DVec3::X), Some(50.0));
    // Along the top of the floor or its end there is nothing in the way.
    assert_eq!(ray(&world, v(-50.0, 100.0), DVec3::X), None);
    assert_eq!(ray(&world, v(80.0, 0.0), DVec3::Y), None);

    let mut world = World::new_3d();
    for x in 0..4 {
        for z in 0..4 {
            let at = d3(f64::from(x) + 0.5, -0.5, f64::from(z) + 0.5);
            add(&mut world, Shape::cuboid(DVec3::ONE), at);
        }
    }
    for (x, z) in [(1.5, 1.5), (2.0, 1.5), (1.5, 2.0), (2.0, 2.0)] {
        let found = ray(&world, d3(x, 5.0, z), DVec3::NEG_Y);
        assert_eq!(found, Some(5.0), "({x}, {z})");
    }
    let sight = ray(&world, d3(2.0, -0.5, -5.0), DVec3::Z);
    assert_eq!(sight, Some(5.0));
    // Along the top of the floor there is nothing in the way.
    assert_eq!(ray(&world, d3(2.0, 0.0, -5.0), DVec3::Z), None);
}

#[test]
fn a_ray_does_not_get_through_the_seam_of_a_tile_slope() {
    let mut tiles = TileGrid::new(2, 2, DVec2::splat(8.0));
    tiles.set(0, 1, Tile::Solid);
    tiles.set(1, 0, Tile::RampRight);
    tiles.set(1, 1, Tile::Solid);
    let mut world = World::new_2d();
    world.add_tiles(tiles);
    // Down the line between the two columns, where the slope starts.
    assert_eq!(ray(&world, v(8.0, -10.0), DVec3::Y), Some(18.0));
    // Along the top of the first column it runs free, until it meets the foot of the slope.
    assert_eq!(ray(&world, v(-10.0, 8.0), DVec3::X), Some(18.0));
}

#[test]
fn a_collider_that_is_nowhere_does_not_hide_the_others_from_long_rays() {
    for nowhere in [f64::NAN, f64::INFINITY] {
        let mut world = World::new_2d();
        add(&mut world, Shape::rect(10.0, 10.0), v(400.0, 0.0));
        add(&mut world, Shape::rect(10.0, 10.0), v(nowhere, 0.0));
        // Enough things elsewhere for the ray to be looked up piece by piece.
        for i in 0..70 {
            add(&mut world, Shape::rect(4.0, 4.0), v(f64::from(i), 500.0));
        }
        assert_eq!(ray(&world, DVec3::ZERO, DVec3::X), Some(395.0), "{nowhere}");
    }
}

#[test]
fn a_fast_body_moving_diagonally_does_not_pass_through_what_is_on_its_way() {
    let mut world = World::new_2d();
    add(&mut world, Shape::rect(8.0, 8.0), v(10.0, 10.0));
    let mut body = Body::new(&world, Shape::rect(4.0, 4.0), DVec3::ZERO);
    // 20 pixels a step on each axis: going level and then down would go around the block.
    body.velocity = v(1200.0, 1200.0);
    let result = body.step(&world, 1.0 / 60.0);
    assert!(!result.hits.is_empty(), "nothing was touched: {result:?}");
    let inside = |p: DVec3| (p.x - 10.0).abs() < 6.0 && (p.y - 10.0).abs() < 6.0;
    assert!(!inside(body.position), "{:?}", body.position);
    // It lands on the block and goes on along it, or past it, but never ends beyond its far side
    // below the top.
    assert!(body.position.y <= 4.0 + 0.05, "{:?}", body.position);
}

#[test]
fn a_fast_diagonal_move_stops_at_thin_things_of_any_direction() {
    for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        // A plate of 2 pixels across the diagonal, much thinner than one step.
        let mut world = World::new_2d();
        add(&mut world, Shape::rect(30.0, 2.0), v(60.0 * sx, 60.0 * sy));
        let mut body = Body::new(&world, Shape::rect(4.0, 4.0), DVec3::ZERO);
        body.velocity = v(7200.0 * sx, 7200.0 * sy);
        let result = body.step(&world, 1.0 / 60.0);
        assert!(!result.hits.is_empty(), "{sx} {sy}: {result:?}");
        assert!(
            body.position.y * sy < 60.0,
            "{sx} {sy}: {:?}",
            body.position
        );
    }
}

#[test]
fn a_fast_diagonal_move_in_3d_does_not_go_around_a_block() {
    let mut world = World::new_3d();
    add(
        &mut world,
        Shape::cuboid(DVec3::splat(2.0)),
        d3(5.0, -5.0, 0.0),
    );
    let mut body = Body::new(&world, Shape::cuboid(DVec3::splat(0.5)), DVec3::ZERO);
    body.velocity = d3(600.0, -600.0, 0.0);
    let result = body.step(&world, 1.0 / 60.0);
    assert!(!result.hits.is_empty(), "{result:?}");
    assert!(body.position.y >= -3.75 - 0.01, "{:?}", body.position);
}

#[test]
fn a_map_without_bounds_answers_like_a_rectangular_one() {
    let cells = [(0, 0), (1, 0), (-9, 2), (7, 7), (8, 8), (-8, -8)];
    let mut tiles = TileGrid::sparse(DVec2::splat(8.0));
    assert_eq!((tiles.columns(), tiles.rows()), (0, 0));
    for (x, y) in cells {
        tiles.set(x, y, Tile::Solid);
    }
    tiles.set(500_000_000, -500_000_000, Tile::Solid);
    for (x, y) in cells {
        assert_eq!(tiles.get(x, y), Tile::Solid);
    }
    assert_eq!(tiles.get(2, 0), Tile::Empty);
    tiles.set(1, 0, Tile::Empty);
    assert_eq!(tiles.get(1, 0), Tile::Empty);
    let mut world = World::new_2d();
    let id = world.add_tiles(tiles);
    // Short and long rays, the long ones past everything.
    for length in [200.0, 1.0e7] {
        let hit = world.raycast(v(-68.0, -100.0), DVec3::Y, length, &Filter::default());
        let y = hit.map(|h| h.point.y);
        assert!(
            y.is_some_and(|y| (y - 16.0).abs() < 1.0e-6),
            "{length}: {y:?}"
        );
        let hit = world.raycast(v(4.0, -100.0), DVec3::Y, length, &Filter::default());
        assert_eq!(hit.and_then(|h| h.tile), Some((id, 0, 0)), "{length}");
        let hit = world.raycast(v(20.0, -100.0), DVec3::Y, length, &Filter::default());
        assert_eq!(hit, None, "nothing is below: {length}");
    }
    let far = world.overlap_tiles(
        &Shape::rect(2.0, 2.0),
        v(4.000_000_004e9, -3.999_999_996e9),
        &Filter::default(),
    );
    assert_eq!(far, [id]);
}
