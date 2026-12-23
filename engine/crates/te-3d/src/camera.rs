//! The camera: where the view is taken from, and how the world lands on the picture.

use glam::camera::rh::proj::directx::{orthographic, perspective};
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};

/// The size of the picture being rendered, and the shape of its pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Width divided by height of one pixel on screen (see `te_gfx::encode::Mode::pixel_aspect`).
    pub pixel_aspect: f32,
}

impl Viewport {
    /// A picture of `width` × `height` pixels, each `pixel_aspect` times as wide as tall.
    pub fn new(width: u32, height: u32, pixel_aspect: f32) -> Self {
        Self {
            width,
            height,
            pixel_aspect,
        }
    }

    /// Width divided by height of the whole picture as seen on screen.
    pub fn aspect(&self) -> f32 {
        let pixel = if self.pixel_aspect > 0.0 {
            self.pixel_aspect
        } else {
            1.0
        };
        self.width.max(1) as f32 * pixel / self.height.max(1) as f32
    }
}

/// A half line in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where it starts.
    pub origin: Vec3,
    /// Where it goes, one unit long.
    pub direction: Vec3,
}

/// A camera. It looks towards -Z with Y up until it is rotated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera3D {
    /// Where the eye is.
    pub position: Vec3,
    /// Euler angles in radians: yaw (`y`) is applied first, then pitch (`x`), then roll (`z`).
    pub rotation: Vec3,
    /// Vertical field of view, in radians.
    pub fov: f32,
    /// Nothing closer than this is drawn.
    pub near: f32,
    /// Nothing farther than this is drawn.
    pub far: f32,
    /// Parallel projection instead of perspective.
    pub orthographic: bool,
    /// Height of the view in world units, for the orthographic projection.
    pub size: f32,
}

impl Default for Camera3D {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
            fov: 60f32.to_radians(),
            near: 0.1,
            far: 100.0,
            orthographic: false,
            size: 10.0,
        }
    }
}

impl Camera3D {
    /// A camera at `position`, looking towards -Z.
    pub fn new(position: Vec3) -> Self {
        Self {
            position,
            ..Self::default()
        }
    }

    /// A camera at `position` looking at `target`.
    pub fn looking_at(position: Vec3, target: Vec3) -> Self {
        let mut camera = Self::new(position);
        camera.look_at(target);
        camera
    }

    /// Turns the camera towards `target`, keeping it level (no roll).
    pub fn look_at(&mut self, target: Vec3) {
        let d = target - self.position;
        let level = (d.x * d.x + d.z * d.z).sqrt();
        if level < 1e-9 && d.y.abs() < 1e-9 {
            return;
        }
        let yaw = if level < 1e-9 {
            self.rotation.y
        } else {
            libm::atan2f(-d.x, -d.z)
        };
        self.rotation = Vec3::new(libm::atan2f(d.y, level), yaw, 0.0);
    }

    /// The rotation as a quaternion.
    pub fn quaternion(&self) -> Quat {
        let r = self.rotation;
        Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
    }

    /// Where the camera looks.
    pub fn forward(&self) -> Vec3 {
        self.quaternion() * Vec3::NEG_Z
    }

    /// The right of the picture.
    pub fn right(&self) -> Vec3 {
        self.quaternion() * Vec3::X
    }

    /// The top of the picture.
    pub fn up(&self) -> Vec3 {
        self.quaternion() * Vec3::Y
    }

    /// The near and far distances, made usable if they are not.
    pub(crate) fn range(&self) -> (f32, f32) {
        let near = if self.orthographic {
            self.near
        } else {
            self.near.max(1e-4)
        };
        (near, self.far.max(near + 1e-3))
    }

    /// Tangents of half the field of view: horizontal and vertical.
    pub(crate) fn half_tangents(&self, viewport: Viewport) -> Vec2 {
        let vertical = libm::tanf(self.fov.clamp(0.01, 3.1) * 0.5);
        Vec2::new(vertical * viewport.aspect(), vertical)
    }

