//! Graphics of Terminal Engine: a pixel framebuffer, 2D drawing, images, and the encoders that turn
//! pixels into terminal cells.
//!
//! The engine always draws in pixels. An encoder (see [`encode`]) translates them into the glyphs and
//! colors of a [`te_core::cell::CellGrid`].

pub mod blit;
pub mod color;
pub mod dither;
pub mod draw;
pub mod encode;
pub mod font;
pub mod framebuffer;
pub mod io;
pub mod pixel;
pub mod raster;
pub mod resample;
pub mod sprite;

pub use framebuffer::{Framebuffer, Rect};
pub use te_core::color::Rgba;
