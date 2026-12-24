use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use audio_dsp::{
    ClockSyncConfig, ClockSyncController, GainSmoother, StereoDelayLine, StereoMeter,
    StereoSincResampler,
};
use rtrb::Consumer;
use serde::{Deserialize, Serialize};
use windows::Win32::Media::Audio::{
    IAudioClient3, IAudioRenderClient, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
    AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use crate::com::{ComGuard, EventHandle, MmcssGuard};
use crate::devices::open_device_by_id;
use crate::format::{make_wave_format_extensible, MixFormat, ParsedWaveFormat};
use crate::telemetry::{SourceTelemetry, TargetLiveParams, TargetStatus, TargetTelemetry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderMode {
    /// Windows 10/11 `IAudioClient3::InitializeSharedAudioStream` at minimum hardware period.
    LowLatencyShared,
    /// WASAPI Exclusive Event-Driven mode (bypasses Windows mixer, direct to DAC).
    Exclusive,
}

impl RenderMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::LowLatencyShared => "低延迟共享 (IAudioClient3)",
            Self::Exclusive => "发烧独占模式 (Exclusive)",
        }
    }
}

pub struct RenderWorker {
    handle: Option<JoinHandle<()>>,
}

impl RenderWorker {
    pub fn spawn(
        device_id: String,
        mode: RenderMode,
        consumer: Consumer<f32>,
        live_params: Arc<TargetLiveParams>,
        stop_flag: Arc<AtomicBool>,
        source_telemetry: Arc<SourceTelemetry>,
        telemetry: Arc<TargetTelemetry>,
    ) -> Self {
        let handle = thread::Builder::new()
            .name(format!("wasapi-render-{}", &device_id[..device_id.len().min(12)]))
            .spawn(move || {
                render_thread_main(
                    device_id,
                    mode,
                    consumer,
                    live_params,
                    stop_flag,
                    source_telemetry,
                    telemetry,
                );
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

fn render_thread_main(
    device_id: String,
    mode: RenderMode,
    mut consumer: Consumer<f32>,
    live_params: Arc<TargetLiveParams>,
    stop_flag: Arc<AtomicBool>,
    source_telemetry: Arc<SourceTelemetry>,
    telemetry: Arc<TargetTelemetry>,
) {
    let Ok(_com) = ComGuard::init_mta() else {
        telemetry
            .status
            .store(TargetStatus::Error as u8, Ordering::Relaxed);
        *telemetry.last_error.lock() = Some("COM initialization failed".to_string());
        return;
    };
    let _mmcss = MmcssGuard::enter_pro_audio();

    // Wait briefly until capture reports its active sample rate.
    while !stop_flag.load(Ordering::Relaxed)
        && source_telemetry.sample_rate.load(Ordering::Relaxed) == 0
    {
        thread::sleep(Duration::from_millis(10));
    }

    while !stop_flag.load(Ordering::Relaxed) {
        let src_rate = source_telemetry.sample_rate.load(Ordering::Relaxed).max(44100);
        match run_render_once(
            &device_id,
            mode,
            src_rate,
            &mut consumer,
            &live_params,
            &stop_flag,
            &source_telemetry,
            &telemetry,
        ) {
            Ok(()) => break,
            Err(err) => {
                log::warn!("RenderWorker ({}) error: {err:#}", telemetry.device_name);
                *telemetry.last_error.lock() = Some(format!("{err:#}"));
                telemetry
                    .status
                    .store(TargetStatus::Reconnecting as u8, Ordering::Relaxed);
                if !stop_flag.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                }
            }
        }
    }

    telemetry
        .status
        .store(TargetStatus::Stopped as u8, Ordering::Relaxed);
}

struct OpenedRenderClient {
    client: IAudioClient3,
    render: IAudioRenderClient,
    event: EventHandle,
    format: ParsedWaveFormat,
    buffer_frames: u32,
    period_frames: u32,
    is_exclusive: bool,
}

fn open_render_client(
    device_id: &str,
    mode: RenderMode,
    preferred_rate: u32,
) -> Result<OpenedRenderClient> {
    let device = open_device_by_id(device_id)?;
    let client: IAudioClient3 = unsafe { device.Activate(CLSCTX_ALL, None) }
        .context("Render: Activate IAudioClient3 failed")?;

    match mode {
        RenderMode::LowLatencyShared => open_shared_low_latency(client),
        RenderMode::Exclusive => open_exclusive(client, preferred_rate),
    }
}

fn open_shared_low_latency(client: IAudioClient3) -> Result<OpenedRenderClient> {
    let mix = MixFormat::get(&client).context("Render: GetMixFormat failed")?;
    let format = mix.parse()?;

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

    let period_frames = if got_period && min_period > 0 {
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
                "Render: InitializeSharedAudioStream(period={min_period}) failed ({res:?}), using default shared mode"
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
            .context("Render: fallback shared Initialize failed")?;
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
        .context("Render: shared Initialize failed")?;
        default_period.max(1)
    };

    let event = EventHandle::new()?;
    unsafe { client.SetEventHandle(event.raw()) }.context("Render: SetEventHandle failed")?;
    let buffer_frames = unsafe { client.GetBufferSize() }.context("Render: GetBufferSize")?;
    let render: IAudioRenderClient =
        unsafe { client.GetService() }.context("Render: GetService IAudioRenderClient")?;

    Ok(OpenedRenderClient {
        client,
        render,
        event,
        format,
        buffer_frames,
        period_frames,
        is_exclusive: false,
    })
}

fn open_exclusive(client: IAudioClient3, preferred_rate: u32) -> Result<OpenedRenderClient> {
    let mut default_hns = 0i64;
    let mut min_hns = 0i64;
    unsafe { client.GetDevicePeriod(Some(&mut default_hns), Some(&mut min_hns)) }
        .context("Exclusive: GetDevicePeriod failed")?;

    let mut period_hns = min_hns.max(30_000); // At least 3.0ms for USB DAC stability

    // Candidate exclusive formats ordered by fidelity & compatibility.
    let rates = if preferred_rate == 48_000 {
        vec![48_000, 44_100, 96_000]
    } else {
        vec![preferred_rate, 48_000, 44_100]
    };

    let mut chosen: Option<(WAVEFORMATEXTENSIBLE, ParsedWaveFormat)> = None;
    'outer: for sr in rates {
        for &(bits, valid, is_float) in &[
            (32, 32, true),
            (32, 32, false),
            (32, 24, false),
            (24, 24, false),
            (16, 16, false),
        ] {
            let candidate = make_wave_format_extensible(sr, 2, bits, valid, is_float);
            let ptr = &candidate as *const WAVEFORMATEXTENSIBLE as *const WAVEFORMATEX;
            let hr = unsafe { client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, ptr, None) };
            if hr.is_ok() {
                if let Ok(parsed) = unsafe { ParsedWaveFormat::from_ptr(ptr) } {
                    chosen = Some((candidate, parsed));
                    break 'outer;
                }
            }
        }
    }

    let Some((ext_fmt, parsed)) = chosen else {
        bail!("No supported Exclusive stereo format found on this device");
    };
    let fmt_ptr = &ext_fmt as *const WAVEFORMATEXTENSIBLE as *const WAVEFORMATEX;

    let first_res = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            period_hns,
            period_hns,
            fmt_ptr,
            None,
        )
    };

    if let Err(e) = first_res {
        if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
            // Recompute aligned duration per MSDN specification.
            let aligned_frames = unsafe { client.GetBufferSize() }
                .context("Exclusive: GetBufferSize after NOT_ALIGNED")?;
            period_hns =
                ((10_000_000.0 * (aligned_frames as f64) / (parsed.sample_rate as f64)) + 0.5)
                    as i64;
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    period_hns,
                    period_hns,
                    fmt_ptr,
                    None,
                )
            }
            .context("Exclusive: aligned Initialize failed")?;
        } else {
            return Err(e).context("Exclusive: Initialize failed (device may be in use or exclusive disabled)");
        }
    }

    let event = EventHandle::new()?;
    unsafe { client.SetEventHandle(event.raw()) }.context("Exclusive: SetEventHandle failed")?;
    let buffer_frames = unsafe { client.GetBufferSize() }.context("Exclusive: GetBufferSize")?;
    let render: IAudioRenderClient =
        unsafe { client.GetService() }.context("Exclusive: GetService IAudioRenderClient")?;

    Ok(OpenedRenderClient {
        client,
        render,
        event,
        format: parsed,
        buffer_frames,
        period_frames: buffer_frames,
        is_exclusive: true,
    })
}

