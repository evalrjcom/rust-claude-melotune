# MeloTune User Guide v1.0.1

## Quick start

1. `melotune --demo`, or **File > Import audio** and pick an algorithm.
2. Each note appears as a blob: height is pitch, width is time, thickness is level.
   The white line is the pitch curve. Pale parts are sibilants.
3. Drag blobs, or run **Macros > Correct Pitch**.
4. Press **Space** to listen, **Ctrl+E** to export.

Your source files are never modified. All edits are non-destructive.

## Choosing an algorithm

| Algorithm | Use for |
| --- | --- |
| Melodic | Lead vocals, solo instruments |
| Polyphonic | Chords: piano, guitar, stacked voices (approximate) |
| Percussive | Drums and loops |
| Percussive Pitched | Tuned percussion, 808s |
| Universal | Full mixes: timing and overall pitch of segments |

Right-click a track to change it. This re-detects notes and drops that track's note edits.

## Tools (keys 1-9 and 0; Attack and Split by button)

| Tool | Action |
| --- | --- |
| Main | Drag up/down: pitch. Left/right: time. Right edge: stretch. Double-click: snap |
| Pitch | Fine pitch in cents |
| Vibrato | Scale vibrato |
| Drift | Scale slow pitch drift |
| Glide | Slide in from the previous note |
| Formant | Shift vocal character without changing pitch |
| Level | Note volume; double-click mutes |
| Fade | Left half: fade-in. Right half: fade-out |
| Time | Edges stretch, middle moves |
| Sibilant | Reduce or boost "s" sounds |
| Attack | Harder or softer note onset |
| Split | Click to cut; double-click to glue to the next note |

Formant, vibrato and drift need the Melodic or Polyphonic algorithm; glide needs
Melodic. On Polyphonic tracks, glue only rejoins notes that you split.

The panel on the right edits the same values numerically. Press **Enter** or click
elsewhere to apply. With several notes selected, **Pitch** and **Start** move them
together and keep their spacing; the other boxes set every note to the typed value.

## Selecting

Click a note, Ctrl/Shift-click to add, or drag a box. A box reaches across every
visible track. Macros act on the selection, or on the whole active track if nothing
is selected.

## Macros

- **Correct Pitch (Ctrl+1):** pitch-center and drift strength; snap to chromatic,
  scale or chord grid. Percussive and Universal tracks are left alone.
- **Quantize Time (Ctrl+2):** to the tempo grid, or to note starts of a reference track
  (matches within 0.3 s).
- **Leveling (Ctrl+3):** raise quiet notes and lower loud ones.

## Song

- **Chord track:** click the gold lane to add, change or remove a chord, or use
  **Song > Detect chords**. Set *Pitch snap* to *Chord Grid* to snap to chord tones.
- **Key, scale and tuning:** equal, just, Pythagorean or meantone; A4 from 415 to 466 Hz.
- **Tempo:** the editor sets a sudden or gradual change at the playhead's bar. It moves
  the grid and MIDI timing, not the audio.
- **Sound Editor:** harmonic levels 1-16 and a tilt control for the active track.

## Transport and files

- Click the ruler to place the playhead; drag it to set a loop range; **Ctrl+L** loops.
- **Record (Ctrl+R)** adds a new track from the default input (10 minute limit).
- Projects (`.mtp`) store edits and refer to your WAV files. Keep them together.
  Recordings are written beside the project when you save, and so is a copy of any
  source file that has since been moved or deleted.
- 16- and 24-bit export clips above full scale; the status bar tells you when it did.
- Only open projects you trust: they name audio files to read from your disk.

## Shortcuts

| Keys | Action |
| --- | --- |
| Space | Play / stop |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+N / O / S / Shift+S | New / open / save / save as |
| Ctrl+I / E / Q | Import / export WAV / quit |
| Ctrl+A / M / K / J | Select all / mute / split at playhead / glue |
| Ctrl+F | Fit view |
| Arrows | Nudge pitch or time (Shift: 10 cents) |
| Wheel | Scroll pitch; Shift: time; Ctrl: zoom time; Alt: zoom pitch |
| Alt while dragging | Ignore snapping |

## Command line

```sh
melotune analyze take.wav
melotune tune take.wav tuned.wav --key A:minor --center 80 --drift 50
melotune midi take.wav take.mid
```
