use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use audio_wasapi::{
    AudioDeviceInfo, EngineTelemetrySnapshot, RenderMode, TargetStatus, TargetTelemetrySnapshot,
};
use egui::{Align, Color32, Layout, Margin, RichText, Ui, Vec2, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::controller::{is_headphone, is_virtual_device, lock, Core, SharedCore};
use crate::theme::{self, Icon};
use crate::tray::{self, TrayCommand, TrayHandle, UiHeartbeat};
use crate::widgets::*;
use crate::{autostart, APP_TITLE};

const HISTORY_LEN: usize = 150;
const PRESETS: [(&str, f32); 3] = [("极低延迟", 2.5), ("平衡", 4.5), ("稳定", 8.0)];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Advanced,
    Settings,
}

enum Action {
    Toggle,
    Restart,
    PushLive(usize),
    AddTarget,
    RemoveTarget(usize),
    RefreshDevices,
    ApplyPreset(f32),
    UseDefaultSource,
    SetAutostart(bool),
    Dirty,
}

pub struct DualAudioApp {
    core: SharedCore,
    logo: egui::TextureHandle,
    page: Page,
    heartbeat: Arc<UiHeartbeat>,
    tray: Option<TrayHandle>,
    histories: Vec<VecDeque<f32>>,
    target_levels: Vec<[f32; 2]>,
    source_level: [f32; 2],
    start_hidden: bool,
    frame_count: u64,
    dirty: bool,
    last_save: Instant,
    autostart_enabled: bool,
}

