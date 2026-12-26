//! JNI entry points for Octane for Twitch on Android TV (`io.github.andreswhr.octane.twitch.Native`).
//! Drives `ot_ui::shell::Shell` on the `GLSurfaceView` thread, recreates GL resources on
//! `Event::ContextLost`, and receives key, text, lifecycle and ExoPlayer media events from Kotlin.

mod glyphs;
mod media;

use glyphs::AndroidGlyphs;
use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jdouble, jfloat, jint};
use jni::JNIEnv;
use media::AndroidPlatform;
use ot_ui::app::Key;
use ot_ui::platform::{Event, LoadId, Media};
use ot_ui::shell::{Shell, Start, Turn};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

struct Runtime {
    shell: Shell,
    plat: AndroidPlatform,
}

// `Shell` contains raw-pointer-free Rust types except `Box<dyn Glyphs>` (`AndroidGlyphs` holds
// `Arc<JavaVM>` and `GlobalRef`, both Send). `Runtime` is only accessed on the GL thread.
unsafe impl Send for Runtime {}

static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);
static EVENTS: OnceLock<Arc<Mutex<Vec<Event>>>> = OnceLock::new();

fn events() -> Arc<Mutex<Vec<Event>>> {
    EVENTS.get_or_init(|| Arc::new(Mutex::new(Vec::new()))).clone()
}

fn push_event(ev: Event) {
    let q = events();
    q.lock().unwrap_or_else(|e| e.into_inner()).push(ev);
}

#[cfg(target_os = "android")]
fn android_log(msg: &str) {
    use std::ffi::{c_char, c_int, CString};
    extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    const INFO: c_int = 4;
    if let Ok(text) = CString::new(msg) {
        unsafe { __android_log_write(INFO, c"Octane".as_ptr(), text.as_ptr()) };
    }
}

#[cfg(not(target_os = "android"))]
fn android_log(msg: &str) {
    eprintln!("{msg}");
}

fn map_keycode(code: i32) -> Option<Key> {
    // Android KeyEvent constants (android.view.KeyEvent).
    match code {
        19 => Some(Key::Up),          // KEYCODE_DPAD_UP
        20 => Some(Key::Down),        // KEYCODE_DPAD_DOWN
        21 => Some(Key::Left),        // KEYCODE_DPAD_LEFT
        22 => Some(Key::Right),       // KEYCODE_DPAD_RIGHT
        23 | 66 | 160 => Some(Key::Ok), // DPAD_CENTER, ENTER, NUMPAD_ENTER
        4 | 111 => Some(Key::Back),   // BACK, ESCAPE
        126 => Some(Key::Play),       // MEDIA_PLAY
        127 => Some(Key::Pause),      // MEDIA_PAUSE
        85 => Some(Key::PlayPause),   // MEDIA_PLAY_PAUSE
        90 => Some(Key::FastForward), // MEDIA_FAST_FORWARD
        89 => Some(Key::Rewind),      // MEDIA_REWIND
        _ => None,
    }
}

