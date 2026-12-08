# Changelog

## 1.0.1 - 2026-12-08

Audit release. Changed code is marked `// v1.0.1:` in the source.

### Data safety

- Saving a project or exporting MIDI can no longer overwrite a track's audio file.
- Saving works when a source file has been moved or deleted (a new copy is written).
- Adding a missing extension now asks before replacing an existing file.
- Quitting asks before dropping a recording or unfinished job; the 64-track limit
  is checked before recording starts.
- Audio added alongside an opened project is marked unsaved.

### Audio

- Separating a note no longer counts as a timing edit and time-stretches nothing.
- Editing a polyphonic note no longer cuts off its start and end.
- Crossfades around very short gaps no longer dip in level.
- De-essing a pitch-shifted note no longer changes its overall level.
- A split note's second half no longer repeats the attack shaping.

### Editor

- Arrow-key nudging and Escape work (the note editor never took keyboard focus).
- Number boxes apply on Enter or focus loss (typing `0.5` produced `0.010.5`).
- Pitch and Start boxes move a multi-note selection together.
- Double-click with the Split tool glues instead of leaving a cut.
- Dragging a loop range during playback works.
- Actions that change nothing no longer add undo steps.
- WAV export runs in the background and reports clipping.

### Files and command line

- MIDI: overlapping same-pitch notes and long non-ASCII track names are correct.
- Projects: chords load in time order; oversized sample-rate conversion is refused.
- CLI: no panic on a closed pipe; options may come anywhere; unknown options and
  out-of-range percentages are errors; non-UTF-8 paths work.

## 1.0.0 - 2026-12-07

First release.

- Five detection algorithms, multitrack note editor, twelve tools.
- Correct Pitch, Quantize Time and Leveling macros.
- Chord track, chord grid, key/tempo detection, tempo map, Sound Editor.
- WAV import/export, MIDI export, `.mtp` projects, playback and recording.
- Headless `analyze`, `tune` and `midi` commands.
