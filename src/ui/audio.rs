//! cpal playback and recording. Streams are dropped (and the device released)
//! as soon as the `Player` or `Recorder` goes away.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use melotune::analysis::LivePitch;
use melotune::input::{self, ChannelPick, Collector, Meter, Settings, MAX_CHANNELS};
use melotune::live::{Reader, Swap};
use melotune::ring::Ring;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const MAX_RECORD_SECONDS: usize = 600;

pub fn output_rate() -> Option<u32> {
    let device = cpal::default_host().default_output_device()?;
    Some(device.default_output_config().ok()?.sample_rate().0)
}

struct Shared {
    /// v1.4.0: the audio, replaceable while it plays, and where it ends.
    data: Swap,
    end: AtomicUsize,
    /// v1.4.0: can be switched while playing.
    looping: AtomicBool,
    position: AtomicUsize,
    done: AtomicBool,
    failed: AtomicBool,
}

pub struct Player {
    _stream: Stream,
    shared: Arc<Shared>,
    pub rate: u32,
}

fn output_stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &StreamConfig,
    start: usize,
    shared: Arc<Shared>,
) -> Result<Stream, String> {
    let channels = usize::from(config.channels).max(1);
    let failed = shared.clone();
    let mut reader = Reader::default();
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _| {
                // No locks or allocation on the audio thread.
                let mut pos = shared.position.load(Ordering::Relaxed);
                let end = shared.end.load(Ordering::Relaxed);
                for frame in out.chunks_mut(channels) {
                    if pos >= end {
                        if shared.looping.load(Ordering::Relaxed) && end > start {
                            pos = start;
                        } else {
                            shared.done.store(true, Ordering::Relaxed);
                        }
                    }
                    let v = if pos < end {
                        let v = shared.data.read(&mut reader, pos).clamp(-1.0, 1.0);
                        pos += 1;
                        v
                    } else {
                        0.0
                    };
                    frame.iter_mut().for_each(|s| *s = T::from_sample(v));
                }
                shared.position.store(pos, Ordering::Relaxed);
            },
            move |_| failed.failed.store(true, Ordering::Relaxed),
            None,
        )
        .map_err(|e| e.to_string())
}

