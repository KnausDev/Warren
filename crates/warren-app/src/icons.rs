//! Program icons as textures, read on a background thread and kept for
//! as long as the app runs.

use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use warren_core::model::ActionKind;
use warren_platform_windows::WindowsPlatform;
use warren_platform_windows::icons::{Icon, program_icon};

/// Icons are read at this size and drawn smaller, so they stay sharp on
/// high-DPI screens.
const SIZE: u32 = 48;

enum Entry {
    Loading,
    Read(Option<Icon>),
    Ready(Option<TextureHandle>),
}

struct Icons {
    entries: Mutex<HashMap<String, Entry>>,
    requests: Sender<String>,
}

static ICONS: OnceLock<Icons> = OnceLock::new();

fn icons(ctx: &egui::Context) -> &'static Icons {
    ICONS.get_or_init(|| {
        let (requests, inbox) = mpsc::channel::<String>();
        let ctx = ctx.clone();
        // Fails only when the OS can't start a thread: no icons then.
        let _ = thread::Builder::new().name("icons".into()).spawn(move || {
            for program in inbox {
                let icon = if program.ends_with(".png") {
                    read_png(&program)
                } else {
                    program_icon(&program, SIZE)
                };
                if let Some(icons) = ICONS.get()
                    && let Ok(mut entries) = icons.entries.lock()
                {
                    entries.insert(program, Entry::Read(icon));
                }
                ctx.request_repaint();
            }
        });
        Icons {
            entries: Mutex::new(HashMap::new()),
            requests,
        }
    })
}

/// The icon of `program` (a path or a name on PATH), once it is read.
pub fn get(ctx: &egui::Context, program: &str) -> Option<TextureHandle> {
    let icons = icons(ctx);
    let mut entries = icons.entries.lock().ok()?;
    let key = program.trim().to_lowercase();
    match entries.get(&key) {
        None => {
            entries.insert(key.clone(), Entry::Loading);
            let _ = icons.requests.send(key);
            None
        }
        Some(Entry::Loading) => None,
        Some(Entry::Ready(texture)) => texture.clone(),
        Some(Entry::Read(icon)) => {
            let texture = icon.as_ref().map(|icon| {
                let image = ColorImage::from_rgba_premultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                ctx.load_texture(format!("icon:{key}"), image, TextureOptions::LINEAR)
            });
            entries.insert(key, Entry::Ready(texture.clone()));
            texture
        }
    }
}

/// The icon for an action: its program, its file or folder, or the browser
/// for a website.
pub fn for_action(ctx: &egui::Context, kind: &ActionKind) -> Option<TextureHandle> {
    static BROWSER: OnceLock<Option<String>> = OnceLock::new();
    match kind {
        ActionKind::App { program, .. } => get(ctx, program),
        ActionKind::Open { path } => get(ctx, path),
        ActionKind::Website { .. } => {
            let browser = BROWSER.get_or_init(|| WindowsPlatform::new().default_browser());
            browser.as_deref().and_then(|b| get(ctx, b))
        }
        _ => None,
    }
}

/// A project's own icon: a `.png`, or anything Windows has an icon for
/// (an `.ico`, a program, a shortcut).
pub fn project(
    ctx: &egui::Context,
    project: &warren_core::model::Project,
) -> Option<TextureHandle> {
    project.icon.as_deref().and_then(|icon| get(ctx, icon))
}

/// A PNG file as premultiplied RGBA.
fn read_png(path: &str) -> Option<Icon> {
    let file = std::fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let a = u16::from(p[3]);
                let mul = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
                [mul(p[0]), mul(p[1]), mul(p[2]), p[3]]
            })
            .collect(),
        png::ColorType::Rgb => buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| {
                let g = ((u16::from(p[0]) * u16::from(p[1]) + 127) / 255) as u8;
                [g, g, g, p[1]]
            })
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some(Icon {
        width: info.width,
        height: info.height,
        rgba,
    })
}