impl DualAudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Self {
        let core = Core::shared();
        let init_hwnd = cc
            .window_handle()
            .ok()
            .and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
                _ => None,
            })
            .unwrap_or(0);
        let heartbeat = UiHeartbeat::new(init_hwnd);
        let tray = match tray::create_tray(core.clone(), cc.egui_ctx.clone(), heartbeat.clone()) {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("Tray icon unavailable: {e:#}");
                None
            }
        };
        Self {
            core,
            logo: cc.egui_ctx.load_texture(
                "dual-audio-sync",
                egui::ColorImage::from_rgba_unmultiplied([64, 64], theme::LOGO_RGBA),
                egui::TextureOptions::LINEAR,
            ),
            page: Page::Home,
            heartbeat,
            tray,
            histories: Vec::new(),
            target_levels: Vec::new(),
            source_level: [0.0; 2],
            start_hidden,
            frame_count: 0,
            dirty: false,
            last_save: Instant::now(),
            autostart_enabled: autostart::is_enabled(),
        }
    }

    fn hwnd_opt(&self) -> Option<isize> {
        let v = self.heartbeat.hwnd.load(Ordering::Relaxed);
        (v != 0).then_some(v)
    }

    fn can_hide_to_tray(&self) -> bool {
        self.tray.is_some() && self.hwnd_opt().is_some()
    }

    fn update_meters(&mut self, snap: Option<&EngineTelemetrySnapshot>) {
        let decay = |old: f32, new: f32| new.max(old * 0.82);
        match snap {
            Some(s) => {
                self.source_level = [
                    decay(self.source_level[0], s.source.peak_l.max(s.source.peak_r)),
                    decay(self.source_level[1], s.source.rms_l.max(s.source.rms_r)),
                ];
                self.target_levels.resize(s.targets.len(), [0.0; 2]);
                self.histories
                    .resize_with(s.targets.len(), || VecDeque::with_capacity(HISTORY_LEN));
                for (i, t) in s.targets.iter().enumerate() {
                    let lv = &mut self.target_levels[i];
                    *lv = [
                        decay(lv[0], t.peak_l.max(t.peak_r)),
                        decay(lv[1], t.rms_l.max(t.rms_r)),
                    ];
                    let h = &mut self.histories[i];
                    if h.len() >= HISTORY_LEN {
                        h.pop_front();
                    }
                    h.push_back(t.buffer_fill_ms);
                }
            }
            None => {
                self.source_level = [0.0; 2];
                self.target_levels.clear();
                self.histories.clear();
            }
        }
    }

    fn apply(&mut self, core: &mut Core, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Toggle => core.toggle(),
                Action::Restart => core.restart_if_running(),
                Action::PushLive(i) => core.push_live_params(i),
                Action::AddTarget => core.add_target(),
                Action::RemoveTarget(i) => {
                    core.remove_target(i);
                    self.histories.clear();
                    self.target_levels.clear();
                }
                Action::RefreshDevices => {
                    core.refresh_devices();
                    core.restart_if_running();
                }
                Action::ApplyPreset(ms) => {
                    for i in 0..core.config.targets.len() {
                        core.config.targets[i].target_buffer_ms = ms;
                        core.push_live_params(i);
                    }
                }
                Action::UseDefaultSource => {
                    if let Some(id) = core.default_device().map(|d| d.id.clone()) {
                        core.config.source_device_id = id.clone();
                        for t in &mut core.config.targets {
                            if t.device_id == id {
                                t.device_id.clear();
                            }
                        }
                        for i in 0..core.config.targets.len() {
                            if core.config.targets[i].device_id.is_empty() {
                                if let Some(free) = core.pick_free_device() {
                                    core.config.targets[i].device_id = free;
                                }
                            }
                        }
                        core.restart_if_running();
                    }
                }
                Action::SetAutostart(on) => {
                    if let Err(e) = autostart::set_enabled(on) {
                        core.last_error = Some(e);
                    }
                    self.autostart_enabled = autostart::is_enabled();
                }
                Action::Dirty => {}
            }
            self.dirty = true;
        }
    }

    // ───────────────────────────── Sidebar ─────────────────────────────

    fn sidebar(&mut self, ui: &mut Ui, running: bool) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.image((self.logo.id(), Vec2::splat(28.0)));
            ui.add_space(4.0);
            ui.label(
                RichText::new("DualAudio Sync")
                    .family(theme::semibold())
                    .size(15.0)
                    .color(theme::TEXT),
            );
        });
        ui.add_space(22.0);

        for (page, icon, label) in [
            (Page::Home, Icon::Home, "主页"),
            (Page::Advanced, Icon::Tune, "高级调校"),
            (Page::Settings, Icon::Settings, "设置"),
        ] {
            if nav_item(ui, icon, label, self.page == page).clicked() {
                self.page = page;
            }
            ui.add_space(2.0);
        }

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(6.0);
            if running {
                status_text(ui, "正在同步输出", theme::SUCCESS);
            } else {
                status_text(ui, "同步输出已关闭", theme::TEXT_TERTIARY);
            }
        });
    }

    // ───────────────────────────── Home ─────────────────────────────

    fn page_home(
        &mut self,
        ui: &mut Ui,
        core: &mut Core,
        devices: &[AudioDeviceInfo],
        snap: Option<&EngineTelemetrySnapshot>,
        actions: &mut Vec<Action>,
    ) {
        let running = core.is_running();
        let validation = core.validation_error();

        // Hero: master switch
        card(ui, |ui| {
            let row_w = ui.available_width();
            let text_w = (row_w - 44.0 - 82.0).max(100.0);
            ui.horizontal(|ui| {
                ui.set_width(row_w);
                ui.set_max_width(row_w);
                icon_tile(ui, Icon::Sync, running);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.set_width(text_w);
                    ui.set_max_width(text_w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new("同步输出")
                            .family(theme::semibold())
                            .size(16.5)
                            .color(theme::TEXT),
                    );
                    let (text, color) = hero_status(core, snap, validation.as_deref());
                    ui.label(RichText::new(text).size(12.5).color(color));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut on = running;
                    let enabled = running || validation.is_none();
                    let resp = ui.add_enabled_ui(enabled, |ui| toggle_switch(ui, &mut on)).inner;
                    if resp.changed() {
                        actions.push(Action::Toggle);
                    }
                    ui.label(
                        RichText::new(if running { "开" } else { "关" })
                            .color(theme::TEXT_SECONDARY),
                    );
                });
            });
        });

        // Source
        section_header(
            ui,
            "声音来源",
            Some("电脑正在播放的声音，会从这台设备复制一份到下面的设备"),
        );
        card(ui, |ui| {
            let src_id = core.config.source_device_id.clone();
            let src = devices.iter().find(|d| d.id == src_id);
            let row_w = ui.available_width();
            let combo_w = (row_w * 0.46).clamp(165.0, 275.0);
            let text_w = (row_w - 44.0 - combo_w - 14.0).max(80.0);
            let mut show_virtual_toggled = false;

            ui.horizontal(|ui| {
                ui.set_width(row_w);
                ui.set_max_width(row_w);
                let icon = match src {
                    Some(d) if is_headphone(&d.name) => Icon::Headphone,
                    _ => Icon::Speaker,
                };
                icon_tile(ui, icon, running);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.set_width(text_w);
                    ui.set_max_width(text_w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("主设备").size(14.0).color(theme::TEXT));
                    let sub = match src {
                        Some(d) if d.is_default_console => {
                            format!("系统默认播放设备 · {} kHz", khz(d.sample_rate))
                        }
                        Some(d) => format!("{} kHz", khz(d.sample_rate)),
                        None => "未选择".to_string(),
                    };
                    ui.label(RichText::new(sub).size(12.0).color(theme::TEXT_SECONDARY));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let blocked: Vec<(String, &str)> = Vec::new();
                    if let Some(id) = device_combo(
                        ui,
                        "source_combo",
                        combo_w,
                        &src_id,
                        devices,
                        core.config.show_virtual_devices,
                        &mut show_virtual_toggled,
                        &blocked,
                    ) {
                        core.config.source_device_id = id.clone();
                        for t in &mut core.config.targets {
                            if t.device_id == id {
                                t.device_id.clear();
                            }
                        }
                        actions.push(Action::Restart);
                    }
                });
            });

            if show_virtual_toggled {
                core.config.show_virtual_devices = true;
                actions.push(Action::Dirty);
            }

            if running {
                ui.add_space(10.0);
                level_bar(ui, self.source_level[0], self.source_level[1]);
            }

            if let Some(def) = devices.iter().find(|d| d.is_default_console) {
                if def.id != src_id {
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "系统默认播放设备是「{}」，声音来源不一致时可能听不到声音。",
                                truncate(&def.name, 26)
                            ))
                            .size(12.5)
                            .color(theme::WARNING),
                        );
                        if link_button(ui, "改用默认设备").clicked() {
                            actions.push(Action::UseDefaultSource);
                        }
                    });
                }
            }
        });

        // Targets
        section_header(
            ui,
            "同时输出到",
            Some("这些设备会与主设备同步发声，可以分别调节音量"),
        );
        let count = core.config.targets.len();
        let mut reveal_virtual = false;
        for idx in 0..count {
            let tsnap = snap.and_then(|s| s.targets.get(idx));
            let mut blocked: Vec<(String, &str)> =
                vec![(core.config.source_device_id.clone(), "声音来源")];
            for (j, other) in core.config.targets.iter().enumerate() {
                if j != idx && !other.device_id.is_empty() {
                    blocked.push((other.device_id.clone(), "已添加"));
                }
            }
            let show_virtual = core.config.show_virtual_devices;
            let level = self.target_levels.get(idx).copied().unwrap_or([0.0; 2]);
            let t = &mut core.config.targets[idx];

            card(ui, |ui| {
                let dev = devices.iter().find(|d| d.id == t.device_id);
                let row_w = ui.available_width();
                let del_w = if count > 1 { 36.0 } else { 0.0 };
                let combo_w = ((row_w - del_w) * 0.46).clamp(160.0, 265.0);
                let text_w = (row_w - 44.0 - combo_w - del_w - 14.0).max(80.0);

                ui.horizontal(|ui| {
                    ui.set_width(row_w);
                    ui.set_max_width(row_w);
                    let icon = match dev {
                        Some(d) if is_headphone(&d.name) => Icon::Headphone,
                        _ => Icon::Speaker,
                    };
                    icon_tile(ui, icon, tsnap.is_some_and(|s| s.status == TargetStatus::Running));
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.set_width(text_w);
                        ui.set_max_width(text_w);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            RichText::new(format!("输出设备 {}", idx + 1))
                                .size(14.0)
                                .color(theme::TEXT),
                        );
                        let (text, color) = target_status(dev, t.mode, tsnap);
                        ui.label(RichText::new(text).size(12.0).color(color));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if count > 1
                            && icon_button(ui, Icon::Delete, theme::TEXT_SECONDARY)
                                .on_hover_text("移除这台设备")
                                .clicked()
                        {
                            actions.push(Action::RemoveTarget(idx));
                        }
                        if let Some(id) = device_combo(
                            ui,
                            &format!("target_combo_{idx}"),
                            combo_w,
                            &t.device_id,
                            devices,
                            show_virtual,
                            &mut reveal_virtual,
                            &blocked,
                        ) {
                            t.device_id = id;
                            actions.push(Action::Restart);
                        }
                    });
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.set_width(row_w);
                    ui.set_max_width(row_w);
                    ui.add_space(44.0);
                    let (icon, tip) = if t.muted {
                        (Icon::Mute, "取消静音")
                    } else {
                        (Icon::Volume, "静音")
                    };
                    let color = if t.muted { theme::DANGER } else { theme::TEXT };
                    if icon_button(ui, icon, color).on_hover_text(tip).clicked() {
                        t.muted = !t.muted;
                        actions.push(Action::PushLive(idx));
                    }

                    let mut pct = (t.volume * 100.0).round();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_sized(
                            [42.0, 22.0],
                            egui::Label::new(
                                RichText::new(format!("{pct:.0}%"))
                                    .size(13.0)
                                    .color(theme::TEXT_SECONDARY),
                            ),
                        );
                        let slider_w = (ui.available_width() - 4.0).max(80.0);
                        let resp = ui
                            .add_enabled_ui(!t.muted, |ui| {
                                fluent_slider(ui, &mut pct, 0.0..=150.0, 1.0, slider_w)
                            })
                            .inner;
                        if resp.changed() {
                            t.volume = pct / 100.0;
                            actions.push(Action::PushLive(idx));
                        }
                    });
                });

                if tsnap.is_some() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.set_width(row_w);
                        ui.set_max_width(row_w);
                        ui.add_space(44.0);
                        level_bar(ui, level[0], level[1]);
                    });
                }
            });
            ui.add_space(8.0);
        }
        if reveal_virtual {
            core.config.show_virtual_devices = true;
            actions.push(Action::Dirty);
        }

        if count < 4 {
            let resp = standard_button(ui, {
                let (font, glyph) = Icon::Add.font_and_text(12.0);
                let mut job = egui::text::LayoutJob::default();
                job.append(&glyph, 0.0, egui::TextFormat::simple(font, theme::TEXT));
                job.append(
                    "  添加输出设备",
                    0.0,
                    egui::TextFormat::simple(egui::FontId::proportional(14.0), theme::TEXT),
                );
                job
            });
            if resp.clicked() {
                actions.push(Action::AddTarget);
            }
        }
        ui.add_space(16.0);
    }

    // ───────────────────────────── Advanced ─────────────────────────────

    fn page_advanced(
        &mut self,
        ui: &mut Ui,
        core: &mut Core,
        devices: &[AudioDeviceInfo],
        snap: Option<&EngineTelemetrySnapshot>,
        actions: &mut Vec<Action>,
    ) {
        section_header(
            ui,
            "延迟预设",
            Some("一键调整所有输出设备的缓冲余量。出现爆音或断续时，请选更稳定的档位"),
        );
        card(ui, |ui| {
            let current = core.config.targets.first().map(|t| t.target_buffer_ms);
            let uniform = core
                .config
                .targets
                .iter()
                .all(|t| Some(t.target_buffer_ms) == current);
            let selected = if uniform {
                PRESETS
                    .iter()
                    .position(|(_, ms)| Some(*ms) == current)
            } else {
                None
            };
            let labels: Vec<&str> = PRESETS.iter().map(|(l, _)| *l).collect();
            if let Some(i) = segmented(ui, &labels, selected) {
                actions.push(Action::ApplyPreset(PRESETS[i].1));
            }
        });

        section_header(ui, "声音来源", None);
        card(ui, |ui| {
            setting_row(
                ui,
                "低延迟加速",
                Some("让主设备以硬件支持的最短周期运行，降低捕获延迟（推荐开启）"),
                44.0,
                |ui| {
                    if toggle_switch(ui, &mut core.config.enable_low_latency_pacer).changed() {
                        actions.push(Action::Restart);
                    }
                },
            );
        });

        for idx in 0..core.config.targets.len() {
            let name = devices
                .iter()
                .find(|d| d.id == core.config.targets[idx].device_id)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| "未选择设备".to_string());
            section_header(ui, &format!("输出设备 {} · {}", idx + 1, truncate(&name, 36)), None);
            let tsnap = snap.and_then(|s| s.targets.get(idx));
            let history = self.histories.get(idx);
            let t = &mut core.config.targets[idx];

            card(ui, |ui| {
                let row_w = ui.available_width();
                let mode_w = (row_w * 0.40).clamp(165.0, 215.0);
                let slider_w = (row_w * 0.28).clamp(110.0, 175.0);

                setting_row(
                    ui,
                    "输出模式",
                    Some("独占模式延迟更低，但其他程序将无法同时使用这台设备"),
                    mode_w + 10.0,
                    |ui| {
                        let before = t.mode;
                        egui::ComboBox::from_id_salt(format!("mode_{idx}"))
                            .width(mode_w)
                            .selected_text(mode_label(t.mode))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut t.mode,
                                    RenderMode::LowLatencyShared,
                                    mode_label(RenderMode::LowLatencyShared),
                                );
                                ui.selectable_value(
                                    &mut t.mode,
                                    RenderMode::Exclusive,
                                    mode_label(RenderMode::Exclusive),
                                );
                            });
                        if t.mode != before {
                            actions.push(Action::Restart);
                        }
                    },
                );
                ui.separator();
                setting_row(
                    ui,
                    "延迟对齐",
                    Some("两台设备出声有先后时，给较快的那台增加一点延迟"),
                    slider_w + 64.0,
                    |ui| {
                        ui.add_sized(
                            [52.0, 22.0],
                            egui::Label::new(
                                RichText::new(format!("{:.1} ms", t.delay_comp_ms))
                                    .color(theme::TEXT_SECONDARY),
                            ),
                        );
                        if fluent_slider(ui, &mut t.delay_comp_ms, 0.0..=50.0, 0.5, slider_w)
                            .changed()
                        {
                            actions.push(Action::PushLive(idx));
                        }
                    },
                );
                ui.separator();
                setting_row(
                    ui,
                    "缓冲余量",
                    Some("越小延迟越低；出现爆音时适当调大"),
                    slider_w + 64.0,
                    |ui| {
                        ui.add_sized(
                            [52.0, 22.0],
                            egui::Label::new(
                                RichText::new(format!("{:.1} ms", t.target_buffer_ms))
                                    .color(theme::TEXT_SECONDARY),
                            ),
                        );
                        if fluent_slider(ui, &mut t.target_buffer_ms, 2.0..=25.0, 0.5, slider_w)
                            .changed()
                        {
                            actions.push(Action::PushLive(idx));
                        }
                    },
                );
                ui.separator();
                setting_row(
                    ui,
                    "时钟漂移校正",
                    Some("自动补偿两台设备的晶振误差，长时间播放也不会跑偏（推荐开启）"),
                    44.0,
                    |ui| {
                        if toggle_switch(ui, &mut t.clock_sync_enabled).changed() {
                            actions.push(Action::PushLive(idx));
                        }
                    },
                );

                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(Icon::Pulse.rich(14.0).color(theme::TEXT_SECONDARY));
                    ui.label(RichText::new("实时诊断").size(13.0).color(theme::TEXT_SECONDARY));
                });
                ui.add_space(4.0);
                match tsnap {
                    Some(s) => diagnostics(ui, s, history, t.target_buffer_ms),
                    None => {
                        ui.label(
                            RichText::new("开启同步输出后显示延迟、缓冲和时钟偏差等数据")
                                .size(12.5)
                                .color(theme::TEXT_TERTIARY),
                        );
                    }
                }
            });
        }
        ui.add_space(16.0);
    }

    // ───────────────────────────── Settings ─────────────────────────────

    fn page_settings(&mut self, ui: &mut Ui, core: &mut Core, actions: &mut Vec<Action>) {
        let tray_ok = self.can_hide_to_tray();

        section_header(ui, "常规", None);
        card(ui, |ui| {
            setting_row(
                ui,
                "开机时自动启动",
                Some("登录 Windows 后在任务栏托盘中静默运行"),
                44.0,
                |ui| {
                    let mut on = self.autostart_enabled;
                    if toggle_switch(ui, &mut on).changed() {
                        actions.push(Action::SetAutostart(on));
                    }
                },
            );
            ui.separator();
            setting_row(
                ui,
                "启动后自动开启同步输出",
                Some("打开程序就立即让所有设备同时出声"),
                44.0,
                |ui| {
                    if toggle_switch(ui, &mut core.config.auto_start_sync).changed() {
                        actions.push(Action::Dirty);
                    }
                },
            );
            ui.separator();
            setting_row(
                ui,
                "关闭窗口时最小化到托盘",
                Some(if tray_ok {
                    "点 × 不会退出，可以从右下角托盘图标重新打开或退出"
                } else {
                    "托盘图标不可用，此选项暂不生效"
                }),
                44.0,
                |ui| {
                    if toggle_switch(ui, &mut core.config.close_to_tray).changed() {
                        actions.push(Action::Dirty);
                    }
                },
            );
        });

        section_header(ui, "设备", None);
        card(ui, |ui| {
            setting_row(
                ui,
                "显示虚拟音频设备",
                Some("例如 Voicemeeter、Steam Streaming、ToDesk 等虚拟声卡"),
                44.0,
                |ui| {
                    if toggle_switch(ui, &mut core.config.show_virtual_devices).changed() {
                        actions.push(Action::Dirty);
                    }
                },
            );
            ui.separator();
            setting_row(
                ui,
                "刷新设备列表",
                Some("插拔耳机、音响或更改系统默认设备后点一下"),
                90.0,
                |ui| {
                    if standard_button(ui, "刷新").clicked() {
                        actions.push(Action::RefreshDevices);
                    }
                },
            );
        });

        section_header(ui, "关于", None);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.image((self.logo.id(), Vec2::splat(36.0)));
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new(format!("DualAudio Sync  v{}", env!("CARGO_PKG_VERSION")))
                            .size(14.0)
                            .color(theme::TEXT),
                    );
                    ui.label(
                        RichText::new("让耳机和音响同时出声 · Rust + WASAPI 低延迟引擎")
                            .size(12.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
            });
        });
        ui.add_space(16.0);
    }
}

