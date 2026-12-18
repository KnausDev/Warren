//! Colours and fonts: Windows 11 dark, like the other KnausDev tools.

use std::{fs, sync::Arc};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Vec2,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::HWND;

use windows::Win32::Foundation::{BOOL, LPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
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
        // Fluent's quiet controls: a light fill, a barely-there outline.
        for (widget, fill, outline) in [
            (&mut visuals.widgets.inactive, white(15), white(20)),
            (&mut visuals.widgets.hovered, white(22), white(26)),
            (&mut visuals.widgets.active, white(9), white(18)),
            (&mut visuals.widgets.open, white(22), white(26)),
        ] {
            widget.weak_bg_fill = fill;
            widget.bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, outline);
            widget.corner_radius = CornerRadius::same(4);
            widget.expansion = 0.0;
        }
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, white(14));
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
        .fill(white(11))
        .stroke(Stroke::new(1.0, white(24)))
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

static MICA: AtomicBool = AtomicBool::new(false);

/// Whether windows get Windows 11's Mica: the blurred, tinted desktop
/// behind them while they have the focus, a plain colour when not.
pub fn has_mica() -> bool {
    MICA.load(Ordering::Relaxed)
}

/// Mica behind the flyout (blur behind it on older Windows), dark title
/// bar colours and round corners.
pub fn make_translucent(cc: &eframe::CreationContext<'_>) {
    let Some(window) = hwnd(cc) else { return };
    if mica(window) {
        MICA.store(true, Ordering::Relaxed);
    } else {
        let _ = window_vibrancy::apply_acrylic(cc, None);
    }
}

/// Dark title bar, round corners and Mica for a window. False where
/// Windows has no Mica (before Windows 11 22H2).
pub fn mica(window: HWND) -> bool {
    let set = |attribute, value: i32| {
        // SAFETY: each attribute is read as one 32-bit value that lives
        // until the call returns.
        unsafe {
            DwmSetWindowAttribute(
                window,
                attribute,
                (&raw const value).cast(),
                size_of::<i32>() as u32,
            )
        }
        .is_ok()
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
    if !set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW.0) {
        return false;
    }
    // The backdrop shows wherever the window draws nothing.
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    // SAFETY: `margins` lives until the call returns.
    unsafe { DwmExtendFrameIntoClientArea(window, &margins) }.is_ok()
}

/// A visible window of this process other than `except`: the main
/// window, which egui opens without handing out its handle.
pub fn other_window(except: HWND) -> Option<HWND> {
    struct Search {
        pid: u32,
        except: HWND,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(window: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed below, alive for
        // the whole enumeration.
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut pid = 0;
        // SAFETY: read-only queries on a window handle.
        let (visible, _) = unsafe {
            (
                IsWindowVisible(window).as_bool(),
                GetWindowThreadProcessId(window, Some(&mut pid)),
            )
        };
        if visible && pid == search.pid && window != search.except {
            search.found = Some(window);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search {
        pid: std::process::id(),
        except,
        found: None,
    };
    // SAFETY: the callback only touches `search`, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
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
