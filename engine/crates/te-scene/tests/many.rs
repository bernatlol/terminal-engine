//! Many bodies at once, and maps that change all the time.

use te_scene::{
    Body, BodyKind, DVec2, Input, Particles, Shape, Stage, Tile, TileMap, single_frame,
};

const DT: f64 = 1.0 / 60.0;

fn floor_map() -> TileMap {
    let image = te_gfx::Framebuffer::new(8, 8);
    let mut map = TileMap::new(single_frame(image).expect("the tile has a size"));
    map.solid_ids.insert(0);
    for cx in -10..200 {
        map.set(cx, 20, Some(0));
    }
    map
}

#[test]
fn three_hundred_falling_bodies_come_to_rest_on_a_tile_floor() {
    let mut stage = Stage::default();
    stage.add_root("floor", floor_map());
    let mut balls = Vec::new();
    for n in 0..300 {
        let mut ball = Body::new_2d(Shape::circle(2.0), BodyKind::Dynamic);
        // They do not collide with each other: only with the floor.
        ball.layer = 0b10;
        let ball = stage.add_root("ball", ball);
        let at = DVec2::new(f64::from(n) * 5.0, f64::from(n % 7) * 10.0);
        stage.tree.transform2_mut(ball).unwrap().position = at;
        balls.push(ball);
    }
    let input = Input::new();
    for _ in 0..90 {
        stage.step(&input, DT);
    }
    for ball in balls {
        let at = stage.tree.global_position2(ball);
        assert!((at.y - 157.99).abs() < 0.02, "{at}");
    }
}

#[test]
fn a_map_that_changes_every_step_stays_right() {
    let mut stage = Stage::default();
    let map = stage.add_root("floor", floor_map());
    let ball = stage.add_root("ball", Body::new_2d(Shape::circle(2.0), BodyKind::Dynamic));
    stage.tree.transform2_mut(ball).unwrap().position = DVec2::new(40.0, 150.0);
    let input = Input::new();
    for n in 0..200 {
        stage
            .tree
            .get_mut::<TileMap>(map)
            .unwrap()
            .set(n % 50 + 100, 3, Some(0));
        stage.step(&input, DT);
    }
    assert!(stage.tree.get::<Body>(ball).unwrap().on_floor);
    // The floor under it goes away, and it falls.
    for cx in 0..10 {
        stage
            .tree
            .get_mut::<TileMap>(map)
            .unwrap()
            .set(cx, 20, None);
    }
    for _ in 0..30 {
        stage.step(&input, DT);
    }
    assert!(stage.tree.global_position2(ball).y > 180.0);
}

#[test]
fn thousands_of_random_tree_operations_keep_it_consistent() {
    use te_scene::{Plain, Tree};

    let mut seed = 5u64;
    let mut dice = move |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % n.max(1)
    };
    let mut tree = Tree::new();
    let mut known = vec![tree.root()];
    for step in 0..20_000 {
        let a = known[dice(known.len())];
        let b = known[dice(known.len())];
        match dice(9) {
            0 | 1 => known.push(tree.create("loose", Plain)),
            2 => {
                let _ = tree.add(a, b);
            }
            3 => {
                if let Some(parent) = tree.parent(b) {
                    tree.remove(parent, b).unwrap();
                }
            }
            4 => tree.queue_free(a),
            5 => {
                for id in tree.detach_queued() {
                    tree.free(id);
                }
            }
            6 => tree.release(a),
            7 => tree.add_to_group(a, "some"),
            _ => tree.remove_from_group(a, "some"),
        }
        if step % 500 != 0 {
            continue;
        }
        known.retain(|&id| tree.contains(id));
        assert_eq!(tree.len(), known.len());
        for &id in &known {
            for &child in tree.children(id) {
                assert_eq!(tree.parent(child), Some(id));
            }
            if let Some(parent) = tree.parent(id) {
                assert!(tree.children(parent).contains(&id));
                assert_eq!(tree.is_inside_tree(id), tree.is_inside_tree(parent));
            } else {
                assert_eq!(tree.is_inside_tree(id), id == tree.root());
            }
        }
        for id in tree.group("some") {
            assert!(tree.is_inside_tree(id) && tree.is_in_group(id, "some"));
        }
        tree.take_events();
    }
}

