//! Rust as the gameplay language: the project's Cargo workspace, a source
//! index for code ↔ editor navigation, an external code editor launcher,
//! cargo tasks with structured diagnostics (`cargo.rs`), script templates
//! (`templates.rs`) and the rebuild-and-reload loop (`crate::session`).

pub mod analyzer;
pub mod analyzer_lsp;
pub mod cargo;
pub mod templates;

use crate::state::*;
use bevy::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The Cargo side of the project.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct RustProject {
    pub workspace: PathBuf,
    /// The crate that holds gameplay code ("scripts").
    pub game_crate: PathBuf,
    /// Package that builds this project's editor (with the game compiled in).
    pub editor_package: String,
    pub player_package: String,
    pub available: bool,
}

impl RustProject {
    /// The workspace at `root`, configured by Project Settings › Project
    /// (game crate, editor and player packages).
    pub fn detect(root: &Path) -> Self {
        let settings =
            becy_runtime::project::ProjectSettings::load(&root.join("assets")).unwrap_or_default();
        Self::with_settings(root, &settings.project)
    }
    pub fn with_settings(root: &Path, p: &becy_runtime::project::ProjectInfo) -> Self {
        let or = |s: &str, d: &str| {
            if s.trim().is_empty() {
                d.to_string()
            } else {
                s.trim().to_string()
            }
        };
        Self {
            workspace: root.to_path_buf(),
            game_crate: root.join(or(&p.game_crate, "crates/game")),
            editor_package: or(&p.editor_package, "becy"),
            player_package: or(&p.player_package, "player"),
            available: root.join("Cargo.toml").is_file(),
        }
    }
    pub fn scripts_dir(&self) -> PathBuf {
        self.game_crate.join("src/scripts")
    }
    /// Source directories of workspace crates (for the source index).
    pub fn source_dirs(&self) -> Vec<PathBuf> {
        let crates = self.workspace.join("crates");
        std::fs::read_dir(&crates)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path().join("src"))
                    .filter(|p| p.is_dir())
                    .collect()
            })
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------- source index

/// Where Rust types are defined: (crate, type name) → (file, line).
#[derive(Resource, Default)]
pub struct SourceIndex {
    items: HashMap<(String, String), (PathBuf, usize)>,
    built: Option<Instant>,
}

impl SourceIndex {
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    /// Every declaration: ((crate, name), (file, line)).
    pub fn items(&self) -> impl Iterator<Item = (&(String, String), &(PathBuf, usize))> {
        self.items.iter()
    }
    pub fn get(&self, krate: &str, name: &str) -> Option<&(PathBuf, usize)> {
        self.items.get(&(krate.to_string(), name.to_string()))
    }
}

/// Find `struct X` / `enum X` / `fn x` declarations in a source file.
pub fn scan_declarations(text: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let mut l = line.trim_start();
        for vis in ["pub(crate) ", "pub(super) ", "pub "] {
            l = l.strip_prefix(vis).unwrap_or(l);
        }
        for kw in ["struct ", "enum ", "fn ", "trait "] {
            if let Some(rest) = l.strip_prefix(kw) {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    out.push((name, i + 1));
                }
            }
        }
    }
    out
}

/// Module path of a source file below `src/` (`lib.rs` → "", `a/mod.rs` →
/// "a", `a/b.rs` → "a::b").
pub fn module_of(src: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(src).unwrap_or(file);
    let mut parts: Vec<String> = rel
        .iter()
        .map(|c| c.to_string_lossy().to_string())
        .collect();
    if let Some(last) = parts.pop() {
        let stem = last.trim_end_matches(".rs").to_string();
        if !matches!(stem.as_str(), "lib" | "main" | "mod") {
            parts.push(stem);
        }
    }
    parts.join("::")
}

pub fn rebuild_source_index(world: &mut World) {
    let Some(project) = world.get_resource::<RustProject>().cloned() else {
        return;
    };
    let mut items = HashMap::new();
    for src in project.source_dirs() {
        let krate = src
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().replace('-', "_"))
            .unwrap_or_default();
        for entry in walkdir::WalkDir::new(&src)
            .into_iter()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
        {
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let module = module_of(&src, entry.path());
            for (name, line) in scan_declarations(&text) {
                let loc = (entry.path().to_path_buf(), line);
                // Exact module path, plus the bare name (first found) as a fallback.
                let qualified = if module.is_empty() {
                    name.clone()
                } else {
                    format!("{module}::{name}")
                };
                items.insert((krate.clone(), qualified), loc.clone());
                items.entry((krate.clone(), name)).or_insert(loc);
            }
        }
    }
    world.insert_resource(SourceIndex {
        items,
        built: Some(Instant::now()),
    });
}

