//! Recording inputs (v1.2.0): the device-independent parts of capturing from
//! microphones, USB microphones and audio interfaces. No audio API in here, so
//! all of it is tested without hardware.

use crate::project;
use crate::ring::Ring;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Largest number of device channels handled.
pub const MAX_CHANNELS: usize = 32;

/// Capture buffer to ask Windows for: 200 ms of frames (v1.2.1). The audio
/// library's default is the smallest the system allows, so a briefly delayed
/// capture thread left breaks in the take. Data still arrives every device
/// period, so the meter is as quick as before.
pub fn windows_capture_frames(rate: u32) -> u32 {
    rate / 5
}
/// In automatic mode, at most this many inputs with signal are kept.
const MAX_ACTIVE: usize = 8;
/// -60 dBFS: below this an input counts as unused.
const ACTIVE_LEVEL: f32 = 0.001;
const CLIP_LEVEL: f32 = 0.999;

/// Which device inputs make up the mono take. Numbers start at 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ChannelPick {
    /// Every input that carries a comparable signal, decided after the take.
    #[default]
    Auto,
    Single(usize),
    /// This input and the next one, mixed.
    Pair(usize),
}

impl ChannelPick {
    /// The choices to offer for a device with `channels` inputs.
    pub fn choices(channels: usize) -> Vec<ChannelPick> {
        let n = channels.clamp(1, MAX_CHANNELS);
        let mut v = vec![ChannelPick::Auto];
        v.extend((0..n).map(ChannelPick::Single));
        v.extend((0..n - 1).step_by(2).map(ChannelPick::Pair));
        v
    }

    pub fn label(self) -> String {
        match self {
            ChannelPick::Auto => "Automatic (inputs with signal)".into(),
            ChannelPick::Single(i) => format!("Input {}", i + 1),
            ChannelPick::Pair(i) => format!("Inputs {} and {} mixed", i + 1, i + 2),
        }
    }

    /// A choice that no longer exists on the device falls back to `Auto`.
    pub fn fit(self, channels: usize) -> ChannelPick {
        match self {
            ChannelPick::Single(i) if i >= channels => ChannelPick::Auto,
            ChannelPick::Pair(i) if i.saturating_add(1) >= channels => ChannelPick::Auto,
            p => p,
        }
    }

    /// Values per frame that have to be stored for this choice.
    pub fn width(self, channels: usize) -> usize {
        match self {
            ChannelPick::Auto => channels.clamp(1, MAX_CHANNELS),
            _ => 1,
        }
    }

    fn encode(self) -> String {
        match self {
            ChannelPick::Auto => "auto".into(),
            ChannelPick::Single(i) => format!("single {i}"),
            ChannelPick::Pair(i) => format!("pair {i}"),
        }
    }

    fn decode(text: &str) -> ChannelPick {
        let number = |s: &str| s.parse().ok().filter(|i| *i < MAX_CHANNELS);
        match text.split_once(' ') {
            Some(("single", n)) => number(n).map_or(ChannelPick::Auto, ChannelPick::Single),
            Some(("pair", n)) => number(n).map_or(ChannelPick::Auto, ChannelPick::Pair),
            _ => ChannelPick::Auto,
        }
    }
}

/// Written by the audio callback, read by the UI. Lock-free.
#[derive(Default)]
pub struct Meter {
    /// Bits of a non-negative float, so that `fetch_max` keeps the larger level.
    peak: AtomicU32,
    clipped: AtomicUsize,
    frames: AtomicUsize,
}

impl Meter {
    /// Highest level since the previous call.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }

    pub fn clipped(&self) -> usize {
        self.clipped.load(Ordering::Relaxed)
    }

    /// Frames delivered by the device; stops moving when the device dies.
    pub fn frames(&self) -> usize {
        self.frames.load(Ordering::Relaxed)
    }
}

