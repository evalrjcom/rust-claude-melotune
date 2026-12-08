# MeloTune Developer Guide v1.0.0

## Layout

| Path | Contents |
| --- | --- |
| `src/melotune_v1.0.0.rs` | Binary entry point and CLI |
| `src/lib.rs` | Headless core |
| `src/analysis.rs` | YIN, segmentation, onsets, multi-pitch separation, tempo, chords |
| `src/render.rs` | PSOLA / WSOLA resynthesis, Sound Editor filter, mix |
| `src/dsp.rs` | FFT, STFT, WSOLA, resampler |
| `src/model.rs` | Project, notes, undo |
| `src/music.rs` | Scales, tunings, chords, tempo map |
| `src/macros.rs`, `midi.rs`, `wav.rs`, `project.rs`, `demo.rs` | As named |
| `src/ui.rs`, `src/ui/` | FLTK window, editor widget, dialogs, cpal audio |

Dependencies are only `fltk` and `cpal`.

## Invariants

- Notes keep their source sample range forever; every edit is a separate field.
- An unedited track renders bit-for-bit identical to its source.
- Polyphonic: `residual + sum(voices) == source`.
- The audio output callback takes no locks and does not allocate.
- File writes go through `project::atomic_write`.
- Untrusted input (WAV, `.mtp`) is size-limited, range-checked and finite-checked.

## Threads

The UI thread owns all state. Loading, analysis and playback rendering run on a
worker that receives a cheap `Project` clone (audio is `Arc`) and posts a `Job` back.
Editing is disabled while a worker runs. Never hold a `RefCell` borrow across a
dialog: dialogs run a nested event loop that redraws.

## Releasing

A version bump changes all of these together (a test enforces most of them):
`Cargo.toml`, `lib.rs` `VERSION`, the entry file's name and header and help text,
`README.md`, `CHANGELOG.md`, both guide file names and titles, and the artifact
names in `.github/workflows/build.yml`. Then tag `vX.Y.Z`.

## Audit notes (v1.0.0)

Fixed before release: project reload after an A4 change or removal of the first
track; Windows verbatim paths rejected on load; opening a FIFO could hang; CLI could
overwrite its input; pitch macro touched percussion; polyphonic overtone ghost notes;
inverted scroll wheel.

Open items: export and some analysis actions run on the UI thread, so long sessions
stall the window; undo snapshots copy all note lists (100 steps);
polyphonic detection is capped at 4000 notes per track.
