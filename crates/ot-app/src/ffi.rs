//! The few SDL2 / GLES2 / libdl entry points the app needs (linked by soname via stubs on the TV).
#![allow(non_snake_case, dead_code)]

use std::ffi::{c_char, c_int, c_void, CStr, CString};

pub const SDL_INIT_VIDEO: u32 = 0x20;
pub const SDL_WINDOW_OPENGL: u32 = 0x2;
pub const SDL_WINDOW_FULLSCREEN: u32 = 0x1;
pub const SDL_QUIT: u32 = 0x100;
pub const SDL_KEYDOWN: u32 = 0x300;
pub const SDL_KEYUP: u32 = 0x301;
pub const SDL_TEXTINPUT: u32 = 0x303;
pub const SDL_MOUSEMOTION: u32 = 0x400;
pub const SDL_MOUSEBUTTONDOWN: u32 = 0x401;
pub const SDL_MOUSEWHEEL: u32 = 0x403;
pub const SDL_GL_CONTEXT_MAJOR_VERSION: c_int = 17;
pub const SDL_GL_CONTEXT_PROFILE_MASK: c_int = 21;
pub const SDL_GL_CONTEXT_PROFILE_ES: c_int = 4;
pub const SDL_GL_ALPHA_SIZE: c_int = 3;
pub const SDL_DISABLE: c_int = 0;
pub const SDL_ENABLE: c_int = 1;

pub const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
pub const GL_SCISSOR_TEST: u32 = 0x0C11;

#[repr(C)]
pub struct SdlRect {
    pub x: c_int,
    pub y: c_int,
    pub w: c_int,
    pub h: c_int,
}

/// SDL_Event is a 56-byte union; we read the type and the key fields by offset.
#[repr(C, align(8))]
pub struct SdlEvent(pub [u8; 56]);

impl SdlEvent {
    pub fn kind(&self) -> u32 {
        u32::from_ne_bytes(self.0[0..4].try_into().unwrap())
    }
    pub fn u32_at(&self, off: usize) -> u32 {
        u32::from_ne_bytes(self.0[off..off + 4].try_into().unwrap())
    }
    pub fn i32_at(&self, off: usize) -> i32 {
        self.u32_at(off) as i32
    }
    /// SDL_TextInputEvent's text (char[32] at 12).
    pub fn text(&self) -> String {
        let b = &self.0[12..44];
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..n]).into_owned()
    }
}

extern "C" {
    pub fn SDL_Init(flags: u32) -> c_int;
    pub fn SDL_Quit();
    pub fn SDL_GetError() -> *const c_char;
    pub fn SDL_SetHint(name: *const c_char, value: *const c_char) -> c_int;
    pub fn SDL_GL_SetAttribute(attr: c_int, value: c_int) -> c_int;
    pub fn SDL_CreateWindow(title: *const c_char, x: c_int, y: c_int, w: c_int, h: c_int, flags: u32) -> *mut c_void;
    pub fn SDL_GL_CreateContext(w: *mut c_void) -> *mut c_void;
    pub fn SDL_GL_SwapWindow(w: *mut c_void);
    pub fn SDL_GL_SetSwapInterval(i: c_int) -> c_int;
    pub fn SDL_PollEvent(e: *mut SdlEvent) -> c_int;
    pub fn SDL_GetWindowSize(w: *mut c_void, x: *mut c_int, y: *mut c_int);
    pub fn SDL_StartTextInput();
    pub fn SDL_StopTextInput();
    pub fn SDL_ShowCursor(toggle: c_int) -> c_int;

    pub fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    pub fn glClear(mask: u32);
    pub fn glViewport(x: c_int, y: c_int, w: c_int, h: c_int);
    pub fn glScissor(x: c_int, y: c_int, w: c_int, h: c_int);
    pub fn glEnable(cap: u32);
    pub fn glDisable(cap: u32);

    pub fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    pub fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub const RTLD_NOW: c_int = 2;

pub fn sdl_error() -> String {
    unsafe { CStr::from_ptr(SDL_GetError()).to_string_lossy().into_owned() }
}

pub fn cstr(s: &str) -> CString {
    CString::new(s).unwrap()
}

/// dlsym into a typed fn pointer (`None` when missing).
pub unsafe fn sym<T: Copy>(lib: *mut c_void, name: &str) -> Option<T> {
    let p = dlsym(lib, cstr(name).as_ptr());
    if p.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&p))
    }
}
