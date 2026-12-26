#!/bin/sh
# Builds Octane for Twitch for Android TV: the Rust library (cargo-ndk), then the APK (Gradle).
#   sh android/build.sh              Debug APK in android/app/build/outputs/apk/debug/
#   RELEASE=1 sh android/build.sh    Release APK in android/app/build/outputs/apk/release/
#     (set OCTANE_KEYSTORE, OCTANE_KEYSTORE_PASS, OCTANE_KEY_ALIAS, OCTANE_KEY_PASS to sign)
# Needs JDK 17+, Gradle 9, cargo-ndk, the Rust target and the SDK/NDK in $ANDROID_HOME (~/Android/Sdk).
# ABI=arm64-v8a builds for a 64-bit system instead of the 32-bit one most TV boxes have.
set -eu
cd "$(dirname "$0")"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/29.0.14206865}"
rm -rf app/src/main/jniLibs
ROOT_DIR="$(cd .. && pwd)"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home/user --remap-path-prefix=$ROOT_DIR=/src"
cargo ndk -t "${ABI:-armeabi-v7a}" -P 23 -o app/src/main/jniLibs build --release -p ot-android
if [ "${RELEASE:-0}" = "1" ]; then
    gradle --console=plain assembleRelease
else
    gradle --console=plain assembleDebug
fi
