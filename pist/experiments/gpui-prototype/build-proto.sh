#!/bin/sh
# Usage: build-proto.sh <gpui-checkout-at-dae5f999> ; env RUSTUP_HOME/CARGO_HOME/CARGO_TARGET_DIR isolated, Rust 1.100.0.
set -e
G="$1"; cp "$(dirname "$0")/pist_proto.rs" "$G/crates/gpui/examples/pist_proto.rs"
cd "$G"; cargo build --locked --release -p gpui --example pist_proto
