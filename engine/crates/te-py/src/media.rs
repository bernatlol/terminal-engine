//! Pictures, sprite sheets, sounds, meshes, materials (`docs/API.md` §3, §8, §9), files and saving
//! (§12) and `te.debug` (§13).

use std::cell::RefCell;
use std::collections::HashMap;

use pyo3::prelude::*;
use pyo3::types::{
    PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple, PyWeakrefMethods, PyWeakrefReference,
};
use te_api::audio::{self, Bus, Sound, Synth, Voice};
use te_api::draw::{self, ImageOptions};
use te_api::fs::{self, Data, MAX_DEPTH};
use te_api::image::{Image, SpriteSheet};
use te_api::mesh::{Material, MaterialArgs, Mesh};
use te_api::{DVec2, Rgba, debug};

use crate::convert::{
    self, bind, color, given, integer, number, number_or, optional_color, optional_number,
    optional_string, raise, read_only, rectangle, string, truth_or, type_error, value_error,
};
use crate::engine::shared;
use crate::host;
use crate::pinned::Pinned;
use crate::values::PyColor;
use crate::video::PyVideo;

// ----- One object per picture, mesh and material -----

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Image,
    Mesh,
    Material,
}

/// The objects that stand for what the engine holds, without keeping them alive: `node.texture is
/// node.texture`.
struct Table {
    map: HashMap<(Kind, u64), Py<PyWeakrefReference>>,
    /// The size at which the entries of collected objects are thrown out.
    prune_at: usize,
}

thread_local! {
    static OBJECTS: RefCell<Table> = RefCell::new(Table { map: HashMap::new(), prune_at: 64 });
}

fn find<'py>(py: Python<'py>, kind: Kind, id: u64) -> Option<Bound<'py, PyAny>> {
    let weak = OBJECTS
        .try_with(|t| t.borrow().map.get(&(kind, id)).map(|w| w.clone_ref(py)))
        .ok()??;
    weak.bind(py).upgrade()
}

fn remember(kind: Kind, id: u64, object: &Bound<'_, PyAny>) -> PyResult<()> {
    let weak = PyWeakrefReference::new(object)?.unbind();
    let py = object.py();
    // A thread that is ending has no table any more; the object is then one more.
    let Ok(old) = OBJECTS.try_with(|t| t.borrow_mut().map.insert((kind, id), weak)) else {
        return Ok(());
    };
    drop(old);
    let full = OBJECTS.with_borrow(|t| t.map.len() >= t.prune_at);
    if full {
        let mut entries = OBJECTS.with_borrow_mut(|t| std::mem::take(&mut t.map));
        entries.retain(|_, weak| weak.bind(py).upgrade().is_some());
        OBJECTS.with_borrow_mut(|t| {
            t.prune_at = (2 * entries.len()).max(64);
            t.map = entries;
        });
    }
    Ok(())
}

// ----- Images -----

#[pyclass(frozen, weakref, name = "Image", module = "te")]
pub(crate) struct PyImage(Pinned<Image>);

