use melotune::analysis::{analyze, detect_chords, detect_tempo};
use melotune::model::{Algorithm, History, Project};
use melotune::wav::{self, Audio, Depth};
use melotune::{demo, macros, midi, music, project, render};
use std::path::PathBuf;

const SR: u32 = 44_100;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("melotune-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Two sung notes a gap apart.
fn two_notes() -> Audio {
    let mut s = vec![0.0; SR as usize * 2];
    demo::voice(&mut s, 0.1, 0.7, 57.0, 30.0, 0.4);
    demo::voice(&mut s, 1.0, 0.7, 62.0, -30.0, 0.4);
    Audio { sample_rate: SR, samples: s }
}

fn project_with(audio: Audio, alg: Algorithm) -> Project {
    let mut p = Project::default();
    p.add_track("t", None, audio, alg).unwrap();
    p
}

/// Pitch of the longest detected note in a rendered buffer.
fn measured(samples: Vec<f32>, from: f64, to: f64) -> f32 {
    let s = samples[(from * f64::from(SR)) as usize..(to * f64::from(SR)) as usize].to_vec();
    let (_, notes) = analyze(&Audio { sample_rate: SR, samples: s }, Algorithm::Melodic, 440.0);
    notes.iter().max_by_key(|n| n.src_end - n.src_start).expect("a note").pitch_orig
}

#[test]
fn detects_notes_and_pitch() {
    let p = project_with(two_notes(), Algorithm::Melodic);
    let n = &p.tracks[0].notes;
    assert_eq!(n.len(), 2, "{n:?}");
    assert!((n[0].pitch_orig - 57.3).abs() < 0.15, "{}", n[0].pitch_orig);
    assert!((n[1].pitch_orig - 61.7).abs() < 0.15, "{}", n[1].pitch_orig);
    assert!((n[0].start - 0.1).abs() < 0.05);
}

#[test]
fn legato_step_is_split_and_vibrato_is_not() {
    let mut s = vec![0.0; SR as usize * 2];
    demo::voice(&mut s, 0.1, 0.8, 60.0, 0.0, 0.4);
    demo::voice(&mut s, 0.86, 0.8, 64.0, 0.0, 0.4);
    let p = project_with(Audio { sample_rate: SR, samples: s }, Algorithm::Melodic);
    assert_eq!(p.tracks[0].notes.len(), 2, "{:?}", p.tracks[0].notes);
}

#[test]
fn unedited_render_is_bit_exact_for_every_algorithm() {
    let a = two_notes();
    for alg in Algorithm::ALL {
        let p = project_with(a.clone(), alg);
        assert_eq!(render::mix(&p), a.samples, "{alg:?}");
    }
}

#[test]
fn pitch_correction_moves_the_rendered_pitch() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
    macros::correct_pitch(&mut p, &ids, 1.0, 0.0, macros::Snap::Chromatic);
    assert_eq!(p.tracks[0].notes[0].pitch, 57.0);
    let out = render::mix(&p);
    assert!((measured(out.clone(), 0.0, 0.9) - 57.0).abs() < 0.15);
    assert!((measured(out, 0.9, 1.9) - 62.0).abs() < 0.15);
}

#[test]
fn large_shift_and_time_stretch() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let id = p.tracks[0].notes[1].id;
    p.edit(&[id], |n| {
        n.pitch = 69.0;
        n.length *= 1.5;
    });
    let out = render::mix(&p);
    assert!(out.len() >= (2.0 * f64::from(SR)) as usize);
    assert!((measured(out.clone(), 1.0, 2.0) - 69.0).abs() < 0.25);
    assert!(out.iter().all(|v| v.is_finite() && v.abs() < 2.0));
}

#[test]
fn mute_fade_and_gain() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let id = p.tracks[0].notes[0].id;
    p.edit(&[id], |n| n.muted = true);
    let out = render::mix(&p);
    let peak = |a: usize, b: usize| out[a..b].iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(peak(SR as usize / 4, SR as usize / 2) < 1e-4);
    assert!(peak(SR as usize * 12 / 10, SR as usize * 14 / 10) > 0.05);
}

#[test]
fn split_merge_and_undo() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let mut h = History::default();
    let id = p.tracks[0].notes[0].id;
    h.push(p.clone());
    let right = p.split_note(id, 0.4).expect("split");
    assert_eq!(p.tracks[0].notes.len(), 3);
    assert_ne!(right, id);
    assert!(p.merge_with_next(id));
    assert_eq!(p.tracks[0].notes.len(), 2);
    assert!(h.undo(&mut p));
    assert!(h.redo(&mut p));
    assert!(p.split_note(id, 50.0).is_none());
}

#[test]
fn polyphonic_finds_chord_and_edits_one_note() {
    let mut s = vec![0.0; SR as usize * 2];
    for m in [60.0, 64.0, 67.0] {
        demo::voice(&mut s, 0.2, 1.4, m, 0.0, 0.2);
    }
    let mut p = project_with(Audio { sample_rate: SR, samples: s }, Algorithm::Polyphonic);
    let found: Vec<i32> =
        p.tracks[0].notes.iter().filter(|n| n.length > 0.5).map(|n| n.pitch_orig.round() as i32).collect();
    for m in [60, 64, 67] {
        assert!(found.contains(&m), "missing {m} in {found:?}");
    }
    assert_eq!(detect_chords(&p)[0].name(), "C");
    let id = p.tracks[0].notes.iter().find(|n| n.pitch_orig.round() == 64.0).unwrap().id;
    p.edit(&[id], |n| n.pitch -= 1.0);
    assert!(render::mix(&p).iter().all(|v| v.is_finite()));
}

#[test]
fn quantize_and_level() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
    macros::quantize_time(&mut p, &ids, 2, 1.0, None);
    for n in &p.tracks[0].notes {
        let beats = p.tempo.seconds_to_beat(n.start) * 2.0;
        assert!((beats - beats.round()).abs() < 1e-9);
    }
    p.edit(&ids[..1], |n| n.rms *= 0.25);
    macros::level(&mut p, &ids, 1.0, 1.0);
    let n = &p.tracks[0].notes;
    let db = |i: usize| 20.0 * n[i].rms.log10() + n[i].gain_db;
    assert!((db(0) - db(1)).abs() < 0.5);
}

#[test]
fn tempo_is_detected_from_clicks() {
    let mut s = vec![0.0; SR as usize * 8];
    for k in 0..16 {
        for i in 0..400 {
            s[k * SR as usize / 2 + i] = if i % 7 < 3 { 0.6 } else { -0.6 };
        }
    }
    let bpm = detect_tempo(&Audio { sample_rate: SR, samples: s }).unwrap();
    assert!((bpm - 120.0).abs() < 2.0, "{bpm}");
}