fn run_render_once(
    device_id: &str,
    mode: RenderMode,
    src_rate: u32,
    consumer: &mut Consumer<f32>,
    live_params: &TargetLiveParams,
    stop_flag: &AtomicBool,
    source_telemetry: &SourceTelemetry,
    telemetry: &TargetTelemetry,
) -> Result<()> {
    telemetry
        .status
        .store(TargetStatus::Priming as u8, Ordering::Relaxed);

    let opened = open_render_client(device_id, mode, src_rate)?;
    let fmt = opened.format;
    let dst_rate = fmt.sample_rate;
    let hw_period_ms = (opened.period_frames as f32) * 1000.0 / (dst_rate.max(1) as f32);

    telemetry.sample_rate.store(dst_rate, Ordering::Relaxed);
    telemetry
        .channels
        .store(fmt.channels as u32, Ordering::Relaxed);
    telemetry
        .hardware_period_ms_bits
        .store(hw_period_ms.to_bits(), Ordering::Relaxed);
    *telemetry.last_error.lock() = None;

    log::info!(
        "RenderWorker ({}) opened: mode={:?}, {}Hz {}ch {:?}, period={} frames ({:.2}ms), buf={} frames",
        telemetry.device_name,
        mode,
        dst_rate,
        fmt.channels,
        fmt.sample_kind,
        opened.period_frames,
        hw_period_ms,
        opened.buffer_frames
    );

    // Pre-fill WASAPI buffer with tight target OS padding (1 period + 2ms safety)
    // rather than the entire 22ms OS buffer, shaving ~10ms of dead render latency.
    let target_os_padding = if opened.is_exclusive {
        opened.buffer_frames
    } else {
        let safety = (dst_rate / 500).max(32); // +2.0ms OS scheduling margin
        opened
            .period_frames
            .saturating_add(safety)
            .min(opened.buffer_frames)
    };

    unsafe {
        let ptr = opened.render.GetBuffer(target_os_padding)?;
        let bytes = target_os_padding as usize * fmt.block_align as usize;
        std::ptr::write_bytes(ptr, 0, bytes);
        opened.render.ReleaseBuffer(target_os_padding, 0)?;
    }

    let mut resampler = StereoSincResampler::new(src_rate, dst_rate);
    let init_margin_ms = live_params.target_buffer_ms() as f64;
    let mut clock_sync =
        ClockSyncController::new(ClockSyncConfig::low_latency(src_rate, init_margin_ms));
    let mut delay_line = StereoDelayLine::new(dst_rate, 100.0);
    let mut gain_smoother = GainSmoother::new(
        dst_rate,
        8.0,
        if live_params.muted() {
            0.0
        } else {
            live_params.volume()
        },
    );
    let mut meter = StereoMeter::new();

    // Flush stale frames before starting.
    drain_consumer_all(consumer);

    unsafe { opened.client.Start() }.context("Render: Start failed")?;

    let mut priming = true;
    let mut last_out_frame = [0.0f32; 2];
    let mut smoothed_headroom_ms: Option<f32> = None;
    let mut smoothed_added_ms: Option<f32> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        if !opened.event.wait(50) {
            continue;
        }

        let (current_os_frames, frames_to_write) = if opened.is_exclusive {
            // In Exclusive event-driven double-buffering, 1 buffer is actively scanning out in DMA
            // while we fill the next buffer.
            (opened.buffer_frames, opened.buffer_frames)
        } else {
            let padding = unsafe { opened.client.GetCurrentPadding() }?;
            let avail = opened.buffer_frames.saturating_sub(padding);
            let write = target_os_padding.saturating_sub(padding).min(avail);
            (padding, write)
        };

        if frames_to_write == 0 {
            continue;
        }

        let user_margin_ms = live_params.target_buffer_ms() as f64;
        let delay_comp_ms = live_params.delay_comp_ms();
        let sync_enabled = live_params.clock_sync_enabled();
        let target_gain = if live_params.muted() {
            0.0
        } else {
            live_params.volume()
        };

        clock_sync.set_target_ms(user_margin_ms);
        delay_line.set_delay_ms(delay_comp_ms);
        gain_smoother.set_target(target_gain);

        // Atomically sample discrete ring-buffer fill + wall-clock time elapsed since last
        // capture packet commit. Adding `unseen_cap_frames` and `current_os_frames` cancels
        // both the capture packet sawtooth and variable OS render padding, completely eliminating
        // beat-frequency aliasing between two 100Hz audio clocks.
        let (mut avail_src_frames, unseen_cap_frames, cap_pkt_ms) =
            sample_continuous_source(consumer, source_telemetry, src_rate);

        let src_per_dst = (src_rate as f64) / (dst_rate.max(1) as f64);
        let needed_src_frames = (frames_to_write as f64) * src_per_dst + 12.0;
        let cap_span_frames = (cap_pkt_ms / 1000.0) * (src_rate as f64);
        let base_pipeline_frames =
            (target_os_padding as f64) * src_per_dst + cap_span_frames + 12.0;
        let user_margin_frames = (user_margin_ms / 1000.0) * (src_rate as f64);
        let target_virtual_frames = base_pipeline_frames + user_margin_frames;

        // Hard overrun protection if buffer ever balloons (e.g. after system sleep/freeze).
        let max_discrete_frames =
            (base_pipeline_frames + user_margin_frames + 0.045 * (src_rate as f64)).ceil() as usize;
        if avail_src_frames > max_discrete_frames {
            let keep_frames = (needed_src_frames + user_margin_frames + 0.5 * cap_span_frames)
                .round() as usize;
            let to_drop_frames = avail_src_frames.saturating_sub(keep_frames);
            discard_consumer_samples(consumer, to_drop_frames * 2);
            avail_src_frames = consumer.slots() / 2;
            telemetry.overruns.fetch_add(1, Ordering::Relaxed);
            clock_sync.reset_transient();
        }

        let os_unplayed_src_frames = (current_os_frames as f64) * src_per_dst;
        let virtual_total_frames =
            (avail_src_frames as f64) + unseen_cap_frames + os_unplayed_src_frames;

        let dt_sec = (frames_to_write as f64) / (dst_rate.max(1) as f64);

        let dst_ptr = unsafe { opened.render.GetBuffer(frames_to_write) }?;
        let total_bytes = (frames_to_write as usize) * (fmt.block_align as usize);
        let dst_slice = unsafe { std::slice::from_raw_parts_mut(dst_ptr, total_bytes) };

        if priming {
            if virtual_total_frames >= target_virtual_frames
                && (avail_src_frames as f64) >= needed_src_frames
            {
                // Trim initial packet-boundary overshoot so headroom starts dead-on target_ms at t=0
                // without winding up the PI controller.
                let overshoot = (virtual_total_frames - target_virtual_frames).floor() as isize;
                let spare = (avail_src_frames as isize) - (needed_src_frames.ceil() as isize);
                let trim = overshoot.min(spare).max(0) as usize;
                if trim > 0 {
                    discard_consumer_samples(consumer, trim * 2);
                    avail_src_frames = consumer.slots() / 2;
                }
                priming = false;
                clock_sync.reset_transient();
                telemetry
                    .status
                    .store(TargetStatus::Running as u8, Ordering::Relaxed);
            } else {
                // Output silence while priming to exact target virtual level.
                dst_slice.fill(0);
                unsafe { opened.render.ReleaseBuffer(frames_to_write, 0) }?;
                continue;
            }
        }

        // Recompute continuous headroom after any startup trim.
        let virtual_total_frames =
            (avail_src_frames as f64) + unseen_cap_frames + os_unplayed_src_frames;
        let virtual_headroom_frames = virtual_total_frames - base_pipeline_frames;

        // Smooth telemetry display (tau ≈ 0.35s) so sub-ms OS wakeup jitter doesn't flicker UI digits.
        let raw_headroom_ms =
            (virtual_headroom_frames.max(0.0) as f32) * 1000.0 / (src_rate.max(1) as f32);
        let target_os_ms = (target_os_padding as f32) * 1000.0 / (dst_rate.max(1) as f32);
        // Net acoustic delay of Target behind Source (resampler group delay = 0.11ms):
        let raw_added_ms = target_os_ms + raw_headroom_ms + 0.11;

        let alpha = (1.0 - (-dt_sec / 0.35).exp()) as f32;
        let disp_headroom = match smoothed_headroom_ms {
            Some(prev) => prev + alpha * (raw_headroom_ms - prev),
            None => raw_headroom_ms,
        };
        let disp_added = match smoothed_added_ms {
            Some(prev) => prev + alpha * (raw_added_ms - prev),
            None => raw_added_ms,
        };
        smoothed_headroom_ms = Some(disp_headroom);
        smoothed_added_ms = Some(disp_added);

        telemetry
            .buffer_fill_ms_bits
            .store(disp_headroom.to_bits(), Ordering::Relaxed);
        telemetry
            .added_latency_ms_bits
            .store(disp_added.to_bits(), Ordering::Relaxed);

        let drift_ratio = if sync_enabled {
            clock_sync.update(virtual_headroom_frames, dt_sec)
        } else {
            1.0
        };

        telemetry
            .drift_ppm_bits
            .store((clock_sync.learned_drift_ppm() as f32).to_bits(), Ordering::Relaxed);
        telemetry.total_offset_ppm_bits.store(
            (clock_sync.total_offset_ppm() as f32).to_bits(),
            Ordering::Relaxed,
        );

        let mut hit_underrun = false;
        let mut fade_step = 0u32;

        for i in 0..(frames_to_write as usize) {
            let raw_frame = if !hit_underrun {
                match resampler.next_output_frame(drift_ratio, || pop_stereo_frame(consumer)) {
                    Some(f) => {
                        last_out_frame = f;
                        f
                    }
                    None => {
                        hit_underrun = true;
                        fade_step = 0;
                        telemetry.underruns.fetch_add(1, Ordering::Relaxed);
                        last_out_frame
                    }
                }
            } else {
                // Smooth short fade to zero on underrun to avoid audible click/pop.
                fade_step += 1;
                let k = (1.0 - (fade_step as f32) / 32.0).max(0.0);
                [last_out_frame[0] * k, last_out_frame[1] * k]
            };

            let delayed = delay_line.process(raw_frame);
            let g = gain_smoother.next_gain();
            let out_frame = [delayed[0] * g, delayed[1] * g];
            meter.push(out_frame);
            fmt.write_stereo_frame(dst_slice, i, out_frame);
        }

        if hit_underrun {
            priming = true;
            smoothed_headroom_ms = None;
            smoothed_added_ms = None;
            telemetry
                .status
                .store(TargetStatus::Priming as u8, Ordering::Relaxed);
        }

        unsafe { opened.render.ReleaseBuffer(frames_to_write, 0) }?;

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

    let _ = unsafe { opened.client.Stop() };
    Ok(())
}

