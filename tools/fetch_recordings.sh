#!/bin/sh
# Fetches openly licensed recordings for tests/recordings.rs (needs curl, ffmpeg).
# The audio is not committed. Source and credits: https://github.com/librosa/data
#   sorohanro solo-trumpet-06 (Mihai Sorohan)        CC BY 3.0
#   LibriSpeech 198-209-0000, 5703-47212-0000        CC BY 4.0
#   Vibe Ace (Kevin MacLeod)                         CC BY 3.0
#   Choice, drum and bass (Admiral Bob)              CC BY-NC
#   Sweet waltz (Setuniman)                          CC BY-NC 3.0
set -eu
dir=${1:?usage: fetch_recordings.sh <folder>}
mkdir -p "$dir"
base=https://raw.githubusercontent.com/librosa/data/main/audio
for name in sorohanro_-_solo-trumpet-06 198-209-0000 5703-47212-0000 Kevin_MacLeod_-_Vibe_Ace \
    admiralbob77_-_Choice_-_Drum-bass 147793__setuniman__sweet-waltz-0i-22mi; do
    [ -f "$dir/$name.wav" ] && continue
    tmp=$(mktemp "$dir/.fetch.XXXXXX")
    curl --fail --silent --show-error --location --max-time 120 --max-filesize 20000000 \
        -o "$tmp" "$base/$name.hq.ogg"
    ffmpeg -nostdin -loglevel error -y -f ogg -i "$tmp" -c:a pcm_s16le -f wav "$dir/$name.wav"
    rm -f "$tmp"
done
echo "recordings ready in $dir"
