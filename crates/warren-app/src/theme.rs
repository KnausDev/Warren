//! Colours and fonts: Windows 11 dark, like the other KnausDev tools.

use std::{fs, sync::Arc};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Vec2,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};

pub const TEXT: Color32 = Color32::WHITE;
pub const QUIET: Color32 = Color32::from_gray(200);
pub const HINT: Color32 = Color32::from_gray(160);
pub const ACCENT: Color32 = Color32::from_rgb(0x60, 0xcd, 0xff);
pub const GREEN: Color32 = Color32::from_rgb(0x6c, 0xcb, 0x5f);
pub const YELLOW: Color32 = Color32::from_rgb(0xfc, 0xe1, 0x00);
pub const RED: Color32 = Color32::from_rgb(0xff, 0x99, 0xa4);
pub const GRAY: Color32 = Color32::from_gray(150);

pub fn white(alpha: u8) -> Color32 {
    Color32::from_white_alpha(alpha)
}

fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, semibold())
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::splat(6.0);
        style.spacing.button_padding = Vec2::new(12.0, 0.0);
        style.interaction.selectable_labels = false;
        let visuals = &mut style.visuals;
        visuals.override_text_color = Some(TEXT);
        visuals.selection.bg_fill = Color32::from_rgb(0x2a, 0x5c, 0x8a);
        for (widget, fill) in [
            (&mut visuals.widgets.inactive, white(10)),
            (&mut visuals.widgets.hovered, white(26)),
            (&mut visuals.widgets.active, white(16)),
            (&mut visuals.widgets.open, white(26)),
        ] {
            widget.weak_bg_fill = fill;
            widget.bg_fill = fill;
            // A faint outline, so radio buttons, checkboxes and buttons
            // stay visible on the translucent background.
            widget.bg_stroke = Stroke::new(1.0, white(70));
            widget.corner_radius = CornerRadius::same(4);
            widget.expansion = 0.0;
        }
    });
}

/// Windows fonts, with egui's own behind them for missing characters.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let built_in = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts.families.insert(semibold(), built_in);
    for (family, file) in [
        (FontFamily::Proportional, "segoeui.ttf"),
        (semibold(), "seguisb.ttf"),
        (FontFamily::Monospace, "consola.ttf"),
    ] {
        if let Ok(bytes) = fs::read(format!(r"C:\Windows\Fonts\{file}")) {
            fonts
                .font_data
                .insert(file.to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, file.to_owned());
        }
    }
    fonts
}

/// The frame of a text field: a faint fill and outline.
pub fn field_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(white(14))
        .stroke(Stroke::new(1.0, white(56)))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(10, 7))
}

/// The window's handle, for Win32 calls.
pub fn hwnd(cc: &eframe::CreationContext<'_>) -> Option<HWND> {
    match cc.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// Blur behind the window, dark title bar colours and round corners.
pub fn make_translucent(cc: &eframe::CreationContext<'_>) {
    let _ = window_vibrancy::apply_acrylic(cc, None);
    let Some(window) = hwnd(cc) else { return };
    for (attribute, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, 1),
        (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0),
    ] {
        // SAFETY: both attributes are read as one 32-bit value that lives
        // until the call returns.
        let _ = unsafe {
            DwmSetWindowAttribute(
                window,
                attribute,
                (&raw const value).cast(),
                size_of::<i32>() as u32,
            )
        };
    }
}

/// A project's colour from its `#rrggbb` setting.
pub fn project_color(hex: &str) -> Color32 {
    let channel = |range: std::ops::Range<usize>| {
        hex.get(range)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .unwrap_or(128)
    };
    Color32::from_rgb(channel(1..3), channel(3..5), channel(5..7))
}

/// Warren's own icon, for the title bar and the taskbar.
pub fn logo() -> Option<std::sync::Arc<eframe::egui::IconData>> {
    static LOGO: std::sync::OnceLock<Option<std::sync::Arc<eframe::egui::IconData>>> =
        std::sync::OnceLock::new();
    LOGO.get_or_init(read_logo).clone()
}

fn read_logo() -> Option<std::sync::Arc<eframe::egui::IconData>> {
    let decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!(
        "../assets/warren-256.png"
    )));
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    rgba.truncate(info.buffer_size());
    Some(std::sync::Arc::new(eframe::egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    }))
}
