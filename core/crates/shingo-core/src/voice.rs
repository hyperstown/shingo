//! Voice messages: what the microphone recorded, encoded the way
//! Signal-Desktop's ts/workers/mp3Encoder.std.ts does it, with the
//! waveform of its ts/util/waveformBuilder.std.ts.

use std::ffi::c_int;

use mp3lame_sys as lame;

/// Signal-Desktop's encoder settings.
const BIT_RATE: c_int = 90;
const QUALITY: c_int = 7;
/// How many samples go to LAME at once.
const CHUNK: usize = 64 * 1024;
/// The largest frame LAME writes, VBR header included.
const MAX_FRAME: usize = 7200;

/// See `audioWaveform` in SignalService.proto.
const MAX_WAVEFORM_SIZE: usize = 100;
const HALF_SIZE: usize = MAX_WAVEFORM_SIZE / 2;
/// Quieter than this, in dB, is silence on the waveform.
const NOISE_BED: f64 = -60.0;

#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("nothing was recorded")]
    Empty,
    #[error("the MP3 encoder failed")]
    Encoder,
}

pub struct VoiceNote {
    pub mp3: Vec<u8>,
    /// One byte per bar, 0 for silence and 255 for the loudest.
    pub waveform: Vec<u8>,
    /// In seconds.
    pub duration: f64,
}

/// Encodes 16-bit mono samples.
pub fn encode(samples: &[i16], sample_rate: u32) -> Result<VoiceNote, VoiceError> {
    if samples.is_empty() {
        return Err(VoiceError::Empty);
    }
    let mut waveform = WaveformBuilder::new();
    for &sample in samples {
        waveform.push(f64::from(sample) / 32768.0);
    }
    let mp3 = Lame::new(sample_rate)?.encode(samples)?;
    Ok(VoiceNote {
        mp3,
        waveform: waveform.collect(),
        duration: samples.len() as f64 / f64::from(sample_rate),
    })
}

struct Lame(*mut lame::lame_global_flags);

impl Lame {
    fn new(sample_rate: u32) -> Result<Self, VoiceError> {
        let rate = c_int::try_from(sample_rate).map_err(|_| VoiceError::Encoder)?;
        // SAFETY: lame_init has no preconditions; a null result is checked.
        let flags = unsafe { lame::lame_init() };
        if flags.is_null() {
            return Err(VoiceError::Encoder);
        }
        let result = Self(flags);
        // SAFETY: `flags` came from lame_init and isn't closed until drop.
        let configured = unsafe {
            lame::lame_set_num_channels(flags, 1) == 0
                && lame::lame_set_mode(flags, lame::MPEG_mode::MONO) == 0
                && lame::lame_set_in_samplerate(flags, rate) == 0
                && lame::lame_set_VBR(flags, lame::vbr_mode::vbr_abr) == 0
                && lame::lame_set_VBR_mean_bitrate_kbps(flags, BIT_RATE) == 0
                && lame::lame_set_quality(flags, QUALITY) == 0
                && lame::lame_init_params(flags) >= 0
        };
        if configured {
            Ok(result)
        } else {
            Err(VoiceError::Encoder)
        }
    }

    fn encode(&mut self, samples: &[i16]) -> Result<Vec<u8>, VoiceError> {
        let mut result = Vec::new();
        for chunk in samples.chunks(CHUNK) {
            // The worst case lame.h gives for a buffer of samples.
            let mut buffer = vec![0u8; chunk.len() * 5 / 4 + MAX_FRAME];
            // SAFETY: both channels point at `chunk.len()` samples (mono
            // ignores the right one), and `buffer` is as long as we say.
            let written = unsafe {
                lame::lame_encode_buffer(
                    self.0,
                    chunk.as_ptr(),
                    chunk.as_ptr(),
                    chunk.len() as c_int,
                    buffer.as_mut_ptr(),
                    buffer.len() as c_int,
                )
            };
            let written = usize::try_from(written).map_err(|_| VoiceError::Encoder)?;
            result.extend_from_slice(&buffer[..written]);
        }
        let mut buffer = vec![0u8; MAX_FRAME];
        // SAFETY: `buffer` is as long as we say.
        let written = unsafe {
            lame::lame_encode_flush(self.0, buffer.as_mut_ptr(), buffer.len() as c_int)
        };
        let written = usize::try_from(written).map_err(|_| VoiceError::Encoder)?;
        result.extend_from_slice(&buffer[..written]);

        // The first frame held the place of the VBR header, which knows the
        // duration only now.
        let mut tag = vec![0u8; MAX_FRAME];
        // SAFETY: `tag` is as long as we say.
        let size = unsafe { lame::lame_get_lametag_frame(self.0, tag.as_mut_ptr(), tag.len()) };
        if size > 0 && size <= tag.len() && size <= result.len() {
            result[..size].copy_from_slice(&tag[..size]);
        }
        Ok(result)
    }
}

