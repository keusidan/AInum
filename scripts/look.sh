#!/usr/bin/env bash
# Runs the real `ainum` in a terminal of its own (tmux), sends keys, and keeps pictures of the screen,
# so the full-screen display can be looked at as it really is. Each picture is a PNG (and the SVG and
# the plain text it was made from).
#
#   scripts/look.sh [--size 100x30] [--out DIR] [--home DIR] [--] STEP...
#
# Steps, in order:
#   shot:NAME     keep a picture of the screen as NAME.png
#   wait:TEXT     wait (up to 20 s) until TEXT is on the screen
#   sleep:SECS    wait SECS seconds
#   type:TEXT     type TEXT as it is
#   anything else is a tmux key name: Enter, Escape, Tab, BTab, Up, Down, C-l, C-t, M-x, F1, …
#
# Example: scripts/look.sh wait:"Type a message" shot:start C-l shot:model Escape type:/eff shot:popup
#
# The program runs with a throw-away HOME (the demo model) unless --home names a folder to use as HOME
# (its ainum settings, keys stored in files). tmux and rsvg-convert come from the system's packages
# (Ubuntu: sudo apt-get install tmux librsvg2-bin).
set -euo pipefail

cd "$(dirname "$0")/.."
size=100x30
out="$PWD/target/look"
home=""
while [ $# -gt 0 ]; do
  case "$1" in
  --size) size="$2"; shift 2 ;;
  --out) out="$2"; shift 2 ;;
  --home) home="$2"; shift 2 ;;
  --) shift; break ;;
  *) break ;;
  esac
done
cols="${size%x*}"
rows="${size#*x}"
command -v tmux >/dev/null || { echo "tmux is not installed (Ubuntu: sudo apt-get install tmux)" >&2; exit 1; }

export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
cargo build -q -p ainum --bin ainum --example ansi2svg
target="${CARGO_TARGET_DIR:-$PWD/target}"
ansi2svg="$target/debug/examples/ansi2svg"

work="$(mktemp -d)"
trap 'tmux -S "$work/tmux.sock" kill-server 2>/dev/null || true; rm -rf -- "$work"' EXIT
mkdir -p "$work/bin" "$work/folder" "$out"
cp "$target/debug/ainum" "$work/bin/ainum"
[ -n "$home" ] || { home="$work/home"; mkdir -p "$home"; }

t() { tmux -S "$work/tmux.sock" "$@"; }
t -f /dev/null new-session -d -s look -x "$cols" -y "$rows" -c "$work/folder" \
  -e HOME="$home" -e AINUM_HOME="$home/.ainum" -e AINUM_SECRET_BACKEND=file \
  -e TERM=xterm-256color -e COLORTERM=truecolor -e PATH="$work/bin:/usr/bin:/bin" \
  "$work/bin/ainum"
sleep 1

for step in "$@"; do
  case "$step" in
  shot:*)
    name="${step#shot:}"
    t capture-pane -p -t look >"$out/$name.txt"
    t capture-pane -e -p -t look | "$ansi2svg" "$cols" "$rows" >"$out/$name.svg"
    if command -v rsvg-convert >/dev/null; then
      rsvg-convert "$out/$name.svg" -o "$out/$name.png"
      echo "$out/$name.png"
    else
      echo "$out/$name.svg"
    fi
    ;;
  wait:*)
    text="${step#wait:}"
    for _ in $(seq 1 100); do
      t capture-pane -p -t look | grep -qF -- "$text" && break
      sleep 0.2
    done
    t capture-pane -p -t look | grep -qF -- "$text" || { echo "not on the screen after 20 s: $text" >&2; t capture-pane -p -t look >&2; exit 1; }
    ;;
  sleep:*) sleep "${step#sleep:}" ;;
  type:*) t send-keys -t look -l -- "${step#type:}"; sleep 0.3 ;;
  *) t send-keys -t look "$step"; sleep 0.3 ;;
  esac
done
