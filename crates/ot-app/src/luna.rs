//! luna-service2 over dlopen (stremio-origin's approach): our own handle on a glib main loop thread.
//! Replies (one-shot or subscription) arrive as (tag, payload) on a channel the main loop drains.

use crate::ffi::{cstr, dlopen, sym, RTLD_NOW};
use std::ffi::{c_char, c_void, CStr};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

type LsFilter = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool;
type FnRegister = unsafe extern "C" fn(*const c_char, *mut *mut c_void, *mut c_void) -> bool;
type FnAttach = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool;
type FnCall = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, LsFilter, *mut c_void, *mut u64, *mut c_void) -> bool;
type FnPayload = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type FnErrInit = unsafe extern "C" fn(*mut c_void) -> bool;
type FnLoopNew = unsafe extern "C" fn(*mut c_void, i32) -> *mut c_void;
type FnLoopRun = unsafe extern "C" fn(*mut c_void);

struct Syms {
    call: FnCall,
    payload: FnPayload,
    err_init: Option<FnErrInit>,
}

static SYMS: OnceLock<Syms> = OnceLock::new();
static TX: OnceLock<Mutex<Sender<(u64, String)>>> = OnceLock::new();

pub struct Luna {
    handle: usize,
    pub name: String,
}

extern "C" fn on_reply(_sh: *mut c_void, msg: *mut c_void, ctx: *mut c_void) -> bool {
    let (Some(s), Some(tx)) = (SYMS.get(), TX.get()) else { return true };
    let p = unsafe { (s.payload)(msg) };
    let text = if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
    let _ = tx.lock().unwrap().send((ctx as usize as u64, text));
    true
}

/// The helper library's contexts and their tags: its callback may be handed the context or our `ud`.
static HELPER_TAGS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

extern "C" fn on_helper_reply(sh: *mut c_void, msg: *mut c_void, ctx: *mut c_void) -> bool {
    let c = ctx as usize;
    let tag = HELPER_TAGS.lock().unwrap().iter().find(|(a, _)| *a == c).map(|(_, t)| *t).unwrap_or(c as u64);
    on_reply(sh, msg, tag as usize as *mut c_void)
}

fn err_buf() -> Box<[u8; 256]> {
    let mut b = Box::new([0u8; 256]);
    if let Some(init) = SYMS.get().and_then(|s| s.err_init) {
        unsafe { init(b.as_mut_ptr() as *mut c_void) };
    }
    b
}

fn err_text(b: &[u8; 256]) -> String {
    // LSError { int error_code; char *message; ... } on 32-bit ARM: message pointer at offset 4.
    let code = i32::from_ne_bytes(b[0..4].try_into().unwrap());
    let ptr = u32::from_ne_bytes(b[4..8].try_into().unwrap()) as usize as *const c_char;
    let msg = if ptr.is_null() || cfg!(not(target_pointer_width = "32")) { String::new() } else { unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned() };
    format!("{code} {msg}")
}

