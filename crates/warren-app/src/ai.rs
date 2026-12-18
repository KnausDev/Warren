//! "Let AI set it up": adds Warren's MCP server to Claude or Codex, so the
//! assistant can write projects for the user.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use eframe::egui::{self, Rect, RichText, Stroke, StrokeKind, Ui, UiBuilder, Vec2};
use warren_mcp::connect::{Assistant, shell_line, write_bundle};

use crate::theme;

/// No console window flashes up for the commands.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub enum AiAction {
    Back,
}

/// How adding to one assistant went.
#[derive(Clone)]
enum Outcome {
    Working,
    Done(String),
    Failed(String),
}

#[derive(Default)]
pub struct AiPage {
    outcomes: [Option<Outcome>; 3],
    running: Vec<(usize, Receiver<Outcome>)>,
}

impl AiPage {
    pub fn show(&mut self, ui: &mut Ui, area: Rect, exe: Option<&Path>) -> Option<AiAction> {
        self.collect();
        let mut chosen = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.label(RichText::new("Let AI set it up").font(theme::bold(17.0)));
            ui.label(
                RichText::new(
                    "Connect Claude or Codex once. Then ask it, for example: \
                     “Make a Warren project for ~/src/my-app with VS Code and its containers.”",
                )
                .font(theme::regular(13.0))
                .color(theme::QUIET),
            );
            ui.add_space(10.0);
            for (index, assistant) in Assistant::ALL.into_iter().enumerate() {
                self.row(ui, index, assistant, exe);
                ui.add_space(6.0);
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "The assistant reads and writes the files in your projects folder, \
                     with the same checks as the editor. Deleted projects go to projects\\deleted.",
                )
                .font(theme::regular(12.0))
                .color(theme::HINT),
            );
            ui.add_space(8.0);
            if ui.add(button("Back")).clicked() {
                chosen = Some(AiAction::Back);
            }
        });
        if !self.running.is_empty() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        chosen
    }

    fn row(&mut self, ui: &mut Ui, index: usize, assistant: Assistant, exe: Option<&Path>) {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 92.0), egui::Sense::hover());
        ui.painter().rect(
            rect,
            6.0,
            theme::white(10),
            Stroke::new(1.0, theme::white(20)),
            StrokeKind::Inside,
        );
        let inner = rect.shrink2(Vec2::new(14.0, 10.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(assistant.name()).font(theme::bold(14.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let Some(exe) = exe else { return };
                    let working = matches!(self.outcomes[index], Some(Outcome::Working));
                    let add = ui.add_enabled(!working, accent_button("Add Warren"));
                    if add.clicked() {
                        self.start(index, assistant, exe.to_owned());
                    }
                    if let Some(command) = assistant.command(exe)
                        && ui
                            .add(button("Copy command"))
                            .on_hover_text(shell_line(&command))
                            .clicked()
                    {
                        ui.ctx().copy_text(shell_line(&command));
                        self.outcomes[index] =
                            Some(Outcome::Done("Copied. Paste it in a terminal.".into()));
                    }
                });
            });
            let (text, color) = match &self.outcomes[index] {
                None => (blurb(assistant).to_owned(), theme::QUIET),
                Some(Outcome::Working) => ("Adding…".to_owned(), theme::QUIET),
                Some(Outcome::Done(text)) => (text.clone(), theme::GREEN),
                Some(Outcome::Failed(text)) => (text.clone(), theme::RED),
            };
            let text = if exe.is_none() {
                "Warren can't find its own program file.".to_owned()
            } else {
                text
            };
            ui.add(
                egui::Label::new(RichText::new(text).font(theme::regular(12.5)).color(color))
                    .wrap(),
            );
        });
        // The scope moved the cursor only past its text; the card is taller.
        ui.advance_cursor_after_rect(rect);
    }

    fn start(&mut self, index: usize, assistant: Assistant, exe: PathBuf) {
        let (sender, receiver) = mpsc::channel();
        self.outcomes[index] = Some(Outcome::Working);
        self.running.push((index, receiver));
        thread::spawn(move || {
            let _ = sender.send(add(assistant, &exe));
        });
    }

    fn collect(&mut self) {
        let outcomes = &mut self.outcomes;
        self.running
            .retain(|(index, receiver)| match receiver.try_recv() {
                Ok(outcome) => {
                    outcomes[*index] = Some(outcome);
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => false,
            });
    }
}

fn blurb(assistant: Assistant) -> &'static str {
    match assistant {
        Assistant::ClaudeDesktop => {
            "Opens an extension in Claude Desktop. Claude asks you to confirm."
        }
        Assistant::ClaudeCode => "Runs “claude mcp add” for all your Claude Code projects.",
        Assistant::Codex => "Runs “codex mcp add”.",
    }
}

fn add(assistant: Assistant, exe: &Path) -> Outcome {
    match assistant.command(exe) {
        None => {
            let bundle = std::env::temp_dir()
                .join("Warren")
                .join("Warren Workspaces.mcpb");
            if let Err(e) = write_bundle(exe, &bundle) {
                return Outcome::Failed(format!("Could not write the extension: {e}"));
            }
            match Command::new("explorer.exe").arg(&bundle).spawn() {
                Ok(_) => Outcome::Done("Opened in Claude Desktop. Confirm it there.".into()),
                Err(e) => Outcome::Failed(format!("Could not open the extension: {e}")),
            }
        }
        Some(command) => run(assistant, &command),
    }
}

/// Runs through `cmd`, because `claude` and `codex` are often `.cmd` files.
fn run(assistant: Assistant, command: &[String]) -> Outcome {
    let output = Command::new("cmd")
        .arg("/C")
        .args(command)
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match output {
        Ok(output) if output.status.success() => {
            Outcome::Done(format!("Added. Restart {} to see it.", assistant.name()))
        }
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stderr);
            let text = if text.trim().is_empty() {
                String::from_utf8_lossy(&output.stdout).into_owned()
            } else {
                text.into_owned()
            };
            let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            if first.contains("is not recognized") {
                Outcome::Failed(format!("{} is not installed.", assistant.name()))
            } else if first.to_lowercase().contains("already exists") {
                Outcome::Done(format!("Already added to {}.", assistant.name()))
            } else {
                Outcome::Failed(first.trim().to_owned())
            }
        }
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

fn button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(13.0))).min_size(Vec2::new(0.0, 30.0))
}

fn accent_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(text)
            .font(theme::regular(13.0))
            .color(egui::Color32::from_gray(20)),
    )
    .fill(theme::ACCENT)
    .min_size(Vec2::new(0.0, 30.0))
}
