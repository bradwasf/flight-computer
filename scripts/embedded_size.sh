#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release -p fcc-core --target thumbv7em-none-eabihf
cargo build --release --manifest-path crates/fcc-embedded/Cargo.toml --target thumbv7em-none-eabihf

elf=crates/fcc-embedded/target/thumbv7em-none-eabihf/release/fcc-embedded
size_tool="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-size"
if [ ! -x "$size_tool" ]; then
    echo "llvm-size not found; install it with: rustup component add llvm-tools" >&2
    exit 1
fi
"$size_tool" -A "$elf" | tee results/embedded_size.txt
