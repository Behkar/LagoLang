#!/bin/sh
set -eu
cd "$(dirname "$0")"

cargo build --release
mkdir -p "$HOME/.local/bin"
install -m 755 target/release/lago "$HOME/.local/bin/lago"

echo "Installed: $HOME/.local/bin/lago"
