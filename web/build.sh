#!/usr/bin/env bash
# Build the wasm module and bindings into web/www/pkg. Serve web/www with any static file server.
# Needs: rustup target add wasm32-unknown-unknown; cargo install wasm-bindgen-cli --version 0.2.130
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -p qrdial-web --release --target wasm32-unknown-unknown
wasm-bindgen --target web --no-typescript --out-dir web/www/pkg target/wasm32-unknown-unknown/release/qrdial_web.wasm
if command -v wasm-opt >/dev/null; then
  wasm-opt -O3 --enable-bulk-memory --enable-nontrapping-float-to-int -o web/www/pkg/qrdial_web_bg.wasm web/www/pkg/qrdial_web_bg.wasm
fi
ls -l web/www/pkg
