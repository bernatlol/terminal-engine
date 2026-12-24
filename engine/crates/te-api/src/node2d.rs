//! The 2D nodes and the game nodes (`docs/API.md` §8): `Node2D`, `Sprite`, `AnimatedSprite`, `Label`,
//! `TileMap`, `Camera2D`, `Particles`, `AudioSource` and `Timer`, over the node kinds of `te_scene`.
//!
//! `position`, `global_position` and `scale` are the vector properties of [`crate::node`], and so are
//! `velocity` and `gravity` of `Particles` ([`vector_field`] says which a node has). `z` is
//! [`crate::node::z`]. Numbers, booleans, colors and text go through [`get`] and [`set`]; pictures,
//! sounds, tiles and the methods have functions of their own.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use glam::{DAffine2, DVec2};
use te_gfx::font::Font;
use te_gfx::sprite::SpriteSheet as Frames;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{
    Align, AnimatedSprite, Animation, AudioSource, Camera2D, DrawItem, Label, Node2D, Particles,
    Place, Sheet, Sprite, TileMap, Timer, Tree,
};

use crate::audio::Sound;
use crate::engine::{Engine, Setup, Shared};
use crate::error::{ApiError, ApiResult};
use crate::image::{Image, SpriteSheet};
use crate::math::{Field, Vector};
use crate::node::{self, NodeHandle, NodeId};
use crate::text::TextStyle;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Node2D", Group::Scene2d),
    ("Node2D.position", Group::Scene2d),
    ("Node2D.rotation", Group::Scene2d),
    ("Node2D.scale", Group::Scene2d),
    ("Node2D.z", Group::Scene2d),
    ("Node2D.global_position", Group::Scene2d),
    ("te.Sprite", Group::Scene2d),
    ("Sprite.image", Group::Scene2d),
    ("Sprite.frame", Group::Scene2d),
    ("Sprite.flip_x", Group::Scene2d),
    ("Sprite.flip_y", Group::Scene2d),
    ("Sprite.tint", Group::Scene2d),
    ("Sprite.centered", Group::Scene2d),
    ("te.AnimatedSprite", Group::Scene2d),
    ("AnimatedSprite.animations", Group::Scene2d),
    ("AnimatedSprite.play", Group::Scene2d),
    ("AnimatedSprite.finished", Group::Scene2d),
    ("AnimatedSprite.flip_x", Group::Scene2d),
    ("AnimatedSprite.flip_y", Group::Scene2d),
    ("AnimatedSprite.tint", Group::Scene2d),
    ("AnimatedSprite.centered", Group::Scene2d),
    ("te.Label", Group::Scene2d),
    ("Label.text", Group::Scene2d),
    ("Label.fg", Group::Scene2d),
    ("Label.bg", Group::Scene2d),
    ("Label.align", Group::Scene2d),
    ("Label.pixel_font", Group::Scene2d),
    ("te.TileMap", Group::Scene2d),
    ("TileMap.tileset", Group::Scene2d),
    ("TileMap.set", Group::Scene2d),
    ("TileMap.get", Group::Scene2d),
    ("TileMap.solid_ids", Group::Scene2d),
    ("TileMap.layer", Group::Scene2d),
    ("te.Camera2D", Group::Scene2d),
    ("Camera2D.zoom", Group::Scene2d),
    ("Camera2D.follow", Group::Scene2d),
    ("Camera2D.shake", Group::Scene2d),
    ("te.Particles", Group::Scene2d),
    ("Particles.amount", Group::Scene2d),
    ("Particles.lifetime", Group::Scene2d),
    ("Particles.velocity", Group::Scene2d),
    ("Particles.spread", Group::Scene2d),
    ("Particles.gravity", Group::Scene2d),
    ("Particles.color_ramp", Group::Scene2d),
    ("Particles.emitting", Group::Scene2d),
    ("Particles.burst", Group::Scene2d),
    ("te.AudioSource", Group::Scene2d),
    ("AudioSource.sound", Group::Scene2d),
    ("AudioSource.volume", Group::Scene2d),
    ("AudioSource.pitch", Group::Scene2d),
    ("AudioSource.loop", Group::Scene2d),
    ("AudioSource.spatial", Group::Scene2d),
    ("AudioSource.play", Group::Scene2d),
    ("AudioSource.stop", Group::Scene2d),
    ("te.Timer", Group::Scene2d),
    ("Timer.wait_time", Group::Scene2d),
    ("Timer.one_shot", Group::Scene2d),
    ("Timer.start", Group::Scene2d),
    ("Timer.stop", Group::Scene2d),
    ("Timer.timeout", Group::Scene2d),
];

/// Largest number a property keeps.
const LARGEST: f64 = 1.0e9;
/// Largest `zoom` of a camera, and its inverse the smallest.
const MOST_ZOOM: f64 = 1.0e4;
/// Most particles of one node.
const MOST_PARTICLES: i64 = 10_000;
/// Most colors of a ramp.
const MOST_COLORS: usize = 256;
/// Most filled cells of one tile map.
const MOST_CELLS: usize = 1 << 20;
/// Most animations of one node, and most frames of one.
const MOST_ANIMATIONS: usize = 1024;
const MOST_FRAMES: usize = 4096;
/// Largest scale of the pixel font of a label.
const MOST_SCALE: f64 = 64.0;

/// The classes of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind2D {
    /// `Node2D`.
    Node2D,
    /// `Sprite`.
    Sprite,
    /// `AnimatedSprite`.
    AnimatedSprite,
    /// `Label`.
    Label,
    /// `TileMap`.
    TileMap,
    /// `Camera2D`.
    Camera2D,
    /// `Particles`.
    Particles,
    /// `AudioSource`.
    AudioSource,
    /// `Timer`.
    Timer,
}

