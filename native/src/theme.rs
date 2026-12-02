use eframe::egui;
use std::path::PathBuf;

const CHAT_CJK_FONT: &str = "astro-chat-cjk";

pub fn chat_font_family() -> egui::FontFamily {
    egui::FontFamily::Name("AstroChatCjk".into())
}

/// Load an installed Chinese font for Markdown text so Latin list markers and
/// CJK glyphs share one set of vertical metrics. The app keeps egui's normal
/// system fallback when no supported system font is present.
pub fn install_chat_font(ctx: &egui::Context) -> bool {
    #[cfg(windows)]
    let candidates = std::env::var_os("WINDIR")
        .map(|windows| PathBuf::from(windows).join("Fonts").join("msyh.ttc"))
        .into_iter()
        .chain([
            PathBuf::from(r"C:\Windows\Fonts\msyh.ttc"),
            PathBuf::from(r"C:\Windows\Fonts\NotoSansSC-VF.ttf"),
        ]);

    #[cfg(not(windows))]
    let candidates = std::iter::empty::<PathBuf>();

    let Some(bytes) = candidates
        .into_iter()
        .find_map(|path| std::fs::read(path).ok())
    else {
        return false;
    };

    let mut fonts = egui::FontDefinitions::default();
    let chat_font = egui::FontData::from_owned(bytes);
    fonts
        .font_data
        .insert(CHAT_CJK_FONT.to_owned(), chat_font.into());
    fonts
        .families
        .insert(chat_font_family(), vec![CHAT_CJK_FONT.to_owned()]);
    ctx.set_fonts(fonts);
    true
}

pub fn use_chat_markdown_font(ui: &mut egui::Ui) {
    let family = chat_font_family();
    let style = ui.style_mut();
    for text_style in [
        egui::TextStyle::Body,
        egui::TextStyle::Heading,
        egui::TextStyle::Button,
        egui::TextStyle::Small,
    ] {
        if let Some(font) = style.text_styles.get_mut(&text_style) {
            font.family = family.clone();
        }
    }
}

pub const INK: egui::Color32 = egui::Color32::from_rgb(34, 43, 48);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(103, 116, 120);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(23, 112, 102);
pub const ACCENT_SOFT: egui::Color32 = egui::Color32::from_rgb(222, 240, 235);
pub const ACCENT_BORDER: egui::Color32 = egui::Color32::from_rgb(176, 214, 203);
pub const SURFACE: egui::Color32 = egui::Color32::from_rgb(255, 255, 253);
pub const CANVAS: egui::Color32 = egui::Color32::from_rgb(250, 251, 249);
pub const RAIL: egui::Color32 = egui::Color32::from_rgb(242, 245, 242);
pub const SUBTLE: egui::Color32 = egui::Color32::from_rgb(236, 240, 237);
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(218, 224, 221);
pub const WARNING: egui::Color32 = egui::Color32::from_rgb(151, 97, 20);
pub const WARNING_SOFT: egui::Color32 = egui::Color32::from_rgb(252, 244, 224);
pub const ERROR: egui::Color32 = egui::Color32::from_rgb(170, 55, 52);
pub const ERROR_SOFT: egui::Color32 = egui::Color32::from_rgb(250, 235, 232);

pub fn quiet_button<'a>(text: impl egui::IntoAtoms<'a>) -> egui::Button<'a> {
    egui::Button::new(text).frame_when_inactive(false)
}

pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        egui::RichText::new(text)
            .color(egui::Color32::WHITE)
            .strong(),
    )
    .fill(ACCENT)
    .stroke(egui::Stroke::new(1.0, ACCENT))
}

pub fn row_button<'a>(text: impl egui::IntoAtoms<'a>, selected: bool) -> egui::Button<'a> {
    let button = egui::Button::new(())
        .left_text(text)
        .selected(selected)
        .frame_when_inactive(selected)
        .truncate();
    if selected {
        button
            .fill(ACCENT_SOFT)
            .stroke(egui::Stroke::new(1.0, ACCENT_BORDER))
    } else {
        button
    }
}

pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(14))
        .show(ui, add)
        .inner
}

pub fn banner<R>(
    ui: &mut egui::Ui,
    fill: egui::Color32,
    stroke: egui::Color32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, stroke))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, add)
        .inner
}

pub fn pill_badge(
    ui: &mut egui::Ui,
    text: &str,
    fill: egui::Color32,
    stroke: egui::Color32,
    color: egui::Color32,
) {
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, stroke))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).small().color(color).strong());
        });
}

pub fn reading_column<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let width = ui.available_width().clamp(1.0, 840.0);
    ui.vertical_centered(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                add(ui)
            },
        )
        .inner
    })
    .inner
}

pub fn install(ctx: &egui::Context) {
    install_chat_font(ctx);
    let mut style = (*ctx.style_of(egui::Theme::Light)).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.panel_fill = CANVAS;
    style.visuals.window_fill = SURFACE;
    style.visuals.extreme_bg_color = egui::Color32::from_rgb(250, 251, 249);
    style.visuals.faint_bg_color = egui::Color32::from_rgb(239, 243, 240);
    style.visuals.code_bg_color = egui::Color32::from_rgb(238, 242, 240);
    style.visuals.warn_fg_color = WARNING;
    style.visuals.error_fg_color = ERROR;
    style.visuals.hyperlink_color = ACCENT;
    style.visuals.selection.bg_fill = ACCENT_SOFT;
    style.visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);

    for (widgets, fill, stroke, text) in [
        (
            &mut style.visuals.widgets.noninteractive,
            CANVAS,
            BORDER,
            INK,
        ),
        (&mut style.visuals.widgets.inactive, SURFACE, BORDER, INK),
        (
            &mut style.visuals.widgets.hovered,
            egui::Color32::from_rgb(234, 243, 239),
            egui::Color32::from_rgb(151, 190, 177),
            INK,
        ),
        (&mut style.visuals.widgets.active, ACCENT_SOFT, ACCENT, INK),
        (
            &mut style.visuals.widgets.open,
            egui::Color32::from_rgb(234, 243, 239),
            egui::Color32::from_rgb(151, 190, 177),
            INK,
        ),
    ] {
        widgets.bg_fill = fill;
        widgets.bg_stroke = egui::Stroke::new(1.0, stroke);
        widgets.fg_stroke = egui::Stroke::new(1.0, text);
        widgets.corner_radius = egui::CornerRadius::same(7);
        widgets.expansion = 1.0;
    }

    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.interact_size = egui::vec2(38.0, 34.0);
    style.spacing.window_margin = egui::Margin::same(16);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.visuals.window_corner_radius = egui::CornerRadius::same(10);
    style.visuals.menu_corner_radius = egui::CornerRadius::same(8);
    style.visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    style.visuals.slider_trailing_fill = true;
    style
        .text_styles
        .insert(egui::TextStyle::Heading, egui::FontId::proportional(20.0));
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(11.5));
    style.visuals.override_text_color = Some(INK);
    ctx.set_style_of(egui::Theme::Light, style);
    ctx.set_theme(egui::ThemePreference::Light);
}

pub fn section(
    ui: &mut egui::Ui,
    title: &str,
    description: Option<&str>,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(title).size(16.0).strong());
                if let Some(description) = description {
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(description).small().color(MUTED));
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
                add(ui);
            });
        });
}
