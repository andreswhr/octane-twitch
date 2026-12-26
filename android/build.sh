#!/bin/sh
# Builds the Android TV proof of concept: the Rust library (cargo-ndk), then the debug APK (Gradle).
#   sh android/build.sh          APK in android/app/build/outputs/apk/debug/
# Needs JDK 17+, Gradle 9, cargo-ndk, the Rust target and the SDK/NDK in $ANDROID_HOME (~/Android/Sdk).
# ABI=arm64-v8a builds for a 64-bit system instead of the 32-bit one most TV boxes have.
set -eu
cd "$(dirname "$0")"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/29.0.14206865}"
rm -rf app/src/main/jniLibs
cargo ndk -t "${ABI:-armeabi-v7a}" -P 23 -o app/src/main/jniLibs build --release --locked -p ot-android-poc
gradle --console=plain assembleDebug