#[test]
fn wav_round_trip_and_hostile_input() {
    let d = temp("wav");
    let a = two_notes();
    for depth in [Depth::Pcm16, Depth::Pcm24, Depth::Float32] {
        let f = d.join("a.wav");
        wav::write(&f, &a, depth).unwrap();
        let b = wav::read(&f).unwrap();
        assert_eq!(b.samples.len(), a.samples.len());
        assert!(a.samples.iter().zip(&b.samples).all(|(x, y)| (x - y).abs() < 1e-3));
    }
    let mut bytes = std::fs::read(d.join("a.wav")).unwrap();
    for cut in 0..80 {
        let _ = wav::decode(&bytes[..cut]);
    }
    for i in 0..44 {
        let old = bytes[i];
        bytes[i] = 0xFF;
        let _ = wav::decode(&bytes);
        bytes[i] = old;
    }
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn project_round_trip_preserves_edits() {
    let d = temp("proj");
    let mut p = demo::project();
    let ids: Vec<u64> = p.tracks.iter().flat_map(|t| t.notes.iter().map(|n| n.id)).collect();
    p.edit(&ids, |n| {
        n.gain_db = -3.0;
        n.attack = 0.5;
    });
    p.tracks[0].sound.harmonics_db[1] = -6.0;
    let file = d.join("song.mtp");
    project::save(&mut p, &file).unwrap();
    let q = project::load(&file).unwrap();
    assert_eq!(q.tracks.len(), 3);
    for (a, b) in p.tracks.iter().zip(&q.tracks) {
        assert_eq!(a.notes, b.notes);
        assert_eq!(a.sound, b.sound);
    }
    assert_eq!(q.chords, p.chords);
    std::fs::write(&file, "MELOTUNE 1\nbogus 1\n").unwrap();
    assert!(project::load(&file).is_err());
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn midi_file_is_well_formed() {
    let p = demo::project();
    let m = midi::encode(&p);
    assert_eq!(&m[..4], b"MThd");
    let mut pos = 14;
    let mut tracks = 0;
    while pos < m.len() {
        assert_eq!(&m[pos..pos + 4], b"MTrk");
        pos += 8 + u32::from_be_bytes(m[pos + 4..pos + 8].try_into().unwrap()) as usize;
        tracks += 1;
    }
    assert_eq!((pos, tracks), (m.len(), 4));
}

#[test]
fn key_detection_on_demo() {
    let p = demo::project();
    let (root, _) =
        music::detect_key(p.tracks[0].notes.iter().map(|n| (n.pitch_orig, n.length as f32))).unwrap();
    assert!(root < 12);
}

#[test]
fn silence_and_tiny_files_do_not_panic() {
    for len in [0usize, 1, 100, 5000] {
        for alg in Algorithm::ALL {
            let p = project_with(Audio { sample_rate: SR, samples: vec![0.0; len] }, alg);
            assert!(p.tracks[0].notes.is_empty());
            assert_eq!(render::mix(&p).len(), len);
        }
    }
}

#[test]
fn version_is_consistent_everywhere() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let v = melotune::VERSION;
    assert_eq!(v, env!("CARGO_PKG_VERSION"));
    for file in [
        "Cargo.toml".to_string(),
        "README.md".to_string(),
        "CHANGELOG.md".to_string(),
        format!("src/melotune_v{v}.rs"),
        format!("docs/MeloTune_User_Guide_v{v}.md"),
        format!("docs/MeloTune_Developer_Guide_v{v}.md"),
    ] {
        let text = std::fs::read_to_string(root.join(&file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert!(text.contains(v), "{file} does not mention {v}");
    }
}

#[test]
fn reload_survives_retuning_resampling_and_track_removal() {
    let d = temp("reload");
    let mut p = demo::project();
    let mut other = two_notes();
    other.samples = melotune::dsp::resample(&other.samples, SR, 48_000);
    other.sample_rate = 48_000;
    let src = d.join("hi.wav");
    wav::write(&src, &other, Depth::Float32).unwrap();
    p.add_track("hi", Some(src.clone()), wav::read(&src).unwrap(), Algorithm::Melodic).unwrap();
    // The resampled track becomes first, and the reference pitch changes.
    p.tracks.rotate_right(1);
    p.a4 = 432.0;
    let file = d.join("song.mtp");
    project::save(&mut p, &file).unwrap();
    let q = project::load(&file).unwrap();
    assert_eq!(q.sample_rate, SR);
    assert_eq!(q.a4, 432.0);
    for (a, b) in p.tracks.iter().zip(&q.tracks) {
        assert_eq!(a.notes, b.notes);
        assert_eq!(a.audio.samples.len(), b.audio.samples.len());
    }
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn pitch_macro_ignores_unpitched_tracks() {
    let mut p = demo::project();
    let ids: Vec<u64> = p.tracks[2].notes.iter().map(|n| n.id).collect();
    assert!(!ids.is_empty());
    macros::correct_pitch(&mut p, &ids, 1.0, 1.0, macros::Snap::Scale);
    assert!(p.tracks[2].notes.iter().all(|n| !n.is_edited(p.sample_rate)));
}

#[test]
fn polyphonic_demo_has_few_ghost_notes() {
    let p = demo::project();
    let long: Vec<i32> =
        p.tracks[1].notes.iter().filter(|n| n.length > 0.3).map(|n| n.pitch_orig.round() as i32).collect();
    let wanted = [48, 52, 55, 53, 57, 60, 59, 62];
    let ghosts = long.iter().filter(|m| !wanted.contains(m)).count();
    assert!(ghosts <= 2, "{long:?}");
}

// ---- v1.0.1 regression tests ----

fn ids(p: &Project, t: usize) -> Vec<u64> {
    p.tracks[t].notes.iter().map(|n| n.id).collect()
}

fn max_difference(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |m, (x, y)| m.max((x - y).abs()))
}

#[test]
fn an_inaudible_edit_leaves_every_track_unchanged() {
    let base = demo::project();
    for i in 0..base.tracks.len() {
        let mut p = base.clone();
        let all = ids(&p, i);
        p.edit(&all, |n| n.gain_db = 0.0002);
        let out = render::render_track(&p.tracks[i], p.sample_rate, p.a4);
        let diff = max_difference(&out, &p.tracks[i].audio.samples);
        assert!(diff < 1e-4, "{}: {diff}", p.tracks[i].name);
    }
}

#[test]
fn separating_a_note_is_not_an_edit() {
    let base = demo::project();
    for id in base.tracks.iter().flat_map(|t| t.notes.iter().map(|n| n.id)) {
        for k in [0.3137, 0.5, 0.8123] {
            let mut p = base.clone();
            let n = p.note(id).unwrap().clone();
            if let Some(right) = p.split_note(id, n.start + n.length * k) {
                assert!(!p.note(id).unwrap().is_edited(p.sample_rate), "left of {id} at {k}");
                assert!(!p.note(right).unwrap().is_edited(p.sample_rate), "right of {id} at {k}");
            }
        }
    }
}

#[test]
fn source_audio_is_never_overwritten_and_a_missing_one_is_rewritten() {
    let d = temp("guard");
    let src = d.join("vocal.wav");
    wav::write(&src, &two_notes(), Depth::Pcm16).unwrap();
    let original = std::fs::read(&src).unwrap();
    let mut p = Project::default();
    p.add_track("v", Some(src.clone()), wav::read(&src).unwrap(), Algorithm::Melodic).unwrap();
    assert!(project::save(&mut p, &src).is_err());
    assert!(midi::export(&p, &src).is_err());
    assert_eq!(std::fs::read(&src).unwrap(), original);

    std::fs::remove_file(&src).unwrap();
    let file = d.join("song.mtp");
    project::save(&mut p, &file).unwrap();
    assert_eq!(project::load(&file).unwrap().tracks[0].notes, p.tracks[0].notes);
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn midi_names_stay_utf8_and_overlapping_notes_do_not_cut_each_other() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    p.tracks[0].name = "é".repeat(80);
    // Same pitch, second note starting inside the first.
    let all = ids(&p, 0);
    p.edit(&all[..1], |n| (n.pitch, n.start, n.length) = (60.0, 0.0, 1.0));
    p.edit(&all[1..], |n| (n.pitch, n.start, n.length) = (60.0, 0.5, 1.0));
    let m = midi::encode(&p);
    let i = m.windows(2).position(|w| w == [0xFF, 0x03]).unwrap();
    assert!(std::str::from_utf8(&m[i + 3..i + 3 + usize::from(m[i + 2])]).is_ok());
    let events: Vec<u8> =
        m.windows(2).filter(|w| (w[0] == 0x90 || w[0] == 0x80) && w[1] == 60).map(|w| w[0]).collect();
    assert_eq!(events, [0x90, 0x80, 0x90, 0x80]);
}

#[test]
fn unchanged_content_is_recognised() {
    let p = demo::project();
    let mut q = p.clone();
    assert!(p.same_content(&q));
    let all = ids(&q, 0);
    q.edit(&all, |n| n.pitch += 0.0);
    assert!(p.same_content(&q));
    q.edit(&all, |n| n.pitch += 0.1);
    assert!(!p.same_content(&q));
}

#[test]
fn chords_load_in_time_order() {
    let d = temp("chords");
    let file = d.join("c.mtp");
    std::fs::write(&file, "MELOTUNE 1\nrate 44100\nchord 4 5 0\nchord -1 0 0\n").unwrap();
    let times: Vec<f64> = project::load(&file).unwrap().chords.iter().map(|c| c.time).collect();
    assert_eq!(times, [0.0, 4.0]);
    std::fs::remove_dir_all(d).unwrap();
}

// ---- v1.1.0 ----

use melotune::progress::{parallel_map, Monitor};
use melotune::recovery::{self, Autosave};
use melotune::ring::Ring;

#[test]
fn parallel_map_keeps_order_and_honours_cancel() {
    let m = Monitor::default();
    for block in [1, 7, 1000, usize::MAX] {
        let out = parallel_map(513, block, &m, |i| i * 2).unwrap();
        assert_eq!(out, (0..513).map(|i| i * 2).collect::<Vec<_>>(), "block {block}");
    }
    assert_eq!(parallel_map(0, 8, &m, |i| i), Some(Vec::new()));
    m.cancel();
    assert_eq!(parallel_map(100, 1, &m, |i| i), None);
}

#[test]
fn cancelled_work_leaves_the_project_alone() {
    let m = Monitor::default();
    m.cancel();
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let before = p.clone();
    for alg in Algorithm::ALL {
        let added = p.add_track_with("x", None, two_notes(), alg, &m);
        assert_eq!(added, Err(melotune::model::CANCELLED.into()), "{alg:?}");
        assert!(!p.set_algorithm_with(0, alg, &m));
    }
    assert!(p.same_content(&before));
    assert_eq!(render::mix_with(&p, &m), None);
    assert_eq!(melotune::dsp::resample_with(&[0.0; 100], 44_100, 48_000, &m), None);
}

#[test]
fn ring_passes_samples_between_threads_without_loss_or_reordering() {
    const N: usize = 200_000;
    let ring = std::sync::Arc::new(Ring::new(256));
    let producer = {
        let ring = ring.clone();
        std::thread::spawn(move || {
            for i in 0..N {
                ring.push(i as f32);
            }
        })
    };
    let mut got = Vec::new();
    while !producer.is_finished() {
        ring.drain_into(&mut got);
    }
    producer.join().unwrap();
    ring.drain_into(&mut got);
    assert_eq!(got.len() + ring.dropped(), N, "every sample is delivered or counted");
    assert!(got.windows(2).all(|w| w[0] < w[1]), "order is preserved");
}

#[test]
fn ring_counts_overflow() {
    let ring = Ring::new(4);
    (0..10).for_each(|i| ring.push(i as f32));
    let mut got = Vec::new();
    ring.drain_into(&mut got);
    assert_eq!((got, ring.dropped()), (vec![0.0, 1.0, 2.0, 3.0], 6));
}

#[test]
fn crashed_session_can_be_recovered_and_a_clean_one_leaves_nothing() {
    let root = temp("recovery");
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    p.tracks[0].notes[0].pitch += 1.0;

    let mut session = Autosave::create(&root).unwrap();
    let origin = root.join("song.mtp");
    session.write(&p, Some(&origin)).unwrap();
    session.write(&p, Some(&origin)).unwrap();
    assert!(p.tracks[0].path.is_none(), "autosave must not change the live project");
    assert!(recovery::orphans(&root).is_empty(), "a running session is not an orphan");

    drop(session); // what remains after a crash: files on disk, lock released
    let found = recovery::orphans(&root);
    assert_eq!(found.len(), 1);
    let takes = std::fs::read_dir(&found[0].dir)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "wav"))
        .count();
    assert_eq!(takes, 1, "each take is copied once");
    assert_eq!(found[0].origin(), Some(origin));
    let restored = project::load(&found[0].project()).unwrap();
    assert_eq!(restored.tracks[0].notes, p.tracks[0].notes);
    found.into_iter().for_each(|o| o.discard());

    let mut clean = Autosave::create(&root).unwrap();
    clean.write(&p, None).unwrap();
    clean.clear();
    drop(clean);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn curve_cache_follows_edits() {
    let p = project_with(two_notes(), Algorithm::Melodic);
    let t = &p.tracks[0];
    let mut cache = render::CurveCache::default();
    let mut note = t.notes[0].clone();
    let first = cache.get(&t.analysis, &note, SR, 440.0);
    assert!(std::rc::Rc::ptr_eq(&first, &cache.get(&t.analysis, &note, SR, 440.0)));
    for edit in 0..4 {
        match edit {
            0 => note.pitch += 1.0,
            1 => note.drift = 0.2,
            2 => note.modulation = 0.0,
            _ => note.src_end -= 4096,
        }
        let cached = cache.get(&t.analysis, &note, SR, 440.0);
        assert_eq!(*cached, render::target_curve(&t.analysis, &note, SR, 440.0), "edit {edit}");
    }
}

// ---- v1.2.0 recording inputs ----

use melotune::input::{self, ChannelPick, Collector, Meter, Settings};

/// Runs device frames through the same path as the recorder.
fn capture(frames: &[Vec<f32>], pick: ChannelPick) -> (Vec<f32>, usize, f32) {
    let channels = frames[0].len();
    let ring = Ring::new(1 << 16);
    let meter = Meter::default();
    frames.iter().for_each(|f| input::feed(f, pick, &ring, &meter));
    let mut queued = Vec::new();
    ring.drain_into(&mut queued);
    let mut take = Collector::new(pick.width(channels), 1 << 20);
    take.add(&queued);
    (take.finish(), meter.clipped(), meter.take_peak())
}

fn interface(channels: usize, live: &[(usize, f32)]) -> Vec<Vec<f32>> {
    (0..1000)
        .map(|i| {
            let mut f = vec![0.0002; channels]; // idle inputs hiss a little
            for &(c, level) in live {
                f[c] = if i % 2 == 0 { level } else { -level };
            }
            f
        })
        .collect()
}

#[test]
fn a_mic_on_one_input_of_an_interface_keeps_its_full_level() {
    for (channels, at) in [(1, 0), (2, 0), (2, 1), (18, 5), (32, 31)] {
        let (take, _, peak) = capture(&interface(channels, &[(at, 0.5)]), ChannelPick::Auto);
        assert_eq!(take.len(), 1000);
        assert!(take.iter().all(|s| (s.abs() - 0.5).abs() < 1e-6), "{channels} ch, input {at}");
        assert_eq!(peak, 0.5);
    }
    // A stereo microphone is mixed.
    let (take, ..) = capture(&interface(2, &[(0, 0.4), (1, 0.6)]), ChannelPick::Auto);
    assert!(take.iter().all(|s| (s.abs() - 0.5).abs() < 1e-6));
}

#[test]
fn chosen_inputs_are_recorded_and_nothing_else() {
    let frames = interface(4, &[(0, 0.9), (2, 0.2), (3, 0.4)]);
    let (take, _, peak) = capture(&frames, ChannelPick::Single(2));
    assert!(take.iter().all(|s| (s.abs() - 0.2).abs() < 1e-6));
    assert_eq!(peak, 0.2, "the meter follows the chosen input");
    let (take, ..) = capture(&frames, ChannelPick::Pair(2));
    assert!(take.iter().all(|s| (s.abs() - 0.3).abs() < 1e-6));
}

#[test]
fn bad_samples_are_removed_and_clipping_is_counted() {
    let frames = vec![vec![f32::NAN], vec![f32::INFINITY], vec![1.0], vec![-1.0]];
    let (take, clipped, _) = capture(&frames, ChannelPick::Auto);
    assert!(take.iter().all(|s| s.is_finite()));
    assert_eq!(clipped, 2);
}

#[test]
fn full_ring_drops_whole_frames_so_channels_stay_aligned() {
    let ring = Ring::new(8);
    (0..5).for_each(|i| ring.push_frame(&[i as f32, -(i as f32), 100.0]));
    let mut got = Vec::new();
    ring.drain_into(&mut got);
    assert_eq!(got, [0.0, -0.0, 100.0, 1.0, -1.0, 100.0]);
    assert_eq!(ring.dropped(), 3);
}

#[test]
fn collector_stops_at_the_limit() {
    let mut take = Collector::new(2, 3);
    take.add(&[0.5; 20]);
    assert!(take.is_full());
    assert_eq!(take.finish().len(), 3);
    assert!(Collector::new(1, 10).finish().is_empty());
}

#[test]
fn take_warnings_name_the_problem() {
    let warn = |level: f32, lost, clipped| input::take_warnings(&[level; 100], 48_000, lost, clipped);
    assert!(warn(0.3, 0, 0).is_empty());
    assert!(warn(0.0, 0, 0)[0].contains("silent"));
    assert!(warn(0.005, 0, 0)[0].contains("very quiet"));
    assert!(warn(0.3, 0, 4800)[0].contains("clipped"));
    assert!(warn(0.3, 24_000, 0)[0].contains("0.50 s"));
}

#[test]
fn recording_settings_survive_a_round_trip_and_reject_junk() {
    let s = Settings {
        device: Some("plughw:CARD=Microphone,DEV=0".into()),
        channel: ChannelPick::Pair(2),
        rate: Some(96_000),
    };
    assert_eq!(Settings::decode(&s.encode()), s);
    let dir = temp("settings");
    let file = dir.join("sub/recording.cfg");
    s.save(&file).unwrap();
    assert_eq!(Settings::load(&file), s);
    assert_eq!(Settings::load(&dir.join("missing")), Settings::default());
    std::fs::remove_dir_all(dir).unwrap();
    let junk = "device=\u{1}\nchannel=single 99\nrate=7\nnonsense\n=\n";
    assert_eq!(Settings::decode(junk), Settings::default());
    assert_eq!(Settings::decode(&format!("device={}", "x".repeat(999))).device, None);
    assert_eq!(ChannelPick::Single(3).fit(2), ChannelPick::Auto);
    assert_eq!(ChannelPick::Pair(1).fit(2), ChannelPick::Auto);
    assert_eq!(ChannelPick::choices(1), [ChannelPick::Auto, ChannelPick::Single(0)]);
    assert_eq!(ChannelPick::choices(4).len(), 1 + 4 + 2);
}

#[test]
fn linux_devices_get_readable_names() {
    let cards = input::parse_cards(
        " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0xf\n \
         1 [Microphone     ]: USB-Audio - Blue Microphones\n",
    );
    assert_eq!(cards.len(), 2);
    let label = |n| input::linux_label(n, &cards);
    assert_eq!(
        label("plughw:CARD=Microphone,DEV=0"),
        Some((2, "Blue Microphones (direct, Microphone)".into()))
    );
    assert_eq!(label("pipewire"), Some((1, "PipeWire".into())));
    for hidden in ["hw:CARD=PCH,DEV=0", "surround51:CARD=PCH,DEV=0", "dsnoop:CARD=PCH", "null"] {
        assert_eq!(label(hidden), None, "{hidden}");
    }
    assert_eq!(input::preferred_rate(&[44_100, 48_000]), Some(48_000));
    assert_eq!(input::preferred_rate(&[16_000]), Some(16_000));
    assert_eq!(input::preferred_rate(&[]), None);
}

// ---- v1.2.1 ----

#[test]
fn windows_capture_buffer_is_200_ms_at_every_rate() {
    for rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
        assert_eq!(melotune::input::windows_capture_frames(rate) * 5, rate);
    }
}

// ---- v1.2.3 pitch shifting without roughness or pops ----

/// A steady tone whose cycle has two nearly equal peaks, with microphone noise.
fn twin_peak_tone(hz: f64) -> Audio {
    let mut seed = 0x1234_5678u32;
    let samples = (0..SR as usize * 2)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = (seed as f32 / u32::MAX as f32 - 0.5) * 0.04;
            let t = i as f64 / f64::from(SR);
            let w = std::f64::consts::TAU * hz * t;
            let edge = (t / 0.05).min((2.0 - t) / 0.05).clamp(0.0, 1.0);
            ((0.12 * w.sin() + 0.3 * (2.0 * w + 0.4).sin() + 0.08 * (5.0 * w).sin()) * edge) as f32 + noise
        })
        .collect();
    Audio { sample_rate: SR, samples }
}