#[test]
fn changing_which_tiles_are_solid_or_slopes_changes_the_collisions() {
    let image = te_gfx::Framebuffer::new(8, 8);
    let mut map = TileMap::new(single_frame(image).expect("the tile has a size"));
    map.set(0, 0, Some(0));
    let mut stage = Stage::default();
    let map = stage.add_root("floor", map);
    // A ray going down the left side of the tile.
    let hit = |stage: &mut Stage| {
        let down = stage.space.raycast_2d(
            &stage.tree,
            DVec2::new(2.0, -10.0),
            DVec2::Y,
            100.0,
            u32::MAX,
            None,
        );
        down.map(|hit| hit.distance.round())
    };
    let change = |stage: &mut Stage, change: fn(&mut TileMap)| {
        change(stage.tree.get_mut::<TileMap>(map).unwrap());
    };
    assert_eq!(hit(&mut stage), None);
    change(&mut stage, |map| {
        map.solid_ids.insert(0);
    });
    assert_eq!(hit(&mut stage), Some(10.0));
    change(&mut stage, |map| {
        map.slopes.insert(0, Tile::RampRight);
    });
    assert_eq!(hit(&mut stage), Some(16.0));
    change(&mut stage, |map| {
        map.slopes.clear();
        map.solid_ids.clear();
    });
    assert_eq!(hit(&mut stage), None);
}

#[test]
fn an_overlap_finds_a_tile_map() {
    let mut stage = Stage::default();
    let floor = stage.add_root("floor", floor_map());
    let shape = Shape::rect(4.0, 4.0);
    let at = |stage: &mut Stage, y: f64, mask| {
        let at = DVec2::new(20.0, y);
        stage.space.overlap_2d(&stage.tree, &shape, at, mask)
    };
    assert_eq!(at(&mut stage, 161.0, u32::MAX), [floor]);
    assert!(at(&mut stage, 150.0, u32::MAX).is_empty());
    assert!(at(&mut stage, 161.0, 0b10).is_empty());
}

#[test]
fn particles_that_live_next_to_nothing_do_not_stop_the_emitter_for_good() {
    let mut stage = Stage::default();
    let mut spark = Particles::default();
    spark.lifetime = 1.0e-320;
    let spark = stage.add_root("spark", spark);
    stage.step(&Input::new(), DT);
    stage.tree.get_mut::<Particles>(spark).unwrap().lifetime = 1.0;
    // Long enough for the ones of the first step to be gone.
    for _ in 0..90 {
        stage.step(&Input::new(), DT);
    }
    assert!(stage.tree.get::<Particles>(spark).unwrap().count() > 0);
}

#[test]
fn a_map_replaced_by_another_one_gets_its_collisions() {
    let level = |row: i32| {
        let mut map = floor_map();
        for cx in -10..200 {
            map.set(cx, 20, None);
            map.set(cx, row, Some(0));
        }
        map
    };
    let mut stage = Stage::default();
    let map = stage.add_root("floor", level(5));
    let floor = |stage: &mut Stage| {
        let from = DVec2::new(20.0, 0.0);
        let space = &mut stage.space;
        let hit = space.raycast_2d(&stage.tree, from, DVec2::Y, 400.0, 1, None);
        hit.map(|hit| hit.point.y)
    };
    assert_eq!(floor(&mut stage), Some(40.0));
    *stage.tree.get_mut::<TileMap>(map).expect("a map") = level(12);
    assert_eq!(floor(&mut stage), Some(96.0));
}

#[test]
fn a_tile_far_away_from_the_rest_does_not_turn_their_collisions_off() {
    for far in [
        (-1_000_000, 20),
        (3, -1_000_000),
        (2_000_000_000, 2_000_000_000),
        (i32::MIN, i32::MIN),
    ] {
        let mut stage = Stage::default();
        let mut map = floor_map();
        map.set(far.0, far.1, Some(0));
        let floor = stage.add_root("floor", map);
        let ball = stage.add_root("ball", Body::new_2d(Shape::circle(2.0), BodyKind::Dynamic));
        stage.tree.transform2_mut(ball).unwrap().position = DVec2::new(1500.0, 100.0);
        let input = Input::new();
        for _ in 0..90 {
            stage.step(&input, DT);
        }
        let at = stage.tree.global_position2(ball);
        assert!((at.y - 157.99).abs() < 0.02, "{far:?}: {at}");
        // The far one is there too.
        let middle = DVec2::new(f64::from(far.0) + 0.5, f64::from(far.1) + 0.5) * 8.0;
        let found = stage
            .space
            .overlap_2d(&stage.tree, &Shape::rect(2.0, 2.0), middle, u32::MAX);
        assert_eq!(found, [floor], "{far:?}");
        // A ray from high above still meets the floor.
        let down = stage.space.raycast_2d(
            &stage.tree,
            DVec2::new(100.0, -5000.0),
            DVec2::new(0.0, 1.0),
            1.0e7,
            u32::MAX,
            None,
        );
        assert_eq!(down.map(|hit| hit.point.y), Some(160.0), "{far:?}");
    }
}