impl Player {
    /// Plays `data` (already at the device rate) between `range` samples.
    pub fn start(
        data: Vec<f32>,
        from: usize,
        range: (usize, usize),
        looping: bool,
    ) -> Result<Player, String> {
        let device = cpal::default_host().default_output_device().ok_or("no audio output device")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let config = supported.config();
        let end = range.1.min(data.len());
        let range = (range.0.min(end), end);
        // Room for notes dragged past the end while playing.
        let spare = (data.len() / 4).max(config.sample_rate.0 as usize * 30);
        let shared = Arc::new(Shared {
            data: Swap::new(&data, data.len() + spare),
            end: AtomicUsize::new(range.1),
            looping: AtomicBool::new(looping),
            position: AtomicUsize::new(from.clamp(range.0, range.1)),
            done: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        });
        let s = shared.clone();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => output_stream::<f32>(&device, &config, range.0, s),
            SampleFormat::I16 => output_stream::<i16>(&device, &config, range.0, s),
            SampleFormat::U16 => output_stream::<u16>(&device, &config, range.0, s),
            SampleFormat::I32 => output_stream::<i32>(&device, &config, range.0, s),
            f => Err(format!("unsupported device format {f}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Player { _stream: stream, shared, rate: config.sample_rate.0 })
    }

    /// Swaps in a newer render without stopping. `end` is the new last sample.
    pub fn update(&self, data: &[f32], end: usize) -> Update {
        if data.len() > self.shared.data.capacity() {
            return Update::Restart;
        }
        if !self.shared.data.publish(data) {
            return Update::Later;
        }
        self.shared.end.store(end.min(data.len()), Ordering::Relaxed);
        Update::Done
    }

    pub fn set_looping(&self, on: bool) {
        self.shared.looping.store(on, Ordering::Relaxed);
    }

    pub fn seconds(&self) -> f64 {
        self.shared.position.load(Ordering::Relaxed) as f64 / f64::from(self.rate)
    }

    pub fn finished(&self) -> bool {
        self.shared.done.load(Ordering::Relaxed) || self.shared.failed.load(Ordering::Relaxed)
    }
}

pub enum Update {
    Done,
    /// The audio thread has not finished the last hand-over.
    Later,
    /// The song grew past the space reserved.
    Restart,
}

/// A recording device as shown to the user.
pub struct InputDevice {
    pub name: String,
    pub label: String,
}

/// Inputs available right now (so a microphone plugged in later is found).
pub fn list_inputs() -> Vec<InputDevice> {
    let Ok(devices) = cpal::default_host().input_devices() else { return Vec::new() };
    let cards = std::fs::read_to_string("/proc/asound/cards").map(|t| input::parse_cards(&t));
    let cards = cards.unwrap_or_default();
    let mut found: Vec<(u8, InputDevice)> = Vec::new();
    for d in devices {
        let Ok(name) = d.name() else { continue };
        let (rank, label) = if cfg!(target_os = "linux") {
            match input::linux_label(&name, &cards) {
                // "System default" is always offered separately.
                Some(l) if name != "default" => l,
                _ => continue,
            }
        } else {
            (0, name.clone())
        };
        if !found.iter().any(|f| f.1.name == name) {
            found.push((rank, InputDevice { name, label }));
        }
    }
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

fn find_device(name: Option<&str>) -> Option<cpal::Device> {
    let host = cpal::default_host();
    match name {
        None => host.default_input_device(),
        Some(name) => host.input_devices().ok()?.find(|d| d.name().is_ok_and(|n| n == name)),
    }
}

const RATES: [u32; 9] = [8_000, 16_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

fn rates_of(configs: &[cpal::SupportedStreamConfigRange]) -> Vec<u32> {
    RATES
        .into_iter()
        .filter(|r| configs.iter().any(|c| (c.min_sample_rate().0..=c.max_sample_rate().0).contains(r)))
        .collect()
}

fn configs_of(device: &cpal::Device) -> Vec<cpal::SupportedStreamConfigRange> {
    device.supported_input_configs().map(Iterator::collect).unwrap_or_default()
}

/// What a device can really do.
pub struct Probe {
    pub channels: usize,
    pub rates: Vec<u32>,
    /// Rate to use when the user leaves it to the program.
    automatic: Option<u32>,
}

pub fn probe(name: Option<&str>) -> Option<Probe> {
    // A Linux "plughw" entry claims to do anything by converting. The matching
    // "hw" entry tells the real input count and rates. It is queried and closed
    // first, because the hardware cannot be opened twice.
    let native = name
        .and_then(|n| n.strip_prefix("plughw:"))
        .and_then(|rest| find_device(Some(&format!("hw:{rest}"))))
        .map(|d| configs_of(&d))
        .filter(|c| !c.is_empty());
    if let Some(configs) = native {
        let rates = rates_of(&configs);
        let channels = configs.iter().map(|c| usize::from(c.channels())).max().unwrap_or(2);
        return Some(Probe { channels, automatic: input::preferred_rate(&rates), rates });
    }
    let device = find_device(name)?;
    let default = device.default_input_config().ok()?;
    Some(Probe {
        channels: usize::from(default.channels()).max(1),
        rates: rates_of(&configs_of(&device)),
        automatic: None,
    })
}

pub enum StartError {
    /// The saved device is not connected.
    Missing(String),
    Failed(String),
}

fn failed(e: impl std::fmt::Display) -> StartError {
    StartError::Failed(e.to_string())
}

/// Preference between sample formats the device offers.
fn quality(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::F32 => 5,
        SampleFormat::I32 => 4,
        SampleFormat::I16 => 3,
        SampleFormat::F64 => 2,
        SampleFormat::U16 => 1,
        _ => 0,
    }
}

pub struct Take {
    pub samples: Vec<f32>,
    pub lost: usize,
    pub clipped: usize,
}

pub struct Recorder {
    stream: Option<Stream>,
    stop: Arc<AtomicBool>,
    /// Frames collected so far, for the length limit.
    collected: Arc<AtomicUsize>,
    collector: Option<JoinHandle<(Vec<f32>, usize)>>,
    /// v1.4.0: pitch of each hop so far, for the live view.
    pitches: Arc<Mutex<Vec<f32>>>,
    limit: usize,
    pub meter: Arc<Meter>,
    error: Arc<AtomicBool>,
    seen: (usize, Instant),
    pub rate: u32,
    pub channels: usize,
    /// Set when the device could not do what was asked.
    pub notice: Option<String>,
}

fn input_stream<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    pick: ChannelPick,
    ring: Arc<Ring>,
    meter: Arc<Meter>,
    error: Arc<AtomicBool>,
) -> Result<Stream, StartError>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    let build = |config: &StreamConfig| {
        let (ring, meter, error) = (ring.clone(), meter.clone(), error.clone());
        device.build_input_stream(
            config,
            move |data: &[T], _| {
                // v1.1.0: no lock and no allocation on the audio thread.
                let mut frame = [0.0f32; MAX_CHANNELS];
                let n = channels.min(MAX_CHANNELS);
                for raw in data.chunks_exact(channels) {
                    for (f, s) in frame.iter_mut().zip(raw) {
                        *f = f32::from_sample(*s);
                    }
                    input::feed(&frame[..n], pick, &ring, &meter);
                }
            },
            move |e| {
                // v1.2.0: an unplugged device repeats this endlessly; report once.
                if !error.swap(true, Ordering::Relaxed) {
                    eprintln!("melotune: recording error: {e}");
                }
            },
            None,
        )
    };
    // v1.2.1: more headroom on Windows; a driver that refuses gets the default.
    if cfg!(windows) {
        let mut roomy = config.clone();
        roomy.buffer_size = cpal::BufferSize::Fixed(input::windows_capture_frames(roomy.sample_rate.0));
        if let Ok(stream) = build(&roomy) {
            return Ok(stream);
        }
    }
    build(config).map_err(failed)
}

impl Recorder {
    /// Opens the chosen input. With `keep` false only the meter works.
    pub fn start(settings: &Settings, keep: bool) -> Result<Recorder, StartError> {
        let name = settings.device.as_deref();
        let probe = probe(name);
        let device = find_device(name).ok_or_else(|| match name {
            Some(n) => StartError::Missing(n.to_string()),
            None => StartError::Failed("no audio input device".into()),
        })?;
        let busy = "the device could not be opened. It may be in use by another program or the \
                    sound server; try \"System default\" under Transport > Audio input.";
        let default = device.default_input_config().map_err(|e| failed(format!("{busy}\n({e})")))?;
        let channels = probe.as_ref().map_or(usize::from(default.channels()), |p| p.channels);
        let wanted = settings.rate.or_else(|| probe.as_ref().and_then(|p| p.automatic));
        let wanted = wanted.unwrap_or(default.sample_rate().0);
        let supported = configs_of(&device)
            .into_iter()
            .filter(|c| usize::from(c.channels()) == channels)
            .filter(|c| (c.min_sample_rate().0..=c.max_sample_rate().0).contains(&wanted))
            .max_by_key(|c| quality(c.sample_format()))
            .map(|c| c.with_sample_rate(cpal::SampleRate(wanted)))
            .unwrap_or(default);
        let config = supported.config();
        let rate = config.sample_rate.0;
        let channels = usize::from(config.channels).max(1);
        let pick = settings.channel.fit(channels);
        let mut notice = Vec::new();
        if settings.rate.is_some_and(|r| r != rate) {
            notice.push(format!("the device does not offer that rate; using {rate} Hz"));
        }
        if pick != settings.channel {
            notice.push("the saved input does not exist on this device; using Automatic".into());
        }

        let width = pick.width(channels);
        let limit = if keep { rate as usize * MAX_RECORD_SECONDS } else { 0 };
        // Room for a few seconds, in case the collector is delayed.
        let ring = Arc::new(Ring::new(rate as usize * width * if width == 1 { 4 } else { 2 }));
        let stop = Arc::new(AtomicBool::new(false));
        let collected = Arc::new(AtomicUsize::new(0));
        let pitches = Arc::new(Mutex::new(Vec::new()));
        // A thread of its own, because dialogs stall the UI loop's timer.
        let collector = {
            let pitches = pitches.clone();
            let (ring, stop, collected) = (ring.clone(), stop.clone(), collected.clone());
            std::thread::Builder::new()
                .name("melotune-record".into())
                .spawn(move || {
                    let mut take = Collector::new(width, limit);
                    let mut queued = Vec::new();
                    let mut lost = 0;
                    let mut live = LivePitch::new(rate);
                    let mut seen = 0;
                    loop {
                        // Read the flag first, so the final drain gets everything.
                        let last = stop.load(Ordering::Acquire);
                        // Overflow after the take is full is not a loss.
                        if !take.is_full() {
                            lost = ring.dropped();
                        }
                        queued.clear();
                        ring.drain_into(&mut queued);
                        take.add(&queued);
                        let found = live.push(take.since(seen));
                        seen = take.frames();
                        if let Ok(mut all) = pitches.lock() {
                            all.extend(found);
                        }
                        collected.store(take.frames(), Ordering::Relaxed);
                        if last {
                            return (take.finish(), lost);
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                })
                .map_err(failed)?
        };
        let meter = Arc::new(Meter::default());
        let error = Arc::new(AtomicBool::new(false));
        let mut recorder = Recorder {
            stream: None,
            stop,
            collected,
            collector: Some(collector),
            pitches,
            limit,
            meter: meter.clone(),
            error: error.clone(),
            seen: (0, Instant::now()),
            rate,
            channels,
            notice: (!notice.is_empty()).then(|| notice.join("; ")),
        };
        macro_rules! open {
            ($t:ty) => {
                input_stream::<$t>(&device, &config, pick, ring, meter, error)
            };
        }
        // v1.2.0: every sample format the audio library knows.
        let stream = match supported.sample_format() {
            SampleFormat::F32 => open!(f32),
            SampleFormat::F64 => open!(f64),
            SampleFormat::I8 => open!(i8),
            SampleFormat::I16 => open!(i16),
            SampleFormat::I32 => open!(i32),
            SampleFormat::I64 => open!(i64),
            SampleFormat::U8 => open!(u8),
            SampleFormat::U16 => open!(u16),
            SampleFormat::U32 => open!(u32),
            SampleFormat::U64 => open!(u64),
            f => Err(failed(format!("unsupported device format {f}"))),
        }?;
        stream.play().map_err(failed)?;
        recorder.stream = Some(stream);
        recorder.seen.1 = Instant::now();
        Ok(recorder)
    }

    /// Pitch frames from hop `from` onwards.
    pub fn pitches_since(&self, from: usize) -> Vec<f32> {
        self.pitches.lock().map_or_else(|_| Vec::new(), |p| p[from.min(p.len())..].to_vec())
    }

    // v1.0.1: lets the UI finish a take that hit the length limit.
    pub fn is_full(&self) -> bool {
        self.limit > 0 && self.collected.load(Ordering::Relaxed) >= self.limit
    }

    pub fn seconds(&self) -> f64 {
        self.collected.load(Ordering::Relaxed) as f64 / f64::from(self.rate.max(1))
    }

    /// True when the device has stopped delivering audio (unplugged, crashed).
    pub fn dead(&mut self) -> bool {
        let frames = self.meter.frames();
        if frames != self.seen.0 {
            self.seen = (frames, Instant::now());
            return false;
        }
        // Some devices need seconds to start; a reported error needs less proof.
        let patience = match (frames, self.error.load(Ordering::Relaxed)) {
            (_, true) => 500,
            (0, false) => 5000,
            _ => 2000,
        };
        self.seen.1.elapsed() > Duration::from_millis(patience)
    }

    pub fn finish(mut self) -> Take {
        // v1.2.0: let audio still inside the driver arrive before closing.
        if !self.error.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(150));
        }
        drop(self.stream.take());
        self.stop.store(true, Ordering::Release);
        let (samples, lost) = self.collector.take().and_then(|c| c.join().ok()).unwrap_or_default();
        Take { samples, lost, clipped: self.meter.clipped() }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        drop(self.stream.take());
        self.stop.store(true, Ordering::Release);
    }
}
