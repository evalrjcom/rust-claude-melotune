# MeloTune Developer Guide v1.4.0

## Layout

| Path | Contents |
| --- | --- |
| `src/melotune_v1.4.0.rs` | Binary entry point and CLI |
| `src/lib.rs` | Headless core |
| `src/analysis.rs` | YIN, segmentation, onsets, multi-pitch separation, tempo, chords |
| `src/render.rs` | PSOLA / WSOLA resynthesis, Sound Editor filter, mix |
| `src/live.rs`, `src/ui/playback.rs` | Swappable playback buffer; following edits while playing |
| `src/dsp.rs` | FFT, STFT, WSOLA, resampler |
| `src/model.rs` | Project, notes, undo |
| `src/progress.rs` | Progress, cancel and the thread-splitting `parallel_map` |
| `src/ring.rs` | Lock-free queue between the input callback and the recorder |
| `src/recovery.rs`, `src/ui/autosave.rs` | Recovery folders; when to autosave and restore |
| `src/input.rs` | Channel picking, meter, take checks, saved input, device names |
| `src/ui/audio.rs`, `src/ui/input_ui.rs` | cpal streams; Audio input window and meter |
| `src/music.rs` | Scales, tunings, chords, tempo and signature map |
| `src/shortcuts.rs`, `src/ui/commands.rs` | Key bindings and `shortcuts.cfg`; command list and custom scale windows |
| `src/macros.rs`, `midi.rs`, `wav.rs`, `project.rs`, `demo.rs` | As named |
| `src/ui.rs`, `src/ui/` | FLTK window, editor widget, dialogs, cpal audio |

Dependencies are only `fltk` and `cpal`.

## Invariants

- Notes keep their source sample range forever; every edit is a separate field.
- An unedited track renders bit-for-bit identical to its source, and an inaudible
  edit changes it only inaudibly (tested).
- A crossfade is never wider than half of either neighbouring segment.
- Nothing is written over a track's source file (`project::guard_source`).
- `State::change` records an undo step only when `Project::same_content` is false.
- Polyphonic: `residual + sum(voices) == source`.
- The audio input and output callbacks take no locks and do not allocate.
- Thread count never changes results: `parallel_map` returns items in order.
- A cancelled job returns `None` or `model::CANCELLED` and leaves the project alone.
- Autosave writes a clone of the project and only inside its own private folder.
- File writes go through `project::atomic_write`.
- Untrusted input (WAV, `.mtp`) is size-limited, range-checked and finite-checked.

## Notes, copies and time (v1.3.0)

- Original notes partition their source, and the audio between them follows them. So a
  deleted original stays as a silent note (`deleted`), and a copy (`pasted`) is left out
  of that tiling and added on top.
- `Note::handles` is a rising piecewise-linear map between source and note position
  (`src_fraction` / `out_fraction`). A handle that has not moved changes nothing.
- `TempoMap` holds tempo points, signature changes and the time of beat 0.
  `Project::retime` keeps musical positions; assigning `Project::tempo` leaves audio put.
- New `.mtp` lines (`handles`, `glides`, `flags`, `custom`, `signature`, `offset`) are
  written only when used.
- `shortcuts.cfg` sits in `recovery::data_dir()`; unreadable entries are ignored.

## macOS

CI builds both Apple targets, joins them with `lipo`, signs ad hoc and zips
`MeloTune.app` (`tools/package_macos.sh`). It runs the tests and checks that the demo
window stays open for 20 s. Not notarised. The runner is Intel (`macos-15-intel`, retired
by GitHub in 2027), so the Apple-silicon half is built but never run in CI.

## Threads

The UI thread owns all state. Loading, analysis, export and playback rendering run on a
worker that receives a cheap `Project` clone (audio is `Arc`) and posts a `Job` back.
Editing is disabled while a worker runs; each job gets a fresh `Monitor`.
Saving and key, chord and tempo detection also use a worker and return a closure
(`Job::Apply`) to run on the UI thread.
Recording adds a collector thread, which also tracks pitch for the live view, and
autosave writes on a short-lived thread. Never hold a `RefCell` borrow across a
dialog: dialogs run a nested event loop that redraws.

## Pitch shifting

PSOLA in `render.rs`. What keeps it clean:

- `pitch_marks` follows each voiced stretch by waveform likeness, over the whole
  source, so marks sit at the same point of every cycle and all notes agree on them.
  Picking each cycle's highest sample made marks jump between peaks.
- Grain spacing is the source cycle divided by the wanted ratio, and a voiced stretch
  starts on a source mark, so a near-zero edit rebuilds the original.
- The shift is the difference between the wanted and analysed pitch curves.
- A note continues the previous note's grain positions across their crossfade.
- Unvoiced holes of up to 30 ms are bridged.
- Breath (the noisy part above 3.5 kHz) is set aside before shifting and added back
  at its source time, so it does not turn into a buzz.
- Where two joined notes are corrected by different amounts, the correction ramps
  across the join (45 ms each side) instead of stepping.

## Render cache and live playback (v1.4.0)

`render::RenderCache` keeps, per source, the analysis for shifting, each note's clip
and the finished track. A clip is reused only if the note, both neighbours, its
margins and the grain positions it started from are all equal, so cached output is
bit-identical to a fresh render (tested with random edits). Entries are found by the
audio `Arc`, held weakly. The cache and the two playback buffers cost several times
the audio's size in memory.

