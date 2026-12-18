#!/usr/bin/env bash
set -euo pipefail

OUT_DIR="${1:-dist/v1.0.0}"
mkdir -p "$OUT_DIR"

cargo build --release -p oxide-daemon -p oxide-cli
cp target/release/oxide-daemon "$OUT_DIR/"
cp target/release/oxide-mesh-net "$OUT_DIR/"
cp packaging/systemd/oxide-daemon.service "$OUT_DIR/"

(
  cd "$OUT_DIR"
  sha256sum oxide-daemon oxide oxide-daemon.service > SHA256SUMS
)

echo "Release artifacts staged in $OUT_DIR"