impl Kind2D {
    /// All of them.
    pub const ALL: [Kind2D; 9] = [
        Kind2D::Node2D,
        Kind2D::Sprite,
        Kind2D::AnimatedSprite,
        Kind2D::Label,
        Kind2D::TileMap,
        Kind2D::Camera2D,
        Kind2D::Particles,
        Kind2D::AudioSource,
        Kind2D::Timer,
    ];

    /// The name of the class.
    pub fn name(self) -> &'static str {
        match self {
            Kind2D::Node2D => "Node2D",
            Kind2D::Sprite => "Sprite",
            Kind2D::AnimatedSprite => "AnimatedSprite",
            Kind2D::Label => "Label",
            Kind2D::TileMap => "TileMap",
            Kind2D::Camera2D => "Camera2D",
            Kind2D::Particles => "Particles",
            Kind2D::AudioSource => "AudioSource",
            Kind2D::Timer => "Timer",
        }
    }
}

/// What a `Sprite` shows.
#[derive(Debug, Clone)]
pub enum SpriteImage {
    /// A whole picture: a sheet of one frame.
    Image(Image),
    /// A sheet of frames.
    Sheet(SpriteSheet),
}

impl SpriteImage {
    fn image(&self) -> &Image {
        match self {
            SpriteImage::Image(image) => image,
            SpriteImage::Sheet(sheet) => sheet.image(),
        }
    }

    /// Width and height of a frame.
    fn frame_size(&self) -> (u32, u32) {
        match self {
            SpriteImage::Image(image) => (image.width(), image.height()),
            SpriteImage::Sheet(sheet) => sheet.frame_size(),
        }
    }

    fn frames(&self) -> i64 {
        match self {
            SpriteImage::Image(_) => 1,
            SpriteImage::Sheet(sheet) => sheet.frame_count(),
        }
    }
}

/// One entry of `AnimatedSprite.animations`: `(sheet, frames, fps)`.
#[derive(Debug, Clone)]
pub struct AnimationValue {
    /// The sheet.
    pub sheet: SpriteSheet,
    /// The frames, in order.
    pub frames: Vec<i64>,
    /// Frames per second.
    pub fps: f64,
}

/// `Label.pixel_font`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PixelFont {
    /// `False`: sharp characters in cells.
    #[default]
    Off,
    /// `True`: the built-in 8 x 8 font, in pixels.
    BuiltIn,
    /// The path of a BDF file.
    File(String),
}

/// A sheet made from an image, and the version of the image it was made from.
struct Made {
    version: u64,
    sheet: Option<Sheet>,
}

/// The 2D nodes of a run.
#[derive(Default)]
pub(crate) struct State {
    /// What sprites and tile maps show.
    pictures: HashMap<NodeId, SpriteImage>,
    animations: HashMap<NodeId, Vec<(String, AnimationValue)>>,
    /// The sheets made of images, by image and frame size.
    sheets: HashMap<(u64, u32, u32), Made>,
    fonts: HashMap<NodeId, (PixelFont, Font)>,
    sounds: HashMap<NodeId, Sound>,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State::default()
    }

    /// The sheet of an image cut into frames, made again if the image changed.
    fn sheet(&mut self, picture: &SpriteImage) -> Option<Sheet> {
        let image = picture.image();
        let (w, h) = picture.frame_size();
        let version = image.version();
        let make = || {
            let pixels: Framebuffer = (*image.pixels()).clone();
            Frames::new(pixels, w, h).map(Arc::new)
        };
        let made = self
            .sheets
            .entry((image.id(), w, h))
            .or_insert_with(|| Made {
                version,
                sheet: make(),
            });
        if made.version != version {
            *made = Made {
                version,
                sheet: make(),
            };
        }
        made.sheet.clone()
    }
}

/// Makes a detached node of this module for a script class called `class`; without a `name`, it is
/// called like its class.
pub fn create(shared: &Shared, kind: Kind2D, class: &str, name: Option<&str>) -> Rc<NodeHandle> {
    match kind {
        Kind2D::Node2D => node::create(shared, class, name, Node2D),
        Kind2D::Sprite => node::create(shared, class, name, Sprite::default()),
        Kind2D::AnimatedSprite => node::create(shared, class, name, AnimatedSprite::default()),
        Kind2D::Label => node::create(shared, class, name, Label::default()),
        Kind2D::TileMap => node::create(shared, class, name, TileMap::default()),
        Kind2D::Camera2D => node::create(shared, class, name, Camera2D::default()),
        Kind2D::Particles => node::create(shared, class, name, Particles::default()),
        Kind2D::AudioSource => node::create(shared, class, name, AudioSource::new("")),
        Kind2D::Timer => node::create(shared, class, name, Timer::new(1.0, false)),
    }
}

/// A property that is a number, a boolean, a color or text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Property {
    /// `rotation` of a 2D node, in radians.
    Rotation,
    /// `frame` of a sprite.
    Frame,
    /// `flip_x`.
    FlipX,
    /// `flip_y`.
    FlipY,
    /// `tint`.
    Tint,
    /// `centered`.
    Centered,
    /// `text` of a label.
    Text,
    /// `fg` of a label.
    Fg,
    /// `bg` of a label; `None` shows what is behind.
    Bg,
    /// `align` of a label: `"left"`, `"center"` or `"right"`.
    Align,
    /// `zoom` of a camera.
    Zoom,
    /// `amount` of particles.
    Amount,
    /// `lifetime` of particles.
    Lifetime,
    /// `spread` of particles, in radians.
    Spread,
    /// `emitting`.
    Emitting,
    /// `volume` of an audio source.
    Volume,
    /// `pitch`.
    Pitch,
    /// `loop`.
    Loop,
    /// `spatial`.
    Spatial,
    /// `wait_time` of a timer, in seconds.
    WaitTime,
    /// `one_shot`.
    OneShot,
    /// `layer` of a tile map.
    Layer,
}

