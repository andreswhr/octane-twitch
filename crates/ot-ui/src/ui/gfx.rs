//! The renderer, ported from Stremio Origin (`src/ui/gfx.c`, GPL-3.0): every screen draws itself
//! each frame in a 1920x1080 layout space. Quads go into one vertex stream and are flushed when
//! the shader, texture or clip changes.
//!
//! Includes Stremio Origin's full GLES2 visual shaders:
//! - `Shape` (SDF rounded rectangles, rings, soft shadows, rounded gradients)
//! - `Image` (SDF rounded images with cover-crop)
//! - `Alpha` (tinted text, radial orbs, vignette)
//! - `Blur` (9-tap separable Gaussian blur into FBO targets)
//! - `Glare` (angled glass sheen, rim specular, drifting top-left glint)
//! - `Liquid` (refractive Liquid Glass with lens edge pull, RGB chromatic fringe & moving light spot)
#![allow(non_snake_case, dead_code)]

use super::palette::{cos_f32, sin_f32, sqrt_f32};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void, CString};

pub type GLuint = c_uint;
type GLint = c_int;
type GLenum = c_uint;

const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
const GL_VERTEX_SHADER: GLenum = 0x8B31;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_ARRAY_BUFFER: GLenum = 0x8892;
const GL_STREAM_DRAW: GLenum = 0x88E0;
const GL_FLOAT: GLenum = 0x1406;
const GL_UNSIGNED_BYTE: GLenum = 0x1401;
const GL_TRIANGLES: GLenum = 0x0004;
const GL_BLEND: GLenum = 0x0BE2;
const GL_SRC_ALPHA: GLenum = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: GLenum = 0x0303;
const GL_ONE: GLenum = 1;
const GL_TEXTURE_2D: GLenum = 0x0DE1;
const GL_TEXTURE0: GLenum = 0x84C0;
const GL_RGBA: GLenum = 0x1908;
const GL_ALPHA: GLenum = 0x1906;
const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
const GL_LINEAR: GLint = 0x2601;
const GL_CLAMP_TO_EDGE: GLint = 0x812F;
const GL_UNPACK_ALIGNMENT: GLenum = 0x0CF5;
const GL_COLOR_BUFFER_BIT: c_uint = 0x4000;
const GL_SCISSOR_TEST: GLenum = 0x0C11;
const GL_FRAMEBUFFER: GLenum = 0x8D40;
const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;

extern "C" {
    fn glCreateShader(t: GLenum) -> GLuint;
    fn glShaderSource(s: GLuint, n: c_int, src: *const *const c_char, len: *const GLint);
    fn glCompileShader(s: GLuint);
    fn glDeleteShader(s: GLuint);
    fn glGetShaderiv(s: GLuint, p: GLenum, out: *mut GLint);
    fn glGetShaderInfoLog(s: GLuint, n: c_int, len: *mut c_int, log: *mut c_char);
    fn glCreateProgram() -> GLuint;
    fn glDeleteProgram(p: GLuint);
    fn glAttachShader(p: GLuint, s: GLuint);
    fn glLinkProgram(p: GLuint);
    fn glGetProgramiv(p: GLuint, q: GLenum, out: *mut GLint);
    fn glGetAttribLocation(p: GLuint, n: *const c_char) -> GLint;
    fn glGetUniformLocation(p: GLuint, n: *const c_char) -> GLint;
    fn glUseProgram(p: GLuint);
    fn glUniform1f(l: GLint, v: f32);
    fn glUniform2f(l: GLint, a: f32, b: f32);
    fn glUniform1i(l: GLint, v: GLint);
    fn glGenBuffers(n: c_int, b: *mut GLuint);
    fn glDeleteBuffers(n: c_int, b: *const GLuint);
    fn glBindBuffer(t: GLenum, b: GLuint);
    fn glBufferData(t: GLenum, size: isize, data: *const c_void, usage: GLenum);
    fn glEnableVertexAttribArray(i: GLuint);
    fn glVertexAttribPointer(i: GLuint, size: GLint, t: GLenum, norm: u8, stride: c_int, off: *const c_void);
    fn glDrawArrays(mode: GLenum, first: GLint, count: c_int);
    fn glEnable(c: GLenum);
    fn glDisable(c: GLenum);
    fn glBlendFuncSeparate(a: GLenum, b: GLenum, c: GLenum, d: GLenum);
    fn glGenTextures(n: c_int, t: *mut GLuint);
    fn glBindTexture(t: GLenum, x: GLuint);
    fn glTexImage2D(t: GLenum, l: GLint, ifmt: GLint, w: c_int, h: c_int, b: GLint, fmt: GLenum, ty: GLenum, px: *const c_void);
    fn glTexParameteri(t: GLenum, p: GLenum, v: GLint);
    fn glDeleteTextures(n: c_int, t: *const GLuint);
    fn glActiveTexture(t: GLenum);
    fn glPixelStorei(p: GLenum, v: GLint);
    fn glViewport(x: c_int, y: c_int, w: c_int, h: c_int);
    fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    fn glClear(m: c_uint);
    fn glScissor(x: c_int, y: c_int, w: c_int, h: c_int);
    fn glGenFramebuffers(n: c_int, f: *mut GLuint);
    fn glBindFramebuffer(t: GLenum, f: GLuint);
    fn glFramebufferTexture2D(t: GLenum, a: GLenum, tt: GLenum, tex: GLuint, lvl: GLint);
    fn glCheckFramebufferStatus(t: GLenum) -> GLenum;
    fn glDeleteFramebuffers(n: c_int, f: *const GLuint);
}

pub const W: f32 = 1920.0;
pub const H: f32 = 1080.0;

