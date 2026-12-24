use anyhow::{bail, Result};
use windows::core::GUID;
use windows::Win32::Media::Audio::{
    IAudioClient, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::CoTaskMemFree;

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 0x0003;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;

const SUBFORMAT_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBFORMAT_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// Owns the COM allocation from GetMixFormat, including on failed initialization/retry.
pub(crate) struct MixFormat(*mut WAVEFORMATEX);

impl MixFormat {
    pub fn get(client: &IAudioClient) -> windows::core::Result<Self> {
        unsafe { client.GetMixFormat().map(Self) }
    }

    pub fn as_ptr(&self) -> *const WAVEFORMATEX {
        self.0
    }

    pub fn parse(&self) -> Result<ParsedWaveFormat> {
        unsafe { ParsedWaveFormat::from_ptr(self.0) }
    }
}

impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleKind {
    F32,
    I16,
    I24Packed,
    I32,
}

#[derive(Debug, Clone, Copy)]
pub struct ParsedWaveFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub valid_bits: u16,
    pub block_align: u16,
    pub sample_kind: SampleKind,
}

impl ParsedWaveFormat {
    /// Parses a WASAPI `WAVEFORMATEX` pointer (including `WAVEFORMATEXTENSIBLE`).
    ///
    /// # Safety
    /// `ptr` must be a valid pointer returned by WASAPI (`GetMixFormat`, etc.).
    pub unsafe fn from_ptr(ptr: *const WAVEFORMATEX) -> Result<Self> {
        if ptr.is_null() {
            bail!("Null WAVEFORMATEX pointer");
        }
        let wf = *ptr;
        let tag = wf.wFormatTag;
        let bits = wf.wBitsPerSample;
        let mut valid_bits = bits;

        let sample_kind = match tag {
            WAVE_FORMAT_IEEE_FLOAT_TAG => {
                if bits != 32 {
                    bail!("Unsupported IEEE float bit depth: {bits}");
                }
                SampleKind::F32
            }
            tag if tag == WAVE_FORMAT_PCM as u16 => match bits {
                16 => SampleKind::I16,
                24 => SampleKind::I24Packed,
                32 => SampleKind::I32,
                _ => bail!("Unsupported PCM bit depth: {bits}"),
            },
            WAVE_FORMAT_EXTENSIBLE_TAG => {
                let ext = *(ptr as *const WAVEFORMATEXTENSIBLE);
                valid_bits = ext.Samples.wValidBitsPerSample;
                let sub = ext.SubFormat;
                if sub == SUBFORMAT_IEEE_FLOAT && bits == 32 {
                    SampleKind::F32
                } else if sub == SUBFORMAT_PCM {
                    match bits {
                        16 => SampleKind::I16,
                        24 => SampleKind::I24Packed,
                        32 => SampleKind::I32,
                        _ => bail!("Unsupported extensible PCM bit depth: {bits}"),
                    }
                } else {
                    bail!("Unsupported WAVEFORMATEXTENSIBLE subformat: {sub:?}, bits={bits}");
                }
            }
            _ => bail!("Unsupported WAVEFORMATEX tag: 0x{tag:04x}"),
        };

        Ok(Self {
            sample_rate: wf.nSamplesPerSec,
            channels: wf.nChannels,
            bits_per_sample: bits,
            valid_bits,
            block_align: wf.nBlockAlign,
            sample_kind,
        })
    }

    #[inline]
    pub fn bytes_per_sample(&self) -> usize {
        (self.bits_per_sample / 8) as usize
    }

    /// Reads one sample from `src` at byte offset and converts to normalized `f32` in `[-1.0, 1.0]`.
    #[inline]
    fn read_sample(&self, bytes: &[u8]) -> f32 {
        match self.sample_kind {
            SampleKind::F32 => {
                let v = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                if v.is_finite() { v } else { 0.0 }
            }
            SampleKind::I16 => {
                let v = i16::from_le_bytes([bytes[0], bytes[1]]);
                (v as f32) / 32768.0
            }
            SampleKind::I24Packed => {
                let raw = ((bytes[2] as i8 as i32) << 16)
                    | ((bytes[1] as i32) << 8)
                    | (bytes[0] as i32);
                (raw as f32) / 8_388_608.0
            }
            SampleKind::I32 => {
                let v = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                (v as f32) / 2_147_483_648.0
            }
        }
    }

