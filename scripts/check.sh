#!/usr/bin/env bash
# Every check of this repository in one place, in the order a change is checked.
#
#   scripts/check.sh            everything: Rust (format, clippy, tests), the screens, Dart and Flutter
#   scripts/check.sh --quick    the Rust part and the screens (most changes to cli/, ainum/, rust/)
#   scripts/check.sh --screens  only the screens: every screen at 80x24, 100x30 and 160x50, the real
#                               program in tmux (/update included, against a local stand-in for GitHub)
#                               and, when flutter is installed, the app's main screens (gui/ subfolder)
#
# To look at any other state of the real program: scripts/look.sh (keys in, pictures out).
#
# The screens are written to $AINUM_SCREENS_DIR (default: target/screens) as .txt, .svg and, when
# rsvg-convert is installed, .png (the tmux screens keep their real colours). tmux and rsvg-convert come from the system's packages
# (Ubuntu: sudo apt-get install tmux librsvg2-bin); without tmux the terminal check is skipped.
set -euo pipefail

cd "$(dirname "$0")/.."
mode="${1:-all}"
case "$mode" in all | --quick | --screens) ;; *)
  echo "usage: scripts/check.sh [--quick | --screens]" >&2
  exit 2
  ;;
esac

export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
screens="${AINUM_SCREENS_DIR:-$PWD/target/screens}"
export AINUM_SCREENS_DIR="$screens"

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }

if [ "$mode" != --screens ]; then
  step "Rust: format"
  cargo fmt --all -- --check
  step "Rust: clippy"
  cargo clippy --workspace --all-targets -- -D warnings
  step "Rust: tests"
  cargo test --workspace
fi

step "Screens: every screen at three sizes -> $screens"
rm -rf "$screens"
mkdir -p "$screens"
cargo test -p arce-ai-cli --lib tui::screens -- --nocapture
step "Screens: the real program in tmux"
if command -v tmux >/dev/null; then
  cargo test -p ainum --test tmux_e2e -- --nocapture
else
  echo "tmux is not installed: skipped (Ubuntu: sudo apt-get install tmux)"
fi
if command -v flutter >/dev/null; then
  step "Screens: the app (GUI) drawn in widget tests"
  (cd gui && AINUM_SHOTS="$screens/gui" flutter test test/ui/screenshots_test.dart)
else
  echo "flutter is not installed: the app's pictures are skipped"
fi
if command -v rsvg-convert >/dev/null; then
  for f in "$screens"/*.svg; do rsvg-convert "$f" -o "${f%.svg}.png"; done
fi
echo "screens: $(find "$screens" -type f | wc -l) files in $screens"

if [ "$mode" = all ]; then
  step "Dart: analyze and test"
  (cd dart && dart analyze && dart test)
  step "Flutter: analyze and test"
  (cd gui && flutter analyze && flutter test)
fi

step "All checks passed"