/// 0xAARRGGBB, as Stremio Origin.
pub type Color = u32;
pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}
pub fn alpha(c: Color, k: f32) -> Color {
    let a = (((c >> 24) & 255) as f32 * k).clamp(0.0, 255.0);
    (c & 0x00ff_ffff) | ((a + 0.5) as u32) << 24
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vtx {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    color: [u8; 4], // r g b a (normalized in the shader)
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    radius: f32,
    soft: f32,
    ring: f32,
    pad: f32,
}

const VS: &str = "attribute vec2 aPos; attribute vec2 aUv; attribute vec4 aCol; attribute vec4 aRect; attribute vec4 aPar;\n\
uniform mediump float uScale; uniform vec2 uView;\n\
varying vec2 vUv; varying vec4 vCol; varying vec4 vRect; varying vec4 vPar; varying vec2 vPos;\n\
void main(){ vUv=aUv; vCol=aCol; vRect=aRect; vPar=aPar; vPos=aPos;\n\
  vec2 p = aPos * uScale; gl_Position = vec4(p.x / uView.x * 2.0 - 1.0, 1.0 - p.y / uView.y * 2.0, 0.0, 1.0); }\n";
const FS_COMMON: &str = "varying vec2 vUv; varying vec4 vCol; varying vec4 vRect; varying vec4 vPar; varying vec2 vPos;\n\
uniform float uScale;\n\
float sdf(){ vec2 q = abs(vPos - vRect.xy) - (vRect.zw - vec2(vPar.x)); return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - vPar.x; }\n\
float cover(float d, float soft){ return 1.0 - smoothstep(-soft, soft, d); }\n";
const FS_SHAPE: &str = "void main(){ float d = sdf(); float s = max(vPar.y, 0.5 / uScale); float a;\n\
  if (vPar.z > 0.0) { float dd = abs(d + vPar.z * 0.5) - vPar.z * 0.5; a = cover(dd, s); }\n\
  else a = cover(d, s);\n\
  gl_FragColor = vec4(vCol.rgb, vCol.a * a); }\n";
const FS_IMAGE: &str = "uniform sampler2D uTex;\n\
void main(){ float d = sdf(); float s = max(vPar.y, 0.5 / uScale); float a = cover(d, s);\n\
  vec4 t = texture2D(uTex, vUv); gl_FragColor = vec4(t.rgb * vCol.rgb, t.a * vCol.a * a); }\n";
const FS_ALPHA: &str = "uniform sampler2D uTex;\n\
void main(){ float t = texture2D(uTex, vUv).a; gl_FragColor = vec4(vCol.rgb, vCol.a * t); }\n";
const FS_BLUR: &str = "uniform sampler2D uTex;\n\
void main(){ vec2 d = vPar.xy; vec4 c = texture2D(uTex, vUv) * 0.2270270270;\n\
  c += (texture2D(uTex, vUv + d * 1.3846153846) + texture2D(uTex, vUv - d * 1.3846153846)) * 0.3162162162;\n\
  c += (texture2D(uTex, vUv + d * 3.2307692308) + texture2D(uTex, vUv - d * 3.2307692308)) * 0.0702702703;\n\
  gl_FragColor = c * vCol; }\n";
// Stremio Origin's glass glare shader (`gfx.c` `FS_GLARE`).
const FS_GLARE: &str = "void main(){ float d = sdf(); float a = cover(d, max(vPar.y, 0.5 / uScale));\n\
  vec2 rel = (vPos - (vRect.xy - vRect.zw)) / (2.0 * vRect.zw); float t = (rel.x + 0.45 * (1.0 - rel.y)) / 1.45, p = vPar.z;\n\
  float wide = 1.0 - smoothstep(0.0, 0.26, abs(t - p)); wide *= wide;\n\
  float thin = 1.0 - smoothstep(0.0, 0.035, abs(t - (p - 0.17)));\n\
  float top = mix(1.0, 0.35, rel.y), rim = (1.0 - smoothstep(0.0, 3.0 * uScale, -d)) * mix(1.0, 0.35, rel.y);\n\
  vec2 cg = (rel - vec2(0.12 + 0.05 * p + vPar.w, 0.09)) * vec2(1.0, vRect.w / vRect.z); cg = vec2(cg.x + cg.y * 0.45, cg.y - cg.x * 0.45);\n\
  float glint = exp(-dot(cg * vec2(9.0, 22.0), cg * vec2(9.0, 22.0))) * (0.35 + 0.65 * (1.0 - smoothstep(0.0, 0.3, abs(p - 0.12))));\n\
  float b = clamp((0.6 * wide + thin) * top + 1.1 * rim + 0.9 * glint, 0.0, 1.0);\n\
  gl_FragColor = vec4(vCol.rgb, vCol.a * a * b); }\n";
// Stremio Origin's Liquid Glass refraction shader (`gfx.c` `FS_LIQUID`).
const FS_LIQUID: &str = "uniform sampler2D uTex;\n\
void main(){ float d = sdf(); float a = cover(d, 0.6 / uScale);\n\
  vec2 rel = vPos - vRect.xy; float band = min(vRect.z, vRect.w);\n\
  float e = clamp(1.0 + d / (band * 0.95), 0.0, 1.0); e = e * e * (3.0 - 2.0 * e); e *= e;\n\
  vec2 n = rel / max(vRect.zw, vec2(1.0)); n *= inversesqrt(dot(n, n) + 0.0001);\n\
  vec2 off = n * (vPar.z * e) * vec2(vPar.w, vPar.y);\n\
  vec2 sp = (vRect.xy - vRect.zw) + vCol.rg * 2.0 * vRect.zw; vec2 ds = vPos - sp; float sr = max(vRect.w, 1.0) * 1.5;\n\
  vec2 ds_n = ds / sr; float q = clamp(1.0 - dot(ds_n, ds_n) * 0.25, 0.0, 1.0); q *= q; float lens = vCol.b * q * q; off += ds * lens * 0.75 * vec2(vPar.w, vPar.y);\n\
  vec3 c = vec3(texture2D(uTex, vUv - off * 1.4).r, texture2D(uTex, vUv - off).g, texture2D(uTex, vUv - off * 0.6).b);\n\
  float l = dot(c, vec3(0.299, 0.587, 0.114)); c = clamp(mix(vec3(l), c, 1.6 + 0.5 * lens) * (1.08 + 0.15 * lens) + 0.025 + 0.02 * lens, 0.0, 1.0);\n\
  c = mix(c, c * vec3(1.03, 0.94, 1.1) + vec3(0.012, 0.0, 0.03), e * 0.45);\n\
  gl_FragColor = vec4(c, vCol.a * a); }\n";
// What the shape and image shaders come to away from the outline, for a fraction of the cost.
const FS_PLAIN: &str = "void main(){ gl_FragColor = vCol; }\n";
const FS_PLAIN_IMAGE: &str = "uniform sampler2D uTex;\n\
void main(){ gl_FragColor = texture2D(uTex, vUv) * vCol; }\n";
const PRECISION: &str = "#ifdef GL_ES\nprecision mediump float;\n#endif\n";

#[derive(Clone, Copy, PartialEq)]
enum P {
    Shape = 0,
    Image = 1,
    Alpha = 2,
    Blur = 3,
    Glare = 4,
    Liquid = 5,
    Plain = 6,
    PlainImage = 7,
}

impl P {
    fn needs_tex(self) -> bool {
        !matches!(self, P::Shape | P::Glare | P::Plain)
    }
}

/// A box on screen: left, top, right, bottom.
type Edges = [f32; 4];

/// Shapes with less inside than this (square units) aren't worth an extra draw.
const MIN_INSIDE: f32 = 6000.0;

/// How far inside a rounded box (corners `r`) every point is at least `edge` away from its outline.
fn inset(r: f32, edge: f32) -> f32 {
    if r > edge {
        r - (r - edge) * std::f32::consts::FRAC_1_SQRT_2
    } else {
        edge
    }
}

/// `a` without `hole`: the strips above, below, left and right of it.
fn around(a: Edges, hole: Edges) -> [Edges; 4] {
    let h = [hole[0].clamp(a[0], a[2]), hole[1].clamp(a[1], a[3]), hole[2].clamp(a[0], a[2]), hole[3].clamp(a[1], a[3])];
    [[a[0], a[1], a[2], h[1]], [a[0], h[3], a[2], a[3]], [a[0], h[1], h[0], h[3]], [h[2], h[1], a[2], h[3]]]
}

#[derive(Default, Clone, Copy)]
struct Prog {
    prog: GLuint,
    a_pos: GLint,
    a_uv: GLint,
    a_col: GLint,
    a_rect: GLint,
    a_par: GLint,
    u_scale: GLint,
    u_view: GLint,
    u_tex: GLint,
}

/// Offscreen GLES2 render target (FBO + RGBA texture) for cached backdrop blur / glass.
pub struct Target {
    pub fbo: GLuint,
    pub tex: GLuint,
    pub w: i32,
    pub h: i32,
}

impl Target {
    pub fn create(w: i32, h: i32) -> Option<Target> {
        unsafe {
            let mut tex = 0;
            glGenTextures(1, &mut tex);
            glBindTexture(GL_TEXTURE_2D, tex);
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA as GLint, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, std::ptr::null());
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            let mut fbo = 0;
            glGenFramebuffers(1, &mut fbo);
            glBindFramebuffer(GL_FRAMEBUFFER, fbo);
            glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            let ok = glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
            if !ok {
                glDeleteFramebuffers(1, &fbo);
                glDeleteTextures(1, &tex);
                return None;
            }
            Some(Target { fbo, tex, w, h })
        }
    }

    pub fn discard_without_delete(mut self) {
        self.fbo = 0;
        self.tex = 0;
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        unsafe {
            if self.fbo != 0 {
                glDeleteFramebuffers(1, &self.fbo);
            }
            if self.tex != 0 {
                glDeleteTextures(1, &self.tex);
            }
        }
    }
}