impl Drop for DualAudioApp {
    fn drop(&mut self) {
        lock(&self.core).shutdown();
    }
}

impl eframe::App for DualAudioApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BG.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let core_arc = self.core.clone();
        let mut core = lock(&core_arc);
        self.frame_count += 1;

        if self.frame_count == 1 {
            if self.hwnd_opt().is_none() {
                if let Some(found) = tray::find_window(APP_TITLE) {
                    self.heartbeat.hwnd.store(found, Ordering::Relaxed);
                }
            }
            if core.config.auto_start_sync && !core.is_running() {
                core.start();
            }
            if self.start_hidden && self.can_hide_to_tray() {
                if let Some(ref t) = self.tray {
                    t.send(TrayCommand::Hide);
                }
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            if core.config.close_to_tray && self.can_hide_to_tray() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if let Some(ref t) = self.tray {
                    t.send(TrayCommand::Hide);
                }
            } else {
                core.shutdown();
            }
        }

        let running = core.is_running();
        let snap = core.ui_telemetry();
        let force_tray = self.heartbeat.take_tray_dirty();
        if let Some(ref mut t) = self.tray {
            t.sync_running(running, force_tray);
        }
        self.update_meters(snap.as_ref());

        // Only schedule 20fps OpenGL repaints when the window is actually visible & not minimized.
        // Eliminates tens of thousands of hidden/minimized WGL SwapBuffers calls per hour.
        let window_active = tray::is_window_active(self.hwnd_opt());
        if running && window_active {
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        let devices = core.devices.clone();
        let mut actions = Vec::new();

        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(192.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(theme::BG)
                    .inner_margin(Margin {
                        left: 12.0,
                        right: 6.0,
                        top: 16.0,
                        bottom: 12.0,
                    }),
            )
            .show(ctx, |ui| self.sidebar(ui, running));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme::BG)
                    .inner_margin(Margin {
                        left: 16.0,
                        right: 18.0,
                        top: 16.0,
                        bottom: 0.0,
                    }),
            )
            .show(ctx, |ui| {
                // Clamp content width to actual available space (never expand past window right edge!).
                let avail_panel_w = (ui.available_width() - 8.0).max(300.0);
                let header_w = avail_panel_w.min(860.0);

                let title = match self.page {
                    Page::Home => "主页",
                    Page::Advanced => "高级调校",
                    Page::Settings => "设置",
                };
                ui.horizontal(|ui| {
                    ui.set_width(header_w);
                    ui.set_max_width(header_w);
                    ui.label(
                        RichText::new(title)
                            .family(theme::semibold())
                            .size(24.0)
                            .color(theme::TEXT),
                    );
                    if self.page != Page::Settings {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::Refresh, theme::TEXT_SECONDARY)
                                .on_hover_text("刷新音频设备列表")
                                .clicked()
                            {
                                actions.push(Action::RefreshDevices);
                            }
                        });
                    }
                });
                ui.add_space(10.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let scroll_avail = (ui.available_width() - 8.0).max(300.0);
                        let content_w = scroll_avail.min(860.0);
                        ui.set_width(content_w);
                        ui.set_max_width(content_w);
                        match self.page {
                            Page::Home => self.page_home(
                                ui,
                                &mut core,
                                &devices,
                                snap.as_ref(),
                                &mut actions,
                            ),
                            Page::Advanced => self.page_advanced(
                                ui,
                                &mut core,
                                &devices,
                                snap.as_ref(),
                                &mut actions,
                            ),
                            Page::Settings => self.page_settings(ui, &mut core, &mut actions),
                        }
                    });
            });

        self.apply(&mut core, actions);

        if self.dirty && self.last_save.elapsed() > Duration::from_millis(800) {
            core.config.save();
            self.dirty = false;
            self.last_save = Instant::now();
        }

        self.heartbeat.mark_frame(core.is_running());
    }
}

