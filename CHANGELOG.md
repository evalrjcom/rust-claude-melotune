# Changelog

## 1.4.0 - 2026-12-08

### Added

- Edits are heard while playback runs; only what changed is rendered again.
- **Shift pitch by cents** (Ctrl+4, CLI `--shift`).
- **Skip if within (cents)** in Correct Pitch (CLI `--tolerance`).
- While recording, notes and a moving playhead are shown.
- Automated tests of the real window.

### Changed

- Correct Pitch now opens with *Skip if within* 20 cents and drift 40% (was no skip
  and 50%). The command line defaults are unchanged.
- Pitch-corrected audio sounds different from 1.3.1 by design: breath is kept out of
  the pitch shifter, and corrections of joined notes meet gradually.

### Performance

- Rendered notes and tracks are cached for playback and export.
- Saving and key, chord and tempo detection no longer freeze the window.
- Undo stores only the notes that changed.

### Fixed

- Keyboard shortcuts could stop working after a background job.
- Playing a backing track while recording scrolled the take's notes off screen.
- Switching Loop on or off during playback was ignored until the next start.
- Correct Pitch could push two back-to-back notes sung at the same pitch a semitone
  apart.

## 1.3.1 - 2026-12-08

### Fixed

- Moving or stretching the last note cut off the release or reverb after it.
- A copy pasted from the very start or end of a file could click.
- A glide with no previous note to come from still reprocessed the audio.
- **Assign beat** moved a beat assigned earlier, and deleted a tempo change at
  the assigned beat.
- MIDI export with a moved bar 1 had shifted note times.
- Changing only the time signature inside a tempo ramp bent the ramp; the tempo
  boxes lowered tempos above 300 BPM and bars over 12 beats on OK.
- Stretching beyond the timeline piled notes up; it is now refused.
- Pasting after changing A4 gave the wrong pitch, and on Polyphonic tracks could
  make a project that would not reopen.
- Gluing could join unrelated pasted copies.
- A project with too many notes could be saved but not opened.
- Quantizing to an empty reference track quantized to the tempo grid instead.
- The ruler did not thin out when zoomed far out with bar 1 moved.
- Exporting one track showed no progress and could not be cancelled.
- A custom scale with no notes was ignored without a message.

### Security

- A crafted project file could make rendering ask for many gigabytes of memory.
  Track length is now capped.

### Performance

- Faster edits of large selections, Sound Editor renders and chord-grid drawing.

## 1.3.0 - 2026-12-08

### Added

- **Handles** tool: stretch one part of a note and squeeze the rest.
- Copy, cut, paste and delete notes; **Edit > Restore deleted notes**.
- **Vol glide** and **Fmt glide**: level and formant arrive from the previous note.
- **Song > Custom scale**: choose the notes and their tuning in cents.
- Time signature changes at any bar.
- **Set bar 1 at playhead**, **Assign beat at playhead**, **Auto Stretch track to
  tempo**, and an option to stretch the audio when the tempo is edited.
- **Help > Commands and shortcuts** (F1): search, run and rebind any command.
- Press Space twice quickly to return to the first note.
- **Magnify** tool.
- macOS app (Apple silicon and Intel).

### Changed

- Tools have their own toolbar row, with a **Tools** menu.
- **Detect tempo** keeps time signatures and the position of bar 1.
- On macOS, Command takes the place of Ctrl.
- Projects that use the new features cannot be opened by older versions.

## 1.2.3 - 2026-12-08

### Fixed

- Correct Pitch and other pitch edits could add clicks, pops and static. The pitch
  shifter lost step with the waveform; it now follows every cycle, so an edited note
  stays close to the original sound.

## 1.2.2 - 2026-12-08

### Fixed

- Space now plays and stops after using a snap menu or a side button; it used to
  reopen it. On Windows this also happened right after launch.

## 1.2.1 - 2026-12-08

### Fixed

- Windows: recordings could contain short breaks, mostly in the first seconds,
  because the smallest possible capture buffer was used. MeloTune now asks for
  200 ms, and falls back to the system default if the driver refuses.

## 1.2.0 - 2026-12-08

### Recording

- **Transport > Audio input**: choose the microphone or interface, which input to
  record and the sample rate, with a live level meter. The choice is remembered.
- Audio interfaces: inputs are no longer all averaged together, which made a mic
  on one input much quieter. *Automatic* keeps only inputs that carry signal.
- Level meter and clip warning while recording; warnings for silent, very quiet,
  clipped or incomplete takes.
- Unplugging the device keeps the audio captured so far.
- A missing saved device is never replaced without asking.
- The meter says to wait until the input delivers audio, so first words are not lost.
- All sample formats of the audio library are accepted.

### Fixed

- The progress bar and Cancel button of 1.1.0 were hidden behind the menu bar for
  jobs started after launch.

## 1.1.0 - 2026-12-08

- Analysis and sample-rate conversion use all CPU cores. Results are identical to
  1.0.1; on a 2-core machine analysis of a 61 s file took about half the time.
- Long jobs show a progress bar and a Cancel button. A cancelled job changes
  nothing. Analysing a new recording cannot be cancelled.
- Autosave every 30 s and after each recording, with restore after a crash.
- Recording uses a lock-free buffer and reports any audio it had to drop.
- Pitch curves are cached instead of recalculated on every redraw (a small gain).
- Optional test run on openly licensed real recordings (`tools/fetch_recordings.sh`).
- A new version merged to `main` is tagged and released automatically.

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
