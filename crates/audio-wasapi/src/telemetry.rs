use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::time::Instant;
use parking_lot::Mutex;

use crate::render::RenderMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SourceStatus {
    Stopped = 0,
    Starting = 1,
    Running = 2,
    Reconnecting = 3,
    Error = 4,
}

impl SourceStatus {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Starting,
            2 => Self::Running,
            3 => Self::Reconnecting,
            4 => Self::Error,
            _ => Self::Stopped,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TargetStatus {
    Stopped = 0,
    Priming = 1,
    Running = 2,
    Reconnecting = 3,
    Error = 4,
}

impl TargetStatus {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Priming,
            2 => Self::Running,
            3 => Self::Reconnecting,
            4 => Self::Error,
            _ => Self::Stopped,
        }
    }
}

/// Lock-free runtime parameters modified from the UI thread and read on the audio thread.
pub struct TargetLiveParams {
    volume_bits: AtomicU32,
    muted: AtomicBool,
    target_buffer_ms_bits: AtomicU32,
    delay_comp_ms_bits: AtomicU32,
    clock_sync_enabled: AtomicBool,
}

impl TargetLiveParams {
    pub fn new(
        volume: f32,
        muted: bool,
        target_buffer_ms: f32,
        delay_comp_ms: f32,
        clock_sync_enabled: bool,
    ) -> Self {
        Self {
            volume_bits: AtomicU32::new(volume.to_bits()),
            muted: AtomicBool::new(muted),
            target_buffer_ms_bits: AtomicU32::new(target_buffer_ms.to_bits()),
            delay_comp_ms_bits: AtomicU32::new(delay_comp_ms.to_bits()),
            clock_sync_enabled: AtomicBool::new(clock_sync_enabled),
        }
    }

