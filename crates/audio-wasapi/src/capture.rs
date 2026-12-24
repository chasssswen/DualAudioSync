use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};
use audio_dsp::StereoMeter;
use rtrb::Producer;
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use crate::com::{ComGuard, EventHandle, MmcssGuard};
use crate::devices::open_device_by_id;
use crate::format::MixFormat;
use crate::telemetry::{SourceStatus, SourceTelemetry, TargetTelemetry};

pub struct TargetSink {
    pub producer: Producer<f32>,
    pub telemetry: Arc<TargetTelemetry>,
}

/// Captures system audio from a render endpoint via WASAPI Loopback (Event-Driven with polling
/// fallback) and fans out interleaved stereo `f32` frames into N lock-free ring buffers.
pub struct CaptureWorker {
    handle: Option<JoinHandle<()>>,
}

impl CaptureWorker {
    pub fn spawn(
        source_device_id: String,
        sinks: Vec<TargetSink>,
        stop_flag: Arc<AtomicBool>,
        telemetry: Arc<SourceTelemetry>,
    ) -> Self {
        let handle = thread::Builder::new()
            .name("wasapi-loopback-capture".to_string())
            .spawn(move || {
                capture_thread_main(source_device_id, sinks, stop_flag, telemetry);
            })
            .ok();

        Self { handle }
    }

    pub fn join(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn capture_thread_main(
    device_id: String,
    mut sinks: Vec<TargetSink>,
    stop_flag: Arc<AtomicBool>,
    telemetry: Arc<SourceTelemetry>,
) {
    let Ok(_com) = ComGuard::init_mta() else {
        telemetry
            .status
            .store(SourceStatus::Error as u8, Ordering::Relaxed);
        *telemetry.last_error.lock() = Some("COM initialization failed".to_string());
        return;
    };
    let _mmcss = MmcssGuard::enter_pro_audio();

    while !stop_flag.load(Ordering::Relaxed) {
        match run_capture_once(&device_id, &mut sinks, &stop_flag, &telemetry) {
            Ok(()) => break,
            Err(err) => {
                log::warn!("CaptureWorker error (reconnecting): {err:#}");
                *telemetry.last_error.lock() = Some(format!("{err:#}"));
                telemetry
                    .status
                    .store(SourceStatus::Reconnecting as u8, Ordering::Relaxed);
                if !stop_flag.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(400));
                }
            }
        }
    }

    telemetry
        .status
        .store(SourceStatus::Stopped as u8, Ordering::Relaxed);
}

