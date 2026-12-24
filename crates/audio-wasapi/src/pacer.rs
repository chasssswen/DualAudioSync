use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};
use windows::Win32::Media::Audio::{
    IAudioClient3, IAudioRenderClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use crate::com::{ComGuard, EventHandle, MmcssGuard};
use crate::devices::open_device_by_id;
use crate::format::MixFormat;
use crate::telemetry::SourceTelemetry;

/// Silent low-latency render stream opened on the Loopback source endpoint.
///
/// Two critical roles for Option B (Direct WASAPI Loopback):
/// 1. Uses `IAudioClient3::InitializeSharedAudioStream` at the hardware's minimum supported period
///    (typically 1.33ms - 2.67ms), forcing Windows Audio Engine to drop the source endpoint's
///    mixing interval from the default 10ms down to minimum hardware latency.
/// 2. Keeps the loopback audio clock continuously ticking even during silence so the loopback
///    capture stream never stalls when audio pauses and never pops on resume.
pub struct SilentPacer {
    handle: Option<JoinHandle<()>>,
}

impl SilentPacer {
    pub fn spawn(
        source_device_id: String,
        low_latency_pacer: bool,
        stop_flag: Arc<AtomicBool>,
        telemetry: Arc<SourceTelemetry>,
    ) -> Self {
        let handle = thread::Builder::new()
            .name("wasapi-silent-pacer".to_string())
            .spawn(move || {
                pacer_thread_main(source_device_id, low_latency_pacer, stop_flag, telemetry);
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

fn pacer_thread_main(
    device_id: String,
    low_latency_pacer: bool,
    stop_flag: Arc<AtomicBool>,
    telemetry: Arc<SourceTelemetry>,
) {
    let Ok(_com) = ComGuard::init_mta() else {
        return;
    };
    let _mmcss = MmcssGuard::enter_pro_audio();

    while !stop_flag.load(Ordering::Relaxed) {
        if let Err(err) = run_pacer_once(&device_id, low_latency_pacer, &stop_flag, &telemetry) {
            log::warn!("SilentPacer stopped/retrying: {err:#}");
            telemetry.pacer_active.store(false, Ordering::Relaxed);
            if !stop_flag.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(400));
            }
        }
    }
    telemetry.pacer_active.store(false, Ordering::Relaxed);
}

fn run_pacer_once(
    device_id: &str,
    low_latency_pacer: bool,
    stop_flag: &AtomicBool,
    telemetry: &SourceTelemetry,
) -> Result<()> {
    let device = open_device_by_id(device_id)?;
    let client: IAudioClient3 = unsafe { device.Activate(CLSCTX_ALL, None) }
        .context("SilentPacer: Activate IAudioClient3 failed")?;

    let mix = MixFormat::get(&client).context("SilentPacer: GetMixFormat failed")?;
    let parsed = mix.parse()?;

    let mut default_period = 0u32;
    let mut fundamental_period = 0u32;
    let mut min_period = 0u32;
    let mut max_period = 0u32;

    let got_period = unsafe {
        client.GetSharedModeEnginePeriod(
            mix.as_ptr(),
            &mut default_period,
            &mut fundamental_period,
            &mut min_period,
            &mut max_period,
        )
    }
    .is_ok();

    let active_period_frames = if low_latency_pacer && got_period && min_period > 0 {
        let res = unsafe {
            client.InitializeSharedAudioStream(
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                min_period,
                mix.as_ptr(),
                None,
            )
        };
        if res.is_ok() {
            min_period
        } else {
            log::warn!(
                "SilentPacer: InitializeSharedAudioStream(period={min_period}) failed ({res:?}), falling back to default shared stream"
            );
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    0,
                    0,
                    mix.as_ptr(),
                    None,
                )
            }
            .context("SilentPacer: fallback Initialize failed")?;
            default_period.max(1)
        }
    } else {
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                0,
                0,
                mix.as_ptr(),
                None,
            )
        }
        .context("SilentPacer: Initialize failed")?;
        default_period.max(1)
    };

    drop(mix);
    let period_ms = (active_period_frames as f32) * 1000.0 / (parsed.sample_rate.max(1) as f32);

    let event = EventHandle::new()?;
    unsafe { client.SetEventHandle(event.raw()) }.context("SilentPacer: SetEventHandle failed")?;

    let buffer_frames = unsafe { client.GetBufferSize() }.context("SilentPacer: GetBufferSize")?;
    let render: IAudioRenderClient =
        unsafe { client.GetService() }.context("SilentPacer: GetService IAudioRenderClient")?;

    // Prime initial buffer with silence.
    unsafe {
        let _ptr = render.GetBuffer(buffer_frames)?;
        render.ReleaseBuffer(buffer_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
    }

    unsafe { client.Start() }.context("SilentPacer: Start failed")?;
    telemetry.pacer_active.store(true, Ordering::Relaxed);
    telemetry
        .pacer_period_ms_bits
        .store(period_ms.to_bits(), Ordering::Relaxed);
    log::info!(
        "SilentPacer running on source: period={active_period_frames} frames ({period_ms:.2} ms)"
    );

    while !stop_flag.load(Ordering::Relaxed) {
        if !event.wait(50) {
            continue;
        }
        let padding = unsafe { client.GetCurrentPadding() }?;
        let avail = buffer_frames.saturating_sub(padding);
        if avail > 0 {
            unsafe {
                let _ptr = render.GetBuffer(avail)?;
                render.ReleaseBuffer(avail, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            }
        }
    }

    let _ = unsafe { client.Stop() };
    Ok(())
}