/// Likeness of one stretch of `x` to the stretch about one period later.
fn periodicity(x: &[f32], at: usize, period: usize) -> f32 {
    let len = 1100;
    (period - 4..=period + 4)
        .map(|lag| {
            let (a, b) = (&x[at..at + len], &x[at + lag..at + lag + len]);
            let dot: f32 = a.iter().zip(b).map(|(p, q)| p * q).sum();
            let energy = |s: &[f32]| s.iter().map(|v| v * v).sum::<f32>();
            dot / (energy(a) * energy(b)).sqrt()
        })
        .fold(-1.0, f32::max)
}

#[test]
fn a_tiny_pitch_edit_sounds_like_the_original() {
    for audio in [two_notes(), twin_peak_tone(150.0)] {
        let mut p = project_with(audio.clone(), Algorithm::Melodic);
        let all = ids(&p, 0);
        p.edit(&all, |n| n.pitch += 0.0005);
        let out = render::mix(&p);
        let error: f32 = audio.samples.iter().zip(&out).map(|(a, b)| (a - b) * (a - b)).sum();
        let signal: f32 = audio.samples.iter().map(|a| a * a).sum();
        let db = 10.0 * (error / signal).log10();
        assert!(db < -18.0, "resynthesis error {db} dB");
    }
}

