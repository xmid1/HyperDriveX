#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT/protocol/hdp"

FUZZ_SECONDS="${FUZZ_SECONDS:-30}"

if ! cargo +nightly fuzz --version >/dev/null 2>&1; then
  echo "cargo-fuzz and a nightly Rust toolchain are required." >&2
  echo "Install with: rustup toolchain install nightly --profile minimal" >&2
  echo "             cargo install cargo-fuzz --locked" >&2
  exit 1
fi

for target in decode_frame stream_decoder payload_decoder; do
  echo "==> fuzz $target for ${FUZZ_SECONDS}s"
  cargo +nightly fuzz run "$target" -- \
    -max_total_time="$FUZZ_SECONDS" \
    -print_funcs=0 \
    -rss_limit_mb=2048
done

echo "PASS: fuzz targets completed without crashes"
