# MeloTune User Guide v1.4.0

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

## Tools (keys 1-9 and 0 pick the first ten)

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
| Handles | Drag inside a note: one side stretches, the other squeezes. Double-click a handle removes it |
| Vol glide | Drag right: the level arrives gradually from the previous note's |
| Fmt glide | Drag right: the formant arrives gradually from the previous note's |
| Magnify | Drag a box to zoom into it. Click: in. Alt-click: out. Double-click: fit |

Formant, vibrato and drift need the Melodic or Polyphonic algorithm; glide, vol glide
and fmt glide need Melodic. A glide needs a note that ends just before. On Polyphonic tracks, glue only rejoins notes that you split.
Pasted copies glue only when they follow on in both the recording and the timeline.

The panel on the right edits the same values numerically. Press **Enter** or click
elsewhere to apply. With several notes selected, **Pitch** and **Start** move them
together and keep their spacing; the other boxes set every note to the typed value.

## Selecting

Click a note, Ctrl/Shift-click to add, or drag a box. A box reaches across every
visible track. Macros act on the selection, or on the whole active track if nothing
is selected.

## Copy, paste and delete

- **Ctrl+C / Ctrl+X** copy or cut the selected notes. **Ctrl+V** pastes at the playhead
  (on the grid when *Time snap* is on), each note into the track it came from.
- A pasted note plays **on top of** whatever is already there.
- **Delete** silences a note. **Edit > Restore deleted notes** brings back all deleted
  notes of the active track.

## Macros

- **Correct Pitch (Ctrl+1):** pitch-center and drift strength; snap to chromatic,
  scale or chord grid. Percussive and Universal tracks are left alone.
  *Skip if within (cents)* leaves notes that are already close exactly as recorded.
  Back-to-back notes sung within 25 cents of each other go to the same pitch, decided
  by the longer one. A note sung near halfway between two semitones can still go the
  wrong way: check it and nudge with the arrow keys.
- **Quantize Time (Ctrl+2):** to the tempo grid, or to note starts of a reference track
  (matches within 0.3 s).
- **Leveling (Ctrl+3):** raise quiet notes and lower loud ones.
- **Shift pitch by cents (Ctrl+4):** type a number; 100 cents is one semitone, negative
  is down. It moves the selected notes, or the whole active track if none are selected.

**Natural-sounding by default:** Correct Pitch opens with *Skip if within* 20 cents and
drift 40%, so notes already close stay exactly as sung. For a harder sound set it to 0
and raise drift. The command line keeps 0 and 50 unless you pass `--tolerance` and
`--drift`.

## Song

- **Chord track:** click the gold lane to add, change or remove a chord, or use
  **Song > Detect chords**. Set *Pitch snap* to *Chord Grid* to snap to chord tones.
- **Key, scale and tuning:** equal, just, Pythagorean or meantone; A4 from 415 to 466 Hz.
- **Custom scale:** tick the notes that belong and give each an offset of up to 100 cents.
  It starts from the scale in use. The project keeps one custom scale; pick *Custom* to use it.
- **Tempo and time signature:** sets tempo (sudden or gradual) and beats per bar from the
  playhead's bar. *Audio: Stays where it is* moves only the grid and MIDI timing;
  *Stretches with the tempo* moves and stretches the notes with it.
- **Set bar 1 at playhead:** lines the grid up with the music without moving the audio.
  MIDI export keeps note times exact by giving the lead-in its own tempo, which can read
  very high when bar 1 is only just after the start.
- **Assign beat at playhead:** say which bar and beat you are hearing; the tempo leading
  to it is worked out. Repeat later in the song to follow a free performance.
- **Auto Stretch track to tempo:** fits the active track, recorded at another tempo, to
  the song's. It assumes the track's first beat is at its start, and replaces any timing
  edits on that track.
- **Sound Editor:** harmonic levels 1-16 and a tilt control for the active track.

## Transport and files