#[test]
fn a_corrected_tone_stays_clean() {
    let mut p = project_with(twin_peak_tone(150.0), Algorithm::Melodic);
    let all = ids(&p, 0);
    p.edit(&all, |n| n.pitch += 0.4);
    let out = render::mix(&p);
    let period = (f64::from(SR) / (150.0 * 2f64.powf(0.4 / 12.0))).round() as usize;
    let worst = (8_000..70_000).step_by(1_000).map(|at| periodicity(&out, at, period)).fold(1.0, f32::min);
    assert!(worst > 0.97, "roughest stretch {worst}");
}

#[test]
fn joined_notes_corrected_together_have_no_dip_between_them() {
    let mut p = project_with(twin_peak_tone(220.0), Algorithm::Melodic);
    let first = p.tracks[0].notes[0].clone();
    let cut = first.start + first.length * 0.5137;
    let right = p.split_note(first.id, cut).expect("a split");
    p.edit(&[first.id], |n| n.pitch += 0.35);
    p.edit(&[right], |n| n.pitch += 0.35);
    let out = render::mix(&p);
    let rms = |at: usize| (out[at..at + 220].iter().map(|v| v * v).sum::<f32>() / 220.0).sqrt();
    let usual = rms(20_000);
    let middle = (cut * f64::from(SR)) as usize;
    for at in (middle - 1_500..middle + 1_500).step_by(55) {
        let level = rms(at) / usual;
        assert!((0.8..1.25).contains(&level), "level {level} at {at}");
    }
}

#[test]
fn broken_low_notes_with_extreme_edits_render_finite_audio() {
    // Bursts of very low pitch with short silences, stretched and shifted hard.
    let samples: Vec<f32> = (0..SR as usize * 3)
        .map(|i| {
            let t = i as f64 / f64::from(SR);
            let on = if (t * 1000.0) as usize % 170 < 120 { 1.0 } else { 0.0 };
            ((std::f64::consts::TAU * 52.0 * t).sin() * 0.4 * on) as f32
        })
        .collect();
    let base = project_with(Audio { sample_rate: SR, samples }, Algorithm::Melodic);
    for (pitch, stretch) in [(-24.0, 0.1), (24.0, 4.0), (0.5, 1.0), (-0.5, 0.33)] {
        let mut p = base.clone();
        let all = ids(&p, 0);
        p.edit(&all, |n| {
            n.pitch += pitch;
            n.length *= stretch;
        });
        let out = render::mix(&p);
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 2.0), "{pitch} {stretch}");
    }
}

// ---- v1.3.0 ----

fn tone_project() -> Project {
    project_with(twin_peak_tone(220.0), Algorithm::Melodic)
}

fn level_at(x: &[f32], seconds: f64) -> f32 {
    let at = (seconds * f64::from(SR)) as usize;
    (x[at..at + 2000].iter().map(|v| v * v).sum::<f32>() / 2000.0).sqrt()
}