impl Property {
    /// All of them.
    pub const ALL: [Property; 22] = [
        Property::Rotation,
        Property::Frame,
        Property::FlipX,
        Property::FlipY,
        Property::Tint,
        Property::Centered,
        Property::Text,
        Property::Fg,
        Property::Bg,
        Property::Align,
        Property::Zoom,
        Property::Amount,
        Property::Lifetime,
        Property::Spread,
        Property::Emitting,
        Property::Volume,
        Property::Pitch,
        Property::Loop,
        Property::Spatial,
        Property::WaitTime,
        Property::OneShot,
        Property::Layer,
    ];

    /// The name of the attribute.
    pub fn name(self) -> &'static str {
        match self {
            Property::Rotation => "rotation",
            Property::Frame => "frame",
            Property::FlipX => "flip_x",
            Property::FlipY => "flip_y",
            Property::Tint => "tint",
            Property::Centered => "centered",
            Property::Text => "text",
            Property::Fg => "fg",
            Property::Bg => "bg",
            Property::Align => "align",
            Property::Zoom => "zoom",
            Property::Amount => "amount",
            Property::Lifetime => "lifetime",
            Property::Spread => "spread",
            Property::Emitting => "emitting",
            Property::Volume => "volume",
            Property::Pitch => "pitch",
            Property::Loop => "loop",
            Property::Spatial => "spatial",
            Property::WaitTime => "wait_time",
            Property::OneShot => "one_shot",
            Property::Layer => "layer",
        }
    }

    /// The property of an attribute name.
    pub fn from_name(name: &str) -> Option<Property> {
        Property::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// The value of a [`Property`].
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    /// `None`.
    None,
    /// An integer.
    Int(i64),
    /// A float.
    Number(f64),
    /// A boolean.
    Bool(bool),
    /// A color.
    Color(Rgba),
    /// Text.
    Str(String),
}

pub(crate) fn no_attribute(tree: &Tree, node: NodeId, name: &str) -> ApiError {
    ApiError::type_error(format!("a {} has no {name}", tree.type_name(node)))
}

fn finite(name: &str, value: f64) -> ApiResult<f64> {
    if value.is_finite() {
        Ok(value.clamp(-LARGEST, LARGEST))
    } else {
        Err(ApiError::value(format!("{name} must be a finite number")))
    }
}

fn number(name: &str, value: &PropertyValue) -> ApiResult<f64> {
    match *value {
        PropertyValue::Number(v) => finite(name, v),
        PropertyValue::Int(v) => finite(name, v as f64),
        _ => Err(ApiError::type_error(format!("{name} must be a number"))),
    }
}

fn integer(name: &str, value: &PropertyValue) -> ApiResult<i64> {
    match *value {
        PropertyValue::Int(v) => Ok(v),
        _ => Err(ApiError::type_error(format!("{name} must be an integer"))),
    }
}

fn boolean(name: &str, value: &PropertyValue) -> ApiResult<bool> {
    match *value {
        PropertyValue::Bool(v) => Ok(v),
        _ => Err(ApiError::type_error(format!("{name} must be a bool"))),
    }
}

fn color(name: &str, value: &PropertyValue) -> ApiResult<Rgba> {
    match *value {
        PropertyValue::Color(v) => Ok(v),
        _ => Err(ApiError::type_error(format!("{name} must be a color"))),
    }
}

fn optional_color(name: &str, value: &PropertyValue) -> ApiResult<Option<Rgba>> {
    match *value {
        PropertyValue::None => Ok(None),
        _ => color(name, value).map(Some),
    }
}

/// A number of the mixer: what is not a number is `otherwise`.
fn sound_number(
    name: &str,
    value: &PropertyValue,
    low: f64,
    high: f64,
    otherwise: f64,
) -> ApiResult<f64> {
    match *value {
        PropertyValue::Number(v) if v.is_nan() => Ok(otherwise),
        PropertyValue::Number(v) => Ok(v.clamp(low, high)),
        PropertyValue::Int(v) => Ok((v as f64).clamp(low, high)),
        _ => Err(ApiError::type_error(format!("{name} must be a number"))),
    }
}

fn align_name(align: Align) -> &'static str {
    match align {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
    }
}

fn read(tree: &Tree, node: NodeId, property: Property) -> Option<PropertyValue> {
    use Property as P;
    use PropertyValue::{Bool, Color, Int, Number, Str};
    if property == P::Rotation {
        return tree.transform2(node).map(|t| Number(t.rotation));
    }
    let maybe = |c: Option<Rgba>| c.map_or(PropertyValue::None, Color);
    if let Some(s) = tree.get::<Sprite>(node) {
        return match property {
            P::Frame => Some(Int(i64::from(s.frame))),
            P::FlipX => Some(Bool(s.flip_x)),
            P::FlipY => Some(Bool(s.flip_y)),
            P::Tint => Some(Color(s.tint)),
            P::Centered => Some(Bool(s.centered)),
            _ => None,
        };
    }
    if let Some(s) = tree.get::<AnimatedSprite>(node) {
        return match property {
            P::FlipX => Some(Bool(s.flip_x)),
            P::FlipY => Some(Bool(s.flip_y)),
            P::Tint => Some(Color(s.tint)),
            P::Centered => Some(Bool(s.centered)),
            _ => None,
        };
    }
    if let Some(l) = tree.get::<Label>(node) {
        return match property {
            P::Text => Some(Str(l.text.clone())),
            P::Fg => Some(Color(l.fg.unwrap_or(Rgba::WHITE))),
            P::Bg => Some(maybe(l.bg)),
            P::Align => Some(Str(align_name(l.align).to_string())),
            _ => None,
        };
    }
    if let Some(c) = tree.get::<Camera2D>(node) {
        return (property == P::Zoom).then_some(Number(c.zoom));
    }
    if let Some(p) = tree.get::<Particles>(node) {
        return match property {
            P::Amount => Some(Int(p.amount as i64)),
            P::Lifetime => Some(Number(p.lifetime)),
            P::Spread => Some(Number(p.spread)),
            P::Emitting => Some(Bool(p.emitting)),
            _ => None,
        };
    }
    if let Some(a) = tree.get::<AudioSource>(node) {
        return match property {
            P::Volume => Some(Number(a.volume)),
            P::Pitch => Some(Number(a.pitch)),
            P::Loop => Some(Bool(a.looped)),
            P::Spatial => Some(Bool(a.spatial)),
            _ => None,
        };
    }
    if let Some(t) = tree.get::<Timer>(node) {
        return match property {
            P::WaitTime => Some(Number(t.wait_time)),
            P::OneShot => Some(Bool(t.one_shot)),
            _ => None,
        };
    }
    if let Some(m) = tree.get::<TileMap>(node) {
        return (property == P::Layer).then_some(Int(i64::from(m.layer)));
    }
    None
}

