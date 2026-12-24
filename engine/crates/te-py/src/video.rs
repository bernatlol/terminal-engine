//! `te.media.Video` (`docs/API.md` §11). As in Tern, no class derives from it.

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};
use te_api::video::Video;

use crate::convert::{bind, given, number, raise, read_only, string};
use crate::engine::shared;
use crate::host;
use crate::pinned::Pinned;

#[pyclass(frozen, name = "Video", module = "te.media")]
pub(crate) struct PyVideo(Pinned<Video>);

impl PyVideo {
    pub fn video(&self) -> PyResult<&Video> {
        self.0.get()
    }
}

#[pymethods]
impl PyVideo {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let values = bind(args, kwargs, "te.media.Video", &["path"], 1, &[])?;
        let path = string(given(&values[0])?, "te.media.Video: path")?;
        let shared = shared()?;
        // Waiting for ffmpeg does not count against the program's time.
        let video = host::not_counted(|| Video::open(&shared, &path)).map_err(raise)?;
        Ok(PyVideo(Pinned::new(video)))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn play(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        bind(args, kwargs, "Video.play", &[], 0, &[])?;
        self.video()?.play(&shared()?);
        Ok(())
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn pause(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        bind(args, kwargs, "Video.pause", &[], 0, &[])?;
        self.video()?.pause(&shared()?);
        Ok(())
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn seek(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let values = bind(args, kwargs, "Video.seek", &["s"], 1, &[])?;
        let seconds = number(given(&values[0])?, "Video.seek: s")?;
        self.video()?.seek(seconds);
        Ok(())
    }

    #[getter]
    fn width(&self) -> PyResult<u32> {
        Ok(self.video()?.width())
    }
    #[setter]
    fn set_width(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("width", "Video"))
    }
    #[getter]
    fn height(&self) -> PyResult<u32> {
        Ok(self.video()?.height())
    }
    #[setter]
    fn set_height(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("height", "Video"))
    }
    #[getter]
    fn playing(&self) -> PyResult<bool> {
        Ok(self.video()?.is_playing())
    }
    #[setter]
    fn set_playing(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("playing", "Video"))
    }
    #[getter]
    fn position(&self) -> PyResult<f64> {
        Ok(self.video()?.position())
    }
    #[setter]
    fn set_position(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("position", "Video"))
    }
    #[getter]
    fn duration(&self) -> PyResult<Option<f64>> {
        Ok(self.video()?.duration())
    }
    #[setter]
    fn set_duration(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("duration", "Video"))
    }
    #[getter]
    fn ended(&self) -> PyResult<bool> {
        Ok(self.video()?.ended())
    }
    #[setter]
    fn set_ended(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("ended", "Video"))
    }
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyVideo>()
}