/// Handles one device frame on the audio thread: no locks, no allocation.
pub fn feed(frame: &[f32], pick: ChannelPick, ring: &Ring, meter: &Meter) {
    let mut clean = [0.0f32; MAX_CHANNELS];
    let n = frame.len().min(MAX_CHANNELS);
    for (c, s) in clean.iter_mut().zip(frame) {
        // A broken driver must not put NaN into the project.
        *c = if s.is_finite() { s.clamp(-8.0, 8.0) } else { 0.0 };
    }
    let used: &[f32] = match pick {
        ChannelPick::Auto => &clean[..n],
        ChannelPick::Single(i) => clean[..n].get(i..i + 1).unwrap_or(&[]),
        ChannelPick::Pair(i) => clean[..n].get(i..i + 2).unwrap_or(&[]),
    };
    let peak = used.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    meter.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
    if peak >= CLIP_LEVEL {
        meter.clipped.fetch_add(1, Ordering::Relaxed);
    }
    meter.frames.fetch_add(1, Ordering::Relaxed);
    match pick {
        ChannelPick::Auto => ring.push_frame(used),
        _ => ring.push(used.iter().sum::<f32>() / used.len().max(1) as f32),
    }
}

/// Builds the mono take from what the callback queued.
pub struct Collector {
    /// One buffer per input that has carried signal (the first always exists).
    inputs: Vec<(usize, Vec<f32>, f32)>,
    width: usize,
    frames: usize,
    limit: usize,
}

impl Collector {
    pub fn new(width: usize, limit: usize) -> Collector {
        let width = width.clamp(1, MAX_CHANNELS);
        Collector { inputs: vec![(0, Vec::new(), 0.0)], width, frames: 0, limit }
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn is_full(&self) -> bool {
        self.frames >= self.limit
    }

    /// The strongest input from frame `from` onwards, for the live view (v1.4.0).
    pub fn since(&self, from: usize) -> &[f32] {
        let best = self.inputs.iter().max_by(|a, b| a.2.total_cmp(&b.2));
        best.map_or(&[], |c| &c.1[from.min(c.1.len())..])
    }

    /// `queued` holds whole frames of `width` values.
    pub fn add(&mut self, queued: &[f32]) {
        for frame in queued.chunks_exact(self.width) {
            if self.is_full() {
                return;
            }
            for (i, &s) in frame.iter().enumerate() {
                if s.abs() > ACTIVE_LEVEL
                    && self.inputs.len() < MAX_ACTIVE
                    && !self.inputs.iter().any(|c| c.0 == i)
                {
                    self.inputs.push((i, vec![0.0; self.frames], 0.0));
                }
            }
            for (i, buffer, peak) in &mut self.inputs {
                buffer.push(frame[*i]);
                *peak = peak.max(frame[*i].abs());
            }
            self.frames += 1;
        }
    }

    /// Mixes the inputs within 20 dB of the loudest one, so that an unused or
    /// noisy second input does not lower the level of the microphone.
    pub fn finish(self) -> Vec<f32> {
        let loudest = self.inputs.iter().fold(0.0f32, |m, c| m.max(c.2));
        let mut keep: Vec<Vec<f32>> =
            self.inputs.into_iter().filter(|c| c.2 >= loudest * 0.1).map(|c| c.1).collect();
        let count = keep.len() as f32;
        let Some(mut mix) = keep.pop() else { return Vec::new() };
        for other in &keep {
            mix.iter_mut().zip(other).for_each(|(m, s)| *m += s);
        }
        if count > 1.0 {
            mix.iter_mut().for_each(|m| *m /= count);
        }
        mix
    }
}

/// Plain-language problems with a finished take.
pub fn take_warnings(samples: &[f32], rate: u32, lost_frames: usize, clipped: usize) -> Vec<String> {
    let mut out = Vec::new();
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak < 0.0001 {
        out.push(
            "The take is silent. Check the chosen input, the mute switch and the system's \
             microphone permission."
                .into(),
        );
    } else if peak < 0.01 {
        out.push(format!(
            "The take is very quiet (peak {:.0} dB). Raise the gain on the microphone or interface.",
            20.0 * peak.log10()
        ));
    }
    // A few samples at full scale are harmless.
    if clipped > rate as usize / 1000 {
        out.push("The input clipped. Lower the gain on the microphone or interface and retake.".into());
    }
    if lost_frames > 0 {
        let seconds = lost_frames as f64 / f64::from(rate.max(1));
        out.push(format!("The computer could not keep up: {seconds:.2} s of this take is missing."));
    }
    out
}

/// Saved recording choices.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Settings {
    /// `None` is the system's default input.
    pub device: Option<String>,
    pub channel: ChannelPick,
    /// `None` lets the program choose.
    pub rate: Option<u32>,
}

