//! webOS 3/4: binds the media pipeline's picture to the main display through libAcbAPI. The sequence follows
//! Stremio Origin's video_webos.c; LeanTube also waits for the pipeline to load before it starts.

use crate::ffi::{cstr, dlopen, sym, RTLD_NOW};
use crate::log;
use serde_json::{json, Value};
use std::ffi::{c_char, c_int, c_long};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const FOREGROUND: c_int = 1;
const BACKGROUND: c_int = 2;
const UNLOADED: c_int = 0;
const LOADED: c_int = 1;
const PLAYING: c_int = 2;

type Callback = extern "C" fn(c_long, c_long, c_long, c_long, c_long, *const c_char);

struct Api {
    create: unsafe extern "C" fn() -> c_long,
    init: unsafe extern "C" fn(c_long, c_int, *const c_char, Callback) -> bool,
    media: unsafe extern "C" fn(c_long, *const c_char) -> bool,
    sink: unsafe extern "C" fn(c_long, c_int) -> bool,
    connect: Option<unsafe extern "C" fn(c_long, c_int, *mut c_long) -> c_int>,
    state: unsafe extern "C" fn(c_long, c_int, c_int, *mut c_long) -> c_int,
    metadata: unsafe extern "C" fn(c_long, *const c_char, *mut c_long) -> c_int,
    window: unsafe extern "C" fn(c_long, c_long, c_long, c_long, c_long, bool, *mut c_long) -> c_int,
    finalize: unsafe extern "C" fn(c_long) -> c_int,
    destroy: unsafe extern "C" fn(c_long),
}

impl Api {
    fn get() -> Option<&'static Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let lib = dlopen(cstr("libAcbAPI.so.1").as_ptr(), RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            Some(Self {
                create: sym(lib, "AcbAPI_create")?,
                init: sym(lib, "AcbAPI_initialize")?,
                media: sym(lib, "AcbAPI_setMediaId")?,
                sink: sym(lib, "AcbAPI_setSinkType")?,
                connect: sym(lib, "AcbAPI_connectDass"),
                state: sym(lib, "AcbAPI_setState")?,
                metadata: sym(lib, "AcbAPI_setMediaVideoData")?,
                window: sym(lib, "AcbAPI_setDisplayWindow")?,
                finalize: sym(lib, "AcbAPI_finalize")?,
                destroy: sym(lib, "AcbAPI_destroy")?,
            })
        }).as_ref()
    }
}

extern "C" fn on_state(_: c_long, task: c_long, event: c_long, app: c_long, play: c_long, reply: *const c_char) {
    let reply = (!reply.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(reply) }.to_string_lossy());
    log(&format!("display: ACB reply task={task} event={event} app={app} play={play} {}", reply.unwrap_or_default()));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Loaded,
    Metadata,
    Window,
    Playing,
    Bound,
}

pub struct Plane {
    api: &'static Api,
    id: c_long,
    pending: Option<String>,
    stage: Stage,
    next: Instant,
}

impl Plane {
    pub fn available() -> bool {
        Api::get().is_some()
    }

    pub fn attach(app_id: &str, media_id: &str) -> Option<Self> {
        let api = Api::get()?;
        unsafe {
            let id = (api.create)();
            if id < 0 {
                return None;
            }
            if !(api.init)(id, 0, cstr(app_id).as_ptr(), on_state) {
                (api.destroy)(id);
                return None;
            }
            let plane = Self {
                api, id, pending: None, stage: Stage::Loaded,
                next: Instant::now() + Duration::from_millis(250),
            };
            // The sink type comes first: after setMediaId the TV refuses it.
            let sink = (api.sink)(id, 0);
            let bound = (api.media)(id, cstr(media_id).as_ptr());
            let loaded = (api.state)(id, FOREGROUND, LOADED, &mut 0);
            log(&format!("display: ACB media={bound} sink={sink} loaded={loaded}"));
            (bound && loaded >= 0).then_some(plane)
        }
    }

    pub fn update(&mut self, media_id: &str, video: &Value) {
        if self.stage == Stage::Bound || video["mediaId"].as_str() != Some(media_id) {
            return;
        }
        let par = video["pixelAspectRatio"].as_str()
            .and_then(|s| s.split_once(':'))
            .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
            .unwrap_or((1, 1));
        let scan = if video["scanType"] == "progressive" { "VIDEO_PROGRESSIVE" } else { "VIDEO_INTERLACED" };
        self.pending = Some(json!({
            "context": media_id, "content": "movie", "video": {
                "width": video["width"], "height": video["height"],
                "frameRate": video["frameRate"], "bitRate": video["bitRate"],
                "scanType": scan, "adaptive": false, "path": "network",
                "pixelAspectRatio": {"width": par.0, "height": par.1},
                "afd": video["afd"].as_u64().unwrap_or(16),
                "rotation": video["rotation"].as_i64().unwrap_or(0).to_string(),
                "mediaVui": video["VUI"],
                "hfr": video["hfr"].as_bool().unwrap_or(false),
                "specificRendering": "none",
                "data3D": {"originalPattern": "2d", "currentPattern": "2d", "typeLR": "LR"},
                "hdrType": video["hdrType"].as_str().unwrap_or("none"),
            },
        }).to_string());
    }

    pub fn tick(&mut self) {
        if self.stage == Stage::Bound || Instant::now() < self.next {
            return;
        }
        let mut task = 0;
        let (stage, status) = unsafe {
            match self.stage {
                Stage::Loaded => {
                    let status = self.api.connect.map(|connect| connect(self.id, 0, &mut task));
                    (Stage::Metadata, status)
                }
                Stage::Metadata => {
                    let Some(metadata) = self.pending.take() else { return };
                    let status = (self.api.metadata)(self.id, cstr(&metadata).as_ptr(), &mut task);
                    (Stage::Window, Some(status))
                }
                Stage::Window => {
                    let status = (self.api.window)(self.id, 0, 0, 1280, 720, true, &mut task);
                    (Stage::Playing, Some(status))
                }
                Stage::Playing => {
                    let status = (self.api.state)(self.id, FOREGROUND, PLAYING, &mut task);
                    (Stage::Bound, Some(status))
                }
                Stage::Bound => return,
            }
        };
        log(&format!("display: ACB {:?} returned {status:?}", self.stage));
        self.stage = stage;
        // ACB processes each request asynchronously through Luna.
        self.next = Instant::now() + Duration::from_millis(250);
    }
}

impl Drop for Plane {
    fn drop(&mut self) {
        unsafe {
            (self.api.state)(self.id, BACKGROUND, UNLOADED, &mut 0);
            (self.api.finalize)(self.id);
            (self.api.destroy)(self.id);
        }
    }
}
