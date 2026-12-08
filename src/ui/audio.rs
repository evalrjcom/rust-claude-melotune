//! cpal playback and recording. Streams are dropped (and the device released)
//! as soon as the `Player` or `Recorder` goes away.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use melotune::ring::Ring;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_RECORD_SECONDS: usize = 600;

pub fn output_rate() -> Option<u32> {
    let device = cpal::default_host().default_output_device()?;
    Some(device.default_output_config().ok()?.sample_rate().0)
}

struct Shared {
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
    data: Arc<Vec<f32>>,
    range: (usize, usize),
    looping: bool,
    shared: Arc<Shared>,
) -> Result<Stream, String> {
    let channels = usize::from(config.channels).max(1);
    let failed = shared.clone();
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _| {
                // No locks or allocation on the audio thread.
                let mut pos = shared.position.load(Ordering::Relaxed);
                for frame in out.chunks_mut(channels) {
                    if pos >= range.1 {
                        if looping && range.1 > range.0 {
                            pos = range.0;
                        } else {
                            shared.done.store(true, Ordering::Relaxed);
                        }
                    }
                    let v = if pos < range.1 {
                        let v = data.get(pos).copied().unwrap_or(0.0).clamp(-1.0, 1.0);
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
        let shared = Arc::new(Shared {
            position: AtomicUsize::new(from.clamp(range.0, range.1)),
            done: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        });
        let data = Arc::new(data);
        let s = shared.clone();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => output_stream::<f32>(&device, &config, data, range, looping, s),
            SampleFormat::I16 => output_stream::<i16>(&device, &config, data, range, looping, s),
            SampleFormat::U16 => output_stream::<u16>(&device, &config, data, range, looping, s),
            SampleFormat::I32 => output_stream::<i32>(&device, &config, data, range, looping, s),
            f => Err(format!("unsupported device format {f}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Player { _stream: stream, shared, rate: config.sample_rate.0 })
    }

    pub fn seconds(&self) -> f64 {
        self.shared.position.load(Ordering::Relaxed) as f64 / f64::from(self.rate)
    }

    pub fn finished(&self) -> bool {
        self.shared.done.load(Ordering::Relaxed) || self.shared.failed.load(Ordering::Relaxed)
    }
}

pub struct Recorder {
    stream: Option<Stream>,
    stop: Arc<AtomicBool>,
    /// Samples collected so far, for the length limit.
    collected: Arc<AtomicUsize>,
    collector: Option<JoinHandle<(Vec<f32>, usize)>>,
    limit: usize,
    pub rate: u32,
}

fn input_stream<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    ring: Arc<Ring>,
) -> Result<Stream, String>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                // v1.1.0: no lock and no allocation on the audio thread.
                for frame in data.chunks(channels) {
                    let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                    ring.push(sum / frame.len() as f32);
                }
            },
            |e| eprintln!("melotune: recording error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

impl Recorder {
    pub fn start() -> Result<Recorder, String> {
        let device = cpal::default_host().default_input_device().ok_or("no audio input device")?;
        let supported = device.default_input_config().map_err(|e| e.to_string())?;
        let config = supported.config();
        let rate = config.sample_rate.0;
        let limit = rate as usize * MAX_RECORD_SECONDS;
        // Room for a few seconds, in case the collector is delayed.
        let ring = Arc::new(Ring::new(rate as usize * 4));
        let stop = Arc::new(AtomicBool::new(false));
        let collected = Arc::new(AtomicUsize::new(0));
        // A thread of its own, because dialogs stall the UI loop's timer.
        let collector = {
            let (ring, stop, collected) = (ring.clone(), stop.clone(), collected.clone());
            std::thread::Builder::new()
                .name("melotune-record".into())
                .spawn(move || {
                    let mut take = Vec::with_capacity(rate as usize * 60);
                    let mut lost = 0;
                    loop {
                        // Read the flag first, so the final drain gets everything.
                        let last = stop.load(Ordering::Acquire);
                        // Overflow after the take is full is not a loss.
                        if take.len() < limit {
                            lost = ring.dropped();
                        }
                        ring.drain_into(&mut take);
                        take.truncate(limit);
                        collected.store(take.len(), Ordering::Relaxed);
                        if last {
                            return (take, lost);
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                })
                .map_err(|e| e.to_string())?
        };
        let mut recorder =
            Recorder { stream: None, stop, collected, collector: Some(collector), limit, rate };
        let r = ring;
        let stream = match supported.sample_format() {
            SampleFormat::F32 => input_stream::<f32>(&device, &config, r),
            SampleFormat::I16 => input_stream::<i16>(&device, &config, r),
            SampleFormat::U16 => input_stream::<u16>(&device, &config, r),
            SampleFormat::I32 => input_stream::<i32>(&device, &config, r),
            f => Err(format!("unsupported device format {f}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        recorder.stream = Some(stream);
        Ok(recorder)
    }

    // v1.0.1: lets the UI finish a take that hit the length limit.
    pub fn is_full(&self) -> bool {
        self.collected.load(Ordering::Relaxed) >= self.limit
    }

    /// Stops and returns the take and the number of samples that were lost.
    pub fn finish(mut self) -> (Vec<f32>, usize) {
        drop(self.stream.take());
        self.stop.store(true, Ordering::Release);
        self.collector.take().and_then(|c| c.join().ok()).unwrap_or_default()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        drop(self.stream.take());
        self.stop.store(true, Ordering::Release);
    }
}