While playing, `ui/playback.rs` renders a changed project on its own thread and
publishes it to `live::Swap`, which cross-fades the callback to it without locks.
A song that outgrows the reserved space restarts at the playhead.

Undo keeps one copy of each unchanged note, shared between steps.

## Window tests

`tools/gui_test.sh target/release/melotune` drives the real window under Xvfb with
xdotool and checks saved files and the title. CI runs it on Linux. It covers editing,
saving, undo/redo, shift by cents, Correct Pitch, key detection and reopening.

`tools/gui_audio_test.sh` does the same for sound, on a private PulseAudio card: an
edit heard during playback, Loop switched while playing, and recording over a backing
track. It also needs `pulseaudio`, `pulseaudio-utils`, `libasound2-plugins` and
ImageMagick. Real hardware is still untested.

## Recording

The input callback converts each frame to `f32` and calls `input::feed`, which meters it
and queues one value (chosen input or pair) or the whole frame (*Automatic*) in the
ring. The collector thread builds the mono take; *Automatic* mixes the inputs within
20 dB of the loudest, keeping at most 8 that exceeded -60 dBFS.

- Linux `plughw:` devices claim any format, so the matching `hw:` device is probed for
  the real input count and rates, then closed before the stream opens.
- A device is considered gone when frames stop arriving (0.5 s after a reported error,
  2 s without one, 5 s before the first frame).
- Windows: the capture stream asks for 200 ms (`input::windows_capture_frames`),
  falling back to the library default (the system minimum, which left breaks in takes).
- The saved choice is `recording.cfg` in the data folder (parsed defensively).
- A Flex gives a re-shown widget no place until `layout()`: use `App::show_footer`.
- Space is play/stop: main-window buttons, menus and the scrollbar must call
  `clear_visible_focus()`, or a focused one takes the key.

Testing without hardware: PulseAudio null sinks as inputs, plus ALSA `pcm` entries with
a `hint` section in `~/.asoundrc` to make extra devices appear. The Windows builds run
under Wine against the same sinks; record a steady sine and look for jumps in the take.

## Recovery folders

`$XDG_STATE_HOME/melotune/recovery` (default `~/.local/state`), `%LOCALAPPDATA%\MeloTune`
on Windows, `~/Library/Application Support/MeloTune` on macOS. One folder per running
program, held by a file lock; an unlocked folder with `recovery.mtp` is offered at start.

## Real recordings

```sh
sh tools/fetch_recordings.sh /tmp/recordings    # needs curl and ffmpeg
MELOTUNE_RECORDINGS=/tmp/recordings cargo test --release --test recordings -- --ignored --nocapture
```

The audio keeps its own licences (some non-commercial) and is not committed. The run
asserts bit-exact unedited output, inaudible tiny edits and finite samples. It also
prints how many notes read back 2 semitones higher after a +2 shift (v1.1.0: from
6/9 on trumpet and 68/128 on a waltz up to 19/21 on speech). That number is a report,
not a pass mark: it mixes detector and resynthesis errors and has no ground truth.

## Releasing

A version bump changes all of these together (a test enforces most of them):
`Cargo.toml`, `lib.rs` `VERSION`, the entry file's name and header and help text,
`README.md`, `CHANGELOG.md`, and both guide file names and titles.

Merging that to `main` publishes the release: no manual tag. `tools/publish_release.sh`
takes the version from `Cargo.toml` and the notes from that version's `CHANGELOG.md`
section, uploads to a draft, then publishes. A version that is already published is
left alone, so ordinary merges release nothing. Binary names follow the version.

## Audit notes (v1.4.0)

- On a sung recording (Vocadito 10, CC BY 4.0, not in this repository) pitch
  detection agreed with librosa's pYIN to a median 6 cents with no octave errors.
  It showed Correct Pitch splitting one held pitch across two semitones; fixed.
- A single singer-wide tuning offset was tried on it and rejected: low and high notes
  were off in different directions, so the offset moved a good note to the wrong one.
- Found by the window test: a background job left the keyboard in an inspector text
  box, so Ctrl+Z and the arrows did nothing afterwards. Focus now returns to the editor.
- Cancel during detection applied the result anyway; it now changes nothing.

## Audit notes (v1.3.1)

Fixes are listed in `CHANGELOG.md` and marked `// v1.3.1:`. Library fixes have tests at
the end of `tests/core.rs`, with seeded random editing (render, save, reload) and damaged
project files. GUI fixes have no automated test. `Track::rendered_len` is the single
definition of a track's length; it is capped, which bounds but does not remove the memory
a crafted project can ask for.

## Audit notes (v1.0.1)

Fixes are listed in `CHANGELOG.md` and marked `// v1.0.1:` in the code. The main
library fixes have regression tests at the end of `tests/core.rs`. Without an automated
test: all GUI and command-line fixes, de-essing level, split attack, the resample limit
and the `rate` line check.

Open items:

- The GUI, recording and autosave timing have no automated test.
- Some per-note work cannot be cancelled mid-way.
- Tempo, key and chord detection and project save run on the UI thread.
- Undo snapshots copy all note lists (100 steps).
- Polyphonic detection is capped at 4000 notes per track.
- Moving the first or last note slides the lead-in or tail rather than stretching it.

## Audit notes (v1.0.0)

Fixed before release: project reload after an A4 change or removal of the first
track; Windows verbatim paths rejected on load; opening a FIFO could hang; CLI could
overwrite its input; pitch macro touched percussion; polyphonic overtone ghost notes;
inverted scroll wheel.