#[test]
fn time_handles_move_the_inside_of_a_note_only() {
    // Quiet first half, loud second half.
    let mut audio = twin_peak_tone(220.0);
    let half = audio.samples.len() / 2;
    audio.samples[..half].iter_mut().for_each(|v| *v *= 0.25);
    for pitch in [0.0, 0.4] {
        let mut p = project_with(audio.clone(), Algorithm::Melodic);
        let note = p.tracks[0].notes.iter().max_by_key(|n| n.src_end - n.src_start).unwrap().clone();
        let before = (note.start, note.length);
        let middle = ((1.0 - note.start) / note.length) as f32;
        p.edit(&[note.id], |n| {
            n.pitch += pitch;
            let i = n.add_handle(middle).expect("handle");
            n.move_handle(i, middle * 0.5);
        });
        let n = p.note(note.id).unwrap();
        assert_eq!((n.start, n.length), before);
        let out = render::mix(&p);
        // The loud part now starts around 0.5 s instead of 1.0 s.
        let (early, late) = (level_at(&out, 0.25), level_at(&out, 0.75));
        assert!(late > early * 2.5, "pitch {pitch}: {early} {late}");
        assert!(out.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn handles_survive_splitting_and_gluing() {
    let mut p = tone_project();
    let id = p.tracks[0].notes[0].id;
    p.edit(&[id], |n| {
        let i = n.add_handle(0.5).unwrap();
        n.move_handle(i, 0.3);
    });
    let n = p.note(id).unwrap().clone();
    let heard = |n: &melotune::model::Note, t: f64| {
        let src = n.src_fraction((t - n.start) / n.length);
        n.src_start as f64 + src * (n.src_end - n.src_start) as f64
    };
    let at = n.start + n.length * 0.6;
    let right = p.split_note(id, at).unwrap();
    for k in [0.1, 0.29, 0.45, 0.8, 0.95] {
        let t = n.start + n.length * k;
        let part = if t < at { p.note(id) } else { p.note(right) }.unwrap();
        assert!((heard(part, t) - heard(&n, t)).abs() < 3.0, "split at {k}");
    }
    assert!(p.merge_with_next(id));
    let joined = p.note(id).unwrap();
    for k in [0.1, 0.29, 0.45, 0.8, 0.95] {
        let t = n.start + n.length * k;
        assert!((heard(joined, t) - heard(&n, t)).abs() < 3.0, "glued at {k}");
    }
}

#[test]
fn copy_paste_adds_a_copy_and_delete_silences() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let original = p.tracks[0].audio.samples.clone();
    let first = p.tracks[0].notes[0].id;
    let clip = p.copy_notes(&[first]);
    let new = p.paste(&clip, 2.2);
    assert_eq!((clip.len(), new.len()), (1, 1));
    let out = render::mix(&p);
    assert!(level_at(&out, 2.4) > 0.05, "copy is heard");
    // The source audio around the original is untouched.
    assert!(max_difference(&out[..SR as usize], &original[..SR as usize]) < 1e-4);

    p.delete_notes(&[first]);
    let out = render::mix(&p);
    assert!(level_at(&out, 0.3) < 1e-4, "deleted note is silent");
    assert!(level_at(&out, 1.2) > 0.05, "its neighbour is not");
    assert!(level_at(&out, 2.4) > 0.05);
    p.delete_notes(&new);
    assert!(p.note(new[0]).is_none(), "a deleted copy is gone");
    p.restore_deleted(0);
    assert_eq!(render::mix(&p), original);
    assert_eq!(midi::encode(&p).len(), midi::encode(&project_with(two_notes(), Algorithm::Melodic)).len());
}

#[test]
fn level_and_formant_arrive_from_the_previous_note() {
    let mut p = tone_project();
    let first = p.tracks[0].notes[0].clone();
    let right = p.split_note(first.id, first.start + first.length * 0.5).unwrap();
    p.edit(&[right], |n| n.gain_db = -20.0);
    let sudden = render::mix(&p);
    p.edit(&[right], |n| n.level_glide = 0.4);
    let glided = render::mix(&p);
    let start = p.note(right).unwrap().start;
    assert!(level_at(&glided, start + 0.05) > level_at(&sudden, start + 0.05) * 3.0);
    assert!((level_at(&glided, start + 0.6) / level_at(&sudden, start + 0.6) - 1.0).abs() < 0.05);

    p.edit(&[first.id], |n| n.formant = 7.0);
    let sudden = render::mix(&p);
    p.edit(&[right], |n| n.formant_glide = 0.4);
    let glided = render::mix(&p);
    let at = (start * f64::from(SR)) as usize + 1500;
    assert!(max_difference(&glided[at..at + 4000], &sudden[at..at + 4000]) > 0.01);
}

#[test]
fn custom_scale_snaps_to_the_chosen_degrees() {
    let mut s = music::Scale { kind: music::ScaleKind::Custom, root: 2, ..Default::default() };
    s.degrees = 1 | 1 << 7;
    s.offsets[7] = -14.0;
    assert_eq!(s.snap(63.0), 62.0);
    assert!((s.snap(68.0) - 68.86).abs() < 1e-4);
    assert!(s.has(7) && !s.has(4));
}

#[test]
fn time_signatures_change_mid_song() {
    let mut m = music::TempoMap::constant(120.0);
    m.set_signature(8, 3); // bars 1 and 2 in four, then three
    m.set_signature(14, 5);
    let bars: Vec<i64> = (0..6).map(|b| m.beat_of_bar(b)).collect();
    assert_eq!(bars, [0, 4, 8, 11, 14, 19]);
    assert_eq!(m.bar_at(12), (3, 11, 3));
    // A change that changes nothing is not kept.
    m.set_signature(11, 3);
    assert_eq!(m.signatures(), [(0, 4), (8, 3), (14, 5)]);
}

#[test]
fn tempo_assignment_and_auto_stretch() {
    let mut m = music::TempoMap::constant(120.0);
    m.set_offset(0.5);
    assert!((m.beat_to_seconds(4.0) - 2.5).abs() < 1e-9);
    assert!((m.seconds_to_beat(0.0) + 1.0).abs() < 1e-9);
    let bpm = m.assign(8.0, 5.3).unwrap();
    assert!((bpm - 100.0).abs() < 1e-9 && (m.beat_to_seconds(8.0) - 5.3).abs() < 1e-9);
    assert!(m.assign(0.0, 1.0).is_err() && m.assign(8.0, 0.6).is_err());

    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let was: Vec<(f64, f64)> = p.tracks[0].notes.iter().map(|n| (n.start, n.length)).collect();
    p.retime(music::TempoMap::constant(60.0));
    for (n, (start, length)) in p.tracks[0].notes.iter().zip(was) {
        assert!((n.start - start * 2.0).abs() < 1e-9 && (n.length - length * 2.0).abs() < 1e-9);
    }
    assert!(level_at(&render::mix(&p), 2.2) > 0.05, "audio followed the tempo");
}

#[test]
fn new_settings_are_saved_and_loaded() {
    let dir = temp("v130");
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let (a, b) = (p.tracks[0].notes[0].id, p.tracks[0].notes[1].id);
    p.scale = music::Scale { kind: music::ScaleKind::Custom, degrees: 0x5, ..Default::default() };
    p.scale.offsets[2] = 12.5;
    p.tempo.set_signature(8, 7);
    p.tempo.set_offset(0.25);
    p.edit(&[a], |n| {
        let i = n.add_handle(0.5).unwrap();
        n.move_handle(i, 0.7);
        n.level_glide = 0.1;
        n.formant_glide = 0.2;
    });
    let copy = p.copy_notes(&[a]);
    p.paste(&copy, 2.5);
    p.delete_notes(&[b]);
    let path = dir.join("all.mtp");
    project::save(&mut p, &path).unwrap();
    let q = project::load(&path).unwrap();
    assert_eq!(q.tracks[0].notes, p.tracks[0].notes);
    assert_eq!((q.scale, &q.tempo), (p.scale, &p.tempo));
    p.scale.kind = music::ScaleKind::Major;
    project::save(&mut p, &dir.join("preset.mtp")).unwrap();
    assert_eq!(project::load(&dir.join("preset.mtp")).unwrap().scale, p.scale);
    assert_eq!(render::mix(&q).len(), render::mix(&p).len());
    // Hostile handle lines are refused or cleaned.
    let text = std::fs::read_to_string(&path).unwrap();
    for bad in ["handles 0.5", "handles nan x", &format!("handles{}", " 0.5 0.5".repeat(40))] {
        let at = text.find("handles").unwrap();
        let end = at + text[at..].find('\n').unwrap();
        std::fs::write(&path, format!("{}{bad}{}", &text[..at], &text[end..])).unwrap();
        assert!(project::load(&path).is_err(), "{bad}");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn shortcuts_parse_save_and_stay_unique() {
    use melotune::shortcuts::{Binding, Overrides};
    for text in ["Ctrl+S", "Ctrl+Shift+Alt+F12", "Delete", "Ctrl+1", "K", "Ctrl++"] {
        assert_eq!(Binding::parse(text).expect(text).to_string(), text);
    }
    for text in ["", "Space", "Escape", "5", "F13", "Ctrl+", "Hyper+A", "Enter", "Up"] {
        assert!(Binding::parse(text).is_none(), "{text}");
    }
    let all = [("save", "Ctrl+S"), ("split", "Ctrl+K")];
    let mut o = Overrides::default();
    o.assign("split", Binding::parse("Ctrl+S"), &all);
    assert_eq!(o.binding("save", "Ctrl+S"), None);
    assert_eq!(o.binding("split", "Ctrl+K"), Binding::parse("Ctrl+S"));
    assert_eq!(Overrides::decode(&o.encode()), o);
    assert_eq!(Overrides::decode("junk\nsave=Banana\n=").binding("save", "Ctrl+S"), Binding::parse("Ctrl+S"));
}

#[test]
fn an_unmoved_handle_changes_nothing() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let original = p.tracks[0].audio.samples.clone();
    let id = p.tracks[0].notes[0].id;
    p.edit(&[id], |n| {
        n.add_handle(0.3).unwrap();
        n.add_handle(0.7).unwrap();
    });
    assert_eq!(render::mix(&p), original);
}

#[test]
fn gluing_does_not_jump_over_a_deleted_note() {
    let mut p = tone_project();
    let first = p.tracks[0].notes[0].clone();
    let second = p.split_note(first.id, first.start + first.length / 3.0).unwrap();
    let third = p.split_note(second, first.start + first.length * 2.0 / 3.0).unwrap();
    p.delete_notes(&[second]);
    assert!(!p.merge_with_next(first.id));
    assert!(p.note(third).is_some() && p.note(second).is_some_and(|n| n.deleted));
}

#[test]
fn auto_stretch_fits_a_track_and_can_be_repeated() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    p.tempo = music::TempoMap::constant(100.0);
    let source: Vec<f64> = p.tracks[0].notes.iter().map(|n| n.start).collect();
    // Recorded at 50 BPM into a 100 BPM song: everything happens twice as soon.
    for _ in 0..2 {
        p.stretch_track(0, 50.0);
        for (n, was) in p.tracks[0].notes.iter().zip(&source) {
            assert!((n.start - was / 2.0).abs() < 1e-9);
        }
    }
    p.stretch_track(0, f64::NAN);
    p.stretch_track(9, 120.0);
    assert!((p.tracks[0].notes[1].start - source[1] / 2.0).abs() < 1e-9);
}

// ---- v1.3.1 audit ----

#[test]
fn moving_the_last_note_keeps_the_audio_after_it() {
    let mut audio = two_notes();
    let quiet = SR as usize / 2;
    audio.samples.extend((0..quiet).map(|i| 0.05 * (i as f32 * 0.07).sin()));
    let mut p = project_with(audio, Algorithm::Melodic);
    let original = render::mix(&p).len();
    let last = p.tracks[0].notes.iter().max_by_key(|n| n.src_start).unwrap().clone();
    let tail = p.tracks[0].audio.samples.len() - last.src_end;
    p.edit(&[last.id], |n| n.start += 1.0);
    let out = render::mix(&p);
    assert!(out.len() >= original + SR as usize - 2, "{} {original} {tail}", out.len());
    assert_eq!(out.len(), (p.duration() * f64::from(SR)).round() as usize);
    assert!(level_at(&out, (out.len() - 3000) as f64 / f64::from(SR)) > 0.01, "tail is heard");
}

#[test]
fn a_copy_at_the_end_fades_out() {
    let mut p = tone_project();
    let id = p.tracks[0].notes[0].id;
    let clip = p.copy_notes(&[id]);
    p.paste(&clip, 5.0);
    let out = render::mix(&p);
    assert!(out[out.len() - 4..].iter().all(|v| v.abs() < 0.01), "{:?}", &out[out.len() - 4..]);
}

#[test]
fn glides_with_nowhere_to_come_from_change_nothing() {
    let mut p = tone_project();
    let original = render::mix(&p);
    let id = p.tracks[0].notes[0].id;
    p.edit(&[id], |n| {
        n.transition = 0.2;
        n.formant_glide = 0.2;
    });
    assert_eq!(render::mix(&p), original);
}

#[test]
fn assigning_a_later_beat_keeps_the_earlier_one() {
    let mut m = music::TempoMap::constant(120.0);
    m.assign(8.0, 4.8).unwrap();
    m.assign(16.0, 8.8).unwrap();
    assert!((m.beat_to_seconds(8.0) - 4.8).abs() < 1e-9, "{}", m.beat_to_seconds(8.0));
    assert!((m.beat_to_seconds(16.0) - 8.8).abs() < 1e-9);
    // A change already at the assigned beat survives.
    let mut m = music::TempoMap::constant(120.0);
    m.set(music::TempoPoint { beat: 8.0, bpm: 90.0, ramp: false });
    m.assign(8.0, 5.0).unwrap();
    assert!((m.beat_to_seconds(10.0) - 5.0 - 2.0 * 60.0 / 90.0).abs() < 1e-9);
}

#[test]
fn stretching_past_the_timeline_changes_nothing() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let id = p.tracks[0].notes[1].id;
    p.edit(&[id], |n| n.start = 3000.0);
    let before = p.tracks[0].notes.clone();
    assert!(!p.retime(music::TempoMap::constant(60.0)));
    assert_eq!((&p.tracks[0].notes, &p.tempo), (&before, &music::TempoMap::constant(120.0)));
    p.tempo = music::TempoMap::constant(20.0);
    p.edit(&[id], |n| n.src_end = n.src_start + 44_100);
    assert!(p.stretch_track(0, 400.0));
}

#[test]
fn copies_follow_the_reference_pitch_and_glue_only_neighbours() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
    let clip = p.copy_notes(&ids);
    let was = p.note(ids[0]).unwrap().pitch;
    p.a4 = 432.0;
    let new = p.paste(&clip, 4.0);
    let shifted = p.note(new[0]).unwrap().pitch;
    assert!((shifted - was - 12.0 * (440.0f32 / 432.0).log2()).abs() < 1e-4);
    // Move the second copy away: the two no longer join.
    p.edit(&[new[1]], |n| n.start += 2.0);
    assert!(!p.merge_with_next(new[0]));
}

