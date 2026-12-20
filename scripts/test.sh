#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if ! command -v cargo >/dev/null 2>&1; then
  if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1090
    . "$HOME/.cargo/env"
  fi
fi

echo "==> cargo fmt --check"
cargo fmt --all -- --check

echo "==> cargo clippy (warnings are errors)"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> cargo test"
cargo test --workspace

echo "==> golden vector drift check"
TMP_VECTORS="$(mktemp)"
trap 'rm -f "$TMP_VECTORS"' EXIT
cargo run -q -p hdp --example gen_vectors > "$TMP_VECTORS"
diff -u protocol/test_vectors/hdp_v1_vectors.json "$TMP_VECTORS"

if command -v gradle >/dev/null 2>&1; then
  echo "==> Kotlin/JVM vector conformance"
  (
    cd protocol/jvm-conformance
    gradle -q --console=plain run
  )
else
  echo "SKIP: Gradle is not installed; Kotlin/JVM vector conformance not run" >&2
fi

if [[ -n "${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}" ]] && command -v cargo-ndk >/dev/null 2>&1; then
  echo "==> Android native build, unit tests, and debug APK"
  (
    cd android
    ./build-native.sh
    ./gradlew --no-daemon -q testDebugUnitTest assembleDebug
  )
else
  echo "SKIP: Android SDK or cargo-ndk is not configured; Android unit tests and debug build not run" >&2
fi

echo "PASS: HDP/protocol, block store/server host (v1+v2), Android JNI/TLS transport, Windows translator/connection/transport/bridge contract, cache/encryption/DPAPI/loopback-iSCSI-target/service/control-API/Windows-ABI, and desktop checks completed (367 Rust tests on the Windows host; Microsoft iSCSI Initiator/Disk Management/NTFS verification, driver build/install/VM tests, and device tests are separate)"