    /// Writes one normalized `f32` sample to `dst`.
    #[inline]
    fn write_sample(&self, dst: &mut [u8], val: f32) {
        let clamped = val.clamp(-1.0, 1.0);
        match self.sample_kind {
            SampleKind::F32 => {
                dst[0..4].copy_from_slice(&clamped.to_le_bytes());
            }
            SampleKind::I16 => {
                let s = (clamped * 32767.0).round() as i16;
                dst[0..2].copy_from_slice(&s.to_le_bytes());
            }
            SampleKind::I24Packed => {
                let s = (clamped * 8_388_607.0).round() as i32;
                dst[0] = (s & 0xFF) as u8;
                dst[1] = ((s >> 8) & 0xFF) as u8;
                dst[2] = ((s >> 16) & 0xFF) as u8;
            }
            SampleKind::I32 => {
                let s = (clamped as f64 * 2_147_483_647.0).round() as i32;
                dst[0..4].copy_from_slice(&s.to_le_bytes());
            }
        }
    }

    /// Reads frame `frame_idx` from a captured WASAPI buffer and downmixes/expands to stereo `[l, r]`.
    #[inline]
    pub fn read_stereo_frame(&self, raw: &[u8], frame_idx: usize) -> [f32; 2] {
        let frame_bytes = self.block_align as usize;
        let bps = self.bytes_per_sample();
        let base = frame_idx * frame_bytes;
        let ch = self.channels as usize;

        match ch {
            0 => [0.0, 0.0],
            1 => {
                let s = self.read_sample(&raw[base..base + bps]);
                [s, s]
            }
            2 => {
                let l = self.read_sample(&raw[base..base + bps]);
                let r = self.read_sample(&raw[base + bps..base + 2 * bps]);
                [l, r]
            }
            _ => {
                // Standard Windows channel order: FL(0), FR(1), FC(2), LFE(3), BL(4), BR(5)...
                let fl = self.read_sample(&raw[base..base + bps]);
                let fr = self.read_sample(&raw[base + bps..base + 2 * bps]);
                let mut l = fl;
                let mut r = fr;
                if ch >= 3 {
                    let fc = self.read_sample(&raw[base + 2 * bps..base + 3 * bps]);
                    l += 0.7071 * fc;
                    r += 0.7071 * fc;
                }
                if ch >= 6 {
                    let bl = self.read_sample(&raw[base + 4 * bps..base + 5 * bps]);
                    let br = self.read_sample(&raw[base + 5 * bps..base + 6 * bps]);
                    l += 0.7071 * bl;
                    r += 0.7071 * br;
                }
                [l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0)]
            }
        }
    }

    /// Writes stereo `[l, r]` into frame `frame_idx` of a WASAPI render buffer.
    #[inline]
    pub fn write_stereo_frame(&self, dst: &mut [u8], frame_idx: usize, frame: [f32; 2]) {
        let frame_bytes = self.block_align as usize;
        let bps = self.bytes_per_sample();
        let base = frame_idx * frame_bytes;
        let ch = self.channels as usize;

        match ch {
            0 => {}
            1 => {
                let mono = 0.5 * (frame[0] + frame[1]);
                self.write_sample(&mut dst[base..base + bps], mono);
            }
            2 => {
                self.write_sample(&mut dst[base..base + bps], frame[0]);
                self.write_sample(&mut dst[base + bps..base + 2 * bps], frame[1]);
            }
            _ => {
                // Write stereo into FL/FR and zero remaining surround channels.
                self.write_sample(&mut dst[base..base + bps], frame[0]);
                self.write_sample(&mut dst[base + bps..base + 2 * bps], frame[1]);
                let rest_start = base + 2 * bps;
                let rest_end = base + frame_bytes;
                dst[rest_start..rest_end].fill(0);
            }
        }
    }
}

/// Builds a `WAVEFORMATEXTENSIBLE` for Exclusive-mode format negotiation.
pub fn make_wave_format_extensible(
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    valid_bits: u16,
    is_float: bool,
) -> WAVEFORMATEXTENSIBLE {
    let block_align = channels * (bits_per_sample / 8);
    let avg_bytes = sample_rate * (block_align as u32);
    let channel_mask = match channels {
        1 => 0x0000_0004, // SPEAKER_FRONT_CENTER
        2 => 0x0000_0003, // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
        _ => 0x0000_0003,
    };

    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE_TAG,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: avg_bytes,
            nBlockAlign: block_align,
            wBitsPerSample: bits_per_sample,
            cbSize: 22,
        },
        Samples: windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: valid_bits,
        },
        dwChannelMask: channel_mask,
        SubFormat: if is_float {
            SUBFORMAT_IEEE_FLOAT
        } else {
            SUBFORMAT_PCM
        },
    }
}
