//! The names of `docs/API.md` whose parts are not built yet: 2D and game nodes, shapes and
//! physics, `te.ui`, and networking, the web and video. Each says so with `NotImplementedError`.

use tern_lang::{ClassSpec, Construct, HostValue, ModuleSpec, Native, Vm};

use crate::context::{define_class, functions, module};
use crate::convert::not_implemented;

/// A class that can be named and derived from, and not yet made.
macro_rules! class {
    ($static:ident, $name:literal, $full:literal) => {
        static $static: ClassSpec = ClassSpec {
            subclassable: true,
            construct: Construct::Payload(|_| Err(not_implemented($full))),
            // So that arguments meant for it are not refused before that is said.
            methods: &[Native {
                name: "__init__",
                func: |_, _| Err(not_implemented($full)),
            }],
            ..ClassSpec::new($name)
        };
    };
}

macro_rules! function {
    ($name:literal, $full:literal) => {
        Native {
            name: $name,
            func: |_, _| Err(not_implemented($full)),
        }
    };
}

class!(NODE2D, "Node2D", "te.Node2D");
class!(SPRITE, "Sprite", "te.Sprite");
class!(ANIMATED, "AnimatedSprite", "te.AnimatedSprite");
class!(LABEL, "Label", "te.Label");
class!(TILEMAP, "TileMap", "te.TileMap");
class!(CAMERA2D, "Camera2D", "te.Camera2D");
class!(PARTICLES, "Particles", "te.Particles");
class!(AUDIO_SOURCE, "AudioSource", "te.AudioSource");
class!(AREA, "Area", "te.Area");
class!(AREA3D, "Area3D", "te.Area3D");
class!(BODY, "Body", "te.Body");
class!(BODY3D, "Body3D", "te.Body3D");

/// The node `te.Timer`; `te.after` gives a timer of its own kind.
static NODE_TIMER: [Native; 1] = [function!("Timer", "te.Timer")];

static SHAPES: [Native; 5] = [
    function!("Rect", "te.shapes.Rect"),
    function!("Circle", "te.shapes.Circle"),
    function!("Box", "te.shapes.Box"),
    function!("Sphere", "te.shapes.Sphere"),
    function!("Capsule", "te.shapes.Capsule"),
];

static PHYSICS: [Native; 2] = [
    function!("raycast", "te.physics.raycast"),
    function!("overlap", "te.physics.overlap"),
];

static UI: [Native; 20] = [
    function!("Panel", "te.ui.Panel"),
    function!("VBox", "te.ui.VBox"),
    function!("HBox", "te.ui.HBox"),
    function!("Grid", "te.ui.Grid"),
    function!("Label", "te.ui.Label"),
    function!("Button", "te.ui.Button"),
    function!("TextInput", "te.ui.TextInput"),
    function!("TextArea", "te.ui.TextArea"),
    function!("Checkbox", "te.ui.Checkbox"),
    function!("Slider", "te.ui.Slider"),
    function!("List", "te.ui.List"),
    function!("Table", "te.ui.Table"),
    function!("Tabs", "te.ui.Tabs"),
    function!("ScrollView", "te.ui.ScrollView"),
    function!("ImageView", "te.ui.ImageView"),
    function!("ProgressBar", "te.ui.ProgressBar"),
    function!("Dialog", "te.ui.Dialog"),
    function!("Menu", "te.ui.Menu"),
    function!("WebView", "te.ui.WebView"),
    function!("theme", "te.ui.theme"),
];

static NET: [Native; 5] = [
    function!("get", "te.net.get"),
    function!("post", "te.net.post"),
    function!("websocket", "te.net.websocket"),
    function!("Server", "te.net.Server"),
    function!("Client", "te.net.Client"),
];

static WEB: [Native; 1] = [function!("open", "te.web.open")];

static MEDIA: [Native; 1] = [function!("Video", "te.media.Video")];

macro_rules! submodule {
    ($static:ident, $name:literal) => {
        static $static: ModuleSpec = ModuleSpec {
            name: $name,
            functions: &[],
            computed: &[],
        };
    };
}

submodule!(SHAPES_MODULE, "te.shapes");
submodule!(PHYSICS_MODULE, "te.physics");
submodule!(UI_MODULE, "te.ui");
submodule!(NET_MODULE, "te.net");
submodule!(WEB_MODULE, "te.web");
submodule!(MEDIA_MODULE, "te.media");

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    for spec in [
        &NODE2D,
        &SPRITE,
        &ANIMATED,
        &LABEL,
        &TILEMAP,
        &CAMERA2D,
        &PARTICLES,
        &AUDIO_SOURCE,
        &AREA,
        &AREA3D,
        &BODY,
        &BODY3D,
    ] {
        define_class(vm, Some(te), spec, None);
    }
    functions(vm, te, &NODE_TIMER);
    for (name, spec, natives) in [
        ("shapes", &SHAPES_MODULE, &SHAPES[..]),
        ("physics", &PHYSICS_MODULE, &PHYSICS[..]),
        ("ui", &UI_MODULE, &UI[..]),
        ("net", &NET_MODULE, &NET[..]),
        ("web", &WEB_MODULE, &WEB[..]),
        ("media", &MEDIA_MODULE, &MEDIA[..]),
    ] {
        let submodule = module(vm, spec);
        functions(vm, &submodule, natives);
        vm.define_attribute(te, name, &submodule);
    }
}
