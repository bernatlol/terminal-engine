//! Fixed scenes shared by the reference-image, whole-renderer and speed tests.
//!
//! Every test crate uses a different part of this file.
#![allow(dead_code)]

use std::sync::Arc;

use te_3d::{
    Billboard, Camera3D, Environment, Fog, GridMap, Light, Line3D, Mat4, Material, Mesh,
    MeshInstance, Paint, Raycaster, Renderer, Scene, Shading, Sky, Texture, TextureFilter, Vec2,
    Vec3,
};
use te_gfx::{Framebuffer, Rgba};

/// Width of the reference pictures: the size of a `half` mode picture at 240 columns.
pub const WIDTH: u32 = 240;
/// Height of the reference pictures.
pub const HEIGHT: u32 = 136;

/// Runs `work` on a pool of exactly `threads` threads, so that the picture can be compared between
/// pools of different sizes.
pub fn on_threads<R: Send>(threads: usize, work: impl FnOnce() -> R + Send) -> R {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("a thread pool")
        .install(work)
}

/// A checkerboard of two colors with smaller copies, for faraway surfaces.
fn checker(cells: u32, a: Rgba, b: Rgba) -> Arc<Texture> {
    Arc::new(
        Texture::checker(64, cells, a, b)
            .filtered(TextureFilter::Bilinear)
            .mipmapped(),
    )
}

/// A lit and textured cube over a checkered floor and a gradient sky.
pub fn spinning_cube() -> Scene {
    let mut scene = Scene::new(Camera3D::looking_at(
        Vec3::new(2.4, 1.8, 3.2),
        Vec3::new(0.0, -0.2, 0.0),
    ));
    scene.environment = Environment {
        sky: Sky::Gradient {
            top: Rgba::rgb(20, 40, 110),
            horizon: Rgba::rgb(210, 170, 140),
            bottom: Rgba::rgb(40, 40, 50),
        },
        fog: None,
        ambient: Rgba::rgb(50, 50, 70),
    };
    scene.lights.push(Light::Directional {
        direction: Vec3::new(-0.5, -1.0, -0.6),
        color: Rgba::rgb(255, 240, 220),
        energy: 0.9,
    });
    let mut cube = MeshInstance::new(
        Arc::new(Mesh::cube(1.4)),
        Material::textured(Arc::new(Texture::checker(
            64,
            8,
            Rgba::rgb(240, 170, 50),
            Rgba::rgb(120, 50, 20),
        ))),
    );
    cube.transform = Mat4::from_rotation_y(0.6) * Mat4::from_rotation_x(0.35);
    scene.meshes.push(cube);
    let floor = Mesh::quad(
        [
            Vec3::new(-8.0, -0.8, 8.0),
            Vec3::new(8.0, -0.8, 8.0),
            Vec3::new(8.0, -0.8, -8.0),
            Vec3::new(-8.0, -0.8, -8.0),
        ],
        Vec2::splat(8.0),
    );
    scene.meshes.push(MeshInstance::new(
        Arc::new(floor),
        Material::textured(checker(8, Rgba::rgb(190, 190, 190), Rgba::rgb(70, 70, 80))),
    ));
    scene
}