impl Settings {
    pub fn encode(&self) -> String {
        format!(
            "device={}\nchannel={}\nrate={}\n",
            self.device.as_deref().unwrap_or(""),
            self.channel.encode(),
            self.rate.unwrap_or(0)
        )
    }

    /// Never fails: anything unusable falls back to the default.
    pub fn decode(text: &str) -> Settings {
        let mut s = Settings::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match key {
                "device" => {
                    let ok = !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control);
                    s.device = ok.then(|| value.to_string());
                }
                "channel" => s.channel = ChannelPick::decode(value),
                "rate" => s.rate = value.parse().ok().filter(|r| (8_000..=384_000).contains(r)),
                _ => {}
            }
        }
        s
    }

    pub fn path() -> Option<PathBuf> {
        Some(crate::recovery::data_dir()?.join("recording.cfg"))
    }

    pub fn load(path: &Path) -> Settings {
        let mut text = String::new();
        let read = std::fs::File::open(path).and_then(|f| f.take(4096).read_to_string(&mut text));
        if read.is_err() {
            return Settings::default();
        }
        Settings::decode(&text)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        project::atomic_write(path, |f| f.write_all(self.encode().as_bytes()))
    }
}

/// Reads `/proc/asound/cards` into (card id, product name) pairs.
pub fn parse_cards(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            // " 1 [Microphone     ]: USB-Audio - Blue Microphones"
            let (_, rest) = line.split_once('[')?;
            let (id, rest) = rest.split_once("]:")?;
            let name = rest.split_once(" - ").map_or(rest, |p| p.1);
            Some((id.trim().to_string(), name.trim().to_string()))
        })
        .collect()
}

/// A readable name and sort rank for a Linux (ALSA) input, or `None` for the
/// many entries that are variations of the same hardware.
pub fn linux_label(name: &str, cards: &[(String, String)]) -> Option<(u8, String)> {
    const HIDDEN: [&str; 24] = [
        "hw",
        "sysdefault",
        "surround",
        "front",
        "rear",
        "center_lfe",
        "side",
        "iec958",
        "spdif",
        "hdmi",
        "dmix",
        "dsnoop",
        "oss",
        "upmix",
        "vdownmix",
        "usbstream",
        "lavrate",
        "samplerate",
        "speex",
        "speexrate",
        "modem",
        "phoneline",
        "a52",
        "null",
    ];
    let kind = name.split(':').next().unwrap_or(name);
    // "surround51" and friends carry digits after the base name.
    if HIDDEN.contains(&kind.trim_end_matches(|c: char| c.is_ascii_digit())) {
        return None;
    }
    Some(match kind {
        "default" => (0, "System default".into()),
        "pipewire" => (1, "PipeWire".into()),
        "pulse" => (1, "PulseAudio".into()),
        "plughw" => {
            let field = |key: &str| name.split([':', ',']).find_map(|p| p.strip_prefix(key));
            let id = field("CARD=").unwrap_or(name);
            let product = cards.iter().find(|c| c.0 == id).map_or(id, |c| c.1.as_str());
            let device = field("DEV=").filter(|d| *d != "0").map(|d| format!(" #{d}")).unwrap_or_default();
            (2, format!("{product}{device} (direct, {id})"))
        }
        _ => (3, name.to_string()),
    })
}

/// The rate to ask for when the user did not choose one.
pub fn preferred_rate(native: &[u32]) -> Option<u32> {
    [48_000, 44_100, 96_000, 88_200]
        .into_iter()
        .find(|r| native.contains(r))
        .or_else(|| native.iter().copied().max())
}
