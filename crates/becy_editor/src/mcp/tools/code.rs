//! CODE and BUILD tools: the Rust side, for gameplay *behaviour* that the
//! scene cannot express. Source access is read-only and limited to the
//! project's workspace (no arbitrary paths, no shell). Cargo runs through
//! the editor's own task runner, so results also appear in Problems.

use super::*;
use crate::mcp::{McpState, Outcome, Reply};
use crate::rust::RustProject;
use crate::rust::cargo::{CargoCommand, CargoTasks, Severity, TestStatus};
use std::path::{Path, PathBuf};

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "search_source",
            category: Category::Code,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Search the project's Rust/WGSL/TOML sources (workspace crates only) for text. Use for gameplay-logic tasks; for scene work use the scene tools instead.",
            params: const {
                &[
                    req("query", Ty::Str, "text to find (case-insensitive)"),
                    opt(
                        "glob",
                        Ty::Str,
                        "file extension filter: rs (default), wgsl, toml, ron, any",
                    ),
                    opt("crate", Ty::Str, "limit to one crate folder, e.g. game"),
                    opt("limit", Ty::Int, "max matches (default 40)"),
                ]
            },
            returns: "{ matches: [{ file, line, text }] }",
            example: "{\"query\": \"fn chase\", \"crate\": \"game\"}",
            handler: search_source,
            risk: None,
        },
        ToolDef {
            name: "read_source_file",
            category: Category::Code,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Read a source file of the workspace (a line range). Paths are relative to the project root, e.g. crates/game/src/lib.rs.",
            params: const {
                &[
                    req("path", Ty::Str, "file relative to the project root"),
                    opt("start_line", Ty::Int, "first line (1-based, default 1)"),
                    opt("end_line", Ty::Int, "last line (default start+200)"),
                ]
            },
            returns: "{ path, start_line, end_line, total_lines, text }",
            example: "{\"path\": \"crates/game/src/lib.rs\", \"start_line\": 1, \"end_line\": 80}",
            handler: read_source,
            risk: None,
        },
        ToolDef {
            name: "find_definition",
            category: Category::Code,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Where a Rust type/function/trait is defined in the workspace (struct, enum, fn, trait, type, mod, const).",
            params: const {
                &[req(
                    "name",
                    Ty::Str,
                    "item name, e.g. Health or chase_player",
                )]
            },
            returns: "{ definitions: [{ file, line, text }] }",
            example: "{\"name\": \"Health\"}",
            handler: find_definition,
            risk: None,
        },
        ToolDef {
            name: "open_source_file",
            category: Category::Code,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Open a workspace source file at a line in the user's code editor (as configured in Becy).",
            params: const {
                &[
                    req("path", Ty::Str, "file relative to the project root"),
                    opt("line", Ty::Int, "line (default 1)"),
                ]
            },
            returns: "{ opened }",
            example: "{\"path\": \"crates/game/src/scripts/hologram.rs\", \"line\": 20}",
            handler: open_source,
            risk: None,
        },
        ToolDef {
            name: "cargo_run_task",
            category: Category::Code,
            permission: Permission::Edit,
            effects: Effects::Process,
            purpose: "Run cargo check / clippy / test / fmt on the workspace in the background (fmt rewrites source formatting). Returns immediately; poll get_cargo_status. Diagnostics also appear in Becy's Problems panel.",
            params: const {
                &[
                    req(
                        "task",
                        Ty::Enum(&["check", "clippy", "test", "fmt"]),
                        "cargo task",
                    ),
                    opt(
                        "wait",
                        Ty::Bool,
                        "wait for the result (up to 10 minutes; default false)",
                    ),
                ]
            },
            returns: "{ started } or the result when waiting",
            example: "{\"task\": \"check\", \"wait\": true}",
            handler: cargo_task,
            risk: None,
        },
        ToolDef {
            name: "get_cargo_status",
            category: Category::Code,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "The running cargo task (with elapsed time) and the latest results: errors/warnings with file:line, test outcomes and failures.",
            params: const { &[opt("limit", Ty::Int, "max diagnostics (default 30)")] },
            returns: "{ running, results }",
            example: "{}",
            handler: |w, a, _| Ok(cargo_summary(w, u(a, "limit", 30)).into()),
            risk: None,
        },
        ToolDef {
            name: "get_build_status",
            category: Category::Build,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Build settings (target, profile) and the current or last player build: stage, progress, errors, output folder.",
            params: const { &[] },
            returns: "{ settings, job }",
            example: "{}",
            handler: build_status,
            risk: None,
        },
        ToolDef {
            name: "prepare_build",
            category: Category::Build,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Pre-flight for shipping: validates the project (scene, assets, latest cargo diagnostics), checks the startup scene and unsaved changes, and lists what must be fixed before start_build.",
            params: const { &[] },
            returns: "{ ready, blockers, warnings }",
            example: "{}",
            handler: prepare_build,
            risk: None,
        },
        ToolDef {
            name: "start_build",
            category: Category::Build,
            permission: Permission::Dangerous,
            effects: Effects::Process,
            purpose: "Build and package the player for the configured target/profile into dist/ (Project ▸ Build). Long-running: poll get_build_status. Needs the user's approval.",
            params: const {
                &[opt(
                    "run_after",
                    Ty::Bool,
                    "run the packaged game afterwards",
                )]
            },
            returns: "{ started }",
            example: "{}",
            handler: start_build,
            risk: None,
        },
    ]
}

