//! Example: a 2D platformer made of nodes. A tile map with slopes, a character controller,
//! coins and spikes as areas, enemies that patrol, a camera that follows, signals, a timer node
//! and particles. All the pictures are made in code.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example platformer -- [--headless] [--frames N]
//!       [--mode NAME] [--snapshot FILE.png]
//!
//! A and D or the side arrows walk, space, W or the up arrow jumps (hold it to jump higher),
//! R starts again, Q quits. `--headless` uses no terminal and a robot plays; `--snapshot`
//! implies it and saves the last frame as a picture.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use te_core::logging;
use te_gfx::encode::Mode;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{
    AnimatedSprite, Animation, Area, Behavior, Body, BodyKind, Camera2D, Control, DVec2, Game,
    GameOptions, Input, Node2D, NodeId, NodeKind, Painter, Particles, Place, Screen, Shape, Sheet,
    Sprite, Stage, Tile, TileMap, Timer, Transform2, run_game, single_frame,
};
use te_term::{Color, CrosstermBackend, HeadlessBackend, Key, Style};

const USAGE: &str =
    "Usage: platformer [--headless] [--frames N] [--mode NAME] [--snapshot FILE.png]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (120, 40);

/// Side of a tile, in pixels.
const TILE: f64 = 8.0;

/// The level, in six screens side by side. `#` ground, `=` bricks, `/` `\` slopes, `^` spikes,
/// `o` coin, `e` enemy, `P` start, `F` flag.
const LEVEL: [[&str; 12]; 6] = [
    [
        "#...............",
        "#...............",
        "#...............",
        "#...............",
        "#........ooo....",
        "#...............",
        "#.......=====...",
        "#...............",
        "#.P..oo.........",
        "################",
        "################",
        "################",
    ],
    [
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        ".......oo.......",
        "....../##\\......",
        "...../####\\..e..",
        "################",
        "################",
        "################",
    ],
    [
        "................",
        "................",
        "................",
        "................",
        "................",
        "......ooo.......",
        "................",
        "................",
        ".............e..",
        "######...#######",
        "######...#######",
        "######...#######",
    ],
    [
        "................",
        "................",
        "................",
        "................",
        "................",
        ".........ooo....",
        "........=====...",
        "................",
        "...^^^..........",
        "################",
        "################",
        "################",
    ],
    [
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "...........oo...",
        "..........####..",
        "....e...######..",
        "################",
        "################",
        "################",
    ],
    [
        "...............#",
        "...............#",
        "...............#",
        "...............#",
        "...............#",
        "...............#",
        "....ooo........#",
        "...............#",
        ".........F.....#",
        "################",
        "################",
        "################",
    ],
];

const COLUMNS: i32 = 96;
const ROWS: i32 = 12;

const PLAYER_LAYER: u32 = 0b10;
const ENEMY_LAYER: u32 = 0b100;
const WALK: f64 = 56.0;
const JUMP: f64 = 190.0;
const GRAVITY: f64 = 600.0;

/// Colors of the pixel art, by letter.
fn color(letter: char) -> Rgba {
    match letter {
        'k' => Rgba::rgb(24, 20, 37),
        'w' => Rgba::rgb(244, 244, 236),
        'r' => Rgba::rgb(216, 67, 72),
        'o' => Rgba::rgb(240, 140, 52),
        'y' => Rgba::rgb(255, 214, 74),
        's' => Rgba::rgb(246, 188, 140),
        'b' => Rgba::rgb(58, 92, 196),
        'g' => Rgba::rgb(86, 178, 76),
        'G' => Rgba::rgb(46, 128, 66),
        'd' => Rgba::rgb(142, 92, 62),
        'D' => Rgba::rgb(108, 68, 52),
        'm' => Rgba::rgb(170, 90, 160),
        'M' => Rgba::rgb(112, 56, 122),
        'x' => Rgba::rgb(180, 188, 204),
        _ => Rgba::TRANSPARENT,
    }
}

/// Frames drawn with letters, side by side in one sheet.
fn sheet(frames: &[&[&str]]) -> Sheet {
    let (w, h) = (frames[0][0].len(), frames[0].len());
    let mut image = Framebuffer::new((w * frames.len()) as u32, h as u32);
    for (n, frame) in frames.iter().enumerate() {
        for (y, row) in frame.iter().enumerate() {
            for (x, letter) in row.chars().enumerate() {
                image.set((n * w + x) as i32, y as i32, color(letter));
            }
        }
    }
    let sheet = te_gfx::sprite::SpriteSheet::new(image, w as u32, h as u32);
    std::sync::Arc::new(sheet.expect("frames have a size"))
}

