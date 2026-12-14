//! Cargo integration: check / clippy / test / fmt / build tasks run in the
//! background with `--message-format=json`, so compiler diagnostics arrive
//! as structured data (file, line, level, rendered text) for the Problems
//! panel instead of scraped text. Saving a `.rs` file in the project
//! triggers `cargo check` automatically.

use super::RustProject;
use crate::state::*;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CargoCommand {
    Check,
    Clippy,
    Test,
    Fmt,
    /// `cargo build --workspace`.
    Build,
    /// `cargo run -p <player>` on the project's startup scene.
    Run,
    /// Build this project's editor (to reload new game code).
    BuildEditor,
}

impl CargoCommand {
    pub fn label(self) -> &'static str {
        match self {
            CargoCommand::Check => "check",
            CargoCommand::Clippy => "clippy",
            CargoCommand::Test => "test",
            CargoCommand::Fmt => "fmt",
            CargoCommand::Build => "build",
            CargoCommand::Run => "run",
            CargoCommand::BuildEditor => "build editor",
        }
    }
    pub fn args(self, project: &RustProject) -> Vec<String> {
        let json = "--message-format=json".to_string();
        match self {
            CargoCommand::Check => vec![
                "check".into(),
                "--workspace".into(),
                "--all-targets".into(),
                json,
            ],
            CargoCommand::Clippy => vec!["clippy".into(), "--workspace".into(), json],
            CargoCommand::Test => vec![
                "test".into(),
                "--workspace".into(),
                "--exclude".into(),
                project.editor_package.clone(),
                json,
            ],
            CargoCommand::Fmt => vec!["fmt".into(), "--all".into()],
            CargoCommand::Build => vec!["build".into(), "--workspace".into(), json],
            CargoCommand::Run => {
                let assets = project.workspace.join("assets");
                let startup = becy_runtime::project::ProjectSettings::load(&assets)
                    .map(|s| s.project.startup_scene)
                    .unwrap_or_else(|_| "scenes/main.scn.ron".into());
                vec![
                    "run".into(),
                    "-p".into(),
                    project.player_package.clone(),
                    json,
                    "--".into(),
                    assets.join(startup).display().to_string(),
                ]
            }
            CargoCommand::BuildEditor => vec![
                "build".into(),
                "-p".into(),
                project.editor_package.clone(),
                json,
            ],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub code: Option<String>,
    /// Absolute path of the primary span.
    pub file: Option<PathBuf>,
    pub line: usize,
    pub column: usize,
    pub rendered: String,
}

#[derive(Clone, Debug)]
pub struct TaskResult {
    pub command: CargoCommand,
    pub success: bool,
    pub diagnostics: Vec<Diagnostic>,
    pub duration: Duration,
    /// Test summary lines (`test result: ok. 5 passed …`).
    pub summary: Vec<String>,
    /// Individual tests (`cargo test`), with failure output.
    pub tests: Vec<TestOutcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestStatus {
    Passed,
    Failed,
    Ignored,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestOutcome {
    /// Path inside the test binary, e.g. `physics_tests::bodies_fall`.
    pub name: String,
    pub status: TestStatus,
    /// The test's captured output (failures), and the panic location.
    pub output: String,
    pub location: Option<(PathBuf, usize)>,
}

/// Turn libtest's text output into per-test outcomes: `test x ... ok`
/// lines, plus the `---- x stdout ----` blocks of failed tests (whose
/// `panicked at file:line:col` gives a location, relative to `workspace`).
pub fn parse_test_output(lines: &[String], workspace: &std::path::Path) -> Vec<TestOutcome> {
    let mut out: Vec<TestOutcome> = Vec::new();
    for l in lines {
        let Some(rest) = l.strip_prefix("test ") else {
            continue;
        };
        let Some((name, status)) = rest.rsplit_once(" ... ") else {
            continue;
        };
        let status = match status.trim() {
            "ok" => TestStatus::Passed,
            "FAILED" => TestStatus::Failed,
            s if s.starts_with("ignored") => TestStatus::Ignored,
            _ => continue,
        };
        out.push(TestOutcome {
            name: name.trim().to_string(),
            status,
            output: String::new(),
            location: None,
        });
    }
    // Failure blocks: "---- name stdout ----" … until the next block or "failures:".
    let mut current: Option<usize> = None;
    for l in lines {
        if let Some(name) = l
            .strip_prefix("---- ")
            .and_then(|r| r.strip_suffix(" stdout ----"))
        {
            current = out.iter().position(|t| t.name == name);
            continue;
        }
        if l == "failures:" || l.starts_with("test result:") {
            current = None;
            continue;
        }
        let Some(i) = current else { continue };
        if let Some(at) = l.split(" panicked at ").nth(1) {
            let mut parts = at.trim_end_matches(':').rsplitn(3, ':');
            let (_col, line, file) = (parts.next(), parts.next(), parts.next());
            if let (Some(file), Some(line)) = (file, line.and_then(|n| n.parse::<usize>().ok())) {
                let p = std::path::PathBuf::from(file);
                out[i].location = Some((
                    if p.is_absolute() {
                        p
                    } else {
                        workspace.join(p)
                    },
                    line,
                ));
            }
        }
        if !out[i].output.is_empty() {
            out[i].output.push('\n');
        }
        out[i].output.push_str(l);
    }
    out
}

impl TaskResult {
    pub fn count(&self, s: Severity) -> usize {
        self.diagnostics.iter().filter(|d| d.severity == s).count()
    }
}

#[derive(Default)]
struct Inner {
    running: Option<(CargoCommand, Instant)>,
    queued: Option<CargoCommand>,
    finished: Vec<TaskResult>,
}

/// Shared task state (the worker thread writes, the UI reads).
#[derive(Resource, Clone, Default)]
pub struct CargoTasks {
    inner: Arc<Mutex<Inner>>,
    /// Latest result per command (main-thread copy).
    pub last: Vec<TaskResult>,
    /// Bumped whenever a task finishes.
    pub revision: u64,
    pub check_on_save: bool,
}

impl CargoTasks {
    pub fn running(&self) -> Option<(CargoCommand, Duration)> {
        self.inner.lock_ok().running.map(|(c, t)| (c, t.elapsed()))
    }
    pub fn last_of(&self, c: CargoCommand) -> Option<&TaskResult> {
        self.last.iter().find(|r| r.command == c)
    }
    /// The diagnostics to show: from the most recent compile-type task.
    pub fn problems(&self) -> Option<&TaskResult> {
        self.last
            .iter()
            .filter(|r| r.command != CargoCommand::Fmt)
            .last()
    }
}

/// Parse one line of `cargo --message-format=json` output.
pub fn parse_message(line: &str, workspace: &std::path::Path) -> Option<Diagnostic> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v.get("reason")?.as_str()? != "compiler-message" {
        return None;
    }
    let m = v.get("message")?;
    let severity = match m.get("level")?.as_str()? {
        "error" | "error: internal compiler error" => Severity::Error,
        "warning" => Severity::Warning,
        _ => Severity::Note,
    };
    let message = m.get("message")?.as_str()?.to_string();
    // The summary line "aborting due to N previous errors" adds nothing.
    if message.starts_with("aborting due to")
        || message.contains("warnings emitted")
        || message.contains("warning emitted")
    {
        return None;
    }
    let spans = m
        .get("spans")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let primary = spans
        .iter()
        .find(|s| s.get("is_primary").and_then(|p| p.as_bool()) == Some(true))
        .or(spans.first());
    let (file, line, column) = match primary {
        Some(s) => (
            s.get("file_name")
                .and_then(|f| f.as_str())
                .map(|f| workspace.join(f)),
            s.get("line_start").and_then(|l| l.as_u64()).unwrap_or(1) as usize,
            s.get("column_start").and_then(|c| c.as_u64()).unwrap_or(1) as usize,
        ),
        None => (None, 0, 0),
    };
    Some(Diagnostic {
        severity,
        message,
        code: m
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(|c| c.as_str())
            .map(str::to_string),
        file,
        line,
        column,
        rendered: m
            .get("rendered")
            .and_then(|r| r.as_str())
            .unwrap_or_default()
            .to_string(),
    })
}

/// Start a task (or queue it behind the running one; one queued at most).
pub fn run(world: &mut World, command: CargoCommand) {
    let Some(project) = world
        .get_resource::<RustProject>()
        .cloned()
        .filter(|p| p.available)
    else {
        world
            .resource::<ConsoleLog>()
            .error("No Cargo workspace found in the project folder");
        return;
    };
    let tasks = world.resource::<CargoTasks>().clone();
    let log = world.resource::<ConsoleLog>().clone();
    {
        let mut inner = tasks.inner.lock_ok();
        if inner.running.is_some() {
            inner.queued = Some(command);
            return;
        }
        inner.running = Some((command, Instant::now()));
    }
    spawn_worker(tasks.inner.clone(), log, project, command);
}

fn spawn_worker(
    inner: Arc<Mutex<Inner>>,
    log: ConsoleLog,
    project: RustProject,
    command: CargoCommand,
) {
    std::thread::spawn(move || {
        let started = Instant::now();
        log.push(
            LogLevel::Info,
            "cargo",
            format!("$ cargo {}", command.args(&project).join(" ")),
        );
        let child = Command::new("cargo")
            .args(command.args(&project))
            .current_dir(&project.workspace)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let (mut diagnostics, mut summary, mut success) = (Vec::new(), Vec::new(), false);
        let mut text_lines: Vec<String> = Vec::new();
        match child {
            Ok(mut child) => {
                let stderr = child.stderr.take().unwrap();
                let log2 = log.clone();
                let err_thread = std::thread::spawn(move || {
                    for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                        if l.trim().is_empty() {
                            continue;
                        }
                        // Cargo's progress ("Compiling …") and fmt output; the game's own log when running.
                        let t = l.trim_start();
                        let cargo_line = [
                            "Compiling",
                            "Finished",
                            "Running",
                            "Blocking",
                            "Checking",
                            "Building",
                            "Updating",
                            "Downloaded",
                            "warning:",
                            "error:",
                        ]
                        .iter()
                        .any(|p| t.starts_with(p));
                        if command == CargoCommand::Run && !cargo_line {
                            let level = if l.contains("ERROR") {
                                LogLevel::Error
                            } else if l.contains("WARN") {
                                LogLevel::Warn
                            } else {
                                LogLevel::Info
                            };
                            log2.push(level, "game", l);
                        } else {
                            log2.push(LogLevel::Debug, "cargo", l);
                        }
                    }
                });
                for l in BufReader::new(child.stdout.take().unwrap())
                    .lines()
                    .map_while(Result::ok)
                {
                    if let Some(d) = parse_message(&l, &project.workspace) {
                        let level = match d.severity {
                            Severity::Error => LogLevel::Error,
                            Severity::Warning => LogLevel::Warn,
                            Severity::Note => LogLevel::Info,
                        };
                        let loc = d
                            .file
                            .as_ref()
                            .map(|f| {
                                format!(
                                    " ({}:{})",
                                    f.strip_prefix(&project.workspace).unwrap_or(f).display(),
                                    d.line
                                )
                            })
                            .unwrap_or_default();
                        log.push(level, "cargo", format!("{}{loc}", d.message));
                        if !diagnostics.contains(&d) {
                            diagnostics.push(d);
                        }
                    } else if !l.starts_with('{') && !l.trim().is_empty() {
                        if command == CargoCommand::Test {
                            text_lines.push(l.clone());
                        }
                        // libtest output from `cargo test`.
                        if l.starts_with("test result:")
                            || l.contains("FAILED")
                            || l.starts_with("failures:")
                        {
                            summary.push(l.clone());
                        }
                        let target = if command == CargoCommand::Run {
                            "game"
                        } else {
                            "test"
                        };
                        log.push(
                            if l.contains("FAILED") {
                                LogLevel::Error
                            } else {
                                LogLevel::Info
                            },
                            target,
                            l,
                        );
                    }
                }
                success = child.wait().map(|s| s.success()).unwrap_or(false);
                let _ = err_thread.join();
            }
            Err(e) => log.push(
                LogLevel::Error,
                "cargo",
                format!("could not start cargo: {e}"),
            ),
        }
        diagnostics
            .sort_by(|a, b| (a.severity, &a.file, a.line).cmp(&(b.severity, &b.file, b.line)));
        let tests = parse_test_output(&text_lines, &project.workspace);
        let result = TaskResult {
            command,
            success,
            diagnostics,
            duration: started.elapsed(),
            summary,
            tests,
        };
        let msg = format!(
            "cargo {} {} in {:.1}s ({} errors, {} warnings)",
            command.label(),
            if success { "succeeded" } else { "failed" },
            result.duration.as_secs_f32(),
            result.count(Severity::Error),
            result.count(Severity::Warning)
        );
        log.push(
            if success {
                LogLevel::Info
            } else {
                LogLevel::Error
            },
            "cargo",
            msg,
        );
        let next = {
            let mut g = inner.lock_ok();
            g.finished.push(result);
            g.running = None;
            g.queued.take()
        };
        if let Some(next) = next {
            inner.lock_ok().running = Some((next, Instant::now()));
            spawn_worker(inner, log, project, next);
        }
    });
}

/// Move finished results into the main-thread copy; react to editor builds.
pub fn poll_tasks(world: &mut World) {
    let finished: Vec<TaskResult> = {
        let tasks = world.resource::<CargoTasks>();
        std::mem::take(&mut tasks.inner.lock_ok().finished)
    };
    for r in finished {
        let (command, success) = (r.command, r.success);
        let errors = r.count(Severity::Error);
        let passed_before = world
            .resource::<CargoTasks>()
            .last_of(command)
            .is_some_and(|x| x.success);
        let mut tasks = world.resource_mut::<CargoTasks>();
        tasks.last.retain(|x| x.command != r.command);
        tasks.last.push(r);
        tasks.revision += 1;
        // Code positions may have moved.
        world.remove_resource::<super::SourceIndex>();
        world.init_resource::<super::SourceIndex>();
        if !success {
            let what = if errors > 0 {
                format!(
                    "cargo {} found {errors} error{}",
                    command.label(),
                    if errors == 1 { "" } else { "s" }
                )
            } else {
                format!("cargo {} failed", command.label())
            };
            crate::ui::toasts::push(
                world,
                crate::design::Tone::Error,
                crate::icons::X_CIRCLE,
                what,
                Some(crate::ui::toasts::ToastAction::Problems),
            );
        } else if !(command == CargoCommand::Check && passed_before) {
            // Check-on-save that keeps passing isn't news.
            crate::ui::toasts::push(
                world,
                crate::design::Tone::Success,
                crate::icons::CHECK_CIRCLE,
                format!("cargo {} finished", command.label()),
                None,
            );
        }
        if command == CargoCommand::BuildEditor && success {
            crate::session::on_editor_built(world);
        }
    }
}

// ---------------------------------------------------------------- check on save

pub struct SourceWatcher {
    _w: notify::RecommendedWatcher,
}

#[derive(Resource)]
pub struct SourceEvents {
    rx: crossbeam_channel::Receiver<notify::Result<notify::Event>>,
    dirty_since: Option<Instant>,
    /// Game code changed since the editor was built (offer a reload).
    pub code_changed: bool,
}

pub fn setup(world: &mut World) {
    world.insert_resource(CargoTasks {
        check_on_save: true,
        ..default()
    });
    let Some(project) = world
        .get_resource::<RustProject>()
        .cloned()
        .filter(|p| p.available)
    else {
        return;
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    use notify::Watcher;
    let watched = (|| -> notify::Result<notify::RecommendedWatcher> {
        let mut w = notify::recommended_watcher(move |r| {
            let _ = tx.send(r);
        })?;
        for dir in project.source_dirs() {
            w.watch(&dir, notify::RecursiveMode::Recursive)?;
        }
        Ok(w)
    })();
    match watched {
        Ok(w) => {
            world.insert_non_send(SourceWatcher { _w: w });
            world.insert_resource(SourceEvents {
                rx,
                dirty_since: None,
                code_changed: false,
            });
        }
        Err(e) => world.resource::<ConsoleLog>().push(
            LogLevel::Warn,
            "cargo",
            format!("Source watcher unavailable: {e}"),
        ),
    }
}

/// Debounced `cargo check` when Rust sources change.
pub fn watch_sources(world: &mut World) {
    let Some(mut ev) = world.get_resource_mut::<SourceEvents>() else {
        return;
    };
    let mut changed = false;
    for e in ev.rx.try_iter().flatten() {
        if e.paths
            .iter()
            .any(|p| p.extension().is_some_and(|x| x == "rs"))
            && !matches!(e.kind, notify::EventKind::Access(_))
        {
            changed = true;
        }
    }
    if changed {
        ev.dirty_since = Some(Instant::now());
        ev.code_changed = true;
    }
    let due = ev
        .dirty_since
        .is_some_and(|t| t.elapsed() > Duration::from_millis(600));
    if due {
        ev.dirty_since = None;
        if world.resource::<CargoTasks>().check_on_save {
            run(world, CargoCommand::Check);
        }
    }
}