fn workspace(world: &World) -> PathBuf {
    world
        .get_resource::<RustProject>()
        .map(|p| p.workspace.clone())
        .unwrap_or_else(|| world.resource::<McpState>().project_root.clone())
}

/// Resolve a path inside the workspace (no escaping, no build output).
fn safe_path(world: &World, rel: &str) -> Result<PathBuf, ToolError> {
    let root = workspace(world);
    let rel = rel.trim().trim_start_matches("./");
    let p = Path::new(rel);
    if p.is_absolute() || rel.split(['/', '\\']).any(|c| c == "..") {
        return Err(ToolError::new(
            "PATH_NOT_ALLOWED",
            "Paths must be relative to the project root and stay inside it",
        ));
    }
    let first = rel.split(['/', '\\']).next().unwrap_or("");
    if matches!(first, "target" | "Library" | "dist" | ".git")
        || rel.contains("/.env")
        || rel.ends_with(".env")
    {
        return Err(ToolError::new(
            "PATH_NOT_ALLOWED",
            format!("'{first}' is not readable through MCP"),
        ));
    }
    let abs = root.join(p);
    let canon = abs
        .canonicalize()
        .map_err(|_| ToolError::new("FILE_NOT_FOUND", format!("No file {rel}")))?;
    let root_c = root.canonicalize().unwrap_or(root);
    if !canon.starts_with(&root_c) {
        return Err(ToolError::new(
            "PATH_NOT_ALLOWED",
            "Path resolves outside the project",
        ));
    }
    Ok(canon)
}

fn source_files(root: &Path, ext: &str, krate: Option<&str>) -> Vec<PathBuf> {
    let base = match krate {
        Some(c) => root.join("crates").join(c),
        None => root.join("crates"),
    };
    walkdir::WalkDir::new(&base)
        .into_iter()
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str(),
                Some("target" | ".git" | "node_modules")
            )
        })
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| ext == "any" || p.extension().and_then(|x| x.to_str()) == Some(ext))
        .take(5000)
        .collect()
}

fn search_source(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let q = rs(a, "query")?.to_lowercase();
    let ext = s(a, "glob")
        .unwrap_or("rs")
        .trim_start_matches("*.")
        .to_string();
    let limit = u(a, "limit", 40).clamp(1, 300);
    let root = workspace(world);
    let mut matches = Vec::new();
    let mut files_hit = 0;
    for f in source_files(&root, &ext, s(a, "crate")) {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        let mut hit = false;
        for (i, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&q) {
                hit = true;
                if matches.len() < limit {
                    matches.push(json!({ "file": f.strip_prefix(&root).unwrap_or(&f).display().to_string(), "line": i + 1, "text": line.trim().chars().take(200).collect::<String>() }));
                }
            }
        }
        if hit {
            files_hit += 1;
        }
    }
    Ok(json!({ "matches": matches, "files_with_matches": files_hit, "truncated": matches.len() >= limit }).into())
}

