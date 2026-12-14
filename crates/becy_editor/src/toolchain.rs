//! External tools Becy can install and use for you:
//!
//! * **Web toolchain**: `rustup target add wasm32-unknown-unknown` and
//!   `wasm-bindgen-cli` at exactly the version in `Cargo.lock` (a mismatch
//!   makes wasm-bindgen refuse the build).
//! * **dx** (Dioxus CLI) for **hot patching**: function bodies of running
//!   systems are patched in place (Bevy's `hotpatching` feature, subsecond).
//!   Becy saves the session, relaunches its own editor package under
//!   `dx serve --hot-patch` with the `hotpatch` feature, and quits; saved
//!   `.rs` files are then patched into the running editor without a restart.
//!   (Changing types or adding systems still needs Reload.)
//!
//! Installs run in the background; their output goes to the Console.

use crate::state::*;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Web,
    Dx,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Web => "Web toolchain (wasm32 target + wasm-bindgen)",
            Tool::Dx => "dx (Dioxus CLI) for hot patching",
        }
    }
}

/// `version` of a package in `Cargo.lock` text.
pub fn lock_version(lock: &str, package: &str) -> Option<String> {
    let mut lines = lock.lines();
    while let Some(l) = lines.next() {
        if l.trim() == format!("name = \"{package}\"") {
            let v = lines.next()?.trim();
            return v
                .strip_prefix("version = \"")
                .and_then(|v| v.strip_suffix('"'))
                .map(String::from);
        }
    }
    None
}

/// The commands that install `tool` for `workspace`.
pub fn install_plan(tool: Tool, workspace: &Path) -> Vec<Vec<String>> {
    let lock = std::fs::read_to_string(workspace.join("Cargo.lock")).unwrap_or_default();
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match tool {
        Tool::Web => {
            let mut bindgen = s(&["cargo", "install", "wasm-bindgen-cli"]);
            if let Some(v) = lock_version(&lock, "wasm-bindgen") {
                bindgen.extend(["--version".into(), v]);
            }
            vec![
                s(&["rustup", "target", "add", "wasm32-unknown-unknown"]),
                bindgen,
            ]
        }
        Tool::Dx => {
            // dx must match the dioxus-devtools protocol Bevy links (0.7.x).
            let v = lock_version(&lock, "dioxus-devtools")
                .map(|v| v.split('.').take(2).collect::<Vec<_>>().join("."))
                .unwrap_or_else(|| "0.7".into());
            vec![
                s(&["cargo", "install", "dioxus-cli", "--locked", "--version"])
                    .into_iter()
                    .chain([format!("^{v}")])
                    .collect(),
            ]
        }
    }
}

pub fn has_dx() -> bool {
    Command::new("dx")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

pub fn has_web_toolchain() -> bool {
    let targets = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("wasm32-unknown-unknown"))
        .unwrap_or(false);
    targets
        && Command::new("wasm-bindgen")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
}

#[derive(Clone, Debug, PartialEq)]
pub enum InstallState {
    Running(Tool, String),
    Done(Tool),
    Failed(Tool, String),
}

/// The background install, if any.
#[derive(Resource, Default, Clone)]
pub struct ToolInstalls(pub Arc<Mutex<Option<InstallState>>>);

impl ToolInstalls {
    pub fn state(&self) -> Option<InstallState> {
        self.0.lock_ok().clone()
    }
    pub fn busy(&self) -> bool {
        matches!(self.state(), Some(InstallState::Running(..)))
    }
}

/// Run `plan` in the background (one install at a time).
pub fn start_install(world: &mut World, tool: Tool) {
    let installs = world.resource::<ToolInstalls>().clone();
    if installs.busy() {
        world
            .resource::<ConsoleLog>()
            .warn("Another tool install is still running");
        return;
    }
    let ws = world
        .get_resource::<crate::rust::RustProject>()
        .map(|p| p.workspace.clone())
        .unwrap_or_default();
    let plan = install_plan(tool, &ws);
    let log = world.resource::<ConsoleLog>().clone();
    *installs.0.lock_ok() = Some(InstallState::Running(
        tool,
        plan.first().map(|c| c.join(" ")).unwrap_or_default(),
    ));
    std::thread::spawn(move || {
        for cmd in &plan {
            let line = cmd.join(" ");
            *installs.0.lock_ok() = Some(InstallState::Running(tool, line.clone()));
            log.info(format!("$ {line}"));
            match Command::new(&cmd[0])
                .args(&cmd[1..])
                .current_dir(&ws)
                .output()
            {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr)
                        .lines()
                        .rev()
                        .take(6)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join("\n");
                    log.error(format!("{line} failed:\n{err}"));
                    *installs.0.lock_ok() = Some(InstallState::Failed(tool, err));
                    return;
                }
                Err(e) => {
                    log.error(format!("{line}: {e}"));
                    *installs.0.lock_ok() = Some(InstallState::Failed(tool, e.to_string()));
                    return;
                }
            }
        }
        log.info(format!("Installed: {}", tool.name()));
        *installs.0.lock_ok() = Some(InstallState::Done(tool));
    });
}

