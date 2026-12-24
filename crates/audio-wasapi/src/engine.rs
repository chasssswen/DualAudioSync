use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{bail, Result};
use rtrb::RingBuffer;
use serde::{Deserialize, Serialize};

use crate::capture::{CaptureWorker, TargetSink};
use crate::pacer::SilentPacer;
use crate::render::{RenderMode, RenderWorker};
use crate::telemetry::{
    EngineTelemetrySnapshot, SourceTelemetry, TargetLiveParams, TargetTelemetry,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetConfig {
    pub device_id: String,
    pub device_name: String,
    pub mode: RenderMode,
    pub volume: f32,
    pub muted: bool,
    pub target_buffer_ms: f32,
    pub delay_comp_ms: f32,
    pub clock_sync_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    pub source_device_id: String,
    pub source_device_name: String,
    /// When enabled, opens a silent `IAudioClient3` minimum-period stream on the source endpoint
    /// to cut Loopback latency from ~10ms down to ~2-3ms and prevent silence stalls.
    pub enable_low_latency_pacer: bool,
    pub targets: Vec<TargetConfig>,
}

pub struct TargetHandle {
    pub params: Arc<TargetLiveParams>,
    pub telemetry: Arc<TargetTelemetry>,
    worker: RenderWorker,
}

pub struct DualAudioEngine {
    stop_flag: Arc<AtomicBool>,
    source_telemetry: Arc<SourceTelemetry>,
    pacer: Option<SilentPacer>,
    capture: Option<CaptureWorker>,
    targets: Vec<TargetHandle>,
}

impl DualAudioEngine {
    /// Starts the low-latency loopback capture -> multi-target render audio engine.
    pub fn start(cfg: EngineConfig) -> Result<Self> {
        if cfg.source_device_id.is_empty() {
            bail!("Source device is not selected");
        }
        if cfg.targets.is_empty() {
            bail!("At least one target output device must be selected");
        }
        for t in &cfg.targets {
            if t.device_id == cfg.source_device_id {
                bail!(
                    "目标设备 '{}' 不能与源设备相同，否则会产生音频回授啸叫！",
                    t.device_name
                );
            }
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let source_telemetry = Arc::new(SourceTelemetry::new());

        // Start SilentPacer first so the source endpoint is already locked at minimum hardware period.
        let pacer = SilentPacer::spawn(
            cfg.source_device_id.clone(),
            cfg.enable_low_latency_pacer,
            Arc::clone(&stop_flag),
            Arc::clone(&source_telemetry),
        );

        let mut sinks = Vec::with_capacity(cfg.targets.len());
        let mut target_handles = Vec::with_capacity(cfg.targets.len());

        // Ring buffer capacity: ~400ms stereo @ 192kHz = 153,600 samples (~600 KB) — plenty of headroom
        // for any OS stall while hot path keeps active fill locked at 2-6ms.
        const RING_CAPACITY_SAMPLES: usize = 163_840;

        for t_cfg in cfg.targets {
            let (producer, consumer) = RingBuffer::<f32>::new(RING_CAPACITY_SAMPLES);
            let live_params = Arc::new(TargetLiveParams::new(
                t_cfg.volume,
                t_cfg.muted,
                t_cfg.target_buffer_ms,
                t_cfg.delay_comp_ms,
                t_cfg.clock_sync_enabled,
            ));
            let t_telemetry = Arc::new(TargetTelemetry::new(
                t_cfg.device_id.clone(),
                t_cfg.device_name.clone(),
                t_cfg.mode,
            ));

            sinks.push(TargetSink {
                producer,
                telemetry: Arc::clone(&t_telemetry),
            });
            let worker = RenderWorker::spawn(
                t_cfg.device_id,
                t_cfg.mode,
                consumer,
                Arc::clone(&live_params),
                Arc::clone(&stop_flag),
                Arc::clone(&source_telemetry),
                Arc::clone(&t_telemetry),
            );

            target_handles.push(TargetHandle {
                params: live_params,
                telemetry: t_telemetry,
                worker,
            });
        }

        let capture = CaptureWorker::spawn(
            cfg.source_device_id,
            sinks,
            Arc::clone(&stop_flag),
            Arc::clone(&source_telemetry),
        );

        Ok(Self {
            stop_flag,
            source_telemetry,
            pacer: Some(pacer),
            capture: Some(capture),
            targets: target_handles,
        })
    }

    pub fn target_params(&self, idx: usize) -> Option<&Arc<TargetLiveParams>> {
        self.targets.get(idx).map(|t| &t.params)
    }

    pub fn telemetry_snapshot(&self) -> EngineTelemetrySnapshot {
        let src = self.source_telemetry.snapshot();
        let src_period_ms = if src.pacer_period_ms > 0.1 {
            src.pacer_period_ms
        } else {
            10.0
        };
        let targets = self
            .targets
            .iter()
            .map(|t| t.telemetry.snapshot(src_period_ms, t.params.delay_comp_ms()))
            .collect();

        EngineTelemetrySnapshot {
            running: !self.stop_flag.load(Ordering::Relaxed),
            source: src,
            targets,
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(mut cap) = self.capture.take() {
            cap.join();
        }
        for t in &mut self.targets {
            t.worker.join();
        }
        if let Some(mut p) = self.pacer.take() {
            p.join();
        }
    }
}

impl Drop for DualAudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}