fn player_sheet() -> Sheet {
    const HEAD: [&str; 5] = ["..rrrr..", ".rrrrrrr", ".ssksk..", ".sssss..", "..ooo..."];
    let body = |rows: [&'static str; 5]| -> Vec<&'static str> {
        HEAD.iter().copied().chain(rows).collect()
    };
    let stand = body([".oooooo.", "s.bbbb.s", "..bbbb..", "..b..b..", ".kk..kk."]);
    let left = body(["soooooo.", "..bbbb.s", "..bbbb..", ".b....b.", "kk....kk"]);
    let right = body([".oooooos", "s.bbbb..", "..bbbb..", "...bb...", "..kkk..."]);
    let jump = body(["soooooos", "..bbbb..", ".bbbbbb.", ".kk..kk.", "........"]);
    sheet(&[&stand, &left, &right, &jump])
}

fn enemy_sheet() -> Sheet {
    sheet(&[
        &[
            "..mmmm..", ".mmmmmm.", "mwkmmkwm", "mwkmmkwm", "mmmmmmmm", "mMMMMMMm", ".mm..mm.",
            "kk....kk",
        ],
        &[
            "........", "..mmmm..", ".mmmmmm.", "mwkmmkwm", "mwkmmkwm", "mMMMMMMm", "mmmmmmmm",
            ".kk..kk.",
        ],
    ])
}

fn coin_sheet() -> Sheet {
    sheet(&[
        &[".yyyy.", "yywwyy", "yywyoy", "yywyoy", "yyooyy", ".yyyy."],
        &["..yy..", ".ywyy.", ".ywoy.", ".ywoy.", ".yooy.", "..yy.."],
        &["..yy..", "..wy..", "..wy..", "..wy..", "..yy..", "..yy.."],
        &["..yy..", ".yywy.", ".yowy.", ".yowy.", ".yooy.", "..yy.."],
    ])
}

fn flag_sheet() -> Sheet {
    let pole = |cloth: [&'static str; 6]| -> Vec<&'static str> {
        let mut rows = vec![".y......."];
        rows.extend(cloth);
        rows.extend([".x......."; 8]);
        rows.push("kkk......");
        rows
    };
    let a = pole([
        ".xgg.....",
        ".xggggg..",
        ".xggwgggg",
        ".xggggg..",
        ".xgg.....",
        ".x.......",
    ]);
    let b = pole([
        ".x.......",
        ".xgggg...",
        ".xggwgg..",
        ".xggggggg",
        ".xgg..ggg",
        ".x.......",
    ]);
    sheet(&[&a, &b])
}

/// Tiles: 0 grass, 1 earth, 2 bricks, 3 slope up to the right, 4 slope up to the left,
/// 5 spikes.
fn tile_sheet() -> Sheet {
    let mut image = Framebuffer::new(48, 8);
    for y in 0..8i32 {
        for x in 0..8i32 {
            let speck = (x * 5 + y * 3) % 11 == 0;
            let earth = if speck { color('D') } else { color('d') };
            let turf = |depth: i32| match depth {
                0 => color('g'),
                1 => color('G'),
                _ => earth,
            };
            image.set(x, y, turf(y));
            image.set(8 + x, y, earth);
            let mortar = y % 4 == 3 || (x + if y / 4 == 0 { 0 } else { 4 }) % 8 == 7;
            let brick = if mortar { color('D') } else { color('o') };
            image.set(16 + x, y, brick);
            // Below the diagonal: the depth under the surface of a slope.
            if y >= 7 - x {
                image.set(24 + x, y, turf(y - (7 - x)));
            }
            if y >= x {
                image.set(32 + x, y, turf(y - x));
            }
            // Two spikes of four pixels.
            let from_tip = y - 3;
            let apart = if x % 4 < 2 { 1 - x % 4 } else { x % 4 - 2 };
            if from_tip >= apart * 2 {
                image.set(40 + x, y, color(if y > 5 { 'x' } else { 'w' }));
            }
        }
    }
    let sheet = te_gfx::sprite::SpriteSheet::new(image, 8, 8);
    std::sync::Arc::new(sheet.expect("tiles have a size"))
}

/// Hills far behind, which move more slowly than the level: a node type of the game's own.
#[derive(Debug)]
struct Hills {
    /// Part of the camera's movement they follow.
    depth: f64,
    color: Rgba,
    height: f64,
    spacing: f64,
}

impl NodeKind for Hills {
    fn type_name(&self) -> &'static str {
        "Hills"
    }

    fn place(&self) -> Place {
        Place::D2(Transform2::default())
    }

    fn draw(&self, painter: &mut Painter<'_>) {
        let (w, h) = (painter.screen.width(), painter.screen.height());
        let zoom = painter.view.matrix2.x_axis.x;
        let shift = painter.view.translation * self.depth;
        for x in 0..w {
            let world = (f64::from(x) - shift.x) / zoom;
            let at = (world / self.spacing).rem_euclid(1.0) * 2.0 - 1.0;
            let top = 92.0 - self.height * (1.0 - at * at);
            let top = (top * zoom + painter.view.translation.y * 0.5 + 8.0).round();
            let top = top.clamp(0.0, f64::from(h)) as u32;
            painter
                .screen
                .canvas
                .rectfill(x as i32, top as i32, 1, h - top, self.color);
        }
    }
}

/// What the player is doing with the keys.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Controls {
    walk: f64,
    jump: bool,
    jump_pressed: bool,
}

