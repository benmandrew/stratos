#!/usr/bin/env bash
# Installs the toolchain pinned in rust-toolchain.toml. The self-hosted
# runner image has no rustup, so this installs it first when it is missing.
set -euo pipefail

if ! command -v rustup >/dev/null 2>&1; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none
  export PATH="$HOME/.cargo/bin:$PATH"
  echo "$HOME/.cargo/bin" >> "$GITHUB_PATH"
fi

rustup toolchain install
rustc --version