impl Drop for Lame {
    fn drop(&mut self) {
        // SAFETY: the flags came from lame_init and are closed once.
        unsafe {
            lame::lame_close(self.0);
        }
    }
}

/// The mean square of the samples in each of up to 100 bars: when the
/// bars run out, pairs of them merge and each takes twice the samples.
struct WaveformBuilder {
    waveform: Vec<f64>,
    length: usize,
    shift: u32,
}

impl WaveformBuilder {
    fn new() -> Self {
        Self {
            waveform: vec![0.0; MAX_WAVEFORM_SIZE],
            length: 0,
            shift: 0,
        }
    }

    fn push(&mut self, sample: f64) {
        let mut index = self.length >> self.shift;
        if index >= MAX_WAVEFORM_SIZE {
            for i in 0..HALF_SIZE {
                self.waveform[i] = (self.waveform[i * 2] + self.waveform[i * 2 + 1]) / 2.0;
            }
            self.waveform[HALF_SIZE..].fill(0.0);
            self.shift += 1;
            index = HALF_SIZE;
        }
        self.waveform[index] += sample * sample / f64::from(1u32 << self.shift);
        self.length += 1;
    }

    fn collect(mut self) -> Vec<u8> {
        let mut length = self.length >> self.shift;
        // The last bar may have fewer samples.
        let last = self.length % (1usize << self.shift);
        if last != 0 {
            self.waveform[length] *= (1usize << self.shift) as f64 / last as f64;
            length += 1;
        }
        self.waveform[..length].iter().map(|&mean| to_peak(mean)).collect()
    }
}

fn to_peak(mean_square: f64) -> u8 {
    let value = (10.0 * mean_square.log10() - NOISE_BED).max(0.0) / -NOISE_BED;
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: usize, sample_rate: usize, amplitude: f64) -> Vec<i16> {
        (0..seconds * sample_rate)
            .map(|i| {
                let phase = i as f64 * 440.0 * std::f64::consts::TAU / sample_rate as f64;
                (phase.sin() * amplitude * 32767.0) as i16
            })
            .collect()
    }

    #[test]
    fn encodes_with_a_vbr_header() {
        let note = encode(&tone(2, 48_000, 0.5), 48_000).unwrap();
        assert!(note.mp3.len() > 1000);
        // An MPEG audio frame starts the file, with the Xing header in it.
        assert_eq!(note.mp3[0], 0xFF);
        assert!(note.mp3[..1000].windows(4).any(|w| w == b"Xing"));
    }

    #[test]
    fn waveform_has_at_most_100_bars() {
        let note = encode(&tone(3, 48_000, 0.5), 48_000).unwrap();
        assert!(!note.waveform.is_empty() && note.waveform.len() <= MAX_WAVEFORM_SIZE);
        // A steady tone at half volume is about -9 dB everywhere.
        assert!(note.waveform.iter().all(|&bar| (200..=230).contains(&bar)));

        let silence = encode(&vec![0; 48_000], 48_000).unwrap();
        assert!(silence.waveform.iter().all(|&bar| bar == 0));

        // Fewer samples than bars give a bar each.
        let mut builder = WaveformBuilder::new();
        for _ in 0..50 {
            builder.push(0.5);
        }
        assert_eq!(builder.collect(), vec![to_peak(0.25); 50]);
    }

    #[test]
    fn nothing_recorded_is_an_error() {
        assert!(matches!(encode(&[], 48_000), Err(VoiceError::Empty)));
    }
}