/// What the parts of the game tell each other.
#[derive(Debug, Default)]
struct State {
    controls: Controls,
    coins: u32,
    total_coins: u32,
    lives: u32,
    stomped: u32,
    hurt: u32,
    won: bool,
    /// The player is out of play until the respawn timer ends.
    down: bool,
}

type Shared = Rc<RefCell<State>>;

struct Player {
    state: Shared,
    sprite: NodeId,
    /// Time left in which a jump still works after walking off a ledge.
    coyote: f64,
    /// Time left in which a jump pressed early is remembered.
    buffered: f64,
}

impl Behavior for Player {
    fn fixed_update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, dt: f64) {
        let (controls, out) = {
            let state = self.state.borrow();
            (state.controls, state.down || state.lives == 0 || state.won)
        };
        let controls = if out { Controls::default() } else { controls };
        let Some(body) = stage.tree.get_mut::<Body>(node) else {
            return;
        };
        self.coyote = if body.on_floor { 0.1 } else { self.coyote - dt };
        self.buffered = if controls.jump_pressed {
            0.12
        } else {
            self.buffered - dt
        };
        body.velocity.x = controls.walk * WALK;
        body.velocity.y = (body.velocity.y + GRAVITY * dt).min(260.0);
        if self.buffered > 0.0 && self.coyote > 0.0 {
            body.velocity.y = -JUMP;
            (self.buffered, self.coyote) = (0.0, 0.0);
        }
        // Letting go of the key cuts the jump short.
        if !controls.jump && body.velocity.y < -JUMP * 0.45 {
            body.velocity.y = -JUMP * 0.45;
        }
        let (on_floor, velocity) = (body.on_floor, body.velocity);
        stage.space.move_and_slide(&mut stage.tree, node, dt);
        if let Some(sprite) = stage.tree.get_mut::<AnimatedSprite>(self.sprite) {
            if velocity.x != 0.0 {
                sprite.flip_x = velocity.x < 0.0;
            }
            sprite.play(match (on_floor, velocity.x != 0.0) {
                (false, _) => "jump",
                (true, true) => "run",
                (true, false) => "idle",
            });
        }
    }
}

struct Enemy {
    direction: f64,
}

impl Behavior for Enemy {
    fn fixed_update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, dt: f64) {
        let at = stage.tree.global_position2(node);
        // Turn at walls and before the ground ends.
        let ahead = at + DVec2::new(self.direction * 6.0, 0.0);
        let ground = stage
            .space
            .raycast_2d(&stage.tree, ahead, DVec2::Y, 10.0, 1, Some(node));
        let Some(body) = stage.tree.get_mut::<Body>(node) else {
            return;
        };
        if body.on_wall || (body.on_floor && ground.is_none()) {
            self.direction = -self.direction;
        }
        body.velocity.x = self.direction * 18.0;
        body.velocity.y = (body.velocity.y + GRAVITY * dt).min(260.0);
        stage.space.move_and_slide(&mut stage.tree, node, dt);
    }
}

struct Platformer {
    stage: Stage,
    state: Shared,
    player: NodeId,
    camera: NodeId,
    start: DVec2,
    mode: Mode,
    headless: bool,
    /// Size of the screen in pixels, for the limits of the camera.
    view: DVec2,
}

