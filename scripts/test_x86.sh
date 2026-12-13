#!/usr/bin/env bash
# Runs the unit tests of self-contained modules as x86_64 with SSE4.1 + BMI2,
# so the x86-only code paths are tested on Apple Silicon (under Rosetta 2).
#
# The full crate can't be cross-compiled (build.rs builds the C++ libraries for
# the host CPU), so this wraps the modules below in a throwaway crate under
# target/x86-tests. Only list modules that don't depend on the rest of the crate.
#
# Usage: scripts/test_x86.sh [cargo test args...]
#   e.g. scripts/test_x86.sh --release
#        scripts/test_x86.sh rmq_on_minheap -- --nocapture
set -euo pipefail

modules=(cartesian_tree)
features="+sse4.1,+bmi2"
target="x86_64-apple-darwin"

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="$root/target/x86-tests"
mkdir -p "$dir/src"

cat > "$dir/Cargo.toml" <<EOF
[package]
name = "rmq_x86_tests"
version = "0.0.0"
edition = "2024"

[workspace]
EOF

lib="$(for m in "${modules[@]}"; do
    printf '#[path = "%s/src/%s.rs"]\npub mod %s;\n' "$root" "$m" "$m"
done)"
# Rewrite only on change, so cargo doesn't rebuild every run.
[[ -f "$dir/src/lib.rs" && "$(cat "$dir/src/lib.rs")" == "$lib" ]] || printf '%s\n' "$lib" > "$dir/src/lib.rs"

rustup target list --installed | grep -qx "$target" || rustup target add "$target"

cd "$dir"
# RUSTFLAGS replaces the rustflags in .cargo/config.toml (target-cpu=native
# would describe the host, not the x86 target).
RUSTFLAGS="-C target-feature=$features" exec cargo test --lib --target "$target" "$@"