#[test]
fn an_empty_reference_track_quantizes_nothing() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    p.add_track(
        "silence",
        None,
        wav::Audio { sample_rate: SR, samples: vec![0.0; 4410] },
        Algorithm::Melodic,
    )
    .unwrap();
    let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
    let before = p.tracks[0].notes.clone();
    macros::quantize_time(&mut p, &ids, 1, 1.0, Some(1));
    assert_eq!(p.tracks[0].notes, before);
}

/// Small repeatable generator; no dependency needed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides.max(1)
    }

    fn unit(&mut self) -> f64 {
        self.roll(10_000) as f64 / 10_000.0
    }
}

#[test]
fn random_editing_never_breaks_rendering_or_saving() {
    let dir = temp("random");
    for (seed, algorithm) in [
        (1u64, Algorithm::Melodic),
        (2, Algorithm::Melodic),
        (3, Algorithm::Polyphonic),
        (4, Algorithm::Percussive),
    ] {
        let mut dice = Dice(seed * 0x9E37_79B9);
        let mut p = project_with(two_notes(), algorithm);
        let mut clip = p.copy_notes(&[]);
        for step in 0..300 {
            let live: Vec<u64> = p.tracks[0].notes.iter().filter(|n| n.live()).map(|n| n.id).collect();
            let Some(&id) = live.get(dice.roll(live.len() as u64) as usize) else {
                p.restore_deleted(0);
                clip = p.copy_notes(&[]);
                if p.tracks[0].notes.is_empty() {
                    break;
                }
                continue;
            };
            let n = p.note(id).unwrap().clone();
            let (x, y) = (dice.unit(), dice.unit());
            match dice.roll(12) {
                0 => {
                    p.split_note(id, n.start + n.length * x);
                }
                1 => {
                    p.merge_with_next(id);
                }
                2 => p.edit(&[id], |n| {
                    if let Some(i) = n.add_handle(x as f32) {
                        n.move_handle(i, y as f32);
                    }
                }),
                3 => clip = p.copy_notes(&[id]),
                4 => {
                    if p.tracks[0].notes.len() < 60 {
                        p.paste(&clip, x * 4.0);
                    }
                }
                5 => p.delete_notes(&[id]),
                6 => p.edit(&[id], |n| {
                    n.start += x - 0.5;
                    n.length *= 0.25 + y * 2.0;
                }),
                7 => p.edit(&[id], |n| {
                    n.pitch += (x as f32 - 0.5) * 12.0;
                    n.formant = (y as f32 - 0.5) * 12.0;
                }),
                8 => p.edit(&[id], |n| {
                    n.transition = x as f32 * 0.3;
                    n.level_glide = y as f32 * 0.3;
                    n.formant_glide = x as f32 * 0.3;
                    n.gain_db = (y as f32 - 0.5) * 20.0;
                }),
                9 => p.edit(&[id], |n| {
                    n.fade_in = x as f32;
                    n.fade_out = y as f32;
                    n.muted = x < 0.2;
                }),
                10 => {
                    p.retime(music::TempoMap::constant(60.0 + x * 180.0));
                }
                _ => p.restore_deleted(0),
            }
            // Handles stay ordered whatever was done to them.
            for n in &p.tracks[0].notes {
                assert!(n.handles.windows(2).all(|h| h[0].src < h[1].src && h[0].out < h[1].out));
                assert!(n.src_start < n.src_end && n.length > 0.0, "step {step}");
            }
            if step % 50 == 49 {
                let out = render::mix(&p);
                assert!(out.iter().all(|v| v.is_finite() && v.abs() < 64.0), "seed {seed} step {step}");
                assert_eq!(out.len(), (p.duration() * f64::from(SR)).round() as usize);
                let path = dir.join(format!("{seed}.mtp"));
                project::save(&mut p, &path).unwrap();
                let q = project::load(&path).unwrap_or_else(|e| panic!("seed {seed} step {step}: {e}"));
                assert_eq!(q.tracks[0].notes, p.tracks[0].notes, "seed {seed} step {step}");
                assert!(midi::encode(&p).len() > 14);
            }
        }
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn damaged_project_files_are_refused_without_crashing() {
    let dir = temp("damaged");
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let id = p.tracks[0].notes[0].id;
    p.edit(&[id], |n| {
        n.add_handle(0.4);
        n.level_glide = 0.1;
        n.attack = 0.5;
    });
    p.tempo.set_signature(4, 3);
    p.tempo.set_offset(0.5);
    p.scale.degrees = 3;
    let path = dir.join("ok.mtp");
    project::save(&mut p, &path).unwrap();
    let good = std::fs::read_to_string(&path).unwrap();
    let words = ["-1", "0", "nan", "inf", "1e308", "4294967296", "18446744073709551615", "x", ""];
    let mut dice = Dice(7);
    for _ in 0..400 {
        let mut lines: Vec<String> = good.lines().map(String::from).collect();
        let at = 1 + dice.roll(lines.len() as u64 - 1) as usize;
        match dice.roll(4) {
            0 => {
                lines.remove(at);
            }
            1 => lines.insert(at, lines[dice.roll(lines.len() as u64) as usize].clone()),
            _ => {
                let mut parts: Vec<&str> = lines[at].split(' ').collect();
                let k = dice.roll(parts.len() as u64) as usize;
                parts[k] = words[dice.roll(words.len() as u64) as usize];
                lines[at] = parts.join(" ");
            }
        }
        let bad = dir.join("bad.mtp");
        std::fs::write(&bad, lines.join("\n")).unwrap();
        // Loading may succeed or fail; neither it nor what follows may panic.
        if let Ok(q) = project::load(&bad) {
            if q.duration() < 60.0 {
                render::mix(&q);
                midi::encode(&q);
            }
        }
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn midi_keeps_times_and_bar_lines_with_a_late_bar_one() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    p.tempo.set_offset(0.75);
    let m = midi::encode(&p);
    // Tempo track events: (tick, microseconds per beat).
    let (mut at, mut tick, mut tempos) = (22usize, 0u32, Vec::new());
    while m[at + 1] == 0xFF || m[at] >= 0x80 {
        let mut delta = 0u32;
        loop {
            delta = (delta << 7) | u32::from(m[at] & 0x7F);
            at += 1;
            if m[at - 1] < 0x80 {
                break;
            }
        }
        tick += delta;
        let (kind, len) = (m[at + 1], m[at + 2] as usize);
        if kind == 0x2F {
            break;
        }
        if kind == 0x51 {
            let b = &m[at + 3..at + 6];
            tempos.push((tick, u32::from_be_bytes([0, b[0], b[1], b[2]])));
        }
        at += 3 + len;
    }
    // One 4/4 bar of lead-in lasting 0.75 s, then the song's 120 BPM.
    assert_eq!(tempos, vec![(0, 187_500), (1920, 500_000)]);
}

#[test]
fn a_project_too_large_to_reopen_is_not_written() {
    let dir = temp("toolarge");
    let mut p = tone_project();
    let note = p.tracks[0].notes[0].clone();
    p.tracks[0].notes = vec![note; melotune::model::MAX_NOTES + 1];
    let path = dir.join("big.mtp");
    assert!(project::save(&mut p, &path).is_err());
    assert!(!path.exists());
    std::fs::remove_dir_all(dir).ok();
}

// ---- v1.4.0 ----

#[test]
fn cached_renders_match_fresh_ones_and_redo_only_what_changed() {
    use melotune::progress::Monitor;
    use melotune::render::RenderCache;
    for (seed, algorithm) in
        [(11u64, Algorithm::Melodic), (12, Algorithm::Polyphonic), (13, Algorithm::Percussive)]
    {
        let mut dice = Dice(seed * 0x9E37_79B9);
        let mut p = project_with(two_notes(), algorithm);
        let mut cache = RenderCache::default();
        for step in 0..60 {
            let live: Vec<u64> = p.tracks[0].notes.iter().filter(|n| n.live()).map(|n| n.id).collect();
            if let Some(&id) = live.get(dice.roll(live.len() as u64) as usize) {
                let n = p.note(id).unwrap().clone();
                let x = dice.unit();
                match dice.roll(7) {
                    0 => {
                        p.split_note(id, n.start + n.length * x);
                    }
                    1 => {
                        p.merge_with_next(id);
                    }
                    2 => p.edit(&[id], |n| n.pitch += x as f32 - 0.5),
                    3 => p.edit(&[id], |n| n.start += 0.1 * (x - 0.5)),
                    4 => p.edit(&[id], |n| n.gain_db = x as f32 * -6.0),
                    5 if p.tracks[0].notes.len() < 40 => {
                        let clip = p.copy_notes(&[id]);
                        p.paste(&clip, x * 3.0);
                    }
                    _ => p.edit(&[id], |n| n.formant = x as f32 * 3.0),
                }
            }
            let cached = render::mix_cached(&p, &Monitor::default(), &mut cache).unwrap();
            assert!(cached == render::mix(&p), "seed {seed} step {step}");
        }
    }
    // An unchanged project costs nothing; one gain change costs one note.
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
    p.edit(&ids, |n| n.formant = 1.0);
    let mut cache = RenderCache::default();
    render::mix_cached(&p, &Monitor::default(), &mut cache).unwrap();
    let first = cache.made;
    render::mix_cached(&p, &Monitor::default(), &mut cache).unwrap();
    assert_eq!(cache.made, first);
    p.edit(&ids[..1], |n| n.gain_db = -3.0);
    render::mix_cached(&p, &Monitor::default(), &mut cache).unwrap();
    // The note itself, and its neighbour which reads it for glides and joins.
    assert!(cache.made - first <= 2, "{} {first}", cache.made);
}

#[test]
fn undo_steps_share_unchanged_notes() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let id = p.tracks[0].notes[0].id;
    let count = p.tracks[0].notes.len();
    let mut history = History::default();
    let original = p.clone();
    for _ in 0..50 {
        history.push(p.clone());
        p.edit(&[id], |n| n.pitch += 0.1);
    }
    assert!(history.stored_notes() <= count + 50, "{}", history.stored_notes());
    let edited = p.clone();
    while history.undo(&mut p) {}
    assert!(p.same_content(&original));
    while history.redo(&mut p) {}
    assert!(p.same_content(&edited));
}

#[test]
fn cents_shift_and_tolerance() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
    p.edit(&ids[..1], |n| n.pitch = 60.08);
    p.edit(&ids[1..2], |n| n.pitch = 64.40);
    let kept = p.note(ids[0]).unwrap().clone();
    let fixed = macros::correct_pitch_beyond(&mut p, &ids[..2], 1.0, 0.5, macros::Snap::Chromatic, 20.0);
    assert_eq!(fixed, 1);
    assert_eq!(p.note(ids[0]), Some(&kept), "a note within tolerance is not touched at all");
    assert!((p.note(ids[1]).unwrap().pitch - 64.0).abs() < 1e-5);
    assert_eq!(macros::shift_cents(&mut p, &ids[..2], -25.0), 2);
    assert!((p.note(ids[1]).unwrap().pitch - 63.75).abs() < 1e-5);
}

#[test]
fn swapped_audio_crossfades_and_waits_for_the_reader() {
    use melotune::live::{Reader, Swap};
    let swap = Swap::new(&[1.0; 4000], 5000);
    let mut reader = Reader::default();
    assert_eq!(swap.read(&mut reader, 0), 1.0);
    assert!(!swap.publish(&[0.0; 6000]), "too long");
    assert!(swap.publish(&[0.0; 5000]));
    assert!(!swap.publish(&[0.5; 5000]), "reader has not moved over yet");
    let heard: Vec<f32> = (0..600).map(|i| swap.read(&mut reader, i)).collect();
    assert!(heard.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01), "no step");
    assert_eq!(heard[599], 0.0);
    assert!(swap.publish(&[0.5; 100]));
    for i in 0..600 {
        swap.read(&mut reader, i);
    }
    assert_eq!((swap.read(&mut reader, 50), swap.read(&mut reader, 100)), (0.5, 0.0));
}

