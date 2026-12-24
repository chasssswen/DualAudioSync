use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use audio_wasapi::{
    list_output_devices, DualAudioEngine, EngineConfig, RenderMode, TargetConfig,
};

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let args: Vec<String> = std::env::args().collect();
    let devices = list_output_devices()?;

    if args.len() <= 1 || args[1] == "--list" {
        println!("=== Windows 活动音频输出设备 ({} 个) ===", devices.len());
        for (i, d) in devices.iter().enumerate() {
            println!(
                "[{}] {} | {}Hz {}ch {}bit | 默认周期 {:.2}ms | IAudioClient3 最小周期 {:.2}ms{}",
                i,
                d.name,
                d.sample_rate,
                d.channels,
                d.bits_per_sample,
                d.default_period_ms,
                d.min_period_ms,
                if d.is_default_console {
                    "  <-- [系统默认]"
                } else {
                    ""
                }
            );
        }
        println!("\n用法测试: dual-audio-cli --route <源序号> <目标序号> [秒数]");
        return Ok(());
    }

    if args[1] == "--route" && args.len() >= 4 {
        let src_idx: usize = args[2].parse()?;
        let dst_idx: usize = args[3].parse()?;
        let secs: u64 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(10);
        let exclusive = args.iter().any(|a| a == "--exclusive");
        let mode = if exclusive {
            RenderMode::Exclusive
        } else {
            RenderMode::LowLatencyShared
        };

        let Some(src) = devices.get(src_idx) else {
            bail!("无效源序号: {src_idx}");
        };
        let Some(dst) = devices.get(dst_idx) else {
            bail!("无效目标序号: {dst_idx}");
        };

        println!("启动低延迟直通路由测试 ({secs}秒):");
        println!("  源设备 (Loopback): {}", src.display_label());
        println!("  目标设备 (Render): {}", dst.display_label());

        let cfg = EngineConfig {
            source_device_id: src.id.clone(),
            source_device_name: src.name.clone(),
            enable_low_latency_pacer: true,
            targets: vec![TargetConfig {
                device_id: dst.id.clone(),
                device_name: dst.name.clone(),
                mode,
                volume: 1.0,
                muted: false,
                target_buffer_ms: 4.5,
                delay_comp_ms: 0.0,
                clock_sync_enabled: true,
            }],
        };

        let mut engine = DualAudioEngine::start(cfg)?;
        let start = Instant::now();

        while start.elapsed() < Duration::from_secs(secs) {
            std::thread::sleep(Duration::from_secs(1));
            let snap = engine.telemetry_snapshot();
            let s = &snap.source;
            if let Some(t) = snap.targets.first() {
                println!(
                    "[{:2}s] SRC={:?}({}Hz pacer={:.2}ms ev={}) | DST={:?}({}Hz hw={:.2}ms) | buf={:.2}ms | 预估附加延迟={:.2}ms | drift={:+.1}ppm | underrun={} overrun={}",
                    start.elapsed().as_secs(),
                    s.status,
                    s.sample_rate,
                    s.pacer_period_ms,
                    s.event_driven,
                    t.status,
                    t.sample_rate,
                    t.hardware_period_ms,
                    t.buffer_fill_ms,
                    t.estimated_added_latency_ms,
                    t.drift_ppm,
                    t.underruns,
                    t.overruns,
                );
            }
        }

        engine.stop();
        println!("测试结束，引擎已安全停止。");
        return Ok(());
    }

    bail!("未知参数。请使用 --list 或 --route <源序号> <目标序号> [秒数]");
}