/// Spheres and a cylinder with every kind of shading, lights, fog, billboards and lines.
pub fn solids() -> Scene {
    let mut scene = Scene::new(Camera3D::looking_at(
        Vec3::new(0.0, 2.2, 6.5),
        Vec3::new(0.0, 0.7, 0.0),
    ));
    let haze = Rgba::rgb(150, 170, 200);
    scene.environment = Environment {
        sky: Sky::Gradient {
            top: Rgba::rgb(60, 100, 190),
            horizon: haze,
            bottom: haze,
        },
        fog: Some(Fog::linear(haze, 5.0, 30.0)),
        ambient: Rgba::rgb(40, 40, 50),
    };
    scene.lights.push(Light::Directional {
        direction: Vec3::new(-0.4, -1.0, -0.5),
        color: Rgba::WHITE,
        energy: 0.6,
    });
    scene.lights.push(Light::Point {
        position: Vec3::new(-1.4, 2.4, 1.6),
        color: Rgba::rgb(255, 160, 90),
        energy: 1.4,
        range: 7.0,
    });
    scene.lights.push(Light::Spot {
        position: Vec3::new(3.0, 4.0, 2.0),
        direction: Vec3::new(-0.3, -1.0, -0.2),
        color: Rgba::rgb(120, 200, 255),
        energy: 1.5,
        range: 9.0,
        angle: 0.5,
    });

    let ground = Mesh::quad(
        [
            Vec3::new(-40.0, 0.0, 40.0),
            Vec3::new(40.0, 0.0, 40.0),
            Vec3::new(40.0, 0.0, -40.0),
            Vec3::new(-40.0, 0.0, -40.0),
        ],
        Vec2::splat(40.0),
    );
    scene.meshes.push(MeshInstance::new(
        Arc::new(ground),
        Material::textured(checker(8, Rgba::rgb(210, 210, 200), Rgba::rgb(90, 110, 80))),
    ));
    let sphere = Arc::new(Mesh::sphere(1.0, 32));
    scene.meshes.push(
        MeshInstance::new(
            sphere.clone(),
            Material::new(Rgba::rgb(220, 60, 50)).with_shading(Shading::Phong),
        )
        .at(Vec3::new(-2.4, 1.0, 0.0)),
    );
    scene.meshes.push(
        MeshInstance::new(
            sphere,
            Material::new(Rgba::rgb(60, 200, 90)).with_shading(Shading::Flat),
        )
        .at(Vec3::new(2.4, 1.0, -1.0)),
    );
    scene.meshes.push(
        MeshInstance::new(
            Arc::new(Mesh::cylinder(0.7, 1.6)),
            Material::new(Rgba::rgb(70, 100, 230)),
        )
        .at(Vec3::new(0.0, 0.8, 0.0)),
    );
    let mut far = MeshInstance::new(
        Arc::new(Mesh::cube(2.0)),
        Material::textured(checker(4, Rgba::rgb(250, 250, 250), Rgba::rgb(60, 60, 60))),
    )
    .at(Vec3::new(-3.0, 1.0, -16.0));
    far.transform *= Mat4::from_rotation_y(0.5);
    scene.meshes.push(far);

    let label = Arc::new(Texture::text("TERN", Rgba::rgb(255, 230, 60)));
    scene.billboards.push(Billboard::new(
        Vec3::new(1.1, 1.0, 2.2),
        Vec2::new(2.0, 0.6),
        label.clone(),
    ));
    scene.billboards.push(Billboard::new(
        Vec3::new(1.5, 1.2, 1.4),
        Vec2::new(2.0, 0.6),
        label,
    ));
    for (to, color) in [
        (Vec3::X, Rgba::rgb(255, 60, 60)),
        (Vec3::Y, Rgba::rgb(60, 255, 60)),
        (Vec3::Z, Rgba::rgb(80, 120, 255)),
    ] {
        scene.lines.push(Line3D {
            from: Vec3::new(0.0, 0.02, 3.0),
            to: Vec3::new(0.0, 0.02, 3.0) + to * 1.5,
            color,
        });
    }
    scene
}

/// Edges only, seen from a parallel projection.
pub fn wireframes() -> Scene {
    let mut camera = Camera3D::looking_at(Vec3::new(3.0, 3.0, 3.0), Vec3::ZERO);
    camera.orthographic = true;
    camera.size = 4.5;
    let mut scene = Scene::new(camera);
    scene.environment.sky = Sky::Color(Rgba::rgb(14, 16, 28));
    let mut cube = Material::new(Rgba::rgb(255, 255, 255));
    cube.wireframe = true;
    scene
        .meshes
        .push(MeshInstance::new(Arc::new(Mesh::cube(2.0)), cube));
    let mut ball = Material::new(Rgba::rgb(90, 220, 255));
    ball.wireframe = true;
    scene
        .meshes
        .push(MeshInstance::new(Arc::new(Mesh::sphere(1.35, 16)), ball));
    let mut back = Material::new(Rgba::rgb(255, 150, 60));
    back.wireframe = true;
    back.double_sided = true;
    scene.meshes.push(
        MeshInstance::new(Arc::new(Mesh::cylinder(0.5, 3.0)), back).at(Vec3::new(0.0, 0.0, 0.0)),
    );
    scene
}

