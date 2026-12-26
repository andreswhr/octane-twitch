//! JNI bridge of the Android TV proof of concept: ot-core's ad-free proxy (127.0.0.1:8089) for a Kotlin
//! activity that plays it with ExoPlayer. Guest only: no account, nothing stored. The Kotlin side is
//! android/app/src/main/java/io/github/andreswhr/octane/twitch/poc/Native.kt, and drives it as ot-app's
//! player.rs does: switch, wait for a new generation, load the master playlist.

use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;
use ot_core::server::Proxy;
use ot_core::twitch::Twitch;
use std::sync::{Arc, Mutex};

const PORT: u16 = 8089;
const MAX_HEIGHT: u32 = 1080;

static PROXY: Mutex<Option<Proxy>> = Mutex::new(None);

/// The running proxy (cloned out: no lock is held while it works).
fn proxy() -> Option<Proxy> {
    PROXY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(target_os = "android")]
fn log(msg: &str) {
    use std::ffi::{c_char, c_int, CString};
    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    const INFO: c_int = 4;
    if let Ok(text) = CString::new(msg) {
        unsafe { __android_log_write(INFO, c"OctanePoc".as_ptr(), text.as_ptr()) };
    }
}

#[cfg(not(target_os = "android"))]
fn log(msg: &str) {
    eprintln!("{msg}");
}

fn java_string(env: &mut JNIEnv, s: Option<String>) -> jstring {
    s.and_then(|s| env.new_string(s).ok()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// Starts the proxy once per process. The port it serves on, or 0 when it could not start.
#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_poc_Native_start(_env: JNIEnv, _class: JClass) -> jint {
    let mut slot = PROXY.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        match Proxy::start(Twitch::new(Default::default(), None), PORT, MAX_HEIGHT, Arc::new(log)) {
            Ok(p) => *slot = Some(p),
            Err(e) => log(&format!("proxy: {e:#}")),
        }
    }
    slot.as_ref().map_or(0, |p| p.port.into())
}

/// Plays `login` from now on. The generation before the switch: the stream is ready once it moves on.
#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_poc_Native_switchTo(mut env: JNIEnv, _class: JClass, login: JString) -> jlong {
    match (proxy(), env.get_string(&login)) {
        (Some(p), Ok(login)) => p.switch(&String::from(login)) as jlong,
        _ => -1,
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_poc_Native_generation(_env: JNIEnv, _class: JClass) -> jlong {
    proxy().map_or(-1, |p| p.generation() as jlong)
}

/// Why the last switch found no stream, or null.
#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_poc_Native_error(mut env: JNIEnv, _class: JClass) -> jstring {
    let error = proxy().and_then(|p| p.error());
    java_string(&mut env, error)
}

/// Stops following the channel; the server stays up for the next switch.
#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_poc_Native_stop(_env: JNIEnv, _class: JClass) {
    if let Some(p) = proxy() {
        p.stop();
    }
}

/// The live channel with the most viewers (a guest query; blocks on the network), or null.
#[no_mangle]
pub extern "system" fn Java_io_github_andreswhr_octane_twitch_poc_Native_topChannel(mut env: JNIEnv, _class: JClass) -> jstring {
    let login = match Twitch::new(Default::default(), None).top_streams(1) {
        Ok(list) => list.into_iter().next().map(|s| s.login),
        Err(e) => {
            log(&format!("top channel: {e:#}"));
            None
        }
    };
    java_string(&mut env, login)
}