struct SavedState {
    surf_w: i32,
    surf_h: i32,
    scale: f32,
    clips: Vec<[f32; 4]>,
    opacity: Vec<f32>,
}

pub struct Gfx {
    progs: [Prog; 8],
    vbo: GLuint,
    vtx: Vec<Vtx>,
    cur: Option<P>,
    cur_tex: GLuint,
    bound_prog: GLuint,
    surf_w: i32,
    surf_h: i32,
    scale: f32,
    clips: Vec<[f32; 4]>,
    opacity: Vec<f32>,
    saved: Option<SavedState>,
    radial: Option<Texture>,
    vignette_home: Option<Texture>,
    vignette_detail: Option<Texture>,
    /// Corners of soft shadows by corner radius, blur and size (`shadow_corner`).
    shadows: HashMap<[u32; 3], Texture>,
    pub draw_calls: u32,
}

fn lerp(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// One corner of a box's soft shadow, from `blur` outside the box to `k` inside, a texel every two units or less. Further in,
/// the shadow only changes across the nearest edge, so stretching the innermost texels draws the rest.
fn shadow_corner([r, blur, k]: [u32; 3]) -> Texture {
    let n = ((blur + k) / 2 + 2) as usize;
    let (r, blur, k) = (r as f32, blur as f32, k as f32);
    let mut px = vec![0u8; n * n];
    // How far a texel is from the rounded corner's centre: the first is `blur` outside the box, the last `k` inside.
    let q = |i: usize| r + blur - i as f32 / (n - 1) as f32 * (blur + k);
    for (i, a) in px.iter_mut().enumerate() {
        let (qx, qy) = (q(i % n), q(i / n));
        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
        let d = sqrt_f32(ox * ox + oy * oy) + qx.max(qy).min(0.0) - r;
        let t = ((d + blur) / (2.0 * blur)).clamp(0.0, 1.0);
        *a = ((1.0 - t * t * (3.0 - 2.0 * t)) * 255.0 + 0.5) as u8;
    }
    Texture::upload(&px, n as i32, n as i32, true, 1.0)
}

fn cs(s: &str) -> CString {
    CString::new(s).unwrap()
}

unsafe fn shader(ty: GLenum, parts: &[&str]) -> GLuint {
    let s = glCreateShader(ty);
    let cstrs: Vec<CString> = parts.iter().map(|p| cs(p)).collect();
    let ptrs: Vec<*const c_char> = cstrs.iter().map(|c| c.as_ptr()).collect();
    glShaderSource(s, ptrs.len() as c_int, ptrs.as_ptr(), std::ptr::null());
    glCompileShader(s);
    let mut ok = 0;
    glGetShaderiv(s, GL_COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut log = [0 as c_char; 1024];
        glGetShaderInfoLog(s, 1024, std::ptr::null_mut(), log.as_mut_ptr());
        crate::log(&format!("gfx: shader: {}", std::ffi::CStr::from_ptr(log.as_ptr()).to_string_lossy()));
    }
    s
}

unsafe fn program(fs: &str) -> anyhow::Result<Prog> {
    // Full precision (the default here): with 16 bits, positions past 1024 round to whole pixels.
    let v = shader(GL_VERTEX_SHADER, &[VS]);
    let f = shader(GL_FRAGMENT_SHADER, &[PRECISION, FS_COMMON, fs]);
    let p = glCreateProgram();
    glAttachShader(p, v);
    glAttachShader(p, f);
    glLinkProgram(p);
    glDeleteShader(v);
    glDeleteShader(f);
    let mut ok = 0;
    glGetProgramiv(p, GL_LINK_STATUS, &mut ok);
    if ok == 0 {
        glDeleteProgram(p);
        anyhow::bail!("gfx: link failed");
    }
    let a = |n: &str| glGetAttribLocation(p, cs(n).as_ptr());
    let u = |n: &str| glGetUniformLocation(p, cs(n).as_ptr());
    Ok(Prog { prog: p, a_pos: a("aPos"), a_uv: a("aUv"), a_col: a("aCol"), a_rect: a("aRect"), a_par: a("aPar"), u_scale: u("uScale"), u_view: u("uView"), u_tex: u("uTex") })
}

fn lin_at(st: &[(f32, f32)], t: f32) -> f32 {
    if t <= st[0].0 {
        return st[0].1;
    }
    for w in st.windows(2) {
        if t <= w[1].0 {
            let d = w[1].0 - w[0].0;
            return if d > 0.0 { w[0].1 + (w[1].1 - w[0].1) * (t - w[0].0) / d } else { w[1].1 };
        }
    }
    st[st.len() - 1].1
}

/// Precomputes Stremio Origin's 640x360 smooth hero vignette alpha map (`app.c` `vig_tex`).
fn build_vignette(detail: bool) -> Texture {
    const VW: usize = 640;
    const VH: usize = 360;
    const MV: &[(f32, f32)] = &[
        (0.0, 0.28),
        (0.10, 0.0),
        (0.30, 0.0),
        (0.45, 0.16),
        (0.57, 0.48),
        (0.67, 0.76),
        (0.76, 0.93),
        (0.84, 1.0),
        (1.0, 1.0),
    ];
    const MH: &[(f32, f32)] = &[(0.0, 0.86), (0.30, 0.54), (0.60, 0.12), (1.0, 0.0)];
    const DV: &[(f32, f32)] = &[(0.0, 0.22), (0.12, 0.0), (0.48, 0.0), (0.68, 0.36), (0.85, 0.74), (1.0, 0.94)];
    const DH: &[(f32, f32)] = &[(0.0, 0.80), (0.34, 0.44), (0.62, 0.08), (1.0, 0.0)];

    let mut px = vec![0u8; VW * VH];
    for y in 0..VH {
        let v = (y as f32 + 0.5) / VH as f32;
        for x in 0..VW {
            let u = (x as f32 + 0.5) / VW as f32;
            let (a1, a2, a3) = if detail {
                (lin_at(DV, v), lin_at(DH, u), 0.0)
            } else {
                let ex = (u - 0.62) / 0.85;
                let ey = (v - 0.22) / 0.70;
                let d = sqrt_f32(ex * ex + ey * ey);
                let oval = if d <= 0.55 { 0.0 } else if d >= 1.0 { 0.38 } else { 0.38 * (d - 0.55) / 0.45 };
                (lin_at(MV, v), lin_at(MH, u), oval)
            };
            let a = 1.0 - (1.0 - a1) * (1.0 - a2) * (1.0 - a3);
            px[y * VW + x] = (a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    Texture::upload(&px, VW as i32, VH as i32, true, 1.0)
}

impl Gfx {
    pub fn new(surf_w: i32, surf_h: i32) -> anyhow::Result<Gfx> {
        unsafe {
            let progs = [
                program(FS_SHAPE)?,
                program(FS_IMAGE)?,
                program(FS_ALPHA)?,
                program(FS_BLUR)?,
                program(FS_GLARE)?,
                program(FS_LIQUID)?,
                program(FS_PLAIN)?,
                program(FS_PLAIN_IMAGE)?,
            ];
            let mut vbo = 0;
            glGenBuffers(1, &mut vbo);
            glBindBuffer(GL_ARRAY_BUFFER, vbo);
            glActiveTexture(GL_TEXTURE0);
            glEnable(GL_BLEND);
            glBlendFuncSeparate(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
            glViewport(0, 0, surf_w, surf_h);
            Ok(Gfx {
                progs,
                vbo,
                vtx: Vec::with_capacity(24576),
                cur: None,
                cur_tex: 0,
                bound_prog: 0,
                surf_w,
                surf_h,
                scale: surf_w as f32 / W,
                clips: Vec::new(),
                opacity: vec![1.0],
                saved: None,
                radial: None,
                vignette_home: None,
                vignette_detail: None,
                shadows: HashMap::new(),
                draw_calls: 0,
            })
        }
    }

    pub fn radial_tex_id(&mut self) -> GLuint {
        if self.radial.is_none() {
            const N: usize = 128;
            let mut px = vec![0u8; N * N];
            for y in 0..N {
                let dy = (y as f32 + 0.5) / N as f32 * 2.0 - 1.0;
                for x in 0..N {
                    let dx = (x as f32 + 0.5) / N as f32 * 2.0 - 1.0;
                    let d = sqrt_f32(dx * dx + dy * dy);
                    let a = if d >= 1.0 { 0.0 } else { let t = 1.0 - d; t * t * (3.0 - 2.0 * t) };
                    px[y * N + x] = (a * 255.0 + 0.5) as u8;
                }
            }
            self.radial = Some(Texture::upload(&px, N as i32, N as i32, true, 1.0));
        }
        self.radial.as_ref().unwrap().id
    }

    pub fn draw_vignette(&mut self, detail: bool, color: Color) {
        let id = if detail {
            if self.vignette_detail.is_none() {
                self.vignette_detail = Some(build_vignette(true));
            }
            self.vignette_detail.as_ref().unwrap().id
        } else {
            if self.vignette_home.is_none() {
                self.vignette_home = Some(build_vignette(false));
            }
            self.vignette_home.as_ref().unwrap().id
        };
        self.alpha_tex_rect_id(id, 0.0, 0.0, W, H, color);
    }

    /// Clears (alpha 0 lets the video plane show through).
    pub fn begin(&mut self, clear: Color) {
        self.draw_calls = 0;
        self.bound_prog = 0;
        if self.shadows.len() > 32 {
            self.shadows.clear(); // sizes left behind by animations
        }
        unsafe {
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
            glBindBuffer(GL_ARRAY_BUFFER, self.vbo);
            glActiveTexture(GL_TEXTURE0);
            glDisable(GL_SCISSOR_TEST);
            let c = |s: u32| ((clear >> s) & 255) as f32 / 255.0;
            glClearColor(c(16), c(8), c(0), c(24));
            glClear(GL_COLOR_BUFFER_BIT);
        }
    }

    pub fn end(&mut self) {
        self.flush();
    }

    pub fn target_begin(&mut self, t: &Target, clear: Color) {
        self.flush();
        self.saved = Some(SavedState {
            surf_w: self.surf_w,
            surf_h: self.surf_h,
            scale: self.scale,
            clips: std::mem::take(&mut self.clips),
            opacity: std::mem::replace(&mut self.opacity, vec![1.0]),
        });
        self.surf_w = t.w;
        self.surf_h = t.h;
        self.scale = t.w as f32 / W;
        self.cur = None;
        self.cur_tex = 0;
        self.bound_prog = 0;
        unsafe {
            glBindFramebuffer(GL_FRAMEBUFFER, t.fbo);
            glViewport(0, 0, t.w, t.h);
            glDisable(GL_SCISSOR_TEST);
            let c = |s: u32| ((clear >> s) & 255) as f32 / 255.0;
            glClearColor(c(16), c(8), c(0), c(24));
            glClear(GL_COLOR_BUFFER_BIT);
        }
    }

    pub fn target_end(&mut self) {
        self.flush();
        if let Some(s) = self.saved.take() {
            self.surf_w = s.surf_w;
            self.surf_h = s.surf_h;
            self.scale = s.scale;
            self.clips = s.clips;
            self.opacity = s.opacity;
            self.cur = None;
            self.cur_tex = 0;
            self.bound_prog = 0;
            unsafe {
                glBindFramebuffer(GL_FRAMEBUFFER, 0);
                glViewport(0, 0, self.surf_w, self.surf_h);
            }
            self.apply_clip();
        }
    }

    /// One axis of a 9-tap Gaussian blur from `src_tex` into `dst` (`gfx.c` `gfx_blur_pass`).
    pub fn blur_pass(&mut self, dst: &Target, src_tex: GLuint, w: i32, h: i32, vertical: bool, spread: f32) {
        self.target_begin(dst, 0);
        let (dx, dy) = if vertical { (0.0, spread / h as f32) } else { (spread / w as f32, 0.0) };
        let lh = dst.h as f32 * W / dst.w as f32;
        self.want(P::Blur, src_tex);
        let col = [255, 255, 255, 255];
        let mk = |x: f32, y: f32, u: f32, v: f32| Vtx {
            x,
            y,
            u,
            v,
            color: col,
            cx: 0.0,
            cy: 0.0,
            hw: 0.0,
            hh: 0.0,
            radius: dx,
            soft: dy,
            ring: 0.0,
            pad: 0.0,
        };
        let (a, b, d, e) = (mk(0.0, 0.0, 0.0, 1.0), mk(W, 0.0, 1.0, 1.0), mk(0.0, lh, 0.0, 0.0), mk(W, lh, 1.0, 0.0));
        self.vtx.extend_from_slice(&[a, b, d, b, e, d]);
        self.target_end();
    }

    fn flush(&mut self) {
        let Some(p) = self.cur else { return };
        if self.vtx.is_empty() {
            return;
        }
        let pr = self.progs[p as usize];
        let n = self.vtx.len();
        let stride = std::mem::size_of::<Vtx>();
        unsafe {
            if self.bound_prog != pr.prog {
                glUseProgram(pr.prog);
                glUniform1f(pr.u_scale, self.scale);
                glUniform2f(pr.u_view, self.surf_w as f32, self.surf_h as f32);
                if p.needs_tex() {
                    glUniform1i(pr.u_tex, 0);
                }
                glBindBuffer(GL_ARRAY_BUFFER, self.vbo);
                let attr = |loc: GLint, cnt: GLint, ty: GLenum, norm: bool, off: usize| {
                    if loc >= 0 {
                        glEnableVertexAttribArray(loc as GLuint);
                        glVertexAttribPointer(loc as GLuint, cnt, ty, norm as u8, stride as c_int, off as *const c_void);
                    }
                };
                attr(pr.a_pos, 2, GL_FLOAT, false, 0);
                attr(pr.a_uv, 2, GL_FLOAT, false, 8);
                attr(pr.a_col, 4, GL_UNSIGNED_BYTE, true, 16);
                attr(pr.a_rect, 4, GL_FLOAT, false, 20);
                attr(pr.a_par, 4, GL_FLOAT, false, 36);
                self.bound_prog = pr.prog;
            }
            if p.needs_tex() {
                glBindTexture(GL_TEXTURE_2D, self.cur_tex);
            }
            glBufferData(GL_ARRAY_BUFFER, (n * stride) as isize, self.vtx.as_ptr() as *const c_void, GL_STREAM_DRAW);
            glDrawArrays(GL_TRIANGLES, 0, n as c_int);
        }
        self.draw_calls += 1;
        self.vtx.clear();
    }

    fn want(&mut self, p: P, tex: GLuint) {
        if self.cur != Some(p) || (p.needs_tex() && self.cur_tex != tex) || self.vtx.len() > 24000 {
            self.flush();
            self.cur = Some(p);
            self.cur_tex = tex;
        }
    }

    fn pack_col(&self, c: Color) -> [u8; 4] {
        let op = *self.opacity.last().unwrap_or(&1.0);
        let c = alpha(c, op);
        [((c >> 16) & 255) as u8, ((c >> 8) & 255) as u8, (c & 255) as u8, (c >> 24) as u8]
    }

    /// The rounded-corner shaders cost about three times a plain one and only matter near the outline: what lies further
    /// in is drawn plain, or not at all in a ring.
    #[allow(clippy::too_many_arguments)]
    fn quad_cols(
        &mut self,
        p: P,
        tex: GLuint,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        c00: [u8; 4],
        c10: [u8; 4],
        c11: [u8; 4],
        c01: [u8; 4],
        radius: f32,
        soft: f32,
        ring: f32,
        pad: f32,
        uv: [f32; 4],
        grow: f32,
    ) {
        let cols = [c00, c10, c11, c01];
        if w <= 0.0 || h <= 0.0 || cols.iter().all(|c| c[3] == 0) {
            return;
        }
        let (cx, cy, hw, hh) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
        let radius = radius.min(hw).min(hh);
        let whole = [x - grow, y - grow, x + w + grow, y + h + grow];
        let flat = cols.iter().all(|c| *c == cols[0]);
        let mk = |xx: f32, yy: f32| {
            let (fx, fy) = ((xx - x) / w, (yy - y) / h);
            let color = if flat {
                cols[0]
            } else {
                let (kx, ky) = (((xx - whole[0]) / (whole[2] - whole[0])).clamp(0.0, 1.0), ((yy - whole[1]) / (whole[3] - whole[1])).clamp(0.0, 1.0));
                std::array::from_fn(|i| {
                    let at = |n: usize| cols[n][i] as f32;
                    (lerp(lerp(at(0), at(1), kx), lerp(at(3), at(2), kx), ky) + 0.5) as u8
                })
            };
            Vtx { x: xx, y: yy, u: uv[0] + fx * (uv[2] - uv[0]), v: uv[1] + fy * (uv[3] - uv[1]), color, cx, cy, hw, hh, radius, soft, ring, pad }
        };
        let put = |g: &mut Gfx, p: P, e: Edges| {
            if e[2] > e[0] && e[3] > e[1] {
                g.want(p, tex);
                let (a, b, c, d) = (mk(e[0], e[1]), mk(e[2], e[1]), mk(e[2], e[3]), mk(e[0], e[3]));
                g.vtx.extend_from_slice(&[a, b, c, a, c, d]);
            }
        };
        let plain = match p {
            P::Shape => P::Plain,
            P::Image => P::PlainImage,
            _ => return put(self, p, whole),
        };
        if radius <= 0.0 && soft <= 0.0 && ring <= 0.0 {
            return put(self, plain, whole);
        }
        let m = inset(radius, ring + soft.max(0.5 / self.scale));
        let inside = [x + m, y + m, x + w - m, y + h - m];
        if w <= 2.0 * m || h <= 2.0 * m || (w - 2.0 * m) * (h - 2.0 * m) < MIN_INSIDE {
            return put(self, p, whole);
        }
        // They don't overlap: start with the one that can join the draw before it.
        let plain_first = ring <= 0.0 && self.cur == Some(plain) && (!plain.needs_tex() || self.cur_tex == tex);
        if plain_first {
            put(self, plain, inside);
        }
        around(whole, inside).into_iter().for_each(|e| put(self, p, e));
        if ring <= 0.0 && !plain_first {
            put(self, plain, inside);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn quad(&mut self, p: P, tex: GLuint, x: f32, y: f32, w: f32, h: f32, c: Color, radius: f32, soft: f32, ring: f32, uv: [f32; 4], grow: f32) {
        let col = self.pack_col(c);
        self.quad_cols(p, tex, x, y, w, h, col, col, col, col, radius, soft, ring, 0.0, uv, grow);
    }

    pub fn grad_h(&mut self, x: f32, y: f32, w: f32, h: f32, left: Color, right: Color) {
        self.rrect_h(x, y, w, h, 0.0, left, right);
    }

    pub fn grad_v(&mut self, x: f32, y: f32, w: f32, h: f32, top: Color, bottom: Color) {
        self.rrect_v(x, y, w, h, 0.0, top, bottom);
    }

    /// Rounded rectangle with vertical gradient (`gfx_rrect_v`).
    pub fn rrect_v(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, top: Color, bottom: Color) {
        let (ct, cb) = (self.pack_col(top), self.pack_col(bottom));
        let grow = if r > 0.0 { 1.0 } else { 0.0 };
        self.quad_cols(P::Shape, 0, x, y, w, h, ct, ct, cb, cb, r, 0.0, 0.0, 0.0, [0.0; 4], grow);
    }

    /// Rounded rectangle with horizontal gradient (`gfx_rrect_h`).
    pub fn rrect_h(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, left: Color, right: Color) {
        let (cl, cr) = (self.pack_col(left), self.pack_col(right));
        let grow = if r > 0.0 { 1.0 } else { 0.0 };
        self.quad_cols(P::Shape, 0, x, y, w, h, cl, cr, cr, cl, r, 0.0, 0.0, 0.0, [0.0; 4], grow);
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        self.quad(P::Shape, 0, x, y, w, h, c, 0.0, 0.0, 0.0, [0.0; 4], 0.0);
    }

    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
        self.quad(P::Shape, 0, x, y, w, h, c, r, 0.0, 0.0, [0.0; 4], 1.0);
    }

    /// A soft shadow / glow: the rounded box blurred by `blur` units.
    pub fn shadow(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, c: Color) {
        self.shadow_around(x, y, w, h, r, blur, c, None);
    }

    /// The shadow of something opaque: `over` (x, y, w, h, corners) hides what is under it, so that isn't drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn shadow_under(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, c: Color, over: [f32; 5]) {
        let [ox, oy, ow, oh, or] = over;
        let m = inset(or, 1.0 / self.scale);
        self.shadow_around(x, y, w, h, r, blur, c, Some([ox + m, oy + m, ox + ow - m, oy + oh - m]));
    }

    /// Nine pieces of one small texture: the shape shader would do the same sums for every pixel, at five times the cost.
    #[allow(clippy::too_many_arguments)]
    fn shadow_around(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, c: Color, hole: Option<Edges>) {
        if w <= 0.0 || h <= 0.0 || c >> 24 == 0 {
            return;
        }
        let blur = blur.round().max(1.0);
        let r = r.min(w / 2.0).min(h / 2.0);
        let k = r.max(blur).min(w / 2.0).min(h / 2.0);
        let key = [r.round() as u32, blur as u32, k.round() as u32];
        let tex = self.shadows.entry(key).or_insert_with(|| shadow_corner(key));
        let (id, half) = (tex.id, 0.5 / tex.w as f32);
        let color = self.pack_col(c);
        let (xs, ys) = ([x - blur, x + k, x + w - k, x + w + blur], [y - blur, y + k, y + h - k, y + h + blur]);
        let ends = [half, 1.0 - half, 1.0 - half, half];
        self.want(P::Alpha, id);
        for (i, j) in (0..9).map(|n| (n % 3, n / 3)) {
            let e = [xs[i], ys[j], xs[i + 1], ys[j + 1]];
            let mk = |x: f32, y: f32| {
                let (u, v) = (lerp(ends[i], ends[i + 1], (x - e[0]) / (e[2] - e[0])), lerp(ends[j], ends[j + 1], (y - e[1]) / (e[3] - e[1])));
                Vtx { x, y, u, v, color, ..Vtx::default() }
            };
            let parts = match hole {
                Some(o) if o[0] < e[2] && e[0] < o[2] && o[1] < e[3] && e[1] < o[3] => around(e, o),
                _ => [e, [0.0; 4], [0.0; 4], [0.0; 4]],
            };
            for p in parts.into_iter().filter(|p| p[2] > p[0] && p[3] > p[1]) {
                let (a, b, c, d) = (mk(p[0], p[1]), mk(p[2], p[1]), mk(p[2], p[3]), mk(p[0], p[3]));
                self.vtx.extend_from_slice(&[a, b, c, a, c, d]);
            }
        }
    }

    /// False while what is drawn is being faded.
    pub fn is_solid(&self) -> bool {
        *self.opacity.last().unwrap_or(&1.0) >= 1.0
    }

    /// Inner outline `t` wide inside the rounded box (`gfx_ring`).
    pub fn ring(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, t: f32, c: Color) {
        self.quad(P::Shape, 0, x, y, w, h, c, r, 0.0, t, [0.0; 4], 1.0);
    }

    /// An outline `t` wide just outside the box (the focus ring).
    pub fn ring_out(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, t: f32, c: Color) {
        self.quad(P::Shape, 0, x - t, y - t, w + 2.0 * t, h + 2.0 * t, c, r + t, 0.0, t, [0.0; 4], 1.0);
    }

    /// Specular glass rim + moving top-left glint (`gfx_glare_at`).
    pub fn glare_at(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, pos: f32, c: Color, shift: f32) {
        let col = self.pack_col(c);
        self.quad_cols(P::Glare, 0, x, y, w, h, col, col, col, col, r, 0.0, pos, shift, [0.0; 4], 1.0);
    }

    /// Refractive Liquid Glass sampling blurred backdrop `tex_id` (`gfx_liquid`).
    #[allow(clippy::too_many_arguments)]
    pub fn liquid(&mut self, tex_id: GLuint, x: f32, y: f32, w: f32, h: f32, r: f32, pull: f32, a: f32, uv: [f32; 4], spot_u: f32, spot_v: f32, spot_k: f32) {
        if tex_id == 0 || a <= 0.002 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let op = *self.opacity.last().unwrap_or(&1.0);
        let sx = (uv[2] - uv[0]) / w;
        let sy = (uv[3] - uv[1]) / h;
        let col = [
            (spot_u.clamp(0.0, 1.0) * 255.0) as u8,
            (spot_v.clamp(0.0, 1.0) * 255.0) as u8,
            (spot_k.clamp(0.0, 1.0) * 255.0) as u8,
            ((a * op).clamp(0.0, 1.0) * 255.0) as u8,
        ];
        self.quad_cols(P::Liquid, tex_id, x, y, w, h, col, col, col, col, r, sy, pull, sx, uv, 0.0);
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        self.rrect(cx - r, cy - r, 2.0 * r, 2.0 * r, r, c);
    }

    /// An image in a rounded rectangle, cover-cropped to the box's aspect.
    pub fn image(&mut self, tex: &Texture, x: f32, y: f32, w: f32, h: f32, r: f32, tint: Color) {
        let (tw, th) = (tex.w as f32, tex.h as f32);
        let (box_a, tex_a) = (w / h, tw / th);
        let uv = if tex_a > box_a {
            let k = box_a / tex_a;
            [(1.0 - k) / 2.0, 0.0, (1.0 + k) / 2.0, 1.0]
        } else {
            let k = tex_a / box_a;
            [0.0, (1.0 - k) / 2.0, 1.0, (1.0 + k) / 2.0]
        };
        let grow = if r > 0.0 { 1.0 } else { 0.0 };
        self.quad(P::Image, tex.id, x, y, w, h, tint, r, 0.0, 0.0, uv, grow);
    }

    /// Raw GL texture drawn with explicit UVs (e.g. FBO textures).
    pub fn image_uv_id(&mut self, tex_id: GLuint, x: f32, y: f32, w: f32, h: f32, r: f32, tint: Color, uv: [f32; 4]) {
        let grow = if r > 0.0 { 1.0 } else { 0.0 };
        self.quad(P::Image, tex_id, x, y, w, h, tint, r, 0.0, 0.0, uv, grow);
    }

    /// An alpha texture (text) tinted.
    pub fn alpha_tex(&mut self, tex: &Texture, x: f32, y: f32, c: Color) {
        let (w, h) = (tex.w as f32 / tex.density, tex.h as f32 / tex.density);
        self.quad(P::Alpha, tex.id, x, y, w, h, c, 0.0, 0.0, 0.0, [0.0, 0.0, 1.0, 1.0], 0.0);
    }

    /// Stretched alpha texture (for radial highlights and vignette).
    pub fn alpha_tex_rect_id(&mut self, tex_id: GLuint, x: f32, y: f32, w: f32, h: f32, c: Color) {
        self.quad(P::Alpha, tex_id, x, y, w, h, c, 0.0, 0.0, 0.0, [0.0, 0.0, 1.0, 1.0], 0.0);
    }

    /// Rotated alpha texture about its center (`gfx_alpha_tex_rot`, used by [`super::orbs::Orbs`]).
    #[allow(clippy::too_many_arguments)]
    pub fn alpha_tex_rot_id(&mut self, tex_id: GLuint, x: f32, y: f32, w: f32, h: f32, deg: f32, c: Color) {
        if tex_id == 0 || ((c >> 24) & 255) == 0 {
            return;
        }
        self.want(P::Alpha, tex_id);
        let col = self.pack_col(c);
        let (cx, cy, hw, hh) = (x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5);
        let rad = deg.to_radians();
        let (cs, sn) = (cos_f32(rad), sin_f32(rad));
        let pts = [(-hw, -hh, 0.0, 0.0), (hw, -hh, 1.0, 0.0), (hw, hh, 1.0, 1.0), (-hw, hh, 0.0, 1.0)];
        let v: [Vtx; 4] = pts.map(|(px, py, u, v)| Vtx {
            x: cx + px * cs - py * sn,
            y: cy + px * sn + py * cs,
            u,
            v,
            color: col,
            cx,
            cy,
            hw,
            hh,
            radius: 0.0,
            soft: 0.0,
            ring: 0.0,
            pad: 0.0,
        });
        self.vtx.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);
    }

    /// Clears (x, y, w, h) to alpha 0: the video plane shows through there (the channel page's preview box).
    pub fn punch(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.clip_push(x, y, w, h);
        unsafe {
            glClearColor(0.0, 0.0, 0.0, 0.0);
            glClear(GL_COLOR_BUFFER_BIT);
        }
        self.clip_pop();
    }

    pub fn clip_push(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.flush();
        self.clips.push([x, y, w, h]);
        self.apply_clip();
    }

    pub fn clip_pop(&mut self) {
        self.flush();
        self.clips.pop();
        self.apply_clip();
    }

    fn apply_clip(&self) {
        unsafe {
            match self.clips.last() {
                None => glDisable(GL_SCISSOR_TEST),
                Some(&[x, y, w, h]) => {
                    glEnable(GL_SCISSOR_TEST);
                    let s = self.scale;
                    glScissor((x * s) as i32, self.surf_h - ((y + h) * s) as i32, (w * s) as i32, (h * s) as i32);
                }
            }
        }
    }

    pub fn opacity_push(&mut self, k: f32) {
        let cur = *self.opacity.last().unwrap_or(&1.0);
        self.opacity.push(cur * k);
    }

    pub fn opacity_pop(&mut self) {
        if self.opacity.len() > 1 {
            self.opacity.pop();
        }
    }
}

/// A GL texture with its size. `density`: texels per layout unit (text is rendered at the surface's scale).
pub struct Texture {
    pub id: GLuint,
    pub w: i32,
    pub h: i32,
    pub density: f32,
}

impl Texture {
    /// RGBA8 pixels (`alpha_only`: one byte per texel).
    pub fn upload(px: &[u8], w: i32, h: i32, alpha_only: bool, density: f32) -> Texture {
        let mut id = 0;
        unsafe {
            glGenTextures(1, &mut id);
            glBindTexture(GL_TEXTURE_2D, id);
            glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            let fmt = if alpha_only { GL_ALPHA } else { GL_RGBA };
            glTexImage2D(GL_TEXTURE_2D, 0, fmt as GLint, w, h, 0, fmt, GL_UNSIGNED_BYTE, px.as_ptr() as *const c_void);
        }
        Texture { id, w, h, density }
    }

    pub fn discard_without_delete(mut self) {
        self.id = 0;
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        if self.id != 0 {
            unsafe { glDeleteTextures(1, &self.id) };
        }
    }
}

impl Gfx {
    pub fn resize(&mut self, surf_w: i32, surf_h: i32) {
        self.surf_w = surf_w.max(1);
        self.surf_h = surf_h.max(1);
        self.scale = (self.surf_w as f32 / W).min(self.surf_h as f32 / H);
    }

    pub fn discard_gl_in_place(&mut self) {
        self.vbo = 0;
        for pr in &mut self.progs {
            pr.prog = 0;
        }
        if let Some(t) = self.radial.take() {
            t.discard_without_delete();
        }
        if let Some(t) = self.vignette_home.take() {
            t.discard_without_delete();
        }
        if let Some(t) = self.vignette_detail.take() {
            t.discard_without_delete();
        }
        for (_, t) in self.shadows.drain() {
            t.discard_without_delete();
        }
    }

    pub fn discard_without_delete(mut self) {
        self.discard_gl_in_place();
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        unsafe {
            if self.vbo != 0 {
                glDeleteBuffers(1, &self.vbo);
            }
            for pr in self.progs {
                if pr.prog != 0 {
                    glDeleteProgram(pr.prog);
                }
            }
        }
    }
}