fn tile_center(cx: i32, cy: i32) -> DVec2 {
    (DVec2::new(f64::from(cx), f64::from(cy)) + 0.5) * TILE
}

fn place(stage: &mut Stage, node: NodeId, at: DVec2) {
    if let Some(t) = stage.tree.transform2_mut(node) {
        t.position = at;
    }
}

fn player_respawns(stage: &mut Stage, state: &Shared, player: NodeId, start: DVec2) {
    state.borrow_mut().down = false;
    if let Some(body) = stage.tree.get_mut::<Body>(player) {
        body.velocity = Default::default();
    }
    place(stage, player, start);
}

/// Takes a life and starts the respawn timer, unless the player is already down.
fn hurt(stage: &mut Stage, state: &Shared, camera: NodeId, respawn: NodeId) {
    {
        let mut state = state.borrow_mut();
        if state.down || state.won || state.lives == 0 {
            return;
        }
        state.down = true;
        state.lives -= 1;
        state.hurt += 1;
    }
    if let Some(camera) = stage.tree.get_mut::<Camera2D>(camera) {
        camera.shake(4.0, 0.4);
    }
    if let Some(timer) = stage.tree.get_mut::<Timer>(respawn) {
        timer.start();
    }
}

/// An area that calls `touched` when the player comes into it.
fn trigger(
    stage: &mut Stage,
    parent: NodeId,
    shape: Shape,
    touched: impl FnMut(&mut Stage, NodeId, Option<NodeId>) + 'static,
) -> NodeId {
    let mut area = Area::new_2d(shape);
    area.mask = PLAYER_LAYER;
    let area = stage.add(parent, "Trigger", area);
    stage.connect(area, "body_entered", touched);
    area
}

