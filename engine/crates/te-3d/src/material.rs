//! What a surface looks like.

use std::sync::Arc;

use te_gfx::Rgba;

use crate::texture::Texture;

/// How light falls on a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shading {
    /// Lights do nothing: the color is shown as it is.
    Unlit,
    /// One light value per triangle: the facets show.
    Flat,
    /// Light computed at the corners and blended across the triangle.
    #[default]
    Gouraud,
    /// Light computed at every pixel.
    Phong,
}

/// The look of a surface.
#[derive(Debug, Clone)]
pub struct Material {
    /// Multiplies the texture; the color of the surface when there is none.
    pub color: Rgba,
    /// A picture stretched over the surface. Pixels that are more than half transparent are holes.
    pub texture: Option<Arc<Texture>>,
    /// How light falls on it.
    pub shading: Shading,
    /// Light the surface gives off by itself, added after the lighting (black = none).
    pub emissive: Rgba,
    /// Shows both faces. Otherwise the face seen from behind is not drawn.
    pub double_sided: bool,
    /// Draws only the edges of the triangles.
    pub wireframe: bool,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            color: Rgba::WHITE,
            texture: None,
            shading: Shading::default(),
            emissive: Rgba::BLACK,
            double_sided: false,
            wireframe: false,
        }
    }
}

impl Material {
    /// A material of one color.
    pub fn new(color: Rgba) -> Self {
        Self {
            color,
            ..Self::default()
        }
    }

    /// A material that shows `texture`.
    pub fn textured(texture: Arc<Texture>) -> Self {
        Self {
            texture: Some(texture),
            ..Self::default()
        }
    }

    /// The same material with that shading.
    pub fn with_shading(mut self, shading: Shading) -> Self {
        self.shading = shading;
        self
    }
}