fn read_source(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let path = safe_path(world, rs(a, "path")?)?;
    let meta =
        std::fs::metadata(&path).map_err(|e| ToolError::new("FILE_NOT_FOUND", e.to_string()))?;
    if meta.len() > 2_000_000 {
        return Err(ToolError::new("FILE_TOO_LARGE", "File is over 2 MB"));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|_| ToolError::new("NOT_TEXT", "Not a UTF-8 text file"))?;
    let lines: Vec<&str> = text.lines().collect();
    let start = u(a, "start_line", 1).max(1);
    let end = u(a, "end_line", start + 200).min(lines.len()).max(start);
    let body: String = lines
        .iter()
        .enumerate()
        .skip(start - 1)
        .take(end + 1 - start)
        .map(|(i, l)| format!("{:>5} {l}\n", i + 1))
        .collect();
    let root = workspace(world).canonicalize().unwrap_or_default();
    Ok(json!({ "path": path.strip_prefix(&root).unwrap_or(&path).display().to_string(), "start_line": start, "end_line": end, "total_lines": lines.len(), "text": body }).into())
}

fn find_definition(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let name = rs(a, "name")?.trim();
    if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(ToolError::invalid("name must be a plain identifier"));
    }
    let root = workspace(world);
    let kinds = [
        "struct", "enum", "fn", "trait", "type", "mod", "const", "static", "union",
    ];
    let mut defs = Vec::new();
    for f in source_files(&root, "rs", None) {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            let t = line.trim_start();
            let t = t
                .strip_prefix("pub(crate) ")
                .or_else(|| t.strip_prefix("pub "))
                .unwrap_or(t);
            let t = t.strip_prefix("async ").unwrap_or(t);
            if kinds.iter().any(|k| {
                t.strip_prefix(k)
                    .and_then(|r| r.strip_prefix(' '))
                    .is_some_and(|r| {
                        r.starts_with(name)
                            && !r[name.len()..]
                                .starts_with(|c: char| c.is_alphanumeric() || c == '_')
                    })
            }) {
                defs.push(json!({ "file": f.strip_prefix(&root).unwrap_or(&f).display().to_string(), "line": i + 1, "text": line.trim().chars().take(200).collect::<String>() }));
            }
        }
        if defs.len() >= 30 {
            break;
        }
    }
    if defs.is_empty() {
        return Err(ToolError::new("DEFINITION_NOT_FOUND", format!("No definition of '{name}' in the workspace crates")).hint("Engine (Bevy) types are not in the workspace; use describe_component_type for reflected types."));
    }
    Ok(json!({ "definitions": defs }).into())
}

fn open_source(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let path = safe_path(world, rs(a, "path")?)?;
    crate::rust::open_in_editor(world, &path, u(a, "line", 1), 1);
    Ok(json!({ "ok": true, "opened": path.display().to_string() }).into())
}

pub fn cargo_summary(world: &World, limit: usize) -> Value {
    let Some(tasks) = world.get_resource::<CargoTasks>() else {
        return json!({ "available": false });
    };
    let running = tasks
        .running()
        .map(|(c, d)| json!({ "task": c.label(), "elapsed_seconds": d.as_secs() }));
    let root = workspace(world);
    let results: Vec<Value> = tasks
        .last
        .iter()
        .map(|r| {
            let diags: Vec<Value> = r
                .diagnostics
                .iter()
                .filter(|d| d.severity != Severity::Note)
                .take(limit)
                .map(|d| json!({
                    "severity": format!("{:?}", d.severity).to_lowercase(),
                    "code": d.code,
                    "message": d.message,
                    "file": d.file.as_ref().map(|f| f.strip_prefix(&root).unwrap_or(f).display().to_string()),
                    "line": d.line,
                    "column": d.column,
                }))
                .collect();
            let failed: Vec<Value> = r.tests.iter().filter(|t| t.status == TestStatus::Failed).take(20).map(|t| json!({ "test": t.name, "output": t.output.chars().take(1500).collect::<String>() })).collect();
            json!({
                "task": r.command.label(),
                "success": r.success,
                "seconds": r.duration.as_secs(),
                "errors": r.count(Severity::Error),
                "warnings": r.count(Severity::Warning),
                "diagnostics": diags,
                "test_summary": r.summary,
                "failed_tests": failed,
            })
        })
        .collect();
    json!({ "available": true, "running": running, "results": results })
}