/// The object of an image: the one it has, or a new one.
pub(crate) fn new_image(py: Python<'_>, image: Image) -> PyResult<Bound<'_, PyAny>> {
    let id = image.id();
    if let Some(found) = find(py, Kind::Image, id) {
        return Ok(found);
    }
    let new = Bound::new(py, PyImage(Pinned::new(image)))?.into_any();
    remember(Kind::Image, id, &new)?;
    Ok(new)
}

pub(crate) fn image_of(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Image> {
    match value.cast::<PyImage>() {
        Ok(image) => Ok(image.get().0.get()?.clone()),
        Err(_) => Err(type_error(format!("{what} must be an Image"))),
    }
}

/// An image or `None`.
pub(crate) fn optional_image(value: &convert::Bound_<'_>, what: &str) -> PyResult<Option<Image>> {
    match value {
        Some(v) if !v.is_none() => image_of(v, what).map(Some),
        _ => Ok(None),
    }
}

/// The whole numbers of a call: a position may be a float, such as half a width.
fn integers<const N: usize>(
    values: &[convert::Bound_<'_>],
    function: &str,
    names: [&str; N],
) -> PyResult<[i64; N]> {
    let mut out = [0; N];
    for ((out, value), name) in out.iter_mut().zip(values).zip(names) {
        let value = given(value)?;
        *out = match value.cast::<PyFloat>() {
            Ok(f) if f.value().is_finite() => f.value().floor() as i64,
            _ => integer(value, &format!("{function}: {name}"))?,
        };
    }
    Ok(out)
}

#[pymethods]
impl PyImage {
    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn load<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Image.load", &["path"], 1, &[])?;
        let path = string(given(&values[0])?, "Image.load: path")?;
        let image = Image::load(&shared()?, &path).map_err(raise)?;
        new_image(args.py(), image)
    }

    #[staticmethod]
    #[pyo3(name = "new", signature = (*args, **kwargs))]
    fn new_picture<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Image.new", &["w", "h", "c"], 3, &[])?;
        let [w, h] = integers(&values, "Image.new", ["w", "h"])?;
        let c = color(given(&values[2])?, "Image.new: c")?;
        let image = Image::new(w, h, c).map_err(raise)?;
        new_image(args.py(), image)
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn from_frame<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        bind(args, kwargs, "Image.from_frame", &[], 0, &[])?;
        let image = Image::from_frame(&shared()?);
        new_image(args.py(), image)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn get(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PyColor> {
        let values = bind(args, kwargs, "Image.get", &["x", "y"], 2, &[])?;
        let [x, y] = integers(&values, "Image.get", ["x", "y"])?;
        Ok(PyColor(self.0.get()?.get(x, y)))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn set(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let values = bind(args, kwargs, "Image.set", &["x", "y", "c"], 3, &[])?;
        let [x, y] = integers(&values, "Image.set", ["x", "y"])?;
        let c = color(given(&values[2])?, "Image.set: c")?;
        self.0.get()?.set(x, y, c);
        Ok(())
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn crop<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Image.crop", &["x", "y", "w", "h"], 4, &[])?;
        let [x, y, w, h] = integers(&values, "Image.crop", ["x", "y", "w", "h"])?;
        let cropped = self.0.get()?.crop(x, y, w, h).map_err(raise)?;
        new_image(args.py(), cropped)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn scaled<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Image.scaled", &["w", "h", "smooth"], 2, &[])?;
        let [w, h] = integers(&values, "Image.scaled", ["w", "h"])?;
        let smooth = truth_or(&values[2], true)?;
        let scaled = self.0.get()?.scaled(w, h, smooth).map_err(raise)?;
        new_image(args.py(), scaled)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn save(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let values = bind(args, kwargs, "Image.save", &["path"], 1, &[])?;
        let path = string(given(&values[0])?, "Image.save: path")?;
        self.0.get()?.save(&shared()?, &path).map_err(raise)
    }

    #[getter]
    fn width(&self) -> PyResult<u32> {
        Ok(self.0.get()?.width())
    }

    #[getter]
    fn height(&self) -> PyResult<u32> {
        Ok(self.0.get()?.height())
    }
    #[setter]
    fn set_width(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("width", "Image"))
    }
    #[setter]
    fn set_height(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("height", "Image"))
    }
}

// ----- Sprite sheets -----

#[pyclass(frozen, name = "SpriteSheet", module = "te")]
pub(crate) struct PySheet(Pinned<SpriteSheet>);

pub(crate) fn sheet_of(value: &Bound<'_, PyAny>, what: &str) -> PyResult<SpriteSheet> {
    match value.cast::<PySheet>() {
        Ok(sheet) => Ok(sheet.get().0.get()?.clone()),
        Err(_) => Err(type_error(format!("{what} must be a SpriteSheet"))),
    }
}

#[pymethods]
impl PySheet {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let names = &["img", "frame_w", "frame_h"];
        let values = bind(args, kwargs, "SpriteSheet", names, 3, &[])?;
        let image = image_of(given(&values[0])?, "SpriteSheet: img")?;
        let [w, h] = integers(&values[1..], "SpriteSheet", ["frame_w", "frame_h"])?;
        let sheet = SpriteSheet::new(image, w, h).map_err(raise)?;
        Ok(PySheet(Pinned::new(sheet)))
    }
}

// ----- Drawing them -----

/// The keyword arguments that `te.image` and `te.sprite` share.
const OPTIONS: [&str; 7] = ["w", "h", "rot", "flip_x", "flip_y", "alpha", "src"];

fn options(values: &[convert::Bound_<'_>], function: &str) -> PyResult<ImageOptions> {
    let [w, h, rot, flip_x, flip_y, alpha, src] = values else {
        return Err(type_error("seven options"));
    };
    Ok(ImageOptions {
        w: optional_number(w, &format!("{function}: w"))?,
        h: optional_number(h, &format!("{function}: h"))?,
        rot: number_or(rot, &format!("{function}: rot"), 0.0)?,
        flip_x: truth_or(flip_x, false)?,
        flip_y: truth_or(flip_y, false)?,
        alpha: number_or(alpha, &format!("{function}: alpha"), 1.0)?,
        src: match src {
            Some(src) if !src.is_none() => Some(rectangle(src, &format!("{function}: src"))?),
            _ => None,
        },
    })
}

#[pyfunction]
#[pyo3(name = "image", signature = (*args, **kwargs))]
fn te_image(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.image", &["img", "x", "y"], 3, &OPTIONS)?;
    let img = given(&values[0])?;
    // A video is drawn as the picture it shows now.
    let video = match img.cast::<PyVideo>() {
        Ok(video) => Some(video.get().video()?.clone()),
        Err(_) => None,
    };
    let image = match video {
        Some(_) => None,
        None => Some(image_of(img, "te.image: img")?),
    };
    let x = number(given(&values[1])?, "te.image: x")?;
    let y = number(given(&values[2])?, "te.image: y")?;
    let options = options(&values[3..], "te.image")?;
    let shared = shared()?;
    if let Some(video) = video {
        // Without a window the picture is waited for, which does not count.
        host::not_counted(|| te_api::video::draw(&shared, &video, x, y, &options));
    } else if let Some(image) = image {
        draw::image(&shared, &image, x, y, &options);
    }
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn sprite(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["sheet", "index", "x", "y"];
    let values = bind(args, kwargs, "te.sprite", names, 4, &OPTIONS)?;
    let sheet = sheet_of(given(&values[0])?, "te.sprite: sheet")?;
    let index = integer(given(&values[1])?, "te.sprite: index")?;
    let x = number(given(&values[2])?, "te.sprite: x")?;
    let y = number(given(&values[3])?, "te.sprite: y")?;
    let options = options(&values[4..], "te.sprite")?;
    draw::sprite(&shared()?, &sheet, index, x, y, &options).map_err(raise)
}

// ----- Sound -----

#[pyclass(frozen, name = "Voice", module = "te")]
struct PyVoice(Pinned<Voice>);

#[pymethods]
impl PyVoice {
    #[pyo3(signature = (*args, **kwargs))]
    fn stop(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        bind(args, kwargs, "Voice.stop", &[], 0, &[])?;
        self.0.get()?.stop();
        Ok(())
    }

    #[getter]
    fn volume(&self) -> PyResult<f64> {
        Ok(self.0.get()?.volume())
    }
    #[setter]
    fn set_volume(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.0.get()?.set_volume(number(value, "Voice.volume")?);
        Ok(())
    }
    #[getter]
    fn pitch(&self) -> PyResult<f64> {
        Ok(self.0.get()?.pitch())
    }
    #[setter]
    fn set_pitch(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.0.get()?.set_pitch(number(value, "Voice.pitch")?);
        Ok(())
    }
}

#[pyclass(frozen, name = "Sound", module = "te")]
pub(crate) struct PySound(Pinned<Sound>);

pub(crate) fn sound_of(value: &Bound<'_, PyAny>) -> PyResult<Sound> {
    match value.cast::<PySound>() {
        Ok(sound) => Ok(sound.get().0.get()?.clone()),
        Err(_) => Err(type_error("AudioSource.sound must be a Sound or None")),
    }
}

#[pymethods]
impl PySound {
    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn load(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let values = bind(args, kwargs, "te.Sound.load", &["path"], 1, &[])?;
        let path = string(given(&values[0])?, "te.Sound.load: path")?;
        let sound = Sound::load(&shared()?, &path).map_err(raise)?;
        Ok(PySound(Pinned::new(sound)))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn play(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PyVoice> {
        let names = &["volume", "pitch", "loop", "pan"];
        let values = bind(args, kwargs, "Sound.play", names, 0, &[])?;
        let volume = number_or(&values[0], "Sound.play: volume", 1.0)?;
        let pitch = number_or(&values[1], "Sound.play: pitch", 1.0)?;
        let looping = truth_or(&values[2], false)?;
        let pan = number_or(&values[3], "Sound.play: pan", 0.0)?;
        let voice = self.0.get()?.play(&shared()?, volume, pitch, looping, pan);
        Ok(PyVoice(Pinned::new(voice)))
    }
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn beep(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["freq", "dur", "wave", "volume"];
    let values = bind(args, kwargs, "te.beep", names, 0, &[])?;
    let freq = number_or(&values[0], "te.beep: freq", 440.0)?;
    let dur = number_or(&values[1], "te.beep: dur", 0.1)?;
    let wave = optional_string(&values[2], "te.beep: wave")?;
    let volume = number_or(&values[3], "te.beep: volume", 0.5)?;
    let wave = wave.as_deref().unwrap_or("square");
    audio::beep(&shared()?, freq, dur, wave, volume).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn music_play(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["path", "loop", "fade"];
    let values = bind(args, kwargs, "te.music.play", names, 1, &[])?;
    let path = string(given(&values[0])?, "te.music.play: path")?;
    let looping = truth_or(&values[1], true)?;
    let fade = number_or(&values[2], "te.music.play: fade", 0.5)?;
    audio::music_play(&shared()?, &path, looping, fade).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn music_stop(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.music.stop", &["fade"], 0, &[])?;
    let fade = number_or(&values[0], "te.music.stop: fade", 0.5)?;
    audio::music_stop(&shared()?, fade);
    Ok(())
}

#[pyfunction]
fn music_volume() -> PyResult<f64> {
    Ok(audio::music_volume(&shared()?))
}

#[pyfunction]
fn set_music_volume(value: &Bound<'_, PyAny>) -> PyResult<()> {
    let volume = number(value, "te.music.volume")?;
    audio::set_music_volume(&shared()?, volume);
    Ok(())
}

/// `te.synth.Voice`.
#[pyclass(frozen, name = "Synth", module = "te")]
struct PySynth(Synth);

#[pymethods]
impl PySynth {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let values = bind(args, kwargs, "te.synth.Voice", &["wave", "adsr"], 1, &[])?;
        let wave = string(given(&values[0])?, "te.synth.Voice: wave")?;
        let adsr = match &values[1] {
            Some(value) if !value.is_none() => {
                let mut numbers = Vec::new();
                for part in convert::items(value)?.iter().take(5) {
                    numbers.push(number(part, "te.synth.Voice: adsr")?);
                }
                let adsr: [f64; 4] = numbers
                    .try_into()
                    .map_err(|_| type_error("te.synth.Voice: adsr is (a, d, s, r)"))?;
                Some(adsr)
            }
            _ => None,
        };
        Ok(PySynth(Synth::new(&wave, adsr).map_err(raise)?))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn play(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PyVoice> {
        let values = bind(args, kwargs, "Voice.play", &["freq", "volume"], 1, &[])?;
        let freq = number(given(&values[0])?, "Voice.play: freq")?;
        let volume = number_or(&values[1], "Voice.play: volume", 1.0)?;
        let voice = self.0.play(&shared()?, freq, volume);
        Ok(PyVoice(Pinned::new(voice)))
    }
}

#[pyclass(frozen, name = "Bus", module = "te")]
struct PyBus(Bus);

#[pymethods]
impl PyBus {
    #[getter]
    fn volume(&self) -> PyResult<f64> {
        Ok(self.0.volume(&shared()?))
    }
    #[setter]
    fn set_volume(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        let volume = number(value, "Bus.volume")?;
        self.0.set_volume(&shared()?, volume);
        Ok(())
    }
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn bus(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<PyBus> {
    let values = bind(args, kwargs, "te.audio.bus", &["name"], 1, &[])?;
    let name = string(given(&values[0])?, "te.audio.bus: name")?;
    Ok(PyBus(audio::bus(&name).map_err(raise)?))
}

// ----- Meshes and materials -----

#[pyclass(frozen, weakref, name = "Mesh", module = "te")]
pub(crate) struct PyMesh(Pinned<Mesh>);

pub(crate) fn new_mesh(py: Python<'_>, mesh: Mesh) -> PyResult<Bound<'_, PyAny>> {
    let id = mesh.id();
    if let Some(found) = find(py, Kind::Mesh, id) {
        return Ok(found);
    }
    let new = Bound::new(py, PyMesh(Pinned::new(mesh)))?.into_any();
    remember(Kind::Mesh, id, &new)?;
    Ok(new)
}

pub(crate) fn mesh_of(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Option<Mesh>> {
    if value.is_none() {
        return Ok(None);
    }
    match value.cast::<PyMesh>() {
        Ok(mesh) => Ok(Some(mesh.get().0.get()?.clone())),
        Err(_) => Err(type_error(format!("{what} must be a Mesh"))),
    }
}

/// Most items that `from_arrays` takes from one list.
const MOST_ITEMS: usize = 6_000_000;

pub(crate) fn list_of<T>(
    value: &convert::Bound_<'_>,
    what: &str,
    mut each: impl FnMut(&Bound<'_, PyAny>, &str) -> PyResult<T>,
) -> PyResult<Vec<T>> {
    let Some(value) = value.as_ref().filter(|v| !v.is_none()) else {
        return Ok(Vec::new());
    };
    let items = convert::items(value)?;
    if items.len() > MOST_ITEMS {
        return Err(value_error(format!("{what} is too long")));
    }
    items.iter().map(|item| each(item, what)).collect()
}

#[pymethods]
impl PyMesh {
    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn cube<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Mesh.cube", &["s"], 0, &[])?;
        let size = optional_number(&values[0], "Mesh.cube: s")?;
        new_mesh(args.py(), Mesh::cube(size).map_err(raise)?)
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn sphere<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Mesh.sphere", &["r", "seg"], 0, &[])?;
        let radius = optional_number(&values[0], "Mesh.sphere: r")?;
        let segments = convert::optional_integer(&values[1], "Mesh.sphere: seg")?;
        new_mesh(args.py(), Mesh::sphere(radius, segments).map_err(raise)?)
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn plane<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Mesh.plane", &["s"], 0, &[])?;
        let size = optional_number(&values[0], "Mesh.plane: s")?;
        new_mesh(args.py(), Mesh::plane(size).map_err(raise)?)
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn cylinder<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Mesh.cylinder", &["r", "h"], 0, &[])?;
        let radius = optional_number(&values[0], "Mesh.cylinder: r")?;
        let height = optional_number(&values[1], "Mesh.cylinder: h")?;
        new_mesh(args.py(), Mesh::cylinder(radius, height).map_err(raise)?)
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn from_arrays<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let names = &["vertices", "indices", "uvs", "normals", "colors"];
        let values = bind(args, kwargs, "Mesh.from_arrays", names, 2, &[])?;
        let vertices = list_of(&values[0], "Mesh.from_arrays: vertices", convert::vec3)?;
        let indices = list_of(&values[1], "Mesh.from_arrays: indices", integer)?;
        let uvs: Vec<DVec2> = list_of(&values[2], "Mesh.from_arrays: uvs", convert::point)?;
        let normals = list_of(&values[3], "Mesh.from_arrays: normals", convert::vec3)?;
        let colors: Vec<Rgba> = list_of(&values[4], "Mesh.from_arrays: colors", color)?;
        let mesh =
            Mesh::from_arrays(&vertices, &indices, &uvs, &normals, &colors).map_err(raise)?;
        new_mesh(args.py(), mesh)
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn load<'py>(
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let values = bind(args, kwargs, "Mesh.load", &["path"], 1, &[])?;
        let path = string(given(&values[0])?, "Mesh.load: path")?;
        let mesh = Mesh::load(&shared()?, &path).map_err(raise)?;
        new_mesh(args.py(), mesh)
    }
}

#[pyclass(frozen, weakref, name = "Material", module = "te")]
pub(crate) struct PyMaterial(Pinned<Material>);

pub(crate) fn material_of(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Option<Material>> {
    if value.is_none() {
        return Ok(None);
    }
    match value.cast::<PyMaterial>() {
        Ok(material) => Ok(Some(material.get().0.get()?.clone())),
        Err(_) => Err(type_error(format!("{what} must be a Material"))),
    }
}

/// The object of a material that a node has: the one it was made as, or a new one.
pub(crate) fn new_material(py: Python<'_>, material: Material) -> PyResult<Bound<'_, PyAny>> {
    let id = material.id();
    if let Some(found) = find(py, Kind::Material, id) {
        return Ok(found);
    }
    let new = Bound::new(py, PyMaterial(Pinned::new(material)))?.into_any();
    remember(Kind::Material, id, &new)?;
    Ok(new)
}

#[pyfunction]
#[pyo3(name = "material", signature = (*args, **kwargs))]
fn make_material<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let names = &[
        "color",
        "texture",
        "shading",
        "emissive",
        "double_sided",
        "wireframe",
    ];
    let values = bind(args, kwargs, "Material", names, 0, &[])?;
    let shading = optional_string(&values[2], "Material: shading")?;
    let material = Material::new(MaterialArgs {
        color: optional_color(&values[0], "Material: color")?,
        texture: optional_image(&values[1], "Material: texture")?,
        shading: shading.as_deref(),
        emissive: optional_color(&values[3], "Material: emissive")?,
        double_sided: truth_or(&values[4], false)?,
        wireframe: truth_or(&values[5], false)?,
    })
    .map_err(raise)?;
    new_material(args.py(), material)
}

#[pymethods]
impl PyMaterial {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let made = make_material(args, kwargs)?;
        let material = made.cast::<PyMaterial>()?.get().0.get()?.clone();
        Ok(PyMaterial(Pinned::new(material)))
    }

    #[getter]
    fn color(&self) -> PyResult<PyColor> {
        Ok(PyColor(self.0.get()?.color()))
    }
    #[setter]
    fn set_color(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.0.get()?.set_color(color(value, "Material.color")?);
        Ok(())
    }
    #[getter]
    fn emissive(&self) -> PyResult<PyColor> {
        Ok(PyColor(self.0.get()?.emissive()))
    }
    #[setter]
    fn set_emissive(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.0
            .get()?
            .set_emissive(color(value, "Material.emissive")?);
        Ok(())
    }
    #[getter]
    fn texture<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        self.0
            .get()?
            .texture()
            .map(|image| new_image(py, image))
            .transpose()
    }
    #[setter]
    fn set_texture(&self, value: Option<Bound<'_, PyAny>>) -> PyResult<()> {
        let texture = optional_image(&value, "Material.texture")?;
        self.0.get()?.set_texture(texture);
        Ok(())
    }
    #[getter]
    fn shading(&self) -> PyResult<&'static str> {
        Ok(self.0.get()?.shading())
    }
    #[setter]
    fn set_shading(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        let name = string(value, "Material.shading")?;
        self.0.get()?.set_shading(&name).map_err(raise)
    }
    #[getter]
    fn double_sided(&self) -> PyResult<bool> {
        Ok(self.0.get()?.double_sided())
    }
    #[setter]
    fn set_double_sided(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.0.get()?.set_double_sided(value.is_truthy()?);
        Ok(())
    }
    #[getter]
    fn wireframe(&self) -> PyResult<bool> {
        Ok(self.0.get()?.wireframe())
    }
    #[setter]
    fn set_wireframe(&self, value: &Bound<'_, PyAny>) -> PyResult<()> {
        self.0.get()?.set_wireframe(value.is_truthy()?);
        Ok(())
    }
}

// ----- Files and saving -----

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn read_text(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<String> {
    let values = bind(args, kwargs, "te.fs.read_text", &["p"], 1, &[])?;
    let path = string(given(&values[0])?, "te.fs.read_text: p")?;
    fs::read_text(&shared()?, &path).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn write_text(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.fs.write_text", &["p", "s"], 2, &[])?;
    let path = string(given(&values[0])?, "te.fs.write_text: p")?;
    let text = string(given(&values[1])?, "te.fs.write_text: s")?;
    fs::write_text(&shared()?, &path, &text).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn exists(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<bool> {
    let values = bind(args, kwargs, "te.fs.exists", &["p"], 1, &[])?;
    let path = string(given(&values[0])?, "te.fs.exists: p")?;
    fs::exists(&shared()?, &path).map_err(raise)
}

#[pyfunction]
#[pyo3(name = "list", signature = (*args, **kwargs))]
fn list_files(
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Vec<String>> {
    let values = bind(args, kwargs, "te.fs.list", &["p"], 1, &[])?;
    let path = string(given(&values[0])?, "te.fs.list: p")?;
    fs::list(&shared()?, &path).map_err(raise)
}

/// What `te.save` can keep: what JSON holds.
fn data(value: &Bound<'_, PyAny>, depth: usize) -> PyResult<Data> {
    if depth > MAX_DEPTH {
        return Err(value_error("te.save: the value is nested too deeply"));
    }
    if value.is_none() {
        return Ok(Data::None);
    }
    if let Ok(b) = value.cast::<PyBool>() {
        return Ok(Data::Bool(b.is_true()));
    }
    if value.cast::<PyInt>().is_ok() {
        let n = value
            .extract()
            .map_err(|_| value_error("te.save: a number is too large"))?;
        return Ok(Data::Int(n));
    }
    if let Ok(f) = value.cast::<PyFloat>() {
        return Ok(Data::Float(f.value()));
    }
    if let Ok(text) = value.cast::<PyString>() {
        return Ok(Data::Str(text.to_string_lossy().into_owned()));
    }
    if let Ok(dict) = value.cast::<PyDict>() {
        // A copy: what converting runs could change the dictionary.
        let dict = dict.copy()?;
        let mut out = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            let Ok(key) = key.cast::<PyString>() else {
                return Err(type_error("te.save: the keys of a dict must be str"));
            };
            out.push((key.to_string_lossy().into_owned(), data(&value, depth + 1)?));
        }
        return Ok(Data::Dict(out));
    }
    if let Some(items) = convert::sequence(value)? {
        let items: PyResult<Vec<Data>> = items.iter().map(|i| data(i, depth + 1)).collect();
        return Ok(Data::List(items?));
    }
    Err(type_error(format!(
        "te.save: a {} cannot be saved (only None, bool, int, float, str, list, tuple and dict)",
        convert::kind_of(value)
    )))
}

fn loaded<'py>(py: Python<'py>, data: &Data) -> PyResult<Bound<'py, PyAny>> {
    Ok(match data {
        Data::None => py.None().into_bound(py),
        Data::Bool(b) => PyBool::new(py, *b).to_owned().into_any(),
        Data::Int(i) => PyInt::new(py, *i).into_any(),
        Data::Float(f) => PyFloat::new(py, *f).into_any(),
        Data::Str(text) => PyString::new(py, text).into_any(),
        Data::List(items) => {
            let out: PyResult<Vec<_>> = items.iter().map(|i| loaded(py, i)).collect();
            PyList::new(py, out?)?.into_any()
        }
        Data::Dict(entries) => {
            let out = PyDict::new(py);
            for (key, value) in entries {
                out.set_item(key, loaded(py, value)?)?;
            }
            out.into_any()
        }
    })
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn save(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.save", &["key", "obj"], 2, &[])?;
    let key = string(given(&values[0])?, "te.save: key")?;
    let data = data(given(&values[1])?, 0)?;
    fs::save(&shared()?, &key, &data).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn load<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = args.py();
    let values = bind(args, kwargs, "te.load", &["key", "default"], 1, &[])?;
    let key = string(given(&values[0])?, "te.load: key")?;
    match fs::load(&shared()?, &key).map_err(raise)? {
        Some(data) => loaded(py, &data),
        None => Ok(values[1]
            .clone()
            .unwrap_or_else(|| py.None().into_bound(py))),
    }
}

// ----- te.debug -----

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn overlay(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.debug.overlay", &["on"], 0, &[])?;
    let on = truth_or(&values[0], true)?;
    debug::overlay_on(&shared()?, on);
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn log(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    if kwargs.is_some_and(|k| !k.is_empty()) {
        return Err(type_error("te.debug.log() takes no keyword arguments"));
    }
    let mut words = Vec::with_capacity(args.len());
    for value in args.iter() {
        words.push(value.str()?.to_string_lossy().into_owned());
    }
    debug::log(&shared()?, &words.join(" "));
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn draw_line3d(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["a", "b", "c"];
    let values = bind(args, kwargs, "te.debug.draw_line3d", names, 3, &[])?;
    let a = convert::vec3(given(&values[0])?, "te.debug.draw_line3d: a")?;
    let b = convert::vec3(given(&values[1])?, "te.debug.draw_line3d: b")?;
    let c = color(given(&values[2])?, "te.debug.draw_line3d: c")?;
    debug::draw_line3d(&shared()?, a, b, c).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn watch(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let names = &["name", "value"];
    let values = bind(args, kwargs, "te.debug.watch", names, 2, &[])?;
    let name = string(given(&values[0])?, "te.debug.watch: name")?;
    let value = given(&values[1])?.str()?.to_string_lossy().into_owned();
    debug::watch(&shared()?, &name, &value);
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn snapshot(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.debug.snapshot", &["path"], 1, &[])?;
    let path = string(given(&values[0])?, "te.debug.snapshot: path")?;
    debug::snapshot(&shared()?, &path).map_err(raise)
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyImage>()?;
    m.add_class::<PySheet>()?;
    m.add_class::<PyVoice>()?;
    m.add_class::<PySound>()?;
    m.add_class::<PySynth>()?;
    m.add_class::<PyBus>()?;
    m.add_class::<PyMesh>()?;
    m.add_class::<PyMaterial>()?;
    macro_rules! add {
        ($($f:ident),*) => {
            $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
        };
    }
    add!(
        te_image,
        sprite,
        beep,
        music_play,
        music_stop,
        music_volume,
        set_music_volume,
        bus,
        read_text,
        write_text,
        exists,
        list_files,
        save,
        load,
        overlay,
        log,
        draw_line3d,
        watch,
        snapshot
    );
    Ok(())
}
