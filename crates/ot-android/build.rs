//! Android build script: links `libGLESv2.so` and `liblog.so` from the Android NDK.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=GLESv2");
        println!("cargo:rustc-link-lib=log");
    }
}
