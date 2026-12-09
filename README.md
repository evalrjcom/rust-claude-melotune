# MeloTune v1.4.0

A note-based pitch and time editor written in Rust with an FLTK interface,
modelled on the published feature set of Melodyne 5 studio.

MeloTune is an independent project with its own code. It is not affiliated with
or endorsed by Celemony. Melodyne is a trademark of Celemony Software GmbH.

## Build and run

```sh
# Needs Rust 1.89 or newer. Debian/Ubuntu build packages:
sudo apt install build-essential cmake libasound2-dev libx11-dev libxext-dev libxft-dev \
  libxinerama-dev libxcursor-dev libxfixes-dev libxrender-dev libfontconfig1-dev \
  libpango1.0-dev libgl1-mesa-dev libglu1-mesa-dev

cargo run --release -- --demo     # built-in three-track session
cargo run --release -- take.wav   # open your own audio
cargo test --release
```

macOS (11 or newer): `cargo run --release -- --demo`. The released app is one build for
Apple silicon and Intel. It is not notarised, so open it the first time with
right-click > Open, or **System Settings > Privacy & Security > Open Anyway**.

Windows: `cargo build --release --no-default-features` (needs CMake and MSVC or MinGW).
For a static MSVC binary add `--features static-crt` and `RUSTFLAGS=-C target-feature=+crt-static`.
When a new version reaches `main`, GitHub Actions tags it and publishes a release with
Linux, MSVC, MinGW and macOS builds.

## Feature status

| Melodyne studio feature | MeloTune v1.4.0 |
| --- | --- |
| Melodic algorithm, sibilant detection | Yes |
| Percussive, Percussive Pitched, Universal | Yes (onset based) |
| Polyphonic (DNA) | **Approximate**: harmonic-mask separation, up to 6 voices |
| Pitch, vibrato, drift, glide tools | Yes |
| Formant, amplitude, fade, sibilant, attack tools | Yes |
| Amplitude and formant transitions | Yes |
| Timing and note separation | Yes (move, stretch, split, glue) |
| Time handles inside a note | Yes |
| Copy, cut, paste and delete notes | Yes, within the track they came from |
| Correct Pitch, Quantize Time, Leveling macros | Yes, across tracks; plus shift by cents |
| Quantize to a reference track | Yes |
| Multitrack and multitrack note editing | Yes, up to 64 tracks |
| Chord Track, chord recognition, Chord Grid | Yes |
| Scales and tunings | Yes: presets and a custom scale editor (12 semitone steps) |
| Tempo detection, assignment, Auto Stretch | Partial: one detected tempo per track |
| Time signature changes | Yes (beats per bar; quarter-note beat) |
| Sound Editor | Partial: 16 harmonic levels and spectral tilt |
| Audio-to-MIDI | Yes |
| Standalone playback and recording | Yes |
| Mic, USB mic and interface selection, input meter | Yes |
| VST3 / AU / AAX plug-in, ARA 2 | **No** |
| Shortcut search and customisation | Yes (one set; no switchable sets) |
| Magnify tool | Yes |
| macOS | Yes, built by CI and started on Intel; not yet tried by hand |

## Known limits

- Audio is processed in **mono**; stereo files are down-mixed and a take is one track.
- Recording uses the system's audio layer (ALSA / PipeWire / PulseAudio, Windows
  WASAPI). No ASIO, no input monitoring and no latency-compensated overdubbing.
- Recording was tested with virtual devices, not with physical hardware.
- The macOS app has not been used on a real Mac: sound, recording and keys are unchecked.
- WAV only, up to 30 minutes and 512 MiB per file.
- Edits made during playback are heard after a short re-render, not instantly.
- Natural-sounding correction is signal processing, not a neural vocoder; large shifts
  can still sound processed.
- Polyphonic results are well below commercial quality; octave doublings can merge.
- Checked on synthetic audio and seven openly licensed recordings (speech, trumpet,
  music, drums and one short sung vocal). Judge sound quality on your own material.
- Pitch detection can drop an octave on some notes and find false low notes in speech.

## Documentation

- [User guide](docs/MeloTune_User_Guide_v1.4.0.md)
- [Developer guide](docs/MeloTune_Developer_Guide_v1.4.0.md)
- [Changelog](CHANGELOG.md)