impl Platformer {
    fn new(mode: Mode, headless: bool) -> Self {
        let mut stage = Stage::default();
        stage.background = Rgba::rgb(112, 184, 232);
        let state: Shared = Rc::new(RefCell::new(State {
            lives: 3,
            ..State::default()
        }));

        for (depth, hill, height, spacing, z) in [
            (0.25, Rgba::rgb(148, 200, 220), 44.0, 130.0, -30.0),
            (0.5, Rgba::rgb(116, 176, 172), 26.0, 90.0, -20.0),
        ] {
            let hills = Hills {
                depth,
                color: hill,
                height,
                spacing,
            };
            let node = stage.add_root("Hills", hills);
            if let Some(t) = stage.tree.transform2_mut(node) {
                t.z = z;
            }
        }

        let mut map = TileMap::new(tile_sheet());
        map.solid_ids.extend([0, 1, 2]);
        map.slopes.insert(3, Tile::RampRight);
        map.slopes.insert(4, Tile::RampLeft);
        let at = |cx: i32, cy: i32| -> u8 {
            let screen = &LEVEL[(cx / 16) as usize];
            screen[cy as usize].as_bytes()[(cx % 16) as usize]
        };
        for cy in 0..ROWS {
            for cx in 0..COLUMNS {
                let id = match at(cx, cy) {
                    b'#' if cy > 0 && !b"#/\\".contains(&at(cx, cy - 1)) && cx != 0 && cx != 95 => {
                        Some(0)
                    }
                    b'#' => Some(1),
                    b'=' => Some(2),
                    b'/' => Some(3),
                    b'\\' => Some(4),
                    b'^' => Some(5),
                    _ => None,
                };
                map.set(cx, cy, id);
            }
        }
        stage.add_root("Level", map);

        let start = (0..ROWS)
            .flat_map(|cy| (0..COLUMNS).map(move |cx| (cx, cy)))
            .find(|&(cx, cy)| at(cx, cy) == b'P')
            .map_or(DVec2::ZERO, |(cx, cy)| tile_center(cx, cy) - DVec2::Y);

        // The player: a body with a picture, followed by the camera.
        let mut body = Body::new_2d(Shape::rect(6.0, 10.0), BodyKind::Kinematic);
        body.layer = PLAYER_LAYER;
        let player = stage.add_root("Player", body);
        place(&mut stage, player, start);
        let mut picture = AnimatedSprite::default();
        let frames = player_sheet();
        for (name, list, fps) in [
            ("idle", vec![0], 1.0),
            ("run", vec![1, 0, 2, 0], 10.0),
            ("jump", vec![3], 1.0),
        ] {
            let animation = Animation {
                sheet: frames.clone(),
                frames: list,
                fps,
            };
            picture.animations.insert(name.into(), animation);
        }
        picture.play("idle");
        let sprite = stage.add(player, "Picture", picture);
        if let Some(t) = stage.tree.transform2_mut(player) {
            t.z = 5.0;
        }
        stage.attach(
            player,
            Player {
                state: state.clone(),
                sprite,
                coyote: 0.0,
                buffered: 0.0,
            },
        );
        let camera = stage.add_root("Camera", Camera2D::default());
        place(&mut stage, camera, start);
        if let Some(camera) = stage.tree.get_mut::<Camera2D>(camera) {
            camera.follow(player, 8.0);
        }

        let respawn = stage.add_root("Respawn", Timer::new(1.0, true));
        let shared = state.clone();
        stage.connect(respawn, "timeout", move |stage, _, _| {
            player_respawns(stage, &shared, player, start);
        });

        let mut particles = Particles::default();
        particles.emitting = false;
        particles.amount = 64;
        particles.lifetime = 0.5;
        particles.velocity = DVec2::new(0.0, -70.0);
        particles.spread = std::f64::consts::TAU;
        particles.gravity = DVec2::new(0.0, 160.0);
        particles.color_ramp = vec![color('w'), color('y'), color('o')];
        let sparks = stage.add_root("Sparks", particles);
        if let Some(t) = stage.tree.transform2_mut(sparks) {
            t.z = 10.0;
        }

        let coins = coin_sheet();
        let enemies = enemy_sheet();
        let flags = flag_sheet();
        for cy in 0..ROWS {
            for cx in 0..COLUMNS {
                let middle = tile_center(cx, cy);
                match at(cx, cy) {
                    b'o' => {
                        let coin = stage.add_root("Coin", Node2D);
                        place(&mut stage, coin, middle);
                        stage.tree.add_to_group(coin, "coins");
                        let mut spin = AnimatedSprite::default();
                        spin.animations.insert(
                            "spin".into(),
                            Animation {
                                sheet: coins.clone(),
                                frames: vec![0, 1, 2, 3],
                                fps: 8.0,
                            },
                        );
                        spin.play("spin");
                        stage.add(coin, "Picture", spin);
                        let shared = state.clone();
                        let mut taken = false;
                        trigger(&mut stage, coin, Shape::circle(3.0), move |stage, _, _| {
                            if std::mem::replace(&mut taken, true) {
                                return;
                            }
                            shared.borrow_mut().coins += 1;
                            place(stage, sparks, middle);
                            if let Some(sparks) = stage.tree.get_mut::<Particles>(sparks) {
                                sparks.burst(14);
                            }
                            stage.tree.queue_free(coin);
                        });
                        state.borrow_mut().total_coins += 1;
                    }
                    b'e' => {
                        let mut body = Body::new_2d(Shape::rect(7.0, 7.0), BodyKind::Kinematic);
                        body.layer = ENEMY_LAYER;
                        let enemy = stage.add_root("Enemy", body);
                        place(&mut stage, enemy, middle);
                        stage.tree.add_to_group(enemy, "enemies");
                        stage.attach(enemy, Enemy { direction: -1.0 });
                        let mut walk = AnimatedSprite::default();
                        walk.animations.insert(
                            "walk".into(),
                            Animation {
                                sheet: enemies.clone(),
                                frames: vec![0, 1],
                                fps: 5.0,
                            },
                        );
                        walk.play("walk");
                        stage.add(enemy, "Picture", walk);
                        let shared = state.clone();
                        trigger(
                            &mut stage,
                            enemy,
                            Shape::rect(7.0, 8.0),
                            move |stage, _, _| {
                                if stage.tree.is_queued(enemy) || shared.borrow().down {
                                    return;
                                }
                                let top = stage.tree.global_position2(enemy).y - 2.0;
                                let feet = stage.tree.global_position2(player).y + 5.0;
                                let falling = stage
                                    .tree
                                    .get::<Body>(player)
                                    .is_some_and(|b| b.velocity.y > 0.0);
                                // From above squashes the enemy; from the side hurts.
                                if falling || feet <= top {
                                    shared.borrow_mut().stomped += 1;
                                    if let Some(body) = stage.tree.get_mut::<Body>(player) {
                                        body.velocity.y = -130.0;
                                    }
                                    place(stage, sparks, stage.tree.global_position2(enemy));
                                    if let Some(sparks) = stage.tree.get_mut::<Particles>(sparks) {
                                        sparks.burst(24);
                                    }
                                    stage.tree.queue_free(enemy);
                                } else {
                                    hurt(stage, &shared, camera, respawn);
                                }
                            },
                        );
                    }
                    b'^' => {
                        let shared = state.clone();
                        let spikes = stage.add_root("Spikes", Node2D);
                        place(&mut stage, spikes, middle + DVec2::Y * 2.0);
                        trigger(
                            &mut stage,
                            spikes,
                            Shape::rect(6.0, 4.0),
                            move |stage, _, _| {
                                hurt(stage, &shared, camera, respawn);
                            },
                        );
                    }
                    b'F' => {
                        let flag = stage.add_root("Flag", Node2D);
                        place(&mut stage, flag, middle - DVec2::Y * 4.0);
                        let mut wave = AnimatedSprite::default();
                        wave.animations.insert(
                            "wave".into(),
                            Animation {
                                sheet: flags.clone(),
                                frames: vec![0, 1],
                                fps: 3.0,
                            },
                        );
                        wave.play("wave");
                        stage.add(flag, "Picture", wave);
                        let shared = state.clone();
                        trigger(&mut stage, flag, Shape::rect(6.0, 16.0), move |_, _, _| {
                            shared.borrow_mut().won = true;
                        });
                    }
                    _ => {}
                }
            }
        }

        // A cloud or two, as plain sprites.
        let cloud = single_frame({
            let mut c = Framebuffer::new(22, 9);
            c.circfill(6, 6, 3, color('w'));
            c.circfill(11, 4, 4, color('w'));
            c.circfill(16, 6, 3, color('w'));
            c.rectfill(6, 6, 11, 4, color('w'));
            c
        })
        .expect("the cloud has a size");
        for (x, y) in [(46.0, 14.0), (190.0, 24.0), (330.0, 10.0), (500.0, 20.0)] {
            let node = stage.add_root("Cloud", Sprite::new(cloud.clone()));
            if let Some(t) = stage.tree.transform2_mut(node) {
                (t.position, t.z) = (DVec2::new(x, y), -10.0);
            }
        }

        Self {
            stage,
            state,
            player,
            camera,
            start,
            mode,
            headless,
            view: DVec2::new(120.0, 80.0),
        }
    }