/// File and line of a type, by its reflected type path ("game::enemies::Health"):
/// the exact module first, then any declaration with that name in the crate.
pub fn source_location(world: &World, type_path: &str) -> Option<(PathBuf, usize)> {
    let index = world.get_resource::<SourceIndex>()?;
    let path = type_path.split('<').next()?;
    let krate = path.split("::").next()?;
    let rest = path
        .strip_prefix(krate)
        .map(|r| r.trim_start_matches("::"))
        .unwrap_or(path);
    let name = path.rsplit("::").next()?;
    index
        .get(krate, rest)
        .or_else(|| index.get(krate, name))
        .cloned()
}

pub fn open_type_source(world: &mut World, type_path: &str) {
    let stale = world
        .get_resource::<SourceIndex>()
        .and_then(|i| i.built)
        .is_none_or(|t| t.elapsed() > Duration::from_secs(2));
    if stale {
        rebuild_source_index(world);
    }
    match source_location(world, type_path) {
        Some((file, line)) => open_in_editor(world, &file, line, 1),
        None => world
            .resource::<ConsoleLog>()
            .error(format!("Source for {type_path} not found in the workspace")),
    }
}

// ---------------------------------------------------------------- external editor

fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
}

/// The command used to open source files: the user's choice (`EditorPrefs`)
/// or the first available of VS Code, Zed, Sublime, RustRover, else the OS.
pub fn editor_command(world: &World) -> String {
    if let Some(cmd) = world
        .get_resource::<crate::assets::EditorPrefs>()
        .and_then(|p| p.code_editor.clone())
        .filter(|c| !c.trim().is_empty())
    {
        return cmd;
    }
    for (exe, tmpl) in [
        ("code", "code -g {file}:{line}:{col}"),
        ("zed", "zed {file}:{line}:{col}"),
        ("subl", "subl {file}:{line}:{col}"),
        ("rustrover", "rustrover --line {line} {file}"),
    ] {
        if on_path(exe) {
            return tmpl.to_string();
        }
    }
    if cfg!(target_os = "macos") {
        "open {file}".into()
    } else if cfg!(windows) {
        "cmd /C start \"\" {file}".into()
    } else {
        "xdg-open {file}".into()
    }
}

/// Open `file` at `line:col` in the code editor.
pub fn open_in_editor(world: &World, file: &Path, line: usize, col: usize) {
    let cmd = editor_command(world);
    let parts: Vec<String> = cmd
        .split_whitespace()
        .map(|p| {
            p.replace("{file}", &file.display().to_string())
                .replace("{line}", &line.to_string())
                .replace("{col}", &col.to_string())
        })
        .collect();
    let Some((exe, args)) = parts.split_first() else {
        return;
    };
    match std::process::Command::new(exe).args(args).spawn() {
        Ok(_) => world.resource::<ConsoleLog>().push(
            LogLevel::Debug,
            "editor",
            format!("Opened {}:{line}", file.display()),
        ),
        Err(e) => world.resource::<ConsoleLog>().error(format!(
            "Could not run `{cmd}`: {e} (set a code editor command in Settings)"
        )),
    }
}

/// The editor command for opening a folder (line/column parts removed).
pub fn folder_command(file_command: &str) -> String {
    file_command
        .replace(":{line}:{col}", "")
        .replace(" -g ", " ")
        .replace("--line {line} ", "")
        .replace(" {line}", "")
        .replace(" {col}", "")
}

/// Open a folder (the workspace) in the code editor.
pub fn open_folder_in_editor(world: &World, dir: &Path) {
    let cmd = folder_command(&editor_command(world));
    let parts: Vec<String> = cmd
        .split_whitespace()
        .map(|p| p.replace("{file}", &dir.display().to_string()))
        .collect();
    let Some((exe, args)) = parts.split_first() else {
        return;
    };
    match std::process::Command::new(exe).args(args).spawn() {
        Ok(_) => world
            .resource::<ConsoleLog>()
            .info(format!("Opened {} in {exe}", dir.display())),
        Err(e) => world
            .resource::<ConsoleLog>()
            .error(format!("Could not run `{cmd}`: {e}")),
    }
}

/// Keep the Rust project in step with Project Settings › Project.
fn follow_settings(
    settings: Option<Res<becy_runtime::project::ProjectSettings>>,
    project: Option<ResMut<RustProject>>,
) {
    let (Some(settings), Some(mut project)) = (settings, project) else {
        return;
    };
    if !settings.is_changed() {
        return;
    }
    let next = RustProject::with_settings(&project.workspace.clone(), &settings.project);
    if *project != next {
        *project = next;
    }
}

pub struct RustPlugin;

impl Plugin for RustPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SourceIndex>()
            .init_resource::<analyzer::Analyzer>()
            .init_resource::<analyzer_lsp::LspDiagnostics>()
            .add_systems(PreStartup, |world: &mut World| {
                let root = world.resource::<EditorDocument>().project_root.clone();
                world.insert_resource(RustProject::detect(&root));
                cargo::setup(world);
            })
            .add_systems(
                Update,
                (
                    cargo::poll_tasks,
                    cargo::watch_sources,
                    follow_settings,
                    analyzer_lsp::poll_lsp,
                ),
            );
    }
}