    #[inline]
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }
    #[inline]
    pub fn set_volume(&self, v: f32) {
        self.volume_bits.store(v.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }
    #[inline]
    pub fn set_muted(&self, m: bool) {
        self.muted.store(m, Ordering::Relaxed);
    }

    #[inline]
    pub fn target_buffer_ms(&self) -> f32 {
        f32::from_bits(self.target_buffer_ms_bits.load(Ordering::Relaxed))
    }
    #[inline]
    pub fn set_target_buffer_ms(&self, ms: f32) {
        self.target_buffer_ms_bits
            .store(ms.clamp(1.5, 40.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn delay_comp_ms(&self) -> f32 {
        f32::from_bits(self.delay_comp_ms_bits.load(Ordering::Relaxed))
    }
    #[inline]
    pub fn set_delay_comp_ms(&self, ms: f32) {
        self.delay_comp_ms_bits
            .store(ms.clamp(0.0, 80.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn clock_sync_enabled(&self) -> bool {
        self.clock_sync_enabled.load(Ordering::Relaxed)
    }
    #[inline]
    pub fn set_clock_sync_enabled(&self, enabled: bool) {
        self.clock_sync_enabled.store(enabled, Ordering::Relaxed);
    }
}

/// Lock-free telemetry written by the capture + pacer workers.
pub struct SourceTelemetry {
    pub epoch: Instant,
    /// SeqLock counter (odd while capture is committing frames, even when quiescent).
    pub push_seq: AtomicU64,
    /// Timestamp (ns since `epoch`) when the most recent capture packet finished committing.
    pub last_push_nanos: AtomicU64,
    /// Smoothed duration (ms) of capture packets arriving from Windows Audio Engine.
    pub capture_packet_ms_bits: AtomicU32,
    pub status: AtomicU8,
    pub sample_rate: AtomicU32,
    pub channels: AtomicU32,
    pub pacer_active: AtomicBool,
    pub pacer_period_ms_bits: AtomicU32,
    pub event_driven: AtomicBool,
    pub peak_l_bits: AtomicU32,
    pub peak_r_bits: AtomicU32,
    pub rms_l_bits: AtomicU32,
    pub rms_r_bits: AtomicU32,
    pub captured_frames: AtomicU64,
    pub last_error: Mutex<Option<String>>,
}

impl SourceTelemetry {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            push_seq: AtomicU64::new(0),
            last_push_nanos: AtomicU64::new(0),
            capture_packet_ms_bits: AtomicU32::new(10.0f32.to_bits()),
            status: AtomicU8::new(SourceStatus::Starting as u8),
            sample_rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            pacer_active: AtomicBool::new(false),
            pacer_period_ms_bits: AtomicU32::new(0.0f32.to_bits()),
            event_driven: AtomicBool::new(false),
            peak_l_bits: AtomicU32::new(0.0f32.to_bits()),
            peak_r_bits: AtomicU32::new(0.0f32.to_bits()),
            rms_l_bits: AtomicU32::new(0.0f32.to_bits()),
            rms_r_bits: AtomicU32::new(0.0f32.to_bits()),
            captured_frames: AtomicU64::new(0),
            last_error: Mutex::new(None),
        }
    }

    #[inline]
    pub fn now_nanos(&self) -> u64 {
        self.epoch.elapsed().as_nanos() as u64
    }

    pub fn snapshot(&self) -> SourceTelemetrySnapshot {
        SourceTelemetrySnapshot {
            status: SourceStatus::from_u8(self.status.load(Ordering::Relaxed)),
            sample_rate: self.sample_rate.load(Ordering::Relaxed),
            channels: self.channels.load(Ordering::Relaxed) as u16,
            pacer_active: self.pacer_active.load(Ordering::Relaxed),
            pacer_period_ms: f32::from_bits(self.pacer_period_ms_bits.load(Ordering::Relaxed)),
            event_driven: self.event_driven.load(Ordering::Relaxed),
            peak_l: f32::from_bits(self.peak_l_bits.load(Ordering::Relaxed)),
            peak_r: f32::from_bits(self.peak_r_bits.load(Ordering::Relaxed)),
            rms_l: f32::from_bits(self.rms_l_bits.load(Ordering::Relaxed)),
            rms_r: f32::from_bits(self.rms_r_bits.load(Ordering::Relaxed)),
            captured_frames: self.captured_frames.load(Ordering::Relaxed),
            last_error: self.last_error.lock().clone(),
        }
    }
}

/// Lock-free telemetry written by each render worker.
pub struct TargetTelemetry {
    pub device_id: String,
    pub device_name: String,
    pub mode: RenderMode,
    pub status: AtomicU8,
    pub sample_rate: AtomicU32,
    pub channels: AtomicU32,
    pub hardware_period_ms_bits: AtomicU32,
    pub buffer_fill_ms_bits: AtomicU32,
    pub added_latency_ms_bits: AtomicU32,
    pub drift_ppm_bits: AtomicU32,
    pub total_offset_ppm_bits: AtomicU32,
    pub underruns: AtomicU64,
    pub overruns: AtomicU64,
    pub peak_l_bits: AtomicU32,
    pub peak_r_bits: AtomicU32,
    pub rms_l_bits: AtomicU32,
    pub rms_r_bits: AtomicU32,
    pub last_error: Mutex<Option<String>>,
}

impl TargetTelemetry {
    pub fn new(device_id: String, device_name: String, mode: RenderMode) -> Self {
        Self {
            device_id,
            device_name,
            mode,
            status: AtomicU8::new(TargetStatus::Priming as u8),
            sample_rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            hardware_period_ms_bits: AtomicU32::new(0.0f32.to_bits()),
            buffer_fill_ms_bits: AtomicU32::new(0.0f32.to_bits()),
            added_latency_ms_bits: AtomicU32::new(0.0f32.to_bits()),
            drift_ppm_bits: AtomicU32::new(0.0f32.to_bits()),
            total_offset_ppm_bits: AtomicU32::new(0.0f32.to_bits()),
            underruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            peak_l_bits: AtomicU32::new(0.0f32.to_bits()),
            peak_r_bits: AtomicU32::new(0.0f32.to_bits()),
            rms_l_bits: AtomicU32::new(0.0f32.to_bits()),
            rms_r_bits: AtomicU32::new(0.0f32.to_bits()),
            last_error: Mutex::new(None),
        }
    }

    pub fn snapshot(&self, _source_period_ms: f32, delay_comp_ms: f32) -> TargetTelemetrySnapshot {
        let hw_period_ms = f32::from_bits(self.hardware_period_ms_bits.load(Ordering::Relaxed));
        let buf_fill_ms = f32::from_bits(self.buffer_fill_ms_bits.load(Ordering::Relaxed));
        let base_added = f32::from_bits(self.added_latency_ms_bits.load(Ordering::Relaxed));
        let estimated_added_latency_ms = if base_added > 0.01 {
            base_added + delay_comp_ms
        } else {
            buf_fill_ms + hw_period_ms + delay_comp_ms + 0.11
        };

        TargetTelemetrySnapshot {
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            mode: self.mode,
            status: TargetStatus::from_u8(self.status.load(Ordering::Relaxed)),
            sample_rate: self.sample_rate.load(Ordering::Relaxed),
            channels: self.channels.load(Ordering::Relaxed) as u16,
            hardware_period_ms: hw_period_ms,
            buffer_fill_ms: buf_fill_ms,
            estimated_added_latency_ms,
            drift_ppm: f32::from_bits(self.drift_ppm_bits.load(Ordering::Relaxed)),
            total_offset_ppm: f32::from_bits(self.total_offset_ppm_bits.load(Ordering::Relaxed)),
            underruns: self.underruns.load(Ordering::Relaxed),
            overruns: self.overruns.load(Ordering::Relaxed),
            peak_l: f32::from_bits(self.peak_l_bits.load(Ordering::Relaxed)),
            peak_r: f32::from_bits(self.peak_r_bits.load(Ordering::Relaxed)),
            rms_l: f32::from_bits(self.rms_l_bits.load(Ordering::Relaxed)),
            rms_r: f32::from_bits(self.rms_r_bits.load(Ordering::Relaxed)),
            last_error: self.last_error.lock().clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SourceTelemetrySnapshot {
    pub status: SourceStatus,
    pub sample_rate: u32,
    pub channels: u16,
    pub pacer_active: bool,
    pub pacer_period_ms: f32,
    pub event_driven: bool,
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
    pub captured_frames: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TargetTelemetrySnapshot {
    pub device_id: String,
    pub device_name: String,
    pub mode: RenderMode,
    pub status: TargetStatus,
    pub sample_rate: u32,
    pub channels: u16,
    pub hardware_period_ms: f32,
    pub buffer_fill_ms: f32,
    pub estimated_added_latency_ms: f32,
    pub drift_ppm: f32,
    pub total_offset_ppm: f32,
    pub underruns: u64,
    pub overruns: u64,
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EngineTelemetrySnapshot {
    pub running: bool,
    pub source: SourceTelemetrySnapshot,
    pub targets: Vec<TargetTelemetrySnapshot>,
}
