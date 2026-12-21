#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

# Dart/Flutter dependencies (pubspec.lock is committed).
flutter pub get

# Python tooling and the PySide6 editor.
python3 -m pip install -r requirements-tools.txt
python3 -m pip install -e "tool/gui[dev,ocr]"

# Rust desktop editor dependencies (Cargo.lock is committed).
cargo fetch --manifest-path tool/gui_rs/Cargo.toml

echo "Turna dev container ready. Try: make quality"
