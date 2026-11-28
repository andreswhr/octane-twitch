//! TV build: link the TV's shared libraries by soname through link-only stubs generated from
//! ci/symbols (ytnative's approach: no LG binary in the repo or the build). Host builds link nothing.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("TARGET").unwrap() != "armv7-unknown-linux-gnueabi" {
        return;
    }
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("stubs");
    println!("cargo:rerun-if-changed=../../ci/symbols");
    let python = std::env::var("PYTHON").unwrap_or_else(|_| "python".into());
    let st = std::process::Command::new(python)
        .arg(root.join("tools/gen-stubs.py"))
        .arg("--out")
        .arg(&out)
        .arg("--lists")
        .arg(root.join("ci/symbols"))
        .status()
        .expect("running tools/gen-stubs.py");
    assert!(st.success(), "gen-stubs failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    for so in ["libSDL2-2.0.so.0", "libSDL2_ttf-2.0.so.0", "libGLESv2.so.2"] {
        println!("cargo:rustc-link-arg=-l:{so}");
    }
    println!("cargo:rustc-link-arg=-ldl");
    println!("cargo:rustc-link-arg=-Wl,--allow-shlib-undefined");
}