fn cargo_task(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let cmd = match rs(a, "task")? {
        "check" => CargoCommand::Check,
        "clippy" => CargoCommand::Clippy,
        "test" => CargoCommand::Test,
        "fmt" => CargoCommand::Fmt,
        other => return Err(ToolError::invalid(format!("unknown task '{other}'"))),
    };
    if !world
        .get_resource::<RustProject>()
        .is_some_and(|p| p.available)
    {
        return Err(ToolError::new(
            "NO_CARGO_WORKSPACE",
            "This project has no Cargo workspace (or the Rust integration is not loaded)",
        ));
    }
    let before = world.resource::<CargoTasks>().revision;
    crate::rust::cargo::run(world, cmd);
    if !b(a, "wait", false) {
        return Ok(json!({ "ok": true, "started": cmd.label(), "summary": format!("cargo {} started", cmd.label()), "next": "poll get_cargo_status" }).into());
    }
    let started = std::time::Instant::now();
    Ok(Outcome::Pending(Box::new(move |world: &mut World| {
        let tasks = world.resource::<CargoTasks>();
        let done = tasks.revision != before && tasks.running().is_none();
        if done || started.elapsed() > std::time::Duration::from_secs(600) {
            let mut v = cargo_summary(world, 40);
            v["summary"] = json!(format!("cargo {} finished", cmd.label()));
            if !done {
                v["timeout"] = json!(true);
            }
            return Some(Ok(Reply::new(v)));
        }
        None
    })))
}

fn build_status(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    let settings = world.get_resource::<becy_runtime::project::ProjectSettings>().map(|s| json!({ "target": s.build.target.label(), "profile": format!("{:?}", s.build.profile), "startup_scene": s.project.startup_scene, "name": s.project.name }));
    let status = world.resource::<crate::packaging::BuildStatus>().clone();
    let job = status.job().map(|j| {
        json!({
            "stage": j.stage.label(),
            "progress": j.progress(),
            "elapsed_seconds": j.elapsed.unwrap_or_else(|| j.started.elapsed()).as_secs(),
            "crates_compiled": j.crates_compiled,
            "current": j.current,
            "errors": j.errors.iter().take(20).collect::<Vec<_>>(),
            "warnings": j.warnings,
            "output": j.output.map(|p| p.display().to_string()),
            "message": j.message,
        })
    });
    Ok(json!({ "settings": settings, "busy": status.busy.load(std::sync::atomic::Ordering::SeqCst), "job": job }).into())
}

fn prepare_build(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    let scene = super::diagnose::validate(world, None, 30);
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();
    if world.resource::<crate::state::EditorDocument>().dirty {
        warnings.push(
            "The open scene has unsaved changes (builds use the saved files): save_scene first."
                .to_string(),
        );
    }
    if let Some(s) = world.get_resource::<becy_runtime::project::ProjectSettings>() {
        let startup = world
            .resource::<crate::state::EditorDocument>()
            .assets_dir()
            .join(&s.project.startup_scene);
        if !startup.is_file() {
            blockers.push(format!(
                "The startup scene '{}' does not exist (Project Settings ▸ Project).",
                s.project.startup_scene
            ));
        }
    }
    if let Some(errors) = scene["counts"]["errors"].as_u64().filter(|n| *n > 0) {
        blockers.push(format!("{errors} scene error(s): see validation.issues."));
    }
    let code = cargo_summary(world, 10);
    if let Some(results) = code["results"].as_array() {
        if results
            .iter()
            .any(|r| r["errors"].as_u64().unwrap_or(0) > 0)
        {
            blockers.push("The latest cargo run reported compile errors.".into());
        }
    }
    if code["results"].as_array().is_none_or(|r| r.is_empty()) {
        warnings.push(
            "No cargo check result yet: run cargo_run_task {task: check, wait: true}.".into(),
        );
    }
    if world
        .resource::<crate::packaging::BuildStatus>()
        .busy
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        blockers.push("A build is already running.".into());
    }
    Ok(json!({ "ready": blockers.is_empty(), "blockers": blockers, "warnings": warnings, "validation": scene, "code": code }).into())
}

fn start_build(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    if world
        .resource::<crate::packaging::BuildStatus>()
        .busy
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(
            ToolError::new("BUILD_RUNNING", "A build is already running")
                .hint("Poll get_build_status."),
        );
    }
    if world
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .is_none()
    {
        return Err(ToolError::new(
            "UNAVAILABLE",
            "Project settings are not loaded",
        ));
    }
    crate::project_settings::start(world, b(a, "run_after", false));
    Ok(Outcome::Ready(Reply::new(
        json!({ "ok": true, "started": true, "summary": "build started", "next": "poll get_build_status" }),
    )))
}
