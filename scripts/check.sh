#!/usr/bin/env bash
# Rust quality gates shared by CI and release workflows.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for script in scripts/*.sh; do
  bash -n "$script"
done
python3 scripts/check-i18n.py
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