    /// What a robot would press: run right, and jump over what is in the way.
    fn robot(&mut self) -> Controls {
        let at = self.stage.tree.global_position2(self.player);
        let body = self.stage.tree.get::<Body>(self.player);
        let (on_floor, rising) = body.map_or((false, false), |b| (b.on_floor, b.velocity.y < 0.0));
        let mut jump = false;
        if on_floor {
            let space = &mut self.stage.space;
            let tree = &self.stage.tree;
            let wall = space
                .raycast_2d(
                    tree,
                    at + DVec2::Y * 3.0,
                    DVec2::X,
                    9.0,
                    1,
                    Some(self.player),
                )
                .is_some_and(|hit| hit.normal.y > -0.5);
            let pit = space
                .raycast_2d(
                    tree,
                    at + DVec2::X * 7.0,
                    DVec2::Y,
                    24.0,
                    1,
                    Some(self.player),
                )
                .is_none();
            let spikes = {
                let (cx, cy) = (((at.x + 9.0) / TILE) as i32, (at.y / TILE) as i32);
                let screen = &LEVEL[(cx / 16).clamp(0, 5) as usize];
                let row = screen[cy.clamp(0, ROWS - 1) as usize].as_bytes();
                row[(cx % 16) as usize] == b'^'
            };
            let enemy = tree.group("enemies").into_iter().any(|enemy| {
                let gap = tree.global_position2(enemy) - at;
                (0.0..26.0).contains(&gap.x) && gap.y.abs() < 10.0
            });
            jump = wall || pit || spikes || enemy;
        }
        let pressed = jump && !self.state.borrow().controls.jump;
        Controls {
            walk: 1.0,
            jump: jump || rising,
            jump_pressed: pressed,
        }
    }