/// Reads a property of a node of this module.
pub fn get(shared: &Shared, node: NodeId, property: Property) -> ApiResult<PropertyValue> {
    shared.with(|e| {
        read(&e.node.tree, node, property)
            .ok_or_else(|| no_attribute(&e.node.tree, node, property.name()))
    })
}

/// Writes a property of a node of this module.
pub fn set(
    shared: &Shared,
    node: NodeId,
    property: Property,
    value: PropertyValue,
) -> ApiResult<()> {
    use Property as P;
    let name = property.name();
    let value = &value;
    shared.with(|e| {
        // The frames of what a sprite shows, to check a frame against.
        let frames = e.node2d.pictures.get(&node).map(SpriteImage::frames);
        let tree = &mut e.node.tree;
        // Whether this node has the property comes before whether the value suits it.
        if read(tree, node, property).is_none() {
            return Err(no_attribute(tree, node, name));
        }
        if property == P::Rotation {
            let radians = number(name, value)?;
            if let Some(t) = tree.transform2_mut(node) {
                t.rotation = radians;
            }
        } else if let Some(s) = tree.get_mut::<Sprite>(node) {
            match property {
                P::Frame => {
                    let frame = integer(name, value)?;
                    let fits = u32::try_from(frame)
                        .ok()
                        .filter(|_| frames.is_none_or(|n| frame < n));
                    s.frame = fits
                        .ok_or_else(|| ApiError::index(format!("frame {frame} is out of range")))?;
                }
                P::FlipX => s.flip_x = boolean(name, value)?,
                P::FlipY => s.flip_y = boolean(name, value)?,
                P::Tint => s.tint = color(name, value)?,
                _ => s.centered = boolean(name, value)?,
            }
        } else if let Some(s) = tree.get_mut::<AnimatedSprite>(node) {
            match property {
                P::FlipX => s.flip_x = boolean(name, value)?,
                P::FlipY => s.flip_y = boolean(name, value)?,
                P::Tint => s.tint = color(name, value)?,
                _ => s.centered = boolean(name, value)?,
            }
        } else if let Some(l) = tree.get_mut::<Label>(node) {
            match property {
                P::Text => match value {
                    PropertyValue::Str(text) => l.text.clone_from(text),
                    _ => return Err(ApiError::type_error("text must be a str")),
                },
                P::Fg => l.fg = optional_color(name, value)?,
                P::Bg => l.bg = optional_color(name, value)?,
                _ => {
                    let PropertyValue::Str(align) = value else {
                        return Err(ApiError::type_error("align must be a str"));
                    };
                    l.align = match align.as_str() {
                        "left" => Align::Left,
                        "center" => Align::Center,
                        "right" => Align::Right,
                        _ => {
                            return Err(ApiError::value(format!(
                                "align must be \"left\", \"center\" or \"right\", not {align:?}"
                            )));
                        }
                    };
                }
            }
        } else if let Some(c) = tree.get_mut::<Camera2D>(node) {
            let zoom = number(name, value)?;
            if zoom <= 0.0 {
                return Err(ApiError::value("zoom must be greater than 0"));
            }
            c.zoom = zoom.clamp(1.0 / MOST_ZOOM, MOST_ZOOM);
        } else if let Some(p) = tree.get_mut::<Particles>(node) {
            match property {
                P::Amount => {
                    let amount = integer(name, value)?;
                    if !(0..=MOST_PARTICLES).contains(&amount) {
                        return Err(ApiError::value(format!(
                            "amount goes from 0 to {MOST_PARTICLES}, not {amount}"
                        )));
                    }
                    p.amount = amount as usize;
                }
                P::Lifetime => p.lifetime = number(name, value)?.max(0.0),
                P::Spread => p.spread = number(name, value)?,
                _ => p.emitting = boolean(name, value)?,
            }
        } else if let Some(a) = tree.get_mut::<AudioSource>(node) {
            match property {
                P::Volume => a.volume = sound_number(name, value, 0.0, 4.0, 0.0)?,
                P::Pitch => a.pitch = sound_number(name, value, 0.01, 100.0, 1.0)?,
                P::Loop => a.looped = boolean(name, value)?,
                _ => a.spatial = boolean(name, value)?,
            }
        } else if let Some(t) = tree.get_mut::<Timer>(node) {
            match property {
                P::WaitTime => {
                    let seconds = number(name, value)?;
                    if seconds <= 0.0 {
                        return Err(ApiError::value("wait_time must be greater than 0"));
                    }
                    t.wait_time = seconds;
                }
                _ => t.one_shot = boolean(name, value)?,
            }
        } else if let Some(m) = tree.get_mut::<TileMap>(node) {
            m.layer = crate::physics::layers(name, integer(name, value)?)?;
        }
        Ok(())
    })
}

