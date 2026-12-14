//! rust-analyzer integration.
//!
//! rust-analyzer runs inside your code editor (VS Code, Zed, RustRover's
//! own engine, Helix…), not inside Becy. Becy's part is to:
//!
//! * detect whether it's installed and show how to install it if not;
//! * give the workspace a `rust-analyzer.toml`: clippy on save, and a
//!   separate target directory so rust-analyzer never holds the cargo lock
//!   while the editor compiles, checks or builds (and the other way round);
//! * open the workspace (or a file at a line) in the code editor.
//!
//! Compiler diagnostics inside Becy come from `cargo check` (Problems panel).
//! rust-analyzer's own diagnostics come through its language-server protocol
//! (`analyzer_lsp.rs`) and show in the Problems panel too.

use crate::state::*;
use bevy::prelude::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnalyzerStatus {
    Installed(String),
    /// Not installed (or the rustup component is missing): how to get it.
    Missing(String),
}

pub const INSTALL_HINT: &str = "rustup component add rust-analyzer";

/// Interpret `rust-analyzer --version` (exit status, stdout, stderr).
pub fn parse_status(success: bool, stdout: &str, stderr: &str) -> AnalyzerStatus {
    let out = stdout.trim();
    if success && out.starts_with("rust-analyzer") {
        AnalyzerStatus::Installed(out.lines().next().unwrap_or(out).to_string())
    } else if stderr.contains("Unknown binary") || stderr.contains("is not installed") {
        AnalyzerStatus::Missing(format!(
            "The rustup component isn't installed. Run: {INSTALL_HINT}"
        ))
    } else {
        AnalyzerStatus::Missing(format!(
            "rust-analyzer wasn't found. Run: {INSTALL_HINT} (or install it with your code editor)"
        ))
    }
}

pub fn detect() -> AnalyzerStatus {
    match std::process::Command::new("rust-analyzer")
        .arg("--version")
        .output()
    {
        Ok(o) => parse_status(
            o.status.success(),
            &String::from_utf8_lossy(&o.stdout),
            &String::from_utf8_lossy(&o.stderr),
        ),
        Err(_) => parse_status(false, "", ""),
    }
}

pub const CONFIG_FILE: &str = "rust-analyzer.toml";

/// The workspace configuration Becy recommends.
pub fn recommended_config() -> String {
    "# Written by Becy. rust-analyzer reads this file from the workspace root.\n\
     \n\
     # Run clippy (not just check) when a file is saved.\n\
     check.command = \"clippy\"\n\
     \n\
     # Use target/rust-analyzer, so rust-analyzer never holds the build lock\n\
     # while Becy compiles, checks or packages the game (and vice versa).\n\
     cargo.targetDir = true\n"
        .to_string()
}

/// Write `rust-analyzer.toml` unless the workspace already has one.
/// Returns the path and whether it was written.
pub fn ensure_config(workspace: &Path) -> std::io::Result<(PathBuf, bool)> {
    let path = workspace.join(CONFIG_FILE);
    if path.exists() {
        return Ok((path, false));
    }
    std::fs::write(&path, recommended_config())?;
    Ok((path, true))
}

/// Cached status (detected once, re-checked on request).
#[derive(Resource, Default)]
pub struct Analyzer {
    pub status: Option<AnalyzerStatus>,
}

/// Rust menu section.
pub fn menu_ui(world: &mut World, ui: &mut bevy_egui::egui::Ui) {
    use bevy_egui::egui::RichText;
    if world.resource::<Analyzer>().status.is_none() {
        world.resource_mut::<Analyzer>().status = Some(detect());
    }
    let status = world.resource::<Analyzer>().status.clone().unwrap();
    let workspace = world
        .get_resource::<super::RustProject>()
        .map(|p| p.workspace.clone());
    ui.menu_button("rust-analyzer", |ui| {
        match &status {
            AnalyzerStatus::Installed(v) => {
                ui.label(RichText::new(format!("✔ {v}")).color(crate::theme::success()));
            }
            AnalyzerStatus::Missing(m) => {
                ui.label(RichText::new(format!("{}  {m}", crate::icons::WARNING)).color(crate::theme::warning()));
                if ui.button("Copy install command").clicked() {
                    ui.ctx().copy_text(INSTALL_HINT.to_string());
                }
            }
        }
        if ui.button("Re-check").clicked() {
            world.resource_mut::<Analyzer>().status = Some(detect());
        }
        let on = world.resource::<super::analyzer_lsp::LspDiagnostics>().enabled;
        let label = if on { "Stop rust-analyzer diagnostics" } else { "Show rust-analyzer diagnostics in Problems" };
        if ui.add_enabled(matches!(status, AnalyzerStatus::Installed(_)), bevy_egui::egui::Button::new(label)).on_hover_text("Runs rust-analyzer as a language server for the game crate (no cargo check, so it never blocks builds)").clicked() {
            if on {
                world.resource_mut::<super::analyzer_lsp::LspDiagnostics>().stop();
            } else if let Err(e) = super::analyzer_lsp::start_for_project(world) {
                world.resource::<ConsoleLog>().error(e);
            }
            ui.close();
        }
        ui.separator();
        if let Some(ws) = workspace {
            let has_config = ws.join(CONFIG_FILE).exists();
            if ui.add_enabled(!has_config, bevy_egui::egui::Button::new("Write rust-analyzer.toml")).on_hover_text("Clippy on save; a separate target dir so it never blocks Becy's builds").clicked() {
                match ensure_config(&ws) {
                    Ok((p, _)) => world.resource::<ConsoleLog>().info(format!("Wrote {}", p.display())),
                    Err(e) => world.resource::<ConsoleLog>().error(format!("Could not write {CONFIG_FILE}: {e}")),
                }
                ui.close();
            }
            if has_config {
                ui.label(RichText::new(format!("{CONFIG_FILE} present")).small().weak());
            }
            if ui.button("Open workspace in code editor").clicked() {
                super::open_folder_in_editor(world, &ws);
                ui.close();
            }
        }
    });
}