impl Luna {
    /// Registers under the first name the bus accepts and runs its loop. Returns the receiver for replies.
    pub fn open(app_id: &str) -> anyhow::Result<(Luna, Receiver<(u64, String)>)> {
        unsafe {
            let l = dlopen(cstr("libluna-service2.so.3").as_ptr(), RTLD_NOW);
            let g = dlopen(cstr("libglib-2.0.so.0").as_ptr(), RTLD_NOW);
            anyhow::ensure!(!l.is_null() && !g.is_null(), "libluna-service2 / libglib not found");
            let register: FnRegister = sym(l, "LSRegister").ok_or_else(|| anyhow::anyhow!("no LSRegister"))?;
            let attach: FnAttach = sym(l, "LSGmainAttach").ok_or_else(|| anyhow::anyhow!("no LSGmainAttach"))?;
            let call: FnCall = sym(l, "LSCall").ok_or_else(|| anyhow::anyhow!("no LSCall"))?;
            let payload: FnPayload = sym(l, "LSMessageGetPayload").ok_or_else(|| anyhow::anyhow!("no payload"))?;
            let err_init: Option<FnErrInit> = sym(l, "LSErrorInit");
            let loop_new: FnLoopNew = sym(g, "g_main_loop_new").ok_or_else(|| anyhow::anyhow!("no g_main_loop_new"))?;
            let loop_run: FnLoopRun = sym(g, "g_main_loop_run").ok_or_else(|| anyhow::anyhow!("no g_main_loop_run"))?;
            let _ = SYMS.set(Syms { call, payload, err_init });
            let (tx, rx) = channel();
            let _ = TX.set(Mutex::new(tx));

            let short = app_id.rsplit('.').next().unwrap_or(app_id);
            let names = [
                format!("com.webos.media.client.{app_id}"),
                format!("com.webos.media.client.{app_id}.{}", std::process::id()),
                app_id.to_string(),
                format!("{app_id}.{short}{}", std::process::id()),
            ];
            let mut handle: *mut c_void = std::ptr::null_mut();
            let mut used = String::new();
            let mut errs = Vec::new();
            for n in &names {
                let mut e = err_buf();
                if register(cstr(n).as_ptr(), &mut handle, e.as_mut_ptr() as *mut c_void) && !handle.is_null() {
                    used = n.clone();
                    break;
                }
                errs.push(format!("{n}: {}", err_text(&e)));
                handle = std::ptr::null_mut();
            }
            if handle.is_null() {
                // Anonymous (a rooted TV allows it).
                let mut e = err_buf();
                if register(std::ptr::null(), &mut handle, e.as_mut_ptr() as *mut c_void) && !handle.is_null() {
                    used = "(anonymous)".into();
                } else {
                    anyhow::bail!("LSRegister refused: {}", errs.join("; "));
                }
            }
            let lp = loop_new(std::ptr::null_mut(), 0);
            let mut e = err_buf();
            anyhow::ensure!(attach(handle, lp, e.as_mut_ptr() as *mut c_void), "LSGmainAttach: {}", err_text(&e));
            let lp_addr = lp as usize;
            std::thread::Builder::new().name("ot-luna".into()).spawn(move || loop_run(lp_addr as *mut c_void))?;
            Ok((Luna { handle: handle as usize, name: used }, rx))
        }
    }

    /// A call through the system helper library (libhelpers `HLunaServiceCall`, as SDL uses it), which sends on
    /// the handle registered under the app's own id; its replies come back tagged `tag`. Stremio Origin
    /// luna_webos.c `HCtx` is its context's layout; `multiple` asks for every reply of a subscription.
    pub fn helper_call(uri: &str, payload: &str, tag: u64, multiple: bool) -> anyhow::Result<()> {
        #[repr(C)]
        struct HCtx {
            cb: LsFilter,
            ud: *mut c_void,
            unknown: *mut c_void,
            multiple: i32,
            public: i32,
            tok: std::ffi::c_ulong,
        }
        type FnHCall = unsafe extern "C" fn(*const c_char, *const c_char, *mut HCtx) -> i32;
        unsafe {
            let h = dlopen(cstr("libhelpers.so.2").as_ptr(), RTLD_NOW);
            anyhow::ensure!(!h.is_null(), "no libhelpers");
            let call: FnHCall = sym(h, "HLunaServiceCall").ok_or_else(|| anyhow::anyhow!("no HLunaServiceCall"))?;
            // (kept for the subscription's life: the library holds on to it)
            let ctx = Box::leak(Box::new(HCtx { cb: on_helper_reply, ud: tag as usize as *mut c_void, unknown: std::ptr::null_mut(), multiple: multiple as i32, public: 0, tok: 0 }));
            HELPER_TAGS.lock().unwrap().push((ctx as *mut HCtx as usize, tag));
            let r = call(cstr(uri).as_ptr(), cstr(payload).as_ptr(), ctx);
            anyhow::ensure!(r == 0, "HLunaServiceCall {uri}: {r}");
        }
        Ok(())
    }

    /// Sends a call; every reply (several for a subscription) comes back tagged with `tag`.
    pub fn call(&self, uri: &str, payload: &str, tag: u64) -> anyhow::Result<()> {
        let s = SYMS.get().unwrap();
        let mut tok = 0u64;
        let mut e = err_buf();
        let ok = unsafe {
            (s.call)(self.handle as *mut c_void, cstr(uri).as_ptr(), cstr(payload).as_ptr(), on_reply, tag as usize as *mut c_void, &mut tok, e.as_mut_ptr() as *mut c_void)
        };
        anyhow::ensure!(ok, "LSCall {uri}: {}", err_text(&e));
        Ok(())
    }
}