#[test]
fn live_pitch_follows_a_take_in_small_pieces() {
    use melotune::analysis::{grow_live_notes, LivePitch};
    let take = two_notes();
    let mut live = LivePitch::new(take.sample_rate);
    let (mut notes, mut frames) = (Vec::new(), 0);
    for piece in take.samples.chunks(441) {
        let f0 = live.push(piece);
        grow_live_notes(&mut notes, frames, &f0, 440.0);
        frames += f0.len();
    }
    notes.retain(|n| n.1 - n.0 > 20);
    let (_, found) = analyze(&take, Algorithm::Melodic, 440.0);
    assert_eq!(notes.len(), found.len());
    for (a, b) in notes.iter().zip(&found) {
        assert!((a.2 - b.pitch).abs() < 0.2, "{a:?} {}", b.pitch);
    }
}

/// Harmonics of `hz` below 3 kHz, plus breath noise above it.
fn breathy(hz: f64, seconds: f64) -> Audio {
    let mut dice = Dice(99);
    let n = (seconds * f64::from(SR)) as usize;
    let (mut a, mut b) = (0.0f32, 0.0f32);
    let samples = (0..n)
        .map(|i| {
            let t = i as f64 / f64::from(SR);
            let tone: f64 =
                (1..=10).map(|h| (std::f64::consts::TAU * hz * h as f64 * t).sin() / h as f64).sum();
            // Second difference: noise concentrated at the top.
            let white = dice.unit() as f32 - 0.5;
            let hiss = white - 2.0 * a + b;
            (b, a) = (a, white);
            0.15 * tone as f32 + 0.03 * hiss
        })
        .collect();
    Audio { sample_rate: SR, samples }
}

