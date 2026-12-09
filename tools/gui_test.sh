#!/usr/bin/env bash
# MeloTune - end-to-end test of the real window: keystrokes go in,
# saved project files and window titles are checked.
#
# Usage: tools/gui_test.sh [path/to/melotune]
# Needs: Xvfb, xdotool, python3. No audio device is needed.
set -euo pipefail

bin=$(realpath "${1:-target/release/melotune}")
work=$(mktemp -d)
xvfb_pid=""
app_pid=""
cleanup() {
    [[ -n $app_pid ]] && kill "$app_pid" 2>/dev/null || true
    # Wait, or the next run's server can have its socket removed under it.
    [[ -n $xvfb_pid ]] && kill "$xvfb_pid" 2>/dev/null && wait "$xvfb_pid" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

fail() {
    echo "FAIL: $*" >&2
    sed 's/^/  app: /' "$work/app.log" >&2 || true
    exit 1
}

# A private display, so nothing on a real desktop receives the keys.
Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp -noreset 3>"$work/display" >/dev/null 2>&1 &
xvfb_pid=$!
for _ in $(seq 100); do [[ -s $work/display ]] && break; sleep 0.1; done
[[ -s $work/display ]] || fail "Xvfb did not start"
DISPLAY=":$(cat "$work/display")"
export DISPLAY
ready=""
for _ in $(seq 100); do xdotool getdisplaygeometry >/dev/null 2>&1 && { ready=1; break; }; sleep 0.1; done
[[ -n $ready ]] || fail "cannot connect to display $DISPLAY"
export HOME="$work/home" XDG_STATE_HOME="$work/state" XDG_CONFIG_HOME="$work/config"
mkdir -p "$HOME"

# Two notes, 30 cents sharp and 30 cents flat.
python3 -I - "$work/in.wav" <<'PY'
import math, struct, sys, wave
rate = 44100
data = [0.0] * (rate * 2)
for start, midi in ((0.1, 57.3), (1.0, 61.7)):
    hz = 440 * 2 ** ((midi - 69) / 12)
    n = int(0.7 * rate)
    for i in range(n):
        env = min(1.0, i / 400, (n - i) / 400)
        data[int(start * rate) + i] = 0.2 * env * sum(math.sin(2 * math.pi * hz * h * i / rate) / h for h in range(1, 6))
with wave.open(sys.argv[1], "wb") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(rate)
    w.writeframes(struct.pack("<%dh" % len(data), *(int(v * 32767) for v in data)))
PY

window=""
title() { xdotool getwindowname "$window" 2>/dev/null || true; }
# wait_for <description> <command...>: retries for up to 20 s.
wait_for() {
    local what=$1
    shift
    for _ in $(seq 200); do
        "$@" && return 0
        kill -0 "$app_pid" 2>/dev/null || fail "the app exited while waiting for: $what"
        sleep 0.1
    done
    fail "timed out waiting for: $what (title: $(title))"
}
title_has() { [[ $(title) == *"$1"* ]]; }
title_clean() { [[ $(title) != *" *"* ]]; }

launch() {
    "$bin" "$@" >"$work/app.log" 2>&1 &
    app_pid=$!
    window=""
    wait_for "main window" find_window
}
find_window() {
    window=$(xdotool search --pid "$app_pid" --name '^MeloTune v' 2>/dev/null | head -n 1) || true
    if [[ -z $window ]]; then
        window=$(xdotool search --name '^MeloTune v' 2>/dev/null | head -n 1) || true
    fi
    [[ -n $window ]]
}
key() {
    xdotool windowfocus --sync "$window" 2>/dev/null || true
    xdotool key --clearmodifiers "$@"
    sleep 0.3
}
pitches() { awk '$1 == "note" { print $0 }' "$work/song.mtp"; }

# A project made by hand, so no file chooser (which differs by desktop) is
# needed: Ctrl+S on a loaded project writes straight back.
{
    printf 'MELOTUNE 1\nrate 44100\na4 440\nscale 0 0 0\nmeter 4\ntempo 0 120 0\n'
    printf 'track 0 0 0 0 1 440\nname take\nfile in.wav\nsound 0%s\n' "$(printf ' 0%.0s' {1..16})"
    printf 'note 1 4410 35280 -1 57.3 0.14 0.1 0.7 57.3 1 1 0 0 0 0 0 0 0\n'
    printf 'note 2 44100 74970 -1 61.7 0.14 1.0 0.7 61.7 1 1 0 0 0 0 0 0 0\n'
    printf 'end\n'
} >"$work/song.mtp"
"$bin" --version | grep -q "MeloTune" || fail "--version"
launch "$work/song.mtp"
wait_for "project to load" title_has "song.mtp"
sleep 1
# Field 8 of a note line (after "note") is the edited pitch.
shown() { awk '$1 == "note" { printf "%.2f ", $10 }' "$work/song.mtp"; }

# Saving runs on a worker: the dirty mark clears when the file is written.
key ctrl+a
key Up
wait_for "edit to mark the project" title_has " *"
key ctrl+s
wait_for "first save" title_clean
[[ $(shown) == "58.30 62.70 " ]] || fail "Up: got $(shown)"
original=$(pitches)

# Undo restores the previous state exactly; redo repeats the edit.
key ctrl+z
sleep 1
wait_for "undo to mark the project" title_has " *"
key ctrl+s
wait_for "save after undo" title_clean
[[ $(shown) == "57.30 61.70 " ]] || fail "undo: got $(shown)"
key ctrl+y
wait_for "redo to mark the project" title_has " *"
key ctrl+s
wait_for "save after redo" title_clean
[[ $(pitches) == "$original" ]] || fail "redo: got $(shown)"

# Shift by cents: the number box is focused with its value selected.
key ctrl+4
sleep 0.5
xdotool type --delay 40 -- "-30"
xdotool key Return
wait_for "cents shift to apply" title_has " *"
key ctrl+s
wait_for "save after shift" title_clean
[[ $(shown) == "58.00 62.40 " ]] || fail "shift by -30 cents: got $(shown)"

# Correct Pitch with its defaults: the note already in tune is not touched
# (drift stays 1), the one 40 cents out is snapped with 40% drift correction.
key ctrl+1
sleep 0.5
xdotool key Return
wait_for "correction to apply" title_has " *"
key ctrl+s
wait_for "save after correction" title_clean
[[ $(shown) == "58.00 62.00 " ]] || fail "correct pitch: got $(shown)"
drifts=$(awk '$1 == "note" { printf "%.2f ", $12 }' "$work/song.mtp")
[[ $drifts == "1.00 0.60 " ]] || fail "correct pitch defaults: drift $drifts"
corrected=$(pitches)

# Key detection runs on a worker and must still apply its result, and the
# keyboard must still work afterwards. Song menu, then "Detect key".
key alt+s
xdotool key d
detected() { [[ $(title) != *"C Chromatic"* ]]; }
wait_for "key detection to apply" detected
key ctrl+z
wait_for "undo after detection" title_has "C Chromatic"
key ctrl+s
wait_for "save after detection" title_clean

# Quit, then reopen: the file must load to the same notes.
key ctrl+q
wait_for_exit() {
    for _ in $(seq 100); do
        kill -0 "$app_pid" 2>/dev/null || return 0
        sleep 0.1
    done
    return 1
}
wait_for_exit || fail "Ctrl+Q did not quit"
wait "$app_pid" || fail "the app exited with an error"
launch "$work/song.mtp"
wait_for "project to load" title_has "song.mtp"
sleep 1
key ctrl+a
key Up
wait_for "edit after reload" title_has " *"
key ctrl+z
key ctrl+s
wait_for "save after reload" title_clean
[[ $(pitches) == "$corrected" ]] || fail "reloaded project differs: $(shown)"
key ctrl+q
wait_for_exit || fail "second quit"
app_pid=""
echo "GUI test passed"