// ───────────────────────────── helpers ─────────────────────────────

fn khz(rate: u32) -> String {
    let k = rate as f32 / 1000.0;
    if (k - k.round()).abs() < 0.01 {
        format!("{:.0}", k)
    } else {
        format!("{:.1}", k)
    }
}

fn mode_label(mode: RenderMode) -> &'static str {
    match mode {
        RenderMode::LowLatencyShared => "共享模式（兼容性最好）",
        RenderMode::Exclusive => "独占模式（延迟更低）",
    }
}

fn hero_status(
    core: &Core,
    snap: Option<&EngineTelemetrySnapshot>,
    validation: Option<&str>,
) -> (String, Color32) {
    if let Some(s) = snap {
        let n = s.targets.len();
        let broken = s
            .targets
            .iter()
            .any(|t| matches!(t.status, TargetStatus::Reconnecting | TargetStatus::Error));
        if broken {
            return (
                "有设备连接异常，正在自动重连…".to_string(),
                theme::WARNING,
            );
        }
        let worst = s
            .targets
            .iter()
            .filter(|t| t.status == TargetStatus::Running)
            .map(|t| t.estimated_added_latency_ms)
            .fold(0.0f32, f32::max);
        if worst > 0.0 {
            return (
                format!("已开启 · 正在同步到 {n} 台设备 · 额外延迟约 {worst:.0} ms"),
                theme::SUCCESS,
            );
        }
        return (format!("已开启 · 正在连接 {n} 台设备…"), theme::SUCCESS);
    }
    if let Some(e) = &core.last_error {
        return (e.clone(), theme::DANGER);
    }
    if let Some(v) = validation {
        return (v.to_string(), theme::WARNING);
    }
    (
        "已关闭 · 打开开关，让耳机和音响同时出声".to_string(),
        theme::TEXT_SECONDARY,
    )
}