/// Called on the GL thread from `GLSurfaceView.Renderer.onSurfaceCreated`.
/// Creates `Shell` on first call; on subsequent calls (EGL context lost & recreated), queues
/// `Event::ContextLost` so all textures, FBOs and programs are rebuilt without deleting dead IDs.
#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onSurfaceCreated(
    mut env: JNIEnv,
    _class: JClass,
    activity: JObject,
    data_dir: JString,
    params_json: JString,
    locale: JString,
    w: jint,
    h: jint,
) {
    let mut guard = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_some() {
        push_event(Event::ContextLost);
        push_event(Event::Visible(true));
        return;
    }
    let Ok(vm) = env.get_java_vm() else {
        android_log("fatal: get_java_vm failed");
        return;
    };
    let vm = Arc::new(vm);
    let Ok(act_ref) = env.new_global_ref(activity) else {
        android_log("fatal: new_global_ref failed");
        return;
    };
    let data_dir: String = env.get_string(&data_dir).map(Into::into).unwrap_or_default();
    let params_s: String = env.get_string(&params_json).map(Into::into).unwrap_or_else(|_| "{}".into());
    let locale_s: String = env.get_string(&locale).map(Into::into).unwrap_or_default();
    let params: serde_json::Value = serde_json::from_str(&params_s).unwrap_or_default();

    let evq = events();
    if !locale_s.is_empty() {
        evq.lock().unwrap_or_else(|e| e.into_inner()).push(Event::Locale(locale_s));
    }
    let mut plat = AndroidPlatform::new(vm.clone(), act_ref.clone(), evq);
    let glyphs = match AndroidGlyphs::new(vm, act_ref) {
        Ok(g) => Box::new(g),
        Err(e) => {
            android_log(&format!("fatal: glyphs: {e:#}"));
            return;
        }
    };
    let start = Start {
        data_dir: PathBuf::from(data_dir),
        params,
        log: Arc::new(android_log),
    };
    match Shell::new(start, glyphs, &mut plat, w.max(1), h.max(1)) {
        Ok(shell) => *guard = Some(Runtime { shell, plat }),
        Err(e) => android_log(&format!("fatal: shell init: {e:#}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onSurfaceChanged(
    _env: JNIEnv,
    _class: JClass,
    w: jint,
    h: jint,
) {
    let mut guard = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rt) = guard.as_mut() {
        rt.shell.resize(w.max(1), h.max(1));
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onDrawFrame(_env: JNIEnv, _class: JClass) {
    let mut guard = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rt) = guard.as_mut() {
        if rt.shell.frame(&mut rt.plat) == Turn::Quit {
            rt.shell.stop(&mut rt.plat);
            rt.plat.notify_quit();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onBackgroundTick(_env: JNIEnv, _class: JClass) {
    let mut guard = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rt) = guard.as_mut() {
        let _ = rt.shell.frame(&mut rt.plat);
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onSetMuted(
    _env: JNIEnv,
    _class: JClass,
    muted: jboolean,
) {
    let mut guard = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rt) = guard.as_mut() {
        rt.shell.set_silent(muted != 0);
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onDestroy(_env: JNIEnv, _class: JClass) {
    let mut guard = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut rt) = guard.take() {
        rt.shell.destroy_without_gl(&mut rt.plat);
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onKey(
    _env: JNIEnv,
    _class: JClass,
    code: jint,
    down: jboolean,
) -> jboolean {
    let Some(k) = map_keycode(code) else { return 0 };
    push_event(if down != 0 { Event::KeyDown(k) } else { Event::KeyUp(k) });
    1
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onText(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
) {
    if let Ok(s) = env.get_string(&text) {
        push_event(Event::Text(s.into()));
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onComposeText(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
) {
    if let Ok(s) = env.get_string(&text) {
        push_event(Event::Compose(Some(s.into())));
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onComposeCancel(
    _env: JNIEnv,
    _class: JClass,
) {
    push_event(Event::Compose(None));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onVisible(
    _env: JNIEnv,
    _class: JClass,
    visible: jboolean,
) {
    push_event(Event::Visible(visible != 0));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaPlaying(
    _env: JNIEnv,
    _class: JClass,
    load_id: jint,
) {
    push_event(Event::Media(LoadId(load_id as u32), Media::Playing));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaPaused(
    _env: JNIEnv,
    _class: JClass,
    load_id: jint,
) {
    push_event(Event::Media(LoadId(load_id as u32), Media::Paused));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaBuffering(
    _env: JNIEnv,
    _class: JClass,
    load_id: jint,
    buffering: jboolean,
) {
    push_event(Event::Media(LoadId(load_id as u32), Media::Buffering(buffering != 0)));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaClock(
    _env: JNIEnv,
    _class: JClass,
    load_id: jint,
    pos_s: jdouble,
    dur_s: jdouble,
) {
    let duration_s = if dur_s.is_finite() && dur_s > 0.0 { Some(dur_s) } else { None };
    push_event(Event::Media(LoadId(load_id as u32), Media::Clock { position_s: pos_s, duration_s }));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaSize(
    _env: JNIEnv,
    _class: JClass,
    load_id: jint,
    w: jint,
    h: jint,
    fps: jfloat,
) {
    push_event(Event::Media(LoadId(load_id as u32), Media::Size { w: w.max(0) as u32, h: h.max(0) as u32, fps }));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaSeekDone(
    _env: JNIEnv,
    _class: JClass,
    load_id: jint,
) {
    push_event(Event::Media(LoadId(load_id as u32), Media::SeekDone));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaEnded(
    _env: JNIEnv,
    _class: JClass,
    load_id: jint,
) {
    push_event(Event::Media(LoadId(load_id as u32), Media::Ended));
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_Native_onMediaFailed(
    mut env: JNIEnv,
    _class: JClass,
    load_id: jint,
    msg: JString,
) {
    let s: String = env.get_string(&msg).map(Into::into).unwrap_or_else(|_| "Playback error".into());
    push_event(Event::Media(LoadId(load_id as u32), Media::Failed(s)));
}