    fn step(&mut self, input: &Input, dt: f64) {
        let controls = if self.headless {
            self.robot()
        } else {
            Controls {
                walk: f64::from(
                    (input.axis("left", "right") + input.axis("a", "d")).clamp(-1.0, 1.0),
                ),
                jump: ["space", "w", "up"].iter().any(|k| input.action_down(k)),
                jump_pressed: ["space", "w", "up"].iter().any(|k| input.action_pressed(k)),
            }
        };
        self.state.borrow_mut().controls = controls;
        // The view stays inside the level.
        let size = DVec2::new(f64::from(COLUMNS), f64::from(ROWS)) * TILE;
        let low = (self.view * 0.5).min(size * 0.5);
        let high = (size - self.view * 0.5).max(low);
        if let Some(camera) = self.stage.tree.get_mut::<Camera2D>(self.camera) {
            camera.limits = Some((low, high));
        }
        self.stage.step(input, dt);
        if self.stage.tree.global_position2(self.player).y > size.y + 24.0 {
            let lives = {
                let mut state = self.state.borrow_mut();
                if !state.down && state.lives > 0 {
                    state.lives -= 1;
                    state.hurt += 1;
                }
                state.lives
            };
            if lives > 0 {
                player_respawns(&mut self.stage, &self.state, self.player, self.start);
            }
        }
    }

    fn hud(&self, screen: &mut Screen) {
        let style = Style {
            fg: Color::Rgb(255, 255, 255),
            bg: Color::Rgb(24, 20, 37),
            ..Style::default()
        };
        let state = self.state.borrow();
        let top = format!(
            " coins {}/{}  lives {}  time {:.0} ",
            state.coins, state.total_coins, state.lives, self.stage.time
        );
        screen.text(1, 0, top, style);
        screen.text(
            1,
            screen.rows().saturating_sub(1),
            " Reach the flag · A D or arrows walk, space jumps, R again, Q quits ",
            style,
        );
        let message = if state.won {
            Some(" YOU MADE IT!  R to play again ")
        } else if state.lives == 0 {
            Some(" GAME OVER  R to try again ")
        } else {
            None
        };
        if let Some(message) = message {
            let col = screen.cols().saturating_sub(message.len() as u16) / 2;
            screen.text(col, screen.rows() / 3, message, style);
        }
    }
}

impl Game for Platformer {
    fn start(&mut self, input: &mut Input) {
        for key in ["space", "w", "up"] {
            // These are key names, so the binding cannot fail.
            let _ = input.bind(key, &[key]);
        }
    }

    fn update(&mut self, input: &Input, dt: f32) -> Control {
        if input.key_pressed(Key::Char('q')) || input.key_pressed(Key::Esc) {
            return Control::Quit;
        }
        if input.key_pressed(Key::Char('r')) {
            let view = self.view;
            *self = Self::new(self.mode, self.headless);
            self.view = view;
        }
        if !self.headless {
            self.step(input, f64::from(dt));
        }
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, input: &Input) {
        screen.set_mode(self.mode);
        // A headless run plays one step per frame, so that it is the same every time.
        if self.headless {
            self.step(input, 1.0 / 60.0);
        }
        self.view = DVec2::new(f64::from(screen.width()), f64::from(screen.height()));
        self.stage.draw(screen);
        self.hud(screen);
    }
}

struct Args {
    options: GameOptions,
    headless: bool,
    snapshot: Option<PathBuf>,
}

fn read_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        options: GameOptions::default(),
        headless: false,
        snapshot: None,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--headless" => out.headless = true,
            "--snapshot" => {
                out.snapshot = Some(PathBuf::from(value()?));
                out.headless = true;
            }
            "--mode" => {
                let name = value()?;
                out.options.mode =
                    Mode::from_name(&name).ok_or_else(|| format!("unknown mode: {name}"))?;
            }
            "--frames" => {
                let frames = value()?.parse().map_err(|_| "--frames needs a number")?;
                out.options.max_frames = Some(frames);
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if out.headless {
        out.options.fps = 0;
        out.options.max_frames.get_or_insert(120);
    }
    Ok(out)
}