/// The vector property that `name` is on this 2D node, if it is one: a binding reads and writes it
/// with [`crate::node::vector`] and [`crate::node::set_vector`], or views it. `velocity` of a body is
/// [`crate::physics::vector_field`]'s.
pub fn vector_field(shared: &Shared, node: NodeId, name: &str) -> Option<Field> {
    shared.with(|e| {
        let tree = &e.node.tree;
        let flat = matches!(tree.place(node), Place::D2(_));
        let particles = tree.get::<Particles>(node).is_some();
        match name {
            "position" if flat => Some(Field::Position),
            "global_position" if flat => Some(Field::GlobalPosition),
            "scale" if flat => Some(Field::Scale),
            "velocity" if particles => Some(Field::Velocity),
            "gravity" if particles => Some(Field::Gravity),
            _ => None,
        }
    })
}

/// `velocity` or `gravity` of particles.
pub(crate) fn particle_vector(tree: &Tree, node: NodeId, field: Field) -> Option<DVec2> {
    let particles = tree.get::<Particles>(node)?;
    match field {
        Field::Velocity => Some(particles.velocity),
        Field::Gravity => Some(particles.gravity),
        _ => None,
    }
}

/// Writes `velocity` or `gravity` of particles.
pub(crate) fn set_particle_vector(
    tree: &mut Tree,
    node: NodeId,
    field: Field,
    value: Vector,
) -> ApiResult<()> {
    if tree.get::<Particles>(node).is_none() {
        return Err(no_attribute(tree, node, field.name()));
    }
    let Vector::V2(v) = value else {
        return Err(ApiError::type_error(format!(
            "{} must be a vec2, not a {}",
            field.name(),
            value.type_name()
        )));
    };
    if !v.is_finite() {
        return Err(ApiError::value(format!(
            "{} must be finite numbers",
            field.name()
        )));
    }
    let v = v.clamp(DVec2::splat(-LARGEST), DVec2::splat(LARGEST));
    if let Some(particles) = tree.get_mut::<Particles>(node) {
        match field {
            Field::Velocity => particles.velocity = v,
            _ => particles.gravity = v,
        }
    }
    Ok(())
}

/// Forgets what was kept for nodes that are gone.
fn prune(e: &mut Engine) {
    let tree = &e.node.tree;
    let state = &mut e.node2d;
    state.pictures.retain(|&id, _| tree.contains(id));
    state.animations.retain(|&id, _| tree.contains(id));
    state.fonts.retain(|&id, _| tree.contains(id));
    state.sounds.retain(|&id, _| tree.contains(id));
}

/// Gives a node the sheet of its picture as the picture is now.
fn show(e: &mut Engine, node: NodeId) {
    let picture = e.node2d.pictures.get(&node).cloned();
    let sheet = picture.and_then(|picture| e.node2d.sheet(&picture));
    let tree = &mut e.node.tree;
    let same = |shown: &Option<Sheet>| match (shown, &sheet) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    // Asked before changing: a change makes the physics look at the node again.
    if tree.get::<Sprite>(node).is_some_and(|s| !same(&s.image)) {
        if let Some(sprite) = tree.get_mut::<Sprite>(node) {
            sprite.image = sheet;
        }
    } else if tree.get::<TileMap>(node).is_some_and(|m| !same(&m.tileset))
        && let Some(map) = tree.get_mut::<TileMap>(node)
    {
        map.tileset = sheet;
    }
}

/// Gives an animated sprite its animations, with the sheets as their images are now.
fn animate(e: &mut Engine, node: NodeId) {
    let Some(list) = e.node2d.animations.get(&node).cloned() else {
        return;
    };
    let made: Vec<(String, Option<Sheet>, AnimationValue)> = list
        .into_iter()
        .map(|(name, value)| {
            let sheet = e.node2d.sheet(&SpriteImage::Sheet(value.sheet.clone()));
            (name, sheet, value)
        })
        .collect();
    let Some(sprite) = e.node.tree.get::<AnimatedSprite>(node) else {
        return;
    };
    let same = sprite.animations.len() == made.len()
        && made.iter().all(|(name, sheet, value)| {
            sprite.animations.get(name).is_some_and(|a| {
                sheet.as_ref().is_some_and(|s| Arc::ptr_eq(s, &a.sheet))
                    && a.fps == value.fps
                    && a.frames
                        .iter()
                        .map(|&f| i64::from(f))
                        .eq(value.frames.iter().copied())
            })
        });
    if same {
        return;
    }
    if let Some(sprite) = e.node.tree.get_mut::<AnimatedSprite>(node) {
        sprite.animations = made
            .into_iter()
            .filter_map(|(name, sheet, value)| {
                let animation = Animation {
                    sheet: sheet?,
                    // Checked when they were given.
                    frames: value
                        .frames
                        .iter()
                        .filter_map(|&f| u32::try_from(f).ok())
                        .collect(),
                    fps: value.fps,
                };
                Some((name, animation))
            })
            .collect();
    }
}

/// Brings what the nodes show up to date with the images, before drawing.
pub(crate) fn refresh(e: &mut Engine) {
    prune(e);
    let pictures: Vec<NodeId> = e.node2d.pictures.keys().copied().collect();
    pictures.into_iter().for_each(|node| show(e, node));
    let animated: Vec<NodeId> = e.node2d.animations.keys().copied().collect();
    animated.into_iter().for_each(|node| animate(e, node));
    // Sheets of images that nothing shows any more are forgotten.
    let state = &mut e.node2d;
    let used: BTreeSet<(u64, u32, u32)> = state
        .pictures
        .values()
        .map(|p| (p.image().id(), p.frame_size()))
        .chain(
            state
                .animations
                .values()
                .flatten()
                .map(|(_, a)| (a.sheet.image().id(), a.sheet.frame_size())),
        )
        .map(|(id, (w, h))| (id, w, h))
        .collect();
    state.sheets.retain(|key, _| used.contains(key));
}