fn run_capture_once(
    device_id: &str,
    sinks: &mut [TargetSink],
    stop_flag: &AtomicBool,
    telemetry: &SourceTelemetry,
) -> Result<()> {
    telemetry
        .status
        .store(SourceStatus::Starting as u8, Ordering::Relaxed);

    let device = open_device_by_id(device_id)?;
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .context("Capture: Activate IAudioClient failed")?;

    let mix = MixFormat::get(&client).context("Capture: GetMixFormat failed")?;
    let fmt = mix.parse()?;

    // Prefer Event-Driven Loopback (Win10 1703+ / Win11) for zero polling jitter.
    // Gracefully fall back to short polling if a virtual/legacy driver rejects EVENTCALLBACK.
    let mut event_handle: Option<EventHandle> = None;
    let init_event_res = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            0,
            0,
            mix.as_ptr(),
            None,
        )
    };

    let event_driven = if init_event_res.is_ok() {
        let ev = EventHandle::new()?;
        unsafe { client.SetEventHandle(ev.raw()) }.context("Capture: SetEventHandle failed")?;
        event_handle = Some(ev);
        true
    } else {
        log::info!(
            "Capture: LOOPBACK|EVENTCALLBACK rejected ({init_event_res:?}), falling back to low-latency polling"
        );
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                200_000, // 20ms ring buffer on OS side
                0,
                mix.as_ptr(),
                None,
            )
        }
        .context("Capture: fallback LOOPBACK Initialize failed")?;
        false
    };

    drop(mix);

    let capture: IAudioCaptureClient =
        unsafe { client.GetService() }.context("Capture: GetService IAudioCaptureClient")?;

    unsafe { client.Start() }.context("Capture: Start failed")?;

    telemetry
        .sample_rate
        .store(fmt.sample_rate, Ordering::Relaxed);
    telemetry
        .channels
        .store(fmt.channels as u32, Ordering::Relaxed);
    telemetry
        .event_driven
        .store(event_driven, Ordering::Relaxed);
    *telemetry.last_error.lock() = None;
    telemetry
        .status
        .store(SourceStatus::Running as u8, Ordering::Relaxed);

    log::info!(
        "CaptureWorker running: {}Hz {}ch {:?}, event_driven={event_driven}",
        fmt.sample_rate,
        fmt.channels,
        fmt.sample_kind
    );

    let mut meter = StereoMeter::new();
    let mut temp_frames: Vec<[f32; 2]> = Vec::with_capacity(2048);
    let mut smoothed_pkt_ms: Option<f32> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        if let Some(ref ev) = event_handle {
            // Wait up to 30ms so stop_flag is checked promptly even if stream is quiet.
            let _ = ev.wait(30);
        } else {
            thread::sleep(Duration::from_millis(1));
        }

        loop {
            let packet_frames = unsafe { capture.GetNextPacketSize() }?;
            if packet_frames == 0 {
                break;
            }

            let mut data_ptr = std::ptr::null_mut();
            let mut num_frames = 0u32;
            let mut flags = 0u32;

            unsafe {
                capture.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)?;
            }

            let n = num_frames as usize;
            let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null();

            temp_frames.clear();
            if is_silent {
                temp_frames.resize(n, [0.0, 0.0]);
            } else {
                let total_bytes = n * (fmt.block_align as usize);
                let raw = unsafe { std::slice::from_raw_parts(data_ptr, total_bytes) };
                for i in 0..n {
                    let frame = fmt.read_stereo_frame(raw, i);
                    meter.push(frame);
                    temp_frames.push(frame);
                }
            }

            unsafe {
                capture.ReleaseBuffer(num_frames)?;
            }

            // Publish frames + high-res timestamp atomically via SeqLock so render threads
            // can reconstruct continuous sub-packet source phase without sawtooth beat jitter.
            telemetry.push_seq.fetch_add(1, Ordering::AcqRel);

            // Fan out stereo frames to all active target ring buffers without blocking.
            for sink in sinks.iter_mut() {
                let needed_samples = n * 2;
                if sink.producer.slots() >= needed_samples {
                    if let Ok(mut chunk) = sink.producer.write_chunk_uninit(needed_samples) {
                        let (s1, s2) = chunk.as_mut_slices();
                        let mut idx = 0usize;
                        for f in &temp_frames {
                            if idx < s1.len() {
                                s1[idx].write(f[0]);
                            } else {
                                s2[idx - s1.len()].write(f[0]);
                            }
                            idx += 1;
                            if idx < s1.len() {
                                s1[idx].write(f[1]);
                            } else {
                                s2[idx - s1.len()].write(f[1]);
                            }
                            idx += 1;
                        }
                        unsafe { chunk.commit_all() };
                    }
                } else {
                    sink.telemetry.overruns.fetch_add(1, Ordering::Relaxed);
                }
            }

            if n > 0 {
                let pkt_ms = (n as f32) * 1000.0 / (fmt.sample_rate.max(1) as f32);
                let ema = match smoothed_pkt_ms {
                    Some(prev) => prev * 0.85 + pkt_ms * 0.15,
                    None => pkt_ms,
                };
                smoothed_pkt_ms = Some(ema);
                telemetry
                    .capture_packet_ms_bits
                    .store(ema.to_bits(), Ordering::Relaxed);
            }
            telemetry
                .last_push_nanos
                .store(telemetry.now_nanos(), Ordering::Relaxed);
            telemetry.push_seq.fetch_add(1, Ordering::Release);

            telemetry
                .captured_frames
                .fetch_add(n as u64, Ordering::Relaxed);

            if is_silent {
                // Decay meter quickly to zero during silent packets.
                telemetry.peak_l_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                telemetry.peak_r_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                telemetry.rms_l_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                telemetry.rms_r_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
            } else {
                let snap = meter.take_snapshot();
                telemetry
                    .peak_l_bits
                    .store(snap.peak_l.to_bits(), Ordering::Relaxed);
                telemetry
                    .peak_r_bits
                    .store(snap.peak_r.to_bits(), Ordering::Relaxed);
                telemetry
                    .rms_l_bits
                    .store(snap.rms_l.to_bits(), Ordering::Relaxed);
                telemetry
                    .rms_r_bits
                    .store(snap.rms_r.to_bits(), Ordering::Relaxed);
            }
        }
    }

    let _ = unsafe { client.Stop() };
    Ok(())
}