fn play(args: &Args) -> io::Result<()> {
    let mut game = Platformer::new(args.options.mode, args.headless);
    if !args.headless {
        let mut backend = CrosstermBackend::enter()?;
        run_game(&mut backend, &mut game, args.options)?;
        return Ok(());
    }
    let mut backend = HeadlessBackend::new(HEADLESS.0, HEADLESS.1);
    let stats = run_game(&mut backend, &mut game, args.options)?;
    let state = game.state.borrow();
    println!(
        "Frames: {}, calculation per frame: {:.2} ms, {} nodes",
        stats.frames,
        stats.avg_cpu_ms,
        game.stage.tree.len()
    );
    println!(
        "Robot at {:.0}, coins {}/{}, enemies squashed {}, hurt {}, won: {}",
        game.stage.tree.global_position2(game.player).x,
        state.coins,
        state.total_coins,
        state.stomped,
        state.hurt,
        state.won
    );
    if let Some(path) = &args.snapshot {
        let picture = te_gfx::raster::render(backend.screen());
        te_gfx::io::save_png(&picture, path).map_err(io::Error::other)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = match read_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = logging::init_file(Path::new("logs/tern.log")) {
        eprintln!("warning: no event log: {e}");
    }
    match play(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_screen_of_the_level_has_the_same_size() {
        for screen in LEVEL {
            assert!(screen.iter().all(|row| row.len() == 16));
        }
    }

    #[test]
    fn the_robot_reaches_the_flag() {
        let mut game = Platformer::new(Mode::Half, true);
        let input = Input::new();
        let mut steps = 0;
        while !game.state.borrow().won && steps < 3600 {
            game.step(&input, 1.0 / 60.0);
            steps += 1;
            if steps % 60 == 0 {
                let at = game.stage.tree.global_position2(game.player);
                println!("{steps}: {at:?} {:?}", game.state.borrow());
            }
        }
        let state = game.state.borrow();
        assert!(state.won, "{state:?}");
        assert!(state.coins >= 6, "{state:?}");
        assert_eq!(state.lives, 3, "{state:?}");
    }

    #[test]
    fn spikes_take_a_life_and_the_player_comes_back() {
        let mut game = Platformer::new(Mode::Half, false);
        let input = Input::new();
        let spikes = tile_center(52, 8);
        place(&mut game.stage, game.player, spikes - DVec2::Y);
        for _ in 0..10 {
            game.step(&input, 1.0 / 60.0);
        }
        assert_eq!(game.state.borrow().lives, 2);
        assert!(game.state.borrow().down);
        for _ in 0..60 {
            game.step(&input, 1.0 / 60.0);
        }
        assert!(!game.state.borrow().down);
        let at = game.stage.tree.global_position2(game.player);
        assert!((at.x - game.start.x).abs() < 1.0, "{at:?}");
    }

    #[test]
    fn the_player_stands_on_the_ground_and_walls_stop_it() {
        let mut game = Platformer::new(Mode::Half, false);
        for _ in 0..30 {
            game.step(&Input::new(), 1.0 / 60.0);
        }
        let body = game.stage.tree.get::<Body>(game.player).unwrap();
        assert!(body.on_floor, "{body:?}");
        let at = game.stage.tree.global_position2(game.player);
        // The ground is at y = 72 and the player is 10 pixels tall.
        assert!((at.y - 66.99).abs() < 0.02, "{at:?}");
    }

    /// The keys of a player, through the same input as in a terminal.
    #[test]
    fn the_keys_walk_and_jump() {
        use std::time::Instant;
        use te_term::{Event, KeyEvent};

        for jump in [Key::Char(' '), Key::Char('w'), Key::Up] {
            let mut game = Platformer::new(Mode::Half, false);
            let mut input = Input::new();
            game.start(&mut input);
            for _ in 0..30 {
                game.step(&input, 1.0 / 60.0);
                input.advance();
            }
            let from = game.stage.tree.global_position2(game.player);
            for key in [Key::Char('d'), jump] {
                input.handle(&Event::Key(KeyEvent::press(key)), Instant::now());
            }
            for _ in 0..15 {
                game.step(&input, 1.0 / 60.0);
                input.advance();
            }
            let to = game.stage.tree.global_position2(game.player);
            assert!(to.x > from.x + 10.0, "{jump:?}: {from:?} {to:?}");
            assert!(to.y < from.y - 15.0, "{jump:?}: {from:?} {to:?}");
        }
    }

    #[test]
    fn the_screen_says_what_the_game_asks_for() {
        let mut backend = HeadlessBackend::new(80, 24);
        let options = GameOptions {
            max_frames: Some(2),
            ..GameOptions::default()
        };
        run_game(
            &mut backend,
            &mut Platformer::new(Mode::Half, true),
            options,
        )
        .expect("it runs");
        let row: String = backend.screen().cells()[80 * 23..][..80]
            .iter()
            .map(|c| c.ch)
            .collect();
        assert!(row.contains("Reach the flag"), "{row:?}");
    }
}
