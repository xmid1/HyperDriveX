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

OUT="protocol/test_vectors/hdp_v1_vectors.json"
TMP="$(mktemp)"
trap 'rm -f "$TMP"' EXIT

cargo run -q -p hdp --example gen_vectors > "$TMP"
python3 -m json.tool "$TMP" >/dev/null
mv "$TMP" "$OUT"
echo "wrote $OUT"
