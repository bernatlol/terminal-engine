//! The names of `docs/API.md` whose parts are not built yet: networking, the web and video. Each
//! says so with `NotImplementedError`.

use tern_lang::{HostValue, ModuleSpec, Native, Vm};

use crate::context::{functions, module};
use crate::convert::not_implemented;

macro_rules! function {
    ($name:literal, $full:literal) => {
        Native {
            name: $name,
            func: |_, _| Err(not_implemented($full)),
        }
    };
}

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

submodule!(NET_MODULE, "te.net");
submodule!(WEB_MODULE, "te.web");
submodule!(MEDIA_MODULE, "te.media");

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    for (name, spec, natives) in [
        ("net", &NET_MODULE, &NET[..]),
        ("web", &WEB_MODULE, &WEB[..]),
        ("media", &MEDIA_MODULE, &MEDIA[..]),
    ] {
        let submodule = module(vm, spec);
        functions(vm, &submodule, natives);
        vm.define_attribute(te, name, &submodule);
    }
}
