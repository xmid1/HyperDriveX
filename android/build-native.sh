#!/usr/bin/env bash
set -euo pipefail

ANDROID_SDK_ROOT="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [[ -z "$ANDROID_SDK_ROOT" ]]; then
  echo "Set ANDROID_HOME or ANDROID_SDK_ROOT to the Android SDK path." >&2
  exit 1
fi
if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  NDK_DIR="$(find "$ANDROID_SDK_ROOT/ndk" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1)"
  if [[ -z "$NDK_DIR" ]]; then
    echo "No NDK found under $ANDROID_SDK_ROOT/ndk." >&2
    exit 1
  fi
  export ANDROID_NDK_HOME="$NDK_DIR"
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/target/jniLibs"
mkdir -p "$OUT"
cargo ndk \
  -t arm64-v8a \
  -t armeabi-v7a \
  -t x86_64 \
  -o "$OUT" \
  build --release -p hyperdrive-android-jni