fn target_status(
    dev: Option<&AudioDeviceInfo>,
    mode: RenderMode,
    snap: Option<&TargetTelemetrySnapshot>,
) -> (String, Color32) {
    let Some(dev) = dev else {
        return ("请选择一台设备".to_string(), theme::WARNING);
    };
    match snap {
        None => {
            let m = match mode {
                RenderMode::LowLatencyShared => "共享模式",
                RenderMode::Exclusive => "独占模式",
            };
            (
                format!("{} kHz · {m}", khz(dev.sample_rate)),
                theme::TEXT_SECONDARY,
            )
        }
        Some(s) => match s.status {
            TargetStatus::Running => (
                format!("● 同步中 · 额外延迟约 {:.0} ms", s.estimated_added_latency_ms),
                theme::SUCCESS,
            ),
            TargetStatus::Priming => ("● 正在缓冲…".to_string(), theme::WARNING),
            TargetStatus::Reconnecting => {
                ("● 设备已断开，正在重连…".to_string(), theme::WARNING)
            }
            TargetStatus::Error => (
                format!(
                    "● 出错：{}",
                    truncate(s.last_error.as_deref().unwrap_or("未知错误"), 30)
                ),
                theme::DANGER,
            ),
            TargetStatus::Stopped => ("● 已停止".to_string(), theme::TEXT_TERTIARY),
        },
    }
}

