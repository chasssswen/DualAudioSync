use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use audio_wasapi::{
    list_output_devices, AudioDeviceInfo, DualAudioEngine, EngineConfig, EngineTelemetrySnapshot,
    TargetConfig, TargetStatus, TargetTelemetrySnapshot,
};

use crate::config::{AppConfig, SavedTarget};

/// Shared between the UI thread and tray menu handlers.
pub type SharedCore = Arc<Mutex<Core>>;

pub fn lock(core: &SharedCore) -> MutexGuard<'_, Core> {
    match core.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Heuristic: virtual sound cards that most users don't want to see by default.
pub fn is_virtual_device(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "voicemeeter",
        "vb-audio",
        "virtual",
        "cable",
        "steam streaming",
        "todesk",
        "sunshine",
        "nvidia broadcast",
    ]
    .iter()
    .any(|k| n.contains(k))
}

pub fn is_headphone(name: &str) -> bool {
    let n = name.to_lowercase();
    ["耳机", "耳麦", "headset", "headphone", "earphone"]
        .iter()
        .any(|k| n.contains(k))
}

/// Keep the summary, device cards and diagnostics on the same one-second tick.
/// Brief re-priming can flicker just like latency changes. Errors and meters stay live.
#[derive(Default)]
struct StatusDisplay {
    next_refresh: Option<Instant>,
    samples: Vec<(TargetStatus, f32)>,
}

impl StatusDisplay {
    fn apply(&mut self, targets: &mut [TargetTelemetrySnapshot], now: Instant) {
        // Show the first running sample immediately after starting or switching devices.
        if self.next_refresh.is_none() && !targets.iter().any(|t| t.status == TargetStatus::Running)
        {
            return;
        }
        let refresh = self.next_refresh.is_none_or(|deadline| now >= deadline);
        if refresh {
            self.next_refresh = Some(now + Duration::from_secs(1));
        }
        let streaming = |s| matches!(s, TargetStatus::Running | TargetStatus::Priming);
        self.samples
            .resize(targets.len(), (TargetStatus::Stopped, 0.0));
        for (target, (status, latency)) in targets.iter_mut().zip(&mut self.samples) {
            if refresh || !streaming(target.status) || !streaming(*status) {
                *status = target.status;
                *latency = target.estimated_added_latency_ms;
            } else {
                target.status = *status;
                target.estimated_added_latency_ms = *latency;
            }
        }
    }
}

pub struct Core {
    pub config: AppConfig,
    pub devices: Vec<AudioDeviceInfo>,
    engine: Option<DualAudioEngine>,
    status_display: StatusDisplay,
    pub last_error: Option<String>,
}

impl Core {
    pub fn new() -> Self {
        let mut core = Self {
            config: AppConfig::load(),
            devices: Vec::new(),
            engine: None,
            status_display: StatusDisplay::default(),
            last_error: None,
        };
        core.refresh_devices();
        core
    }

    pub fn shared() -> SharedCore {
        Arc::new(Mutex::new(Self::new()))
    }

    pub fn refresh_devices(&mut self) {
        match list_output_devices() {
            Ok(list) => self.devices = list,
            Err(e) => self.last_error = Some(format!("无法读取音频设备：{e:#}")),
        }
        self.ensure_defaults();
    }

    fn has_device(&self, id: &str) -> bool {
        self.devices.iter().any(|d| d.id == id)
    }

    pub fn default_device(&self) -> Option<&AudioDeviceInfo> {
        self.devices.iter().find(|d| d.is_default_console)
    }

    pub fn device(&self, id: &str) -> Option<&AudioDeviceInfo> {
        self.devices.iter().find(|d| d.id == id)
    }

    pub fn device_name(&self, id: &str) -> String {
        self.device(id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "未选择".to_string())
    }

    /// Picks a free physical device not used as source or by other targets.
    pub fn pick_free_device(&self) -> Option<String> {
        let mut used: HashSet<&str> = HashSet::new();
        used.insert(self.config.source_device_id.as_str());
        for t in &self.config.targets {
            used.insert(t.device_id.as_str());
        }
        let free = |d: &&AudioDeviceInfo| !used.contains(d.id.as_str());
        self.devices
            .iter()
            .filter(free)
            .find(|d| !is_virtual_device(&d.name))
            .or_else(|| self.devices.iter().find(free))
            .map(|d| d.id.clone())
    }

    fn ensure_defaults(&mut self) {
        if self.devices.is_empty() {
            return;
        }
        if !self.has_device(&self.config.source_device_id) {
            if let Some(id) = self
                .default_device()
                .or_else(|| self.devices.first())
                .map(|d| d.id.clone())
            {
                self.config.source_device_id = id;
            }
        }
        if self.config.targets.is_empty() {
            self.config.targets.push(SavedTarget::default());
        }
        for i in 0..self.config.targets.len() {
            let id = self.config.targets[i].device_id.clone();
            let valid = !id.is_empty() && id != self.config.source_device_id && self.has_device(&id);
            if !valid {
                self.config.targets[i].device_id.clear();
                if let Some(free) = self.pick_free_device() {
                    self.config.targets[i].device_id = free;
                }
            }
        }
    }

    pub fn add_target(&mut self) {
        let mut t = SavedTarget::default();
        if let Some(id) = self.pick_free_device() {
            t.device_id = id;
        }
        self.config.targets.push(t);
        self.restart_if_running();
    }

    pub fn remove_target(&mut self, idx: usize) {
        if idx < self.config.targets.len() && self.config.targets.len() > 1 {
            self.config.targets.remove(idx);
            self.restart_if_running();
        }
    }