/// Energy of the third difference: all but removes the harmonics.
fn air_level(x: &[f32]) -> f32 {
    let part = &x[x.len() / 4..x.len() * 3 / 4];
    let e: f32 = part.windows(4).map(|w| (w[3] - 3.0 * w[2] + 3.0 * w[1] - w[0]).powi(2)).sum();
    (e / part.len() as f32).sqrt()
}

#[test]
fn breath_survives_a_large_shift() {
    let audio = breathy(220.0, 1.5);
    let before = air_level(&audio.samples);
    let mut p = project_with(audio, Algorithm::Melodic);
    let ids: Vec<u64> = p.tracks[0].notes.iter().map(|n| n.id).collect();
    p.edit(&ids, |n| n.pitch += 4.0);
    let after = air_level(&render::mix(&p));
    assert!((after / before - 1.0).abs() < 0.2, "{before} {after}");
}

/// Pitch in MIDI numbers of about four cycles centred on `at` seconds.
fn short_pitch(x: &[f32], at: f64) -> f32 {
    let mid = (at * f64::from(SR)) as usize;
    let seg = &x[mid - 400..mid + 400];
    let score = |lag: usize| {
        let (a, b) = (&seg[..seg.len() - lag], &seg[lag..]);
        let dot: f32 = a.iter().zip(b).map(|(p, q)| p * q).sum();
        let e: f32 = a.iter().map(|v| v * v).sum::<f32>() * b.iter().map(|v| v * v).sum::<f32>();
        dot / e.sqrt().max(1e-9)
    };
    let lag = (150..300).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap();
    music::hz_to_midi(SR as f32 / lag as f32, 440.0)
}

#[test]
fn corrections_of_joined_notes_meet_halfway() {
    let mut p = project_with(breathy(220.0, 1.5), Algorithm::Melodic);
    let first = p.tracks[0].notes[0].clone();
    let at = first.start + first.length / 2.0;
    let second = p.split_note(first.id, at).unwrap();
    p.edit(&[first.id], |n| n.pitch += 1.0);
    p.edit(&[second], |n| n.pitch -= 1.0);
    let out = render::mix(&p);
    let base = first.pitch;
    assert!((short_pitch(&out, at - 0.2) - base - 1.0).abs() < 0.25);
    assert!((short_pitch(&out, at + 0.2) - base + 1.0).abs() < 0.25);
    // At the join the correction is passing through the middle.
    let join = short_pitch(&out, at) - base;
    assert!(join.abs() < 0.6, "{join}");
}

#[test]
fn back_to_back_notes_at_one_pitch_get_one_target() {
    let mut p = project_with(two_notes(), Algorithm::Melodic);
    let first = p.tracks[0].notes[0].clone();
    let second = p.split_note(first.id, first.start + first.length * 0.3).unwrap();
    let ids = [first.id, second];
    // Either side of the halfway point, but only 5 cents apart.
    p.edit(&[first.id], |n| n.pitch = 46.52);
    p.edit(&[second], |n| n.pitch = 46.47);
    let mut joined = p.clone();
    macros::correct_pitch(&mut joined, &ids, 1.0, 0.5, macros::Snap::Chromatic);
    for id in ids {
        assert_eq!(joined.note(id).unwrap().pitch, 46.0, "the longer note decides");
    }
    // After a pause they are separate notes, each to its nearest.
    let mut apart = p.clone();
    apart.edit(&[second], |n| n.start += 0.5);
    macros::correct_pitch(&mut apart, &ids, 1.0, 0.5, macros::Snap::Chromatic);
    assert_eq!(apart.note(first.id).unwrap().pitch, 47.0);
    // A real step between them is kept.
    let mut step = p.clone();
    step.edit(&[first.id], |n| n.pitch = 46.9);
    macros::correct_pitch(&mut step, &ids, 1.0, 0.5, macros::Snap::Chromatic);
    assert_eq!((step.note(first.id).unwrap().pitch, step.note(second).unwrap().pitch), (47.0, 46.0));
}
