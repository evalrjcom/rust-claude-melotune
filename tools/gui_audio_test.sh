#!/usr/bin/env bash
# MeloTune - end-to-end test of playback and recording in the real window, on a
# private virtual sound card. What the app plays is captured and measured.
#
# Usage: tools/gui_audio_test.sh [path/to/melotune]
# Needs: Xvfb, xdotool, pulseaudio, pulseaudio-utils, libasound2-plugins,
#        ImageMagick, python3.
set -euo pipefail

bin=$(realpath "${1:-target/release/melotune}")
work=$(mktemp -d)
xvfb_pid="" app_pid="" rec_pid="" play_pid=""
cleanup() {
    [[ -n $play_pid ]] && kill "$play_pid" 2>/dev/null || true
    [[ -n $rec_pid ]] && kill "$rec_pid" 2>/dev/null || true
    [[ -n $app_pid ]] && kill "$app_pid" 2>/dev/null || true
    pulseaudio --kill 2>/dev/null || true
    [[ -n $xvfb_pid ]] && kill "$xvfb_pid" 2>/dev/null && wait "$xvfb_pid" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*" >&2
    grep -v '^$' "$work/app.log" 2>/dev/null | grep -v dconf | sed 's/^/  app: /' >&2 || true
    exit 1
}

# Everything private: the user's own sound server and settings are not touched.
export HOME="$work/home" XDG_STATE_HOME="$work/state" XDG_CONFIG_HOME="$work/config"
export XDG_RUNTIME_DIR="$work/run" PULSE_SERVER="unix:$work/run/pulse/native"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
env -u PULSE_SERVER pulseaudio -n --daemonize=yes --exit-idle-time=-1 \
    -L "module-null-sink sink_name=card" -L module-native-protocol-unix 2>/dev/null ||
    fail "pulseaudio did not start"
for _ in $(seq 100); do pactl info >/dev/null 2>&1 && break; sleep 0.1; done
pactl set-default-sink card
pactl set-default-source card.monitor

Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp -noreset 3>"$work/display" >/dev/null 2>&1 &
xvfb_pid=$!
for _ in $(seq 100); do [[ -s $work/display ]] && break; sleep 0.1; done
[[ -s $work/display ]] || fail "Xvfb did not start"
DISPLAY=":$(cat "$work/display")"
export DISPLAY

# tone <file> <seconds> <hz>
tone() {
    python3 -I - "$@" <<'PY'
import math, struct, sys, wave
path, seconds, hz = sys.argv[1], float(sys.argv[2]), float(sys.argv[3])
rate = 44100
n = int(rate * seconds)
data = [0.2 * min(1, i / 400, (n - i) / 400) * sum(math.sin(2 * math.pi * hz * h * i / rate) / h for h in range(1, 6)) for i in range(n)]
with wave.open(path, "wb") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(rate)
    w.writeframes(struct.pack("<%dh" % n, *(int(v * 32767) for v in data)))
PY
}
# project <name> <seconds>: one A3 note filling the file.
project() {
    tone "$work/$1.wav" "$2" 220
    {
        printf 'MELOTUNE 1\nrate 44100\na4 440\nscale 0 0 0\nmeter 4\ntempo 0 120 0\n'
        printf 'track 0 0 0 0 1 440\nname t\nfile %s.wav\nsound 0%s\n' "$1" "$(printf ' 0%.0s' {1..16})"
        printf 'note 1 0 %d -1 57 0.14 0 %s 57 1 1 0 0 0 0 0 0 0\nend\n' "$((44100 * $2))" "$2"
    } >"$work/$1.mtp"
}

