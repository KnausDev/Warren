//! The tray icon and its menu.

use std::sync::Arc;

use anyhow::Context;
use eframe::egui::Color32;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::app::{Request, Requests};
use crate::theme;

/// What the icon shows besides the burrows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    Off,
    Busy,
    Problem,
}

pub struct Tray {
    icon: TrayIcon,
    track: CheckMenuItem,
    shown: (Light, String),
}

impl Tray {
    pub fn new(requests: &Requests, tracking: bool) -> anyhow::Result<Self> {
        let open = MenuItem::new("Open Warren", true, None);
        let track = CheckMenuItem::new("Track time", true, tracking, None);
        let quit = MenuItem::new("Quit Warren", true, None);
        let menu = Menu::with_items(&[&open, &track, &PredefinedMenuItem::separator(), &quit])?;
        let commands = [
            (open.id().clone(), Request::OpenWindow),
            (track.id().clone(), Request::ToggleTimeTracking),
            (quit.id().clone(), Request::Quit),
        ];
        let to_app = requests.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some((_, request)) = commands.iter().find(|(id, _)| *id == event.id) {
                to_app.send(request.clone());
            }
        })));
        let to_app = requests.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                to_app.send(Request::Toggle);
            }
        }));

        let shown = (Light::Off, "Warren".to_owned());
        let icon = TrayIconBuilder::new()
            .with_icon(draw(shown.0)?)
            .with_tooltip(&shown.1)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .context("can't add the tray icon")?;
        Ok(Self { icon, track, shown })
    }

    /// Ticks "Track time" or not.
    pub fn set_tracking(&self, on: bool) {
        self.track.set_checked(on);
    }

    pub fn show(&mut self, light: Light, tooltip: String) {
        let state = (light, tooltip);
        if state == self.shown {
            return;
        }
        if let Ok(icon) = draw(state.0) {
            let _ = self.icon.set_icon(Some(icon));
        }
        let _ = self.icon.set_tooltip(Some(&state.1));
        self.shown = state;
    }
}

const SIZE: u32 = 32;
/// Samples along each side of a pixel, for smooth edges.
const SAMPLES: u32 = 4;

/// Three burrow entrances, with a light in the corner while Warren works or
/// when something needs attention.
fn draw(light: Light) -> anyhow::Result<Icon> {
    let light = match light {
        Light::Off => None,
        Light::Busy => Some(theme::YELLOW),
        Light::Problem => Some(theme::RED),
    };
    let color_at = |point: (f32, f32)| -> Option<Color32> {
        let from_light = distance(point, (25.0, 25.0));
        match light {
            Some(color) if from_light < 6.5 => return Some(color),
            Some(_) if from_light < 8.5 => return None,
            _ => {}
        }
        let holes = [(16.0, 9.5), (8.5, 22.0), (23.5, 22.0)];
        holes
            .iter()
            .any(|&center| on_burrow(point, center))
            .then_some(theme::TEXT)
    };

    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut sum = [0_u32; 3];
            let mut covered = 0;
            for sample in 0..SAMPLES * SAMPLES {
                let at =
                    |pixel: u32, step: u32| pixel as f32 + (step as f32 + 0.5) / SAMPLES as f32;
                let point = (at(x, sample % SAMPLES), at(y, sample / SAMPLES));
                if let Some(color) = color_at(point) {
                    covered += 1;
                    for (sum, part) in sum.iter_mut().zip(color.to_array()) {
                        *sum += u32::from(part);
                    }
                }
            }
            pixels.extend(sum.map(|sum| (sum / covered.max(1)) as u8));
            pixels.push((covered * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    Ok(Icon::from_rgba(pixels, SIZE, SIZE)?)
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// A ring with a flat floor: the mouth of a burrow.
fn on_burrow(point: (f32, f32), center: (f32, f32)) -> bool {
    let d = distance(point, center);
    (4.0..6.5).contains(&d) && point.1 <= center.1 + 3.0
        || (point.1 - (center.1 + 3.0)).abs() < 1.2 && (point.0 - center.0).abs() < 7.5
}