/// Draws one node at its place in the drawing order.
pub(crate) fn paint(e: &mut Engine, view: DAffine2, item: &DrawItem) {
    if e.node.tree.get::<Label>(item.node).is_some() {
        paint_label(e, view, item);
    } else {
        te_scene::draw_node(&e.node.tree, &mut e.screen.screen, view, item);
    }
}

/// A label: in cells with the rest of the text, or with a pixel font on the canvas.
fn paint_label(e: &mut Engine, view: DAffine2, item: &DrawItem) {
    let Some(label) = e.node.tree.get::<Label>(item.node) else {
        return;
    };
    let transform = view * item.global;
    let at = transform.translation;
    if !at.is_finite() || label.text.is_empty() {
        return;
    }
    // Where the text starts, as a part of its width before the position.
    let before = match label.align {
        Align::Left => 0.0,
        Align::Center => 0.5,
        Align::Right => 1.0,
    };
    let fg = label.fg.unwrap_or(Rgba::WHITE);
    let screen = &mut e.screen.screen;
    if let Some((_, font)) = e.node2d.fonts.get(&item.node) {
        // Pixels grow with the node and the zoom, in whole steps.
        let scale = transform.matrix2.x_axis.length().round();
        let scale = if scale.is_finite() {
            scale.clamp(1.0, MOST_SCALE) as u32
        } else {
            1
        };
        let height = i64::from(font.line_height()) * i64::from(scale);
        let limit = |v: f64| v.clamp(-LARGEST, LARGEST) as i32;
        for (down, line) in (0i64..).zip(label.text.split('\n')) {
            let y = limit(at.y.round()).saturating_add((down * height).min(1 << 30) as i32);
            if i64::from(y) >= i64::from(screen.height()) {
                break;
            }
            let width = font.text_width(line, scale);
            let x = limit((at.x - f64::from(width) * before).round());
            if let Some(bg) = label.bg {
                screen.canvas.rectfill(x, y, width, height as u32, bg);
            }
            screen.canvas.pixel_text_with(font, x, y, line, fg, scale);
        }
        return;
    }
    let size = (screen.cols(), screen.rows());
    if size.0 == 0 || size.1 == 0 {
        return;
    }
    // The size of a cell in pixels is not the same in every mode.
    let cell = DVec2::new(
        f64::from(screen.width()) / f64::from(size.0),
        f64::from(screen.height()) / f64::from(size.1),
    );
    let style = TextStyle {
        fg,
        bg: label.bg,
        ..TextStyle::default()
    };
    let limit = |v: f64| v.floor().clamp(-LARGEST, LARGEST) as i64;
    // To the nearest pixel first, as pictures are placed: a label on a body that rests a hair
    // above its floor belongs where the body is drawn.
    let row = limit(at.y.round() / cell.y);
    for (down, line) in (0i64..).zip(label.text.split('\n')) {
        let row = row.saturating_add(down);
        if row >= i64::from(size.1) {
            break;
        }
        let width = crate::text::text_width(line) as f64;
        let col = limit((at.x - width * cell.x * before).round() / cell.x);
        e.text.line(col, row, line, style, size);
    }
}

/// Reads or changes something of a node of kind `K`, with the error for another kind.
fn change<K: te_scene::NodeKind, R>(
    shared: &Shared,
    node: NodeId,
    name: &str,
    f: impl FnOnce(&mut K) -> R,
) -> ApiResult<R> {
    shared.with(|e| {
        let tree = &mut e.node.tree;
        match tree.get_mut::<K>(node) {
            Some(kind) => Ok(f(kind)),
            None => Err(no_attribute(tree, node, name)),
        }
    })
}

fn check<K: te_scene::NodeKind>(tree: &Tree, node: NodeId, name: &str) -> ApiResult<()> {
    match tree.get::<K>(node) {
        Some(_) => Ok(()),
        None => Err(no_attribute(tree, node, name)),
    }
}

/// `Sprite.image`.
pub fn image(shared: &Shared, node: NodeId) -> ApiResult<Option<SpriteImage>> {
    shared.with(|e| {
        check::<Sprite>(&e.node.tree, node, "image")?;
        Ok(e.node2d.pictures.get(&node).cloned())
    })
}

/// `Sprite.image = img_or_sheet`.
pub fn set_image(shared: &Shared, node: NodeId, image: Option<SpriteImage>) -> ApiResult<()> {
    set_picture::<Sprite>(shared, node, "image", image)
}

/// `TileMap.tileset`.
pub fn tileset(shared: &Shared, node: NodeId) -> ApiResult<Option<SpriteSheet>> {
    shared.with(|e| {
        check::<TileMap>(&e.node.tree, node, "tileset")?;
        Ok(match e.node2d.pictures.get(&node) {
            Some(SpriteImage::Sheet(sheet)) => Some(sheet.clone()),
            _ => None,
        })
    })
}

/// `TileMap.tileset = sheet`: tile number `n` is frame `n` of the sheet, and its size is that of a
/// frame.
pub fn set_tileset(shared: &Shared, node: NodeId, sheet: Option<SpriteSheet>) -> ApiResult<()> {
    set_picture::<TileMap>(shared, node, "tileset", sheet.map(SpriteImage::Sheet))
}

fn set_picture<K: te_scene::NodeKind>(
    shared: &Shared,
    node: NodeId,
    name: &str,
    picture: Option<SpriteImage>,
) -> ApiResult<()> {
    let old = shared.with(|e| {
        check::<K>(&e.node.tree, node, name)?;
        let old = match picture {
            Some(picture) => e.node2d.pictures.insert(node, picture),
            None => e.node2d.pictures.remove(&node),
        };
        show(e, node);
        Ok::<_, ApiError>(old)
    })?;
    drop(old);
    Ok(())
}

