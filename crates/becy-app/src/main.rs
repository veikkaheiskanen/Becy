//! The generic Becy editor.
//!
//! This binary is the public editor: it contains the editor and the Becy
//! runtime, but no game code and no game assets. It opens a project folder,
//! edits its scenes and assets, and runs the generic runtime for Play.
//!
//! Project-specific editors (a game crate plus its editor extensions) are
//! built the same way as a project editor in a game repository.

mod capture;
mod project_root;
mod starter;

use becy_editor::{EditorPlugin, default_plugins};
use becy_runtime::RuntimePlugin;
use bevy::prelude::*;
use std::path::PathBuf;

fn main() {
    // `becy-app --mcp-bridge <project>`: the stdio MCP transport AI clients
    // launch. It forwards to the running editor.
    if let Some(code) = becy_editor::mcp::bridge::run_if_requested() {
        std::process::exit(code);
    }

    let args: Vec<String> = std::env::args().collect();

    // `becy-app --becy-runtime <scene>`: this binary as a game runtime,
    // without the editor. Play in a game window starts this process.
    if args.get(1).map(String::as_str) == Some(becy_editor::runtime_host::RUNTIME_FLAG) {
        let scene = args.get(2).map(PathBuf::from);
        if let AppExit::Error(code) = becy_runtime::standalone::run(scene, |_| {}) {
            std::process::exit(code.get() as i32);
        }
        return;
    }

    // `becy-app --make-starter <folder>`: write the neutral Starter project.
    // Used by the release script and by maintainers; not part of normal use.
    if args.get(1).map(String::as_str) == Some("--make-starter") {
        let root = args
            .get(2)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("samples/starter"));
        if let Err(e) = starter::make(&root) {
            eprintln!("becy-app: could not make the Starter project: {e}");
            std::process::exit(1);
        }
        return;
    }

    // An explicit folder, this folder, or the Starter project shipped with
    // the editor. (First run from Finder has no project in `/`.)
    let project_root = project_root::resolve(&project_root::Inputs::from_env());
    let project_root = std::fs::canonicalize(&project_root).unwrap_or(project_root);
    let _ = std::env::set_current_dir(&project_root);

    let mut app = App::new();
    let capture = capture::requested();
    let plugins = default_plugins(&project_root);
    app.add_plugins(if capture.is_some() {
        capture::plugins(plugins)
    } else {
        plugins
    })
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorPlugin {
        project_root: project_root.clone(),
    });
    // Play in a game window: this executable, started with --becy-runtime.
    becy_editor::runtime_host::set_runtime_executable(&mut app, std::env::current_exe().ok());
    if let Some(out) = capture {
        capture::add(&mut app, out);
    }

    if let AppExit::Error(code) = app.run() {
        std::process::exit(code.get() as i32);
    }
}
