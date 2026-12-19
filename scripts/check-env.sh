#!/usr/bin/env bash
set -u

if ! command -v cargo >/dev/null 2>&1; then
  if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1090
    . "$HOME/.cargo/env"
  fi
fi

echo "HyperDrive X environment check"
echo "=============================="
echo "OS: $(uname -srm)"
echo "Rust: $(rustc --version 2>/dev/null || echo MISSING)"
echo "Cargo: $(cargo --version 2>/dev/null || echo MISSING)"
echo "rustfmt: $(rustfmt --version 2>/dev/null || echo MISSING)"
echo "Clippy: $(cargo clippy --version 2>/dev/null || echo MISSING)"
echo "Java: $(java -version 2>&1 | head -1 || echo MISSING)"
echo "Gradle: $(gradle --version 2>/dev/null | awk '/^Gradle / {print $0}' | head -1 || echo MISSING)"
echo "cargo-ndk: $(cargo ndk --version 2>/dev/null || echo MISSING)"
echo "Nightly Rust: $(rustc +nightly --version 2>/dev/null || echo MISSING)"
echo "cargo-fuzz: $(cargo-fuzz --version 2>/dev/null || echo MISSING)"
echo "Python: $(python3 --version 2>/dev/null || echo MISSING)"
echo "Git: $(git --version 2>/dev/null || echo MISSING)"

echo
echo "Windows driver environment:"
if command -v cl >/dev/null 2>&1 || [ -n "${WDKContentRoot:-}" ]; then
  echo "  WDK/Visual Studio hints detected; verify SDK/WDK versions manually."
else
  echo "  NOT READY: no Windows SDK/WDK/Visual Studio on this host."
fi
if command -v signtool >/dev/null 2>&1; then
  echo "  signtool: $(command -v signtool)"
else
  echo "  signtool: MISSING"
fi

echo
echo "Android build environment:"
ANDROID_SDK_PATH="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [ -n "$ANDROID_SDK_PATH" ] && [ -d "$ANDROID_SDK_PATH" ]; then
  echo "  SDK path: $ANDROID_SDK_PATH"
  if [ -d "$ANDROID_SDK_PATH/platforms" ]; then
    echo "  platforms: $(ls "$ANDROID_SDK_PATH/platforms" 2>/dev/null | tr '\n' ' ')"
  fi
  if [ -d "$ANDROID_SDK_PATH/build-tools" ]; then
    echo "  build-tools: $(ls "$ANDROID_SDK_PATH/build-tools" 2>/dev/null | tr '\n' ' ')"
  fi
else
  echo "  NOT READY: ANDROID_HOME/ANDROID_SDK_ROOT is unset or its path does not exist."
fi
if [ -n "${ANDROID_NDK_HOME:-}" ]; then
  echo "  ANDROID_NDK_HOME=$ANDROID_NDK_HOME"
elif [ -n "$ANDROID_SDK_PATH" ] && [ -d "$ANDROID_SDK_PATH/ndk" ]; then
  echo "  NDK versions under SDK: $(ls "$ANDROID_SDK_PATH/ndk" 2>/dev/null | tr '\n' ' ')"
else
  echo "  ANDROID_NDK_HOME unset and no NDK found under SDK."
fi
if command -v adb >/dev/null 2>&1; then
  echo "  adb: $(command -v adb)"
elif [ -n "$ANDROID_SDK_PATH" ] && [ -x "$ANDROID_SDK_PATH/platform-tools/adb" ]; then
  echo "  adb: $ANDROID_SDK_PATH/platform-tools/adb (not on PATH)"
else
  echo "  adb: MISSING"
fi
if command -v rustup >/dev/null 2>&1; then
  INSTALLED_TARGETS="$(rustup target list --installed 2>/dev/null || true)"
  for target in aarch64-linux-android armv7-linux-androideabi x86_64-linux-android; do
    if printf '%s\n' "$INSTALLED_TARGETS" | grep -qx "$target"; then
      echo "  Rust target $target: installed"
    else
      echo "  Rust target $target: MISSING"
    fi
  done
else
  echo "  rustup: MISSING; cannot inspect Rust Android targets"
fi
echo "  Note: an Android device or emulator is still required for runtime tests."
echo "  Note: /tmp SDK installations are ephemeral."

echo
echo "The Rust workspace (18 crates: protocol/session, storage/server-host/JNI host boundary, translator/connection/transport, cache/encryption/DPAPI, service, desktop, control API, Windows ABI) can be built/tested on this host if Rust is present."
echo "The Windows service/desktop release binaries build with: cargo build --release -p hyperdrive-service -p hyperdrive-desktop"
echo "JVM conformance requires Java and Gradle; the Android debug build also requires the SDK, NDK, cargo-ndk, and Rust Android targets."
echo "The HyperDriveVmd Storport driver requires Windows 11 + VS 2022 + matching WDK (kernel headers, storport.lib, Inf2Cat), admin rights, and test signing in a disposable VM; see driver/vm-test-plan.md."
echo "Fuzzing requires nightly Rust and cargo-fuzz. Android device tests, a real WDK driver build/install/VM run, and elevated service installation remain blocked until those environments exist."
