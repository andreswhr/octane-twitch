//! Android TV `Platform` implementation: forwards playback, video-rect, keyboard, and keep-awake
//! orders to `MainActivity` over JNI (where Kotlin dispatches them onto the main looper for ExoPlayer
//! and `SurfaceView.LayoutParams`), and drains queued input/media/lifecycle `Event`s on each GL frame.

use jni::objects::{GlobalRef, JValue};
use jni::JavaVM;
use ot_ui::platform::{Caps, Event, LoadId, Platform, Source};
use std::sync::{Arc, Mutex};

pub struct AndroidPlatform {
    vm: Arc<JavaVM>,
    activity: GlobalRef,
    events: Arc<Mutex<Vec<Event>>>,
    last_rect: (i32, i32, i32, i32),
}

impl AndroidPlatform {
    pub fn new(vm: Arc<JavaVM>, activity: GlobalRef, events: Arc<Mutex<Vec<Event>>>) -> Self {
        Self {
            vm,
            activity,
            events,
            last_rect: (-1, -1, -1, -1),
        }
    }

    fn call_void(&self, name: &str, sig: &str, args: &[JValue]) {
        let Ok(mut env) = self.vm.attach_current_thread() else { return };
        if env.call_method(&self.activity, name, sig, args).is_err() {
            let _ = env.exception_clear();
        }
    }

    pub fn notify_quit(&self) {
        self.call_void("onQuit", "()V", &[]);
    }
}

impl Platform for AndroidPlatform {
    fn caps(&self) -> Caps {
        Caps {
            movable_video: true,
            self_update: false,
            pointer: false,
        }
    }

    fn load(&mut self, id: LoadId, source: Source<'_>, muted: bool) -> anyhow::Result<()> {
        let (kind, url, start_ms): (i32, &str, i64) = match source {
            Source::Live { url } => (0, url, 0),
            Source::Hls { url, start_s } => (1, url, (start_s * 1000.0).max(0.0) as i64),
            Source::File { url, start_s } => (2, url, (start_s * 1000.0).max(0.0) as i64),
        };
        let mut env = self.vm.attach_current_thread()?;
        let jurl = env.new_string(url)?;
        if env
            .call_method(
                &self.activity,
                "onLoad",
                "(IILjava/lang/String;JZ)V",
                &[
                    JValue::Int(id.0 as i32),
                    JValue::Int(kind),
                    JValue::Object(&jurl),
                    JValue::Long(start_ms),
                    JValue::Bool(muted as u8),
                ],
            )
            .is_err()
        {
            let _ = env.exception_clear();
            anyhow::bail!("JNI onLoad failed");
        }
        Ok(())
    }

    fn unload(&mut self) {
        self.call_void("onUnload", "()V", &[]);
    }

    fn set_paused(&mut self, paused: bool) {
        self.call_void("onSetPaused", "(Z)V", &[JValue::Bool(paused as u8)]);
    }

    fn seek(&mut self, to_s: f64) {
        let ms = (to_s * 1000.0).max(0.0) as i64;
        self.call_void("onSeek", "(J)V", &[JValue::Long(ms)]);
    }

    fn place_video(&mut self, x: i32, y: i32, w: i32, h: i32) {
        if self.last_rect == (x, y, w, h) {
            return;
        }
        self.last_rect = (x, y, w, h);
        self.call_void(
            "onPlaceVideo",
            "(IIII)V",
            &[JValue::Int(x), JValue::Int(y), JValue::Int(w), JValue::Int(h)],
        );
    }

    fn keyboard(&mut self, open: bool) {
        self.call_void("onKeyboard", "(Z)V", &[JValue::Bool(open as u8)]);
    }

    fn keep_awake(&mut self, on: bool) {
        self.call_void("onKeepAwake", "(Z)V", &[JValue::Bool(on as u8)]);
    }

    fn poll(&mut self, out: &mut Vec<Event>) {
        let mut q = self.events.lock().unwrap_or_else(|e| e.into_inner());
        out.append(&mut *q);
    }
}