window=""
find_window() {
    window=$(xdotool search --name '^MeloTune v' 2>/dev/null | head -n 1) || true
    [[ -n $window ]]
}
launch() {
    "$bin" "$1" >"$work/app.log" 2>&1 &
    app_pid=$!
    window=""
    for _ in $(seq 200); do find_window && break; sleep 0.1; done
    [[ -n $window ]] || fail "no window"
    sleep 1.5
    xdotool windowfocus --sync "$window" 2>/dev/null || true
}
quit() {
    kill "$app_pid" 2>/dev/null || true
    wait "$app_pid" 2>/dev/null || true
    app_pid=""
}
key() {
    xdotool key --clearmodifiers "$@"
    sleep 0.2
}
capture() {
    parec -d card.monitor --rate=44100 --channels=1 --format=s16le --latency-msec=50 "$work/$1.raw" &
    rec_pid=$!
    sleep 0.5
}
end_capture() {
    kill "$rec_pid" 2>/dev/null || true
    wait "$rec_pid" 2>/dev/null || true
    rec_pid=""
}
# heard <file>: one line per 0.1 s of sound: its pitch in Hz, or 0 for silence.
heard() {
    python3 -I - "$work/$1.raw" <<'PY'
import struct, sys
raw = open(sys.argv[1], "rb").read()
x = struct.unpack("<%dh" % (len(raw) // 2), raw[: len(raw) // 2 * 2])
rate = 44100
for s in range(0, len(x) - 4410, 4410):
    seg = x[s : s + 4410]
    if sum(v * v for v in seg) / len(seg) < 200 ** 2:
        print(0)
        continue
    def score(lag):
        a = sum(seg[i] * seg[i + lag] for i in range(0, 2000, 2))
        return a / (sum(seg[i + lag] ** 2 for i in range(0, 2000, 2)) ** 0.5 + 1e-9)
    print(round(rate / max(range(100, 240), key=score)))
PY
}

# 1. An edit made during playback is heard without stopping.
project long 12
launch "$work/long.mtp"
key ctrl+a
capture live
key space
sleep 3
for _ in 1 2 3 4; do xdotool key Up; done
sleep 3
key space
end_capture
quit
heard live | python3 -I -c '
import sys
v = [int(x) for x in sys.stdin]
on = [i for i, f in enumerate(v) if f]
assert on, "nothing was played"
part = v[on[0] + 1 : on[-1]]
assert 0 not in part, "playback was interrupted: %s" % v
assert any(abs(f - 220) < 4 for f in part[:10]), "original pitch not heard: %s" % v
assert all(abs(f - 277) < 6 for f in part[-10:]), "edit not heard: %s" % v
' || fail "live edit"

# 2. Turning Loop on during playback takes effect at once.
project short 2
launch "$work/short.mtp"
capture loop
key space
sleep 0.8
key ctrl+l
sleep 5
heard loop | tail -n 8 | grep -qv '^0$' || fail "Loop switched on while playing was ignored"
key space
end_capture
quit

# 3. Recording: notes stay on screen while the backing track loops, and the
#    take becomes a track.
launch "$work/short.mtp"
key ctrl+l
tone "$work/sing.wav" 12 330
key ctrl+r
# Silence first, so the notes lie well past the backing track's 2 seconds.
sleep 4
paplay -d card "$work/sing.wav" >/dev/null 2>&1 &
play_pid=$!
sleep 2
key space
sleep 2
# Red pixels of the take's notes, in several frames.
for shot in 1 2 3 4 5; do
    import -window root "$work/shot.png"
    red=$(convert "$work/shot.png" -fill black +opaque '#EB5A50' -fill white -opaque '#EB5A50' \
        -format '%[fx:int(mean*w*h)]' info:)
    ((red > 500)) || fail "the take's notes left the screen (frame $shot: $red red pixels)"
    sleep 0.3
done
key space
key ctrl+r
sleep 3
key ctrl+s
for _ in $(seq 100); do
    (($(grep -c '^track ' "$work/short.mtp") == 2)) && break
    sleep 0.1
done
(($(grep -c '^track ' "$work/short.mtp") == 2)) || fail "the recording was not added and saved"
quit
echo "Audio test passed"