/// `AnimatedSprite.animations`, in the order they were given.
pub fn animations(shared: &Shared, node: NodeId) -> ApiResult<Vec<(String, AnimationValue)>> {
    shared.with(|e| {
        check::<AnimatedSprite>(&e.node.tree, node, "animations")?;
        Ok(e.node2d.animations.get(&node).cloned().unwrap_or_default())
    })
}

/// `AnimatedSprite.animations = {name: (sheet, frames, fps), ...}`. A name given twice keeps the last.
pub fn set_animations(
    shared: &Shared,
    node: NodeId,
    mut list: Vec<(String, AnimationValue)>,
) -> ApiResult<()> {
    if list.len() > MOST_ANIMATIONS {
        return Err(ApiError::value(format!(
            "animations: at most {MOST_ANIMATIONS} of them"
        )));
    }
    for (name, animation) in &list {
        if animation.frames.len() > MOST_FRAMES {
            return Err(ApiError::value(format!(
                "animations: {name:?} has more than {MOST_FRAMES} frames"
            )));
        }
        if !(animation.fps.is_finite() && animation.fps >= 0.0) {
            return Err(ApiError::value(format!(
                "animations: the frames per second of {name:?} are 0 or more"
            )));
        }
        let count = animation.sheet.frame_count();
        if let Some(bad) = animation.frames.iter().find(|&&f| !(0..count).contains(&f)) {
            return Err(ApiError::index(format!(
                "animations: {name:?} has frame {bad}, and its sheet has {count}"
            )));
        }
    }
    let mut seen = BTreeSet::new();
    list.reverse();
    list.retain(|(name, _)| seen.insert(name.clone()));
    list.reverse();
    let old = shared.with(|e| {
        check::<AnimatedSprite>(&e.node.tree, node, "animations")?;
        let old = e.node2d.animations.insert(node, list);
        animate(e, node);
        Ok::<_, ApiError>(old)
    })?;
    drop(old);
    Ok(())
}

/// `AnimatedSprite.play(name)`: it goes on if it is already the one playing.
pub fn play_animation(shared: &Shared, node: NodeId, name: &str) -> ApiResult<()> {
    shared.with(|e| {
        check::<AnimatedSprite>(&e.node.tree, node, "play")?;
        animate(e, node);
        let found = e
            .node
            .tree
            .get_mut::<AnimatedSprite>(node)
            .is_some_and(|sprite| sprite.play(name));
        if found {
            Ok(())
        } else {
            Err(ApiError::value(format!(
                "AnimatedSprite.play: there is no animation {name:?}"
            )))
        }
    })
}

fn cell_of(function: &str, cx: i64, cy: i64) -> ApiResult<(i32, i32)> {
    i32::try_from(cx)
        .ok()
        .zip(i32::try_from(cy).ok())
        .ok_or_else(|| ApiError::value(format!("{function}: cell ({cx}, {cy}) is too far")))
}

/// `TileMap.set(cx, cy, id)`: puts a tile in a cell; `None` empties it.
pub fn set_tile(shared: &Shared, node: NodeId, cx: i64, cy: i64, id: Option<i64>) -> ApiResult<()> {
    let function = "TileMap.set";
    let (cx, cy) = cell_of(function, cx, cy)?;
    shared.with(|e| {
        check::<TileMap>(&e.node.tree, node, "set")?;
        let frames = e.node2d.pictures.get(&node).map(SpriteImage::frames);
        let id = match id {
            None => None,
            Some(id) => Some(
                u32::try_from(id)
                    .ok()
                    .filter(|_| frames.is_none_or(|n| id < n))
                    .ok_or_else(|| {
                        ApiError::index(format!("{function}: tile {id} is out of range"))
                    })?,
            ),
        };
        if let Some(map) = e.node.tree.get_mut::<TileMap>(node) {
            if id.is_some() && map.len() >= MOST_CELLS && map.get(cx, cy).is_none() {
                return Err(ApiError::value(format!(
                    "{function}: a map has at most {MOST_CELLS} tiles"
                )));
            }
            if map.get(cx, cy) != id {
                map.set(cx, cy, id);
            }
        }
        Ok(())
    })
}

/// `TileMap.get(cx, cy)`: the tile of a cell, or `None`.
pub fn tile(shared: &Shared, node: NodeId, cx: i64, cy: i64) -> ApiResult<Option<i64>> {
    shared.with(|e| {
        let tree = &e.node.tree;
        let map = tree
            .get::<TileMap>(node)
            .ok_or_else(|| no_attribute(tree, node, "get"))?;
        Ok(cell_of("TileMap.get", cx, cy)
            .ok()
            .and_then(|(cx, cy)| map.get(cx, cy))
            .map(i64::from))
    })
}

/// `TileMap.solid_ids`, in order.
pub fn solid_ids(shared: &Shared, node: NodeId) -> ApiResult<Vec<i64>> {
    change(shared, node, "solid_ids", |map: &mut TileMap| {
        map.solid_ids.iter().map(|&id| i64::from(id)).collect()
    })
}

/// `TileMap.solid_ids = [...]`: the tiles that are walls.
pub fn set_solid_ids(shared: &Shared, node: NodeId, ids: &[i64]) -> ApiResult<()> {
    if ids.len() > MOST_CELLS {
        return Err(ApiError::value("solid_ids: too many"));
    }
    let ids: BTreeSet<u32> = ids
        .iter()
        .map(|&id| {
            u32::try_from(id)
                .map_err(|_| ApiError::index(format!("solid_ids: tile {id} is out of range")))
        })
        .collect::<ApiResult<_>>()?;
    change(shared, node, "solid_ids", |map: &mut TileMap| {
        map.solid_ids = ids;
    })
}