/// The text of the small level, the same for the raycaster and the triangle renderer.
pub const MAZE: [&str; 9] = [
    "#########",
    "#.......#",
    "#.##.%%.#",
    "#.#...#.#",
    "#.#.#.#.#",
    "#...#...#",
    "#.#%%%#.#",
    "#.......#",
    "#########",
];

/// Walls type 1 are `#`, type 2 are `%`.
pub fn maze_map() -> GridMap {
    GridMap::from_rows(&MAZE, |c| match c {
        '#' => 1,
        '%' => 2,
        _ => 0,
    })
}

/// A raycaster with textured walls, floor and ceiling, and a scene to look at its level.
pub fn maze() -> (GridMap, Raycaster, Scene) {
    let bricks = Arc::new(Texture::checker(
        32,
        4,
        Rgba::rgb(170, 80, 60),
        Rgba::rgb(120, 50, 40),
    ));
    let stone = Arc::new(
        Texture::checker(32, 2, Rgba::rgb(110, 130, 150), Rgba::rgb(80, 100, 120)).mipmapped(),
    );
    let tiles = Arc::new(
        Texture::checker(32, 2, Rgba::rgb(150, 140, 120), Rgba::rgb(90, 85, 75)).mipmapped(),
    );
    let mut raycaster = Raycaster::new();
    raycaster.walls = vec![Paint::Texture(bricks), Paint::Texture(stone)];
    raycaster.floor = Paint::Texture(tiles.clone());
    raycaster.ceiling = Some(Paint::Texture(tiles));
    let mut scene = Scene::new(Camera3D::new(Vec3::new(1.5, 0.5, 7.5)));
    scene.camera.rotation.y = -std::f32::consts::FRAC_PI_2 + 0.15;
    scene.environment.fog = Some(Fog::linear(Rgba::rgb(10, 10, 20), 2.0, 9.0));
    scene.environment.ambient = Rgba::rgb(60, 60, 70);
    scene.lights.push(Light::Point {
        position: Vec3::new(3.0, 0.8, 7.5),
        color: Rgba::rgb(255, 220, 180),
        energy: 1.6,
        range: 10.0,
    });
    let barrel = Arc::new(Texture::text("BARREL", Rgba::rgb(255, 200, 80)));
    // The text is five times as wide as it is tall.
    scene.billboards.push(Billboard::new(
        Vec3::new(3.2, 0.2, 7.65),
        Vec2::new(0.6, 0.12),
        barrel.clone(),
    ));
    scene.billboards.push(Billboard::new(
        Vec3::new(4.6, 0.75, 7.7),
        Vec2::new(0.8, 0.16),
        barrel,
    ));
    (maze_map(), raycaster, scene)
}

/// Renders `scene` with the triangle renderer into a new picture.
pub fn draw(scene: &Scene, width: u32, height: u32, pixel_aspect: f32) -> Framebuffer {
    let mut picture = Framebuffer::filled(width, height, Rgba::BLACK);
    Renderer::new().render(scene, &mut picture, pixel_aspect);
    picture
}

/// Renders the maze with the raycaster into a new picture.
pub fn draw_maze(width: u32, height: u32, pixel_aspect: f32) -> Framebuffer {
    let (map, mut raycaster, scene) = maze();
    let mut picture = Framebuffer::filled(width, height, Rgba::BLACK);
    raycaster.render(&map, &scene, &mut picture, pixel_aspect);
    picture
}