/// `dx serve` arguments that run this project's editor with hot patching.
pub fn hotpatch_command(editor_package: &str, project_root: &Path) -> Vec<String> {
    vec![
        "dx".into(),
        "serve".into(),
        "--hot-patch".into(),
        "--package".into(),
        editor_package.into(),
        "--features".into(),
        "hotpatch".into(),
        "--args".into(),
        format!(
            "{} {}",
            shell_quote(&project_root.display().to_string()),
            crate::session::RESTORE_FLAG
        ),
    ]
}

fn shell_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Is this editor running under `dx` with hot patching compiled in?
pub fn hotpatch_active() -> bool {
    cfg!(feature = "hotpatch") || std::env::var_os("DIOXUS_CLI_ENABLED").is_some()
}

/// Save the session and relaunch under `dx serve --hot-patch`.
pub fn run_with_hotpatching(world: &mut World) -> Result<(), String> {
    if !has_dx() {
        return Err("dx isn't installed (Rust › Hot patching › Install dx)".into());
    }
    let project = world
        .get_resource::<crate::rust::RustProject>()
        .cloned()
        .ok_or("no Rust project")?;
    let root = world.resource::<EditorDocument>().project_root.clone();
    crate::session::save_session(world)?;
    let cmd = hotpatch_command(&project.editor_package, &root);
    world
        .resource::<ConsoleLog>()
        .info(format!("$ {}", cmd.join(" ")));
    Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(&project.workspace)
        .spawn()
        .map_err(|e| format!("dx: {e}"))?;
    world.write_message(AppExit::Success);
    Ok(())
}

/// Rust menu section.
pub fn menu_ui(world: &mut World, ui: &mut bevy_egui::egui::Ui) {
    use bevy_egui::egui::{Button, RichText};
    let installs = world.resource::<ToolInstalls>().clone();
    ui.menu_button("Hot patching", |ui| {
        if hotpatch_active() {
            ui.label(
                RichText::new(format!(
                    "{i_check}  Running under dx: saved code is patched live",
                    i_check = crate::icons::CHECK
                ))
                .color(crate::theme::success()),
            );
        }
        let dx = has_dx();
        if !dx {
            ui.label(
                RichText::new("dx (Dioxus CLI) isn't installed").color(crate::theme::warning()),
            );
            if ui
                .add_enabled(!installs.busy(), Button::new("Install dx"))
                .on_hover_text(
                    install_plan(Tool::Dx, Path::new("."))
                        .iter()
                        .map(|c| c.join(" "))
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
                .clicked()
            {
                start_install(world, Tool::Dx);
                ui.close();
            }
        }
        if ui
            .add_enabled(
                dx && !hotpatch_active(),
                Button::new("Restart with hot patching"),
            )
            .on_hover_text("Save the session and relaunch this editor under `dx serve --hot-patch`")
            .clicked()
        {
            if let Err(e) = run_with_hotpatching(world) {
                world.resource::<ConsoleLog>().error(e);
            }
            ui.close();
        }
    });
    if let Some(s) = installs.state() {
        match s {
            InstallState::Running(t, cmd) => {
                ui.label(RichText::new(format!("Installing {}: {cmd}", t.name())).small());
            }
            InstallState::Failed(t, e) => {
                ui.label(
                    RichText::new(format!("Install failed ({}): {e}", t.name()))
                        .small()
                        .color(crate::theme::error()),
                );
            }
            InstallState::Done(_) => {}
        }
    }
}

pub fn workspace_of(world: &World) -> PathBuf {
    world
        .get_resource::<crate::rust::RustProject>()
        .map(|p| p.workspace.clone())
        .unwrap_or_default()
}