/// Responsive device picker. Returns the newly picked device id.
#[allow(clippy::too_many_arguments)]
fn device_combo(
    ui: &mut Ui,
    id_salt: &str,
    width: f32,
    current: &str,
    devices: &[AudioDeviceInfo],
    show_virtual: bool,
    reveal_virtual: &mut bool,
    blocked: &[(String, &str)],
) -> Option<String> {
    let full_name = devices
        .iter()
        .find(|d| d.id == current)
        .map(|d| d.name.as_str());
    let max_chars = ((width - 36.0).max(80.0) / 9.5) as usize;
    let label = full_name
        .map(|n| truncate(n, max_chars.max(12)))
        .unwrap_or_else(|| "请选择设备".to_string());

    let mut picked = None;
    let inner = egui::ComboBox::from_id_salt(id_salt)
        .width(width)
        .height(340.0)
        .selected_text(label)
        .show_ui(ui, |ui| {
            ui.set_min_width(width.max(280.0));
            let mut hidden = 0;
            for d in devices {
                if !show_virtual && is_virtual_device(&d.name) && d.id != current {
                    hidden += 1;
                    continue;
                }
                let reason = blocked.iter().find(|(id, _)| id == &d.id).map(|(_, r)| *r);
                let mut text = d.name.clone();
                if d.is_default_console {
                    text.push_str("  · 默认");
                }
                if let Some(r) = reason {
                    text.push_str(&format!("（{r}）"));
                }
                let resp = ui.add_enabled(
                    reason.is_none(),
                    egui::SelectableLabel::new(d.id == current, text),
                );
                if resp.clicked() && d.id != current {
                    picked = Some(d.id.clone());
                }
            }
            if hidden > 0 {
                ui.separator();
                if link_button(ui, &format!("显示已隐藏的 {hidden} 个虚拟音频设备")).clicked() {
                    *reveal_virtual = true;
                }
            }
        });

    if let Some(name) = full_name {
        inner.response.on_hover_text(name);
    }
    picked
}

fn diagnostics(
    ui: &mut Ui,
    s: &TargetTelemetrySnapshot,
    history: Option<&VecDeque<f32>>,
    target_ms: f32,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 28.0;
        let lat_color = if s.estimated_added_latency_ms < 12.0 {
            theme::SUCCESS
        } else {
            theme::TEXT
        };
        metric(
            ui,
            "额外延迟",
            &format!("{:.1} ms", s.estimated_added_latency_ms),
            lat_color,
        );
        metric(
            ui,
            "硬件周期",
            &format!("{:.2} ms", s.hardware_period_ms),
            theme::TEXT,
        );
        metric(
            ui,
            "缓冲余量",
            &format!("{:.1} ms", s.buffer_fill_ms),
            theme::TEXT,
        );
        metric(
            ui,
            "时钟偏差",
            &format!("{:+.0} ppm", s.drift_ppm),
            theme::TEXT,
        );
        let glitch = s.underruns + s.overruns;
        metric(
            ui,
            "断续次数",
            &glitch.to_string(),
            if glitch == 0 {
                theme::TEXT
            } else {
                theme::WARNING
            },
        );
    });
    if let Some(h) = history {
        ui.add_space(8.0);
        sparkline(ui, h, target_ms);
    }
}