    /// Half the width and half the height of an orthographic view.
    pub(crate) fn half_extent(&self, viewport: Viewport) -> Vec2 {
        let half = self.size.abs().max(1e-4) * 0.5;
        Vec2::new(half * viewport.aspect(), half)
    }

    /// From world coordinates to camera coordinates.
    pub fn view_matrix(&self) -> Mat4 {
        Mat4::from_quat(self.quaternion().conjugate()) * Mat4::from_translation(-self.position)
    }

    /// From camera coordinates to clip coordinates, with depth from 0 (near) to 1 (far).
    pub fn projection(&self, viewport: Viewport) -> Mat4 {
        let (near, far) = self.range();
        if self.orthographic {
            let half = self.half_extent(viewport);
            orthographic(-half.x, half.x, -half.y, half.y, near, far)
        } else {
            let fov = self.fov.clamp(0.01, 3.1);
            perspective(fov, viewport.aspect(), near, far)
        }
    }

    /// The ray that goes through the point (`x`, `y`) of the picture, in pixels: the center of the
    /// first pixel is (0.5, 0.5).
    pub fn screen_to_ray(&self, x: f32, y: f32, viewport: Viewport) -> Ray {
        let nx = x / viewport.width.max(1) as f32 * 2.0 - 1.0;
        let ny = 1.0 - y / viewport.height.max(1) as f32 * 2.0;
        let rotation = self.quaternion();
        if self.orthographic {
            let half = self.half_extent(viewport);
            Ray {
                origin: self.position + rotation * Vec3::new(nx * half.x, ny * half.y, 0.0),
                direction: rotation * Vec3::NEG_Z,
            }
        } else {
            let t = self.half_tangents(viewport);
            Ray {
                origin: self.position,
                direction: (rotation * Vec3::new(nx * t.x, ny * t.y, -1.0)).normalize(),
            }
        }
    }

    /// Where a point of the world lands on the picture, in pixels, or `None` if it is behind the
    /// near plane. The point may be outside the picture. Useful to put sharp text next to things.
    pub fn world_to_screen(&self, point: Vec3, viewport: Viewport) -> Option<Vec2> {
        let clip = self.projection(viewport) * self.view_matrix() * point.extend(1.0);
        if clip.z < 0.0 || clip.w <= 0.0 {
            return None;
        }
        Some(Vec2::new(
            (clip.x / clip.w + 1.0) * 0.5 * viewport.width as f32,
            (1.0 - clip.y / clip.w) * 0.5 * viewport.height as f32,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn looking_at_a_point_turns_towards_it() {
        for target in [
            Vec3::new(3.0, 1.0, -2.0),
            Vec3::new(-1.0, -4.0, 5.0),
            Vec3::new(0.0, 0.0, 7.0),
        ] {
            let camera = Camera3D::looking_at(Vec3::new(0.5, 0.5, 0.5), target);
            let wanted = (target - camera.position).normalize();
            assert!(close(camera.forward(), wanted), "{target}");
            assert!(camera.right().y.abs() < 1e-5, "level");
        }
    }

    #[test]
    fn rays_and_projection_agree() {
        let mut camera = Camera3D::new(Vec3::new(1.0, 2.0, 3.0));
        camera.rotation = Vec3::new(-0.3, 0.8, 0.2);
        let viewport = Viewport::new(160, 100, 0.5);
        for orthographic in [false, true] {
            camera.orthographic = orthographic;
            for (x, y) in [(0.5, 0.5), (80.0, 50.0), (159.5, 99.5), (30.0, 70.0)] {
                let ray = camera.screen_to_ray(x, y, viewport);
                let point = ray.origin + ray.direction * 7.0;
                let back = camera.world_to_screen(point, viewport).unwrap();
                assert!((back - Vec2::new(x, y)).length() < 1e-2, "{x} {y}: {back}");
            }
        }
    }
}
