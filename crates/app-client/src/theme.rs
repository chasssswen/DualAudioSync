//! Windows 11 "Settings"-like light theme: colors, fonts, Fluent icons, app icon.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{
    Color32, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText, Rounding, Stroke,
    TextStyle, Theme, Visuals,
};

pub const BG: Color32 = Color32::from_rgb(243, 243, 243);
pub const CARD: Color32 = Color32::from_rgb(251, 251, 251);
pub const BORDER: Color32 = Color32::from_rgb(229, 229, 229);
pub const TEXT: Color32 = Color32::from_rgb(26, 26, 26);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(96, 96, 96);
pub const TEXT_TERTIARY: Color32 = Color32::from_rgb(140, 140, 140);
pub const ACCENT: Color32 = Color32::from_rgb(0, 95, 184);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(26, 111, 192);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(222, 236, 249);
pub const SUCCESS: Color32 = Color32::from_rgb(15, 123, 15);
pub const WARNING: Color32 = Color32::from_rgb(157, 93, 0);
pub const DANGER: Color32 = Color32::from_rgb(196, 43, 28);
pub const SUBTLE: Color32 = Color32::from_rgb(240, 240, 240);
pub const NAV_HOVER: Color32 = Color32::from_rgb(234, 234, 234);
pub const NAV_SELECTED: Color32 = Color32::from_rgb(230, 230, 230);
pub const TRACK: Color32 = Color32::from_rgb(222, 222, 222);

const ICON_FAMILY: &str = "fluent-icons";
const SEMIBOLD_FAMILY: &str = "semibold";
static ICONS_LOADED: AtomicBool = AtomicBool::new(false);

pub fn semibold() -> FontFamily {
    FontFamily::Name(SEMIBOLD_FAMILY.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Home,
    Tune,
    Settings,
    Speaker,
    Headphone,
    Volume,
    Mute,
    Add,
    Delete,
    Refresh,
    Sync,
    Pulse,
}

impl Icon {
    /// Segoe Fluent Icons / Segoe MDL2 Assets code points.
    fn code(self) -> char {
        match self {
            Icon::Home => '\u{E80F}',
            Icon::Tune => '\u{E9E9}',
            Icon::Settings => '\u{E713}',
            Icon::Speaker => '\u{E7F5}',
            Icon::Headphone => '\u{E7F6}',
            Icon::Volume => '\u{E767}',
            Icon::Mute => '\u{E74F}',
            Icon::Add => '\u{E710}',
            Icon::Delete => '\u{E74D}',
            Icon::Refresh => '\u{E72C}',
            Icon::Sync => '\u{E895}',
            Icon::Pulse => '\u{E9D9}',
        }
    }

    fn fallback(self) -> &'static str {
        match self {
            Icon::Home => "🏠",
            Icon::Tune => "🎛",
            Icon::Settings => "⚙",
            Icon::Speaker => "🔈",
            Icon::Headphone => "🎧",
            Icon::Volume => "🔊",
            Icon::Mute => "🔇",
            Icon::Add => "+",
            Icon::Delete => "🗑",
            Icon::Refresh => "⟳",
            Icon::Sync => "🔁",
            Icon::Pulse => "📈",
        }
    }

    pub fn font_and_text(self, size: f32) -> (FontId, String) {
        if ICONS_LOADED.load(Ordering::Relaxed) {
            (
                FontId::new(size, FontFamily::Name(ICON_FAMILY.into())),
                self.code().to_string(),
            )
        } else {
            (FontId::proportional(size), self.fallback().to_string())
        }
    }

    pub fn rich(self, size: f32) -> RichText {
        let (font, text) = self.font_and_text(size);
        RichText::new(text).font(font)
    }
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    install_style(ctx);
}

fn fonts_dir() -> String {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    format!(r"{windir}\Fonts")
}

fn read_first(names: &[&str]) -> Option<Vec<u8>> {
    let dir = fonts_dir();
    names
        .iter()
        .find_map(|n| std::fs::read(format!(r"{dir}\{n}")).ok())
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let default_prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    let mut prop: Vec<String> = Vec::new();
    let mut semi: Vec<String> = Vec::new();

    if let Some(bytes) = read_first(&["msyh.ttc", "msyh.ttf", "simhei.ttf"]) {
        fonts
            .font_data
            .insert("yahei".into(), FontData::from_owned(bytes));
        prop.push("yahei".into());
    }
    if let Some(bytes) = read_first(&["msyhbd.ttc", "msyhbd.ttf"]) {
        fonts
            .font_data
            .insert("yahei-bold".into(), FontData::from_owned(bytes));
        semi.push("yahei-bold".into());
    }
    semi.extend(prop.iter().cloned());
    prop.extend(default_prop.iter().cloned());
    semi.extend(default_prop.iter().cloned());

    if prop.iter().any(|f| f == "yahei") {
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("yahei".into());
    }
    fonts.families.insert(FontFamily::Proportional, prop);
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD_FAMILY.into()), semi);

    if let Some(bytes) = read_first(&["SegoeIcons.ttf", "segmdl2.ttf"]) {
        fonts
            .font_data
            .insert("fluent".into(), FontData::from_owned(bytes));
        fonts
            .families
            .insert(FontFamily::Name(ICON_FAMILY.into()), vec!["fluent".into()]);
        ICONS_LOADED.store(true, Ordering::Relaxed);
    }

    ctx.set_fonts(fonts);
}

fn install_style(ctx: &egui::Context) {
    ctx.set_theme(Theme::Light);
    ctx.style_mut_of(Theme::Light, |style| {
        let mut v = Visuals::light();
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.extreme_bg_color = Color32::WHITE;
        v.faint_bg_color = SUBTLE;
        v.window_stroke = Stroke::new(1.0_f32, BORDER);
        v.window_rounding = Rounding::same(8.0);
        v.menu_rounding = Rounding::same(8.0);
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
        v.hyperlink_color = ACCENT;
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;
        v.interact_cursor = Some(egui::CursorIcon::PointingHand);

        let r = Rounding::same(4.0);
        v.widgets.noninteractive.bg_fill = CARD;
        v.widgets.noninteractive.weak_bg_fill = CARD;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.noninteractive.rounding = r;

        v.widgets.inactive.bg_fill = TRACK;
        v.widgets.inactive.weak_bg_fill = Color32::WHITE;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.inactive.rounding = r;

        v.widgets.hovered.bg_fill = ACCENT_HOVER;
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(246, 246, 246);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(210, 210, 210));
        v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.hovered.rounding = r;
        v.widgets.hovered.expansion = 0.0;

        v.widgets.active.bg_fill = ACCENT;
        v.widgets.active.weak_bg_fill = Color32::from_rgb(240, 240, 240);
        v.widgets.active.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(200, 200, 200));
        v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.active.rounding = r;
        v.widgets.active.expansion = 0.0;

        v.widgets.open = v.widgets.active;
        v.widgets.open.weak_bg_fill = Color32::WHITE;

        style.visuals = v;

        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(12.0, 5.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.slider_rail_height = 4.0;
        style.spacing.menu_margin = Margin::same(6.0);

        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(12.0));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::new(26.0, semibold()));
    });
}

pub const TRAY_RGBA: &[u8; 32 * 32 * 4] = include_bytes!(concat!(env!("OUT_DIR"), "/logo-32.rgba"));
pub const LOGO_RGBA: &[u8; 64 * 64 * 4] = include_bytes!(concat!(env!("OUT_DIR"), "/logo-64.rgba"));