    /// Returns a user-facing reason why sync can't start, if any.
    pub fn validation_error(&self) -> Option<String> {
        if self.devices.is_empty() {
            return Some("没有找到可用的音频输出设备".to_string());
        }
        if !self.has_device(&self.config.source_device_id) {
            return Some("请先选择声音来源设备".to_string());
        }
        let mut seen = HashSet::new();
        for (i, t) in self.config.targets.iter().enumerate() {
            if t.device_id.is_empty() {
                return Some(format!("请为「输出设备 {}」选择一台设备", i + 1));
            }
            if !self.has_device(&t.device_id) {
                return Some(format!("「输出设备 {}」已断开，请重新选择", i + 1));
            }
            if t.device_id == self.config.source_device_id {
                return Some("输出设备不能与声音来源相同".to_string());
            }
            if !seen.insert(t.device_id.as_str()) {
                return Some("同一台设备被重复添加了".to_string());
            }
        }
        None
    }

    pub fn is_running(&self) -> bool {
        self.engine.is_some()
    }

    pub fn start(&mut self) {
        self.stop();
        if let Some(reason) = self.validation_error() {
            self.last_error = Some(reason);
            return;
        }
        let targets = self
            .config
            .targets
            .iter()
            .map(|t| TargetConfig {
                device_id: t.device_id.clone(),
                device_name: self.device_name(&t.device_id),
                mode: t.mode,
                volume: t.volume,
                muted: t.muted,
                target_buffer_ms: t.target_buffer_ms,
                delay_comp_ms: t.delay_comp_ms,
                clock_sync_enabled: t.clock_sync_enabled,
            })
            .collect();
        let cfg = EngineConfig {
            source_device_id: self.config.source_device_id.clone(),
            source_device_name: self.device_name(&self.config.source_device_id),
            enable_low_latency_pacer: self.config.enable_low_latency_pacer,
            targets,
        };
        match DualAudioEngine::start(cfg) {
            Ok(engine) => {
                self.engine = Some(engine);
                self.last_error = None;
            }
            Err(e) => self.last_error = Some(format!("启动失败：{e:#}")),
        }
    }

    pub fn stop(&mut self) {
        self.status_display = StatusDisplay::default();
        if let Some(mut engine) = self.engine.take() {
            engine.stop();
        }
    }

    pub fn toggle(&mut self) {
        if self.is_running() {
            self.stop();
        } else {
            self.start();
        }
    }

    pub fn restart_if_running(&mut self) {
        if self.is_running() {
            self.start();
        }
    }

    pub fn ui_telemetry(&mut self) -> Option<EngineTelemetrySnapshot> {
        let mut snap = self.engine.as_ref()?.telemetry_snapshot();
        self.status_display.apply(&mut snap.targets, Instant::now());
        Some(snap)
    }

    /// Pushes live-adjustable params (volume, mute, buffer, delay, clock sync) to the engine.
    pub fn push_live_params(&self, idx: usize) {
        let (Some(engine), Some(t)) = (self.engine.as_ref(), self.config.targets.get(idx)) else {
            return;
        };
        if let Some(p) = engine.target_params(idx) {
            p.set_volume(t.volume);
            p.set_muted(t.muted);
            p.set_target_buffer_ms(t.target_buffer_ms);
            p.set_delay_comp_ms(t.delay_comp_ms);
            p.set_clock_sync_enabled(t.clock_sync_enabled);
        }
    }

    pub fn shutdown(&mut self) {
        self.stop();
        self.config.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audio_wasapi::{telemetry::TargetTelemetry, RenderMode};

    fn target(status: TargetStatus, latency: f32) -> TargetTelemetrySnapshot {
        let mut t =
            TargetTelemetry::new(String::new(), String::new(), RenderMode::LowLatencyShared)
                .snapshot(10.0, 0.0);
        t.status = status;
        t.estimated_added_latency_ms = latency;
        t
    }

    #[test]
    fn latencies_refresh_together_once_per_second_while_meters_stay_live() {
        let mut display = StatusDisplay::default();
        let start = Instant::now();
        for ms in [0, 50, 500, 999, 1000, 1050, 1999, 2000] {
            let current = ms as f32;
            let mut targets = [
                target(TargetStatus::Running, 4.0 + current),
                target(TargetStatus::Running, 8.0 + current),
            ];
            targets[0].peak_l = current / 2000.0;
            targets[0].buffer_fill_ms = current;
            display.apply(&mut targets, start + Duration::from_millis(ms));
            let held = (ms / 1000 * 1000) as f32;
            assert_eq!(targets[0].estimated_added_latency_ms, 4.0 + held);
            assert_eq!(targets[1].estimated_added_latency_ms, 8.0 + held);
            assert_eq!(targets[0].peak_l, current / 2000.0);
            assert_eq!(targets[0].buffer_fill_ms, current);
        }
    }

    #[test]
    fn brief_priming_is_held_but_faults_and_recovery_are_immediate() {
        use TargetStatus::*;
        let mut display = StatusDisplay::default();
        let start = Instant::now();
        for (ms, live, shown) in [
            (0, Priming, Priming),
            (50, Running, Running),
            (100, Priming, Running),
            (1050, Priming, Priming),
            (1100, Reconnecting, Reconnecting),
            (1150, Error, Error),
            (1200, Running, Running),
            (1250, Stopped, Stopped),
        ] {
            let mut targets = [target(live, 5.0)];
            display.apply(&mut targets, start + Duration::from_millis(ms));
            assert_eq!(targets[0].status, shown, "at {ms} ms");
        }
    }
}
