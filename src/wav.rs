//! Bounds-checked RIFF/WAVE reader and writer (PCM 8/16/24/32, float 32/64).

use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

/// Hard limits so a hostile or corrupt file cannot exhaust memory.
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_FRAMES: usize = 48_000 * 60 * 30;
const MAX_CHANNELS: usize = 32;

/// Mono audio. Multichannel input is down-mixed on load.
#[derive(Clone, Debug, PartialEq)]
pub struct Audio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

pub fn read(path: &Path) -> io::Result<Audio> {
    // Checked before opening: opening a FIFO would block forever.
    if !std::fs::metadata(path)?.is_file() {
        return Err(bad("not a regular file"));
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(bad("not a regular file"));
    }
    let mut data = Vec::new();
    // `take` enforces the limit even if the file grows while being read.
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(bad("file exceeds 512 MiB limit"));
    }
    decode(&data)
}

pub fn decode(data: &[u8]) -> io::Result<Audio> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(bad("not a RIFF/WAVE file"));
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, usize, u32, usize)> = None;
    let mut body: Option<&[u8]> = None;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let len = le32(&data[pos + 4..pos + 8]) as usize;
        let start = pos + 8;
        // Truncated chunks are clamped rather than trusted.
        let end = start.saturating_add(len).min(data.len());
        let chunk = &data[start..end];
        if id == b"fmt " {
            if chunk.len() < 16 {
                return Err(bad("short fmt chunk"));
            }
            let mut tag = le16(&chunk[0..2]);
            let channels = le16(&chunk[2..4]) as usize;
            let rate = le32(&chunk[4..8]);
            let bits = le16(&chunk[14..16]) as usize;
            if tag == 0xFFFE && chunk.len() >= 26 {
                tag = le16(&chunk[24..26]);
            }
            fmt = Some((tag, channels, rate, bits));
        } else if id == b"data" {
            body = Some(chunk);
        }
        pos = start.saturating_add(len).saturating_add(len & 1);
    }
    let (tag, channels, rate, bits) = fmt.ok_or_else(|| bad("missing fmt chunk"))?;
    let body = body.ok_or_else(|| bad("missing data chunk"))?;
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(bad("unsupported channel count"));
    }
    if !(8_000..=384_000).contains(&rate) {
        return Err(bad("unsupported sample rate"));
    }
    let conv: fn(&[u8]) -> f32 = match (tag, bits) {
        (1, 8) => |b| (b[0] as f32 - 128.0) / 128.0,
        (1, 16) => |b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
        (1, 24) => |b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        (1, 32) => |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        (3, 32) => |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        (3, 64) => |b| f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
        _ => return Err(bad("unsupported sample format")),
    };
    let width = bits / 8;
    let frame = width * channels;
    let frames = body.len() / frame;
    if frames > MAX_FRAMES {
        return Err(bad("audio longer than the 30 minute limit"));
    }
    let samples = body
        .chunks_exact(frame)
        .map(|f| {
            let sum: f32 = f.chunks_exact(width).map(conv).sum();
            let v = sum / channels as f32;
            // NaN/Inf from float files would poison every later FFT.
            if v.is_finite() {
                v.clamp(-8.0, 8.0)
            } else {
                0.0
            }
        })
        .collect();
    Ok(Audio { sample_rate: rate, samples })
}

#[derive(Clone, Copy, Debug)]
pub enum Depth {
    Pcm16,
    Pcm24,
    Float32,
}

/// Writes to a temporary sibling then renames, so a failed export never
/// destroys an existing file.
pub fn write(path: &Path, audio: &Audio, depth: Depth) -> io::Result<()> {
    crate::project::atomic_write(path, |file| {
        let mut w = BufWriter::new(file);
        encode(&mut w, audio, depth)?;
        w.flush()
    })
}

fn encode<W: Write>(w: &mut W, audio: &Audio, depth: Depth) -> io::Result<()> {
    let (tag, bits): (u16, u16) = match depth {
        Depth::Pcm16 => (1, 16),
        Depth::Pcm24 => (1, 24),
        Depth::Float32 => (3, 32),
    };
    let width = u32::from(bits / 8);
    let len = u32::try_from(audio.samples.len())
        .ok()
        .and_then(|n| n.checked_mul(width))
        .filter(|n| *n < u32::MAX - 64)
        .ok_or_else(|| bad("audio too large for WAV"))?;
    let pad = len & 1;
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + len + pad).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&tag.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&audio.sample_rate.to_le_bytes())?;
    w.write_all(&(audio.sample_rate * width).to_le_bytes())?;
    w.write_all(&(bits / 8).to_le_bytes())?;
    w.write_all(&bits.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&len.to_le_bytes())?;
    for &s in &audio.samples {
        match depth {
            Depth::Pcm16 => {
                let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                w.write_all(&v.to_le_bytes())?;
            }
            Depth::Pcm24 => {
                let v = (s.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
                w.write_all(&v.to_le_bytes()[0..3])?;
            }
            Depth::Float32 => w.write_all(&s.to_le_bytes())?,
        }
    }
    if pad == 1 {
        w.write_all(&[0])?;
    }
    Ok(())
}