/// Reads `(avail_src_frames, unseen_cap_frames, capture_packet_ms)` atomically using
/// `SourceTelemetry`'s SeqLock so packet commits never create sawtooth jumps.
fn sample_continuous_source(
    consumer: &Consumer<f32>,
    source_telemetry: &SourceTelemetry,
    src_rate: u32,
) -> (usize, f64, f64) {
    let mut avail = 0usize;
    let mut t_push = 0u64;
    let mut pkt_ms = 10.0f32;
    let mut t_now = 0u64;

    for _ in 0..16 {
        let s1 = source_telemetry.push_seq.load(Ordering::Acquire);
        if (s1 & 1) != 0 {
            std::hint::spin_loop();
            continue;
        }
        avail = consumer.slots() / 2;
        t_push = source_telemetry.last_push_nanos.load(Ordering::Relaxed);
        pkt_ms = f32::from_bits(
            source_telemetry
                .capture_packet_ms_bits
                .load(Ordering::Relaxed),
        );
        t_now = source_telemetry.now_nanos();
        let s2 = source_telemetry.push_seq.load(Ordering::Acquire);
        if s1 == s2 {
            break;
        }
    }

    let cap_pkt_ms = (pkt_ms as f64).clamp(1.0, 50.0);
    let unseen = if t_push == 0 {
        0.0
    } else {
        let elapsed_ms = ((t_now.saturating_sub(t_push)) as f64) / 1_000_000.0;
        let clamped_ms = elapsed_ms.clamp(0.0, cap_pkt_ms * 1.25);
        (clamped_ms / 1000.0) * (src_rate as f64)
    };

    (avail, unseen, cap_pkt_ms)
}

#[inline]
fn pop_stereo_frame(consumer: &mut Consumer<f32>) -> Option<[f32; 2]> {
    if consumer.slots() < 2 {
        return None;
    }
    let l = consumer.pop().ok()?;
    let r = consumer.pop().ok()?;
    Some([l, r])
}

fn discard_consumer_samples(consumer: &mut Consumer<f32>, mut count: usize) {
    while count > 0 {
        let avail = consumer.slots();
        if avail == 0 {
            break;
        }
        let n = avail.min(count);
        if let Ok(chunk) = consumer.read_chunk(n) {
            chunk.commit_all();
        } else {
            break;
        }
        count -= n;
    }
}

fn drain_consumer_all(consumer: &mut Consumer<f32>) {
    let avail = consumer.slots();
    if avail > 0 {
        if let Ok(chunk) = consumer.read_chunk(avail) {
            chunk.commit_all();
        }
    }
}