- Edits made while playing are heard after a moment, without restarting.
- Click the ruler to place the playhead; drag it to set a loop range; **Ctrl+L** loops.
- **Space** plays and stops. Press it **twice quickly** to stop and return to the first note.
- **Record (Ctrl+R)** adds a new track (10 minute limit); see *Recording* below.
- Projects (`.mtp`) store edits and refer to your WAV files. Keep them together.
  Recordings are written beside the project when you save, and so is a copy of any
  source file that has since been moved or deleted.
- 16- and 24-bit export clips above full scale; the status bar tells you when it did.
- Only open projects you trust: they name audio files to read from your disk.

## Recording

**Set up once** in **Transport > Audio input**:

1. Pick the device. Press **Refresh** after plugging one in.
2. Pick the input. *Automatic* suits most mics. On an interface you can name the exact
   input, or mix a pair.
3. Leave the sample rate on *Automatic* unless you need a particular one.
4. Speak or sing and watch the meter. Aim for peaks around -12 to -6 dB; set the gain
   on the mic or interface itself.

**While recording**, the notes you sing appear in red and the playhead moves with them.
This preview is rough; the full analysis runs when you stop. Wait until the meter shows
**REC** before you perform. The meter turns red
on clipping. Afterwards MeloTune warns if the take is silent, very quiet, clipped or
has gaps. If the device is unplugged, what was captured is kept.

**Which device to pick**

- Windows: pick the mic or interface by name. If a take is silent, allow microphone
  access for desktop apps in Windows privacy settings.
- Linux: *System default* works for most mics. For an interface with several inputs,
  pick its entry marked *direct*; the system default may mix inputs together. If the
  direct entry is busy, another program or the sound server is using it.

Not supported: ASIO drivers, hearing yourself through MeloTune (use your interface's
direct monitoring) and latency-corrected overdubbing.

## Progress and Cancel

Loading, saving, analysis, export and playback preparation show a progress bar at the bottom.
**Cancel** stops the job and leaves your project as it was. A new recording's analysis
has no Cancel button, so the take cannot be lost that way.

## Autosave and recovery

While there are unsaved changes, MeloTune keeps a recovery copy: every 30 seconds and
right after each recording. Saving, discarding or a normal exit removes it. After a
crash, start MeloTune without a file name and choose **Restore**, **Later** or
**Discard**; then save to keep the work. The copy includes unsaved recordings and is
stored in your own user folder. It is a safety net, not a substitute for saving.

## Shortcuts

**F1** (**Help > Commands and shortcuts**) lists every command. Type to search, then
**Run**, **Set key**, **Clear key** or **Reset all**. A key given to one command is taken
from the one that had it. Space, arrows, Esc and plain digits are fixed. On macOS, read
**Ctrl** as **Command**; F1 may need the Fn key.

Defaults:

| Keys | Action |
| --- | --- |
| Space | Play / stop; twice: back to the first note |
| F1 | Commands and shortcuts |
| Ctrl+C / X / V, Delete | Copy / cut / paste / delete notes |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+N / O / S / Shift+S | New / open / save / save as |
| Ctrl+I / E / Q | Import / export WAV / quit |
| Ctrl+A / M / K / J | Select all / mute / split at playhead / glue |
| Ctrl+1 / 2 / 3 / 4 | Correct Pitch / Quantize / Leveling / shift by cents |
| Ctrl+F | Fit view |
| Arrows | Nudge pitch or time (Shift: 10 cents) |
| Wheel | Scroll pitch; Shift: time; Ctrl: zoom time; Alt: zoom pitch |
| Alt while dragging | Ignore snapping |

## Command line

```sh
melotune analyze take.wav
melotune tune take.wav tuned.wav --key A:minor --center 80 --drift 50
melotune tune take.wav tuned.wav --tolerance 20   # fix only notes over 20 cents out
melotune tune take.wav up.wav --center 0 --drift 0 --shift 15
melotune midi take.wav take.mid
```