/// `Camera2D.follow(node, smooth=0)`: keeps the node in the middle of the screen. `smooth` is how fast
/// it catches up, 0 being at once. `None` stops following.
pub fn follow(shared: &Shared, node: NodeId, target: Option<NodeId>, smooth: f64) -> ApiResult<()> {
    if !(smooth >= 0.0 && smooth.is_finite()) {
        return Err(ApiError::value("Camera2D.follow: smooth is 0 or more"));
    }
    change(
        shared,
        node,
        "follow",
        |camera: &mut Camera2D| match target {
            Some(target) => camera.follow(target, smooth),
            None => camera.unfollow(),
        },
    )
}

/// `Camera2D.shake(amount, dur)`: moves the view by up to `amount` pixels for `dur` seconds, fading
/// out.
pub fn shake(shared: &Shared, node: NodeId, amount: f64, duration: f64) -> ApiResult<()> {
    let amount = finite("Camera2D.shake: amount", amount)?;
    let duration = finite("Camera2D.shake: dur", duration)?;
    change(shared, node, "shake", |camera: &mut Camera2D| {
        camera.shake(amount, duration);
    })
}

/// `Particles.color_ramp`.
pub fn color_ramp(shared: &Shared, node: NodeId) -> ApiResult<Vec<Rgba>> {
    change(shared, node, "color_ramp", |p: &mut Particles| {
        p.color_ramp.clone()
    })
}

/// `Particles.color_ramp = [...]`: the colors over the life of a particle. With none, none is drawn.
pub fn set_color_ramp(shared: &Shared, node: NodeId, colors: &[Rgba]) -> ApiResult<()> {
    if colors.len() > MOST_COLORS {
        return Err(ApiError::value(format!(
            "color_ramp: at most {MOST_COLORS} colors"
        )));
    }
    change(shared, node, "color_ramp", |p: &mut Particles| {
        p.color_ramp = colors.to_vec();
    })
}

/// `Particles.burst(n)`: throws `n` particles at once.
pub fn burst(shared: &Shared, node: NodeId, n: i64) -> ApiResult<()> {
    let n = usize::try_from(n)
        .map_err(|_| ApiError::value("Particles.burst: the number is 0 or more"))?;
    change(shared, node, "burst", |p: &mut Particles| p.burst(n))
}

/// `AudioSource.sound`.
pub fn sound(shared: &Shared, node: NodeId) -> ApiResult<Option<Sound>> {
    shared.with(|e| {
        check::<AudioSource>(&e.node.tree, node, "sound")?;
        Ok(e.node2d.sounds.get(&node).cloned())
    })
}

/// `AudioSource.sound = te.Sound.load(...)`. A source that is playing goes on with the new one from
/// the next `play`.
pub fn set_sound(shared: &Shared, node: NodeId, sound: Option<Sound>) -> ApiResult<()> {
    let old = shared.with(|e| {
        check::<AudioSource>(&e.node.tree, node, "sound")?;
        let name = sound.as_ref().map_or("", Sound::path);
        if let Some(source) = e.node.tree.get_mut::<AudioSource>(node) {
            name.clone_into(&mut source.sound);
            if sound.is_none() {
                source.stop();
            }
        }
        if let Some(sound) = &sound {
            e.audio.name_sound(sound);
        }
        Ok::<_, ApiError>(match sound {
            Some(sound) => e.node2d.sounds.insert(node, sound),
            None => e.node2d.sounds.remove(&node),
        })
    })?;
    drop(old);
    Ok(())
}

/// `AudioSource.play()`: from the start. Without a sound nothing is heard.
pub fn play_source(shared: &Shared, node: NodeId) -> ApiResult<()> {
    shared.with(|e| {
        check::<AudioSource>(&e.node.tree, node, "play")?;
        let silent = e.ledger.discards_writes() || !e.node2d.sounds.contains_key(&node);
        if !silent && let Some(source) = e.node.tree.get_mut::<AudioSource>(node) {
            source.play();
        }
        Ok(())
    })
}

/// `AudioSource.stop()`.
pub fn stop_source(shared: &Shared, node: NodeId) -> ApiResult<()> {
    change(shared, node, "stop", AudioSource::stop)
}

/// `Timer.start()`: counts `wait_time` from now.
pub fn start_timer(shared: &Shared, node: NodeId) -> ApiResult<()> {
    change(shared, node, "start", Timer::start)
}

/// `Timer.stop()`.
pub fn stop_timer(shared: &Shared, node: NodeId) -> ApiResult<()> {
    change(shared, node, "stop", Timer::stop)
}

/// `Label.pixel_font`.
pub fn pixel_font(shared: &Shared, node: NodeId) -> ApiResult<PixelFont> {
    shared.with(|e| {
        check::<Label>(&e.node.tree, node, "pixel_font")?;
        Ok(e.node2d
            .fonts
            .get(&node)
            .map_or_else(PixelFont::default, |(choice, _)| choice.clone()))
    })
}

/// `Label.pixel_font = True`, or the path of a BDF font; `False` goes back to cells.
pub fn set_pixel_font(shared: &Shared, node: NodeId, choice: PixelFont) -> ApiResult<()> {
    shared.with(|e| check::<Label>(&e.node.tree, node, "pixel_font"))?;
    // Reading a font file is outside the borrow: it may ask for permission.
    let font = match &choice {
        PixelFont::Off => None,
        PixelFont::BuiltIn => Some(crate::image::font(shared, None)?),
        PixelFont::File(path) => Some(crate::image::font(shared, Some(path))?),
    };
    shared.with(|e| {
        if let Some(label) = e.node.tree.get_mut::<Label>(node) {
            label.pixel_font = font.is_some();
        }
        match font {
            Some(font) => {
                e.node2d.fonts.insert(node, (choice, font));
            }
            None => {
                e.node2d.fonts.remove(&node);
            }
        }
    });
    Ok(())
}
