//! Build pipeline: compile the `player` crate for a profile and target,
//! package it with the assets and project settings, optionally run it.
//!
//! Stages (shown in Build Settings with progress and errors):
//! 1. **Check**: the target's Rust toolchain is installed (`rustup target
//!    list --installed`) and extra tools exist (Web: `wasm-bindgen`).
//! 2. **Compile**: `cargo build -p player --profile <p> [--target <t>]
//!    --message-format=json`. Compiled crates are counted against the last
//!    build of the same configuration for a progress estimate; compiler
//!    errors are collected.
//! 3. **Package**: `<output>/<target>-<profile>/` with the executable, the
//!    assets (minus editor-only files), `project.ron` and the startup scene.
//!    Web builds also run `wasm-bindgen` and write an `index.html`.
//! 4. **Run** (Build & Run, native only): launch the packaged game; its log
//!    appears in the console.
//!
//! The shipped game is the same `RuntimePlugin` + `GamePlugin` the editor
//! uses, minus the editor (and minus Bevy's `trace` feature).

use crate::api::{BuildContext, BuildStage};
use crate::plugins::BuildStep;
use crate::state::{ConsoleLog, LogLevel};
use becy_runtime::project::{BuildProfile, BuildTarget, ProjectSettings};
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Checking,
    Compiling,
    Packaging,
    Running,
    Done,
    Failed,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Checking => "Checking toolchain",
            Stage::Compiling => "Compiling",
            Stage::Packaging => "Packaging",
            Stage::Running => "Running",
            Stage::Done => "Done",
            Stage::Failed => "Failed",
        }
    }
}

/// A build in progress (or the last one).
#[derive(Clone, Debug)]
pub struct BuildJob {
    pub profile: BuildProfile,
    pub target: BuildTarget,
    pub stage: Stage,
    pub started: Instant,
    pub elapsed: Option<Duration>,
    pub crates_compiled: usize,
    /// Crates the same configuration compiled last time (progress estimate).
    pub expected_crates: Option<usize>,
    pub current: String,
    pub errors: Vec<String>,
    pub warnings: usize,
    pub output: Option<PathBuf>,
    pub message: String,
}

impl BuildJob {
    fn new(profile: BuildProfile, target: BuildTarget) -> Self {
        Self {
            profile,
            target,
            stage: Stage::Checking,
            started: Instant::now(),
            elapsed: None,
            crates_compiled: 0,
            expected_crates: None,
            current: String::new(),
            errors: Vec::new(),
            warnings: 0,
            output: None,
            message: String::new(),
        }
    }
    /// 0..1 when an estimate exists.
    pub fn progress(&self) -> Option<f32> {
        match self.stage {
            Stage::Done => Some(1.0),
            Stage::Packaging | Stage::Running => Some(0.97),
            Stage::Compiling => self
                .expected_crates
                .filter(|n| *n > 0)
                .map(|n| (self.crates_compiled as f32 / n as f32).min(0.95)),
            _ => None,
        }
    }
}

#[derive(Resource, Default, Clone)]
pub struct BuildStatus {
    pub busy: Arc<AtomicBool>,
    pub job: Arc<Mutex<Option<BuildJob>>>,
}

impl BuildStatus {
    pub fn job(&self) -> Option<BuildJob> {
        self.job.lock_ok().clone()
    }
    fn update(&self, f: impl FnOnce(&mut BuildJob)) {
        if let Some(j) = self.job.lock_ok().as_mut() {
            f(j);
        }
    }
}

// ================================================================ plain functions

/// `cargo build` arguments for the player.
pub fn cargo_args(profile: BuildProfile, target: BuildTarget) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "build".into(),
        "-p".into(),
        "player".into(),
        "--profile".into(),
        profile.cargo_profile().into(),
    ];
    if let Some(t) = target.triple() {
        a.extend(["--target".into(), t.into()]);
    }
    a.push("--message-format=json".into());
    a
}

/// Where cargo puts the player executable.
pub fn artifact_path(workspace: &Path, profile: BuildProfile, target: BuildTarget) -> PathBuf {
    let mut p = workspace.join("target");
    if let Some(t) = target.triple() {
        p = p.join(t);
    }
    p.join(profile.target_dir())
        .join(target.executable(cfg!(windows)))
}

/// Package folder name: `macos-arm64-shipping` style.
pub fn package_name(target: BuildTarget, profile: BuildProfile) -> String {
    let t = match target {
        BuildTarget::Host => std::env::consts::OS.to_string(),
        BuildTarget::WindowsX64 => "windows-x64".into(),
        BuildTarget::LinuxX64 => "linux-x64".into(),
        BuildTarget::MacOsArm64 => "macos-arm64".into(),
        BuildTarget::MacOsX64 => "macos-x64".into(),
        BuildTarget::Web => "web".into(),
    };
    format!("{t}-{}", format!("{profile:?}").to_lowercase())
}

/// Parse `rustup target list --installed` output.
pub fn parse_installed_targets(out: &str) -> HashSet<String> {
    out.lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// The host's own triple (compiled-in).
pub fn host_triple() -> String {
    format!(
        "{}-{}",
        std::env::consts::ARCH,
        match std::env::consts::OS {
            "macos" => "apple-darwin",
            "linux" => "unknown-linux-gnu",
            "windows" => "pc-windows-msvc",
            o => o,
        }
    )
}

/// What the target needs that's missing (`None` = ready).
pub fn missing_requirements(
    target: BuildTarget,
    installed: &HashSet<String>,
    has_wasm_bindgen: bool,
) -> Option<String> {
    let triple = target.triple()?;
    if triple == host_triple() {
        return None;
    }
    if !installed.contains(triple) {
        return Some(format!(
            "The Rust target isn't installed. Run: rustup target add {triple}"
        ));
    }
    if target == BuildTarget::Web && !has_wasm_bindgen {
        return Some("Web builds need wasm-bindgen. Run: cargo install wasm-bindgen-cli".into());
    }
    let os = |t: &str| t.split('-').nth(2).unwrap_or("").to_string();
    if target != BuildTarget::Web && os(triple) != os(&host_triple()) {
        // Cross-OS builds need a linker for that platform; let cargo try and report.
        return None;
    }
    None
}

fn copy_dir_filtered(
    src: &Path,
    dst: &Path,
    skip: &dyn Fn(&Path) -> bool,
) -> std::io::Result<usize> {
    let mut n = 0;
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        if skip(&path) {
            continue;
        }
        let to = dst.join(entry.file_name());
        if path.is_dir() {
            n += copy_dir_filtered(&path, &to, skip)?;
        } else {
            std::fs::copy(&path, to)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Is this a macOS package (bundles, codesign)?
pub fn is_macos(target: BuildTarget) -> bool {
    matches!(target, BuildTarget::MacOsArm64 | BuildTarget::MacOsX64)
        || (target == BuildTarget::Host && cfg!(target_os = "macos"))
}

/// Where the game's files go inside a package folder: `<Name>.app/Contents`
/// for macOS bundles, the folder itself otherwise. (executable dir, resources dir)
pub fn package_layout(
    dir: &Path,
    settings: &ProjectSettings,
    target: BuildTarget,
) -> (PathBuf, PathBuf) {
    if is_macos(target) && settings.build.macos_app_bundle {
        let contents = dir
            .join(format!("{}.app", app_name(&settings.project.name)))
            .join("Contents");
        (contents.join("MacOS"), contents.join("Resources"))
    } else {
        (dir.to_path_buf(), dir.to_path_buf())
    }
}

/// A file-system-safe application name.
pub fn app_name(name: &str) -> String {
    let n: String = name
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    if n.trim().is_empty() {
        "Game".into()
    } else {
        n.trim().to_string()
    }
}

/// The macOS bundle's Info.plist.
pub fn info_plist(settings: &ProjectSettings, executable: &str) -> String {
    let p = &settings.project;
    let id: String = format!(
        "com.{}.{}",
        if p.company.is_empty() {
            "becy"
        } else {
            &p.company
        },
        p.name
    )
    .to_lowercase()
    .chars()
    .map(|c| {
        if c.is_ascii_alphanumeric() || c == '.' {
            c
        } else {
            '-'
        }
    })
    .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n  <key>CFBundleName</key><string>{name}</string>\n  <key>CFBundleDisplayName</key><string>{name}</string>\n  <key>CFBundleIdentifier</key><string>{id}</string>\n  <key>CFBundleVersion</key><string>{ver}</string>\n  <key>CFBundleShortVersionString</key><string>{ver}</string>\n  <key>CFBundleExecutable</key><string>{executable}</string>\n  <key>CFBundlePackageType</key><string>APPL</string>\n  <key>NSHighResolutionCapable</key><true/>\n  <key>LSMinimumSystemVersion</key><string>11.0</string>\n</dict></plist>\n",
        name = xml_escape(&p.name),
        ver = xml_escape(&p.version),
        id = xml_escape(&id),
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The packaged executable (inside the bundle on macOS).
pub fn packaged_executable(dir: &Path, settings: &ProjectSettings, target: BuildTarget) -> PathBuf {
    package_layout(dir, settings, target)
        .0
        .join(target.executable(cfg!(windows)))
}

/// Sign the package. macOS: `codesign` (ad-hoc with identity "-"),
/// Windows: `signtool`. Returns what was done, or the error.
pub fn sign_package(
    dir: &Path,
    settings: &ProjectSettings,
    target: BuildTarget,
) -> Result<String, String> {
    let identity = if settings.build.sign_identity.trim().is_empty() {
        "-".to_string()
    } else {
        settings.build.sign_identity.trim().to_string()
    };
    if is_macos(target) {
        let what = if settings.build.macos_app_bundle {
            dir.join(format!("{}.app", app_name(&settings.project.name)))
        } else {
            packaged_executable(dir, settings, target)
        };
        let mut cmd = Command::new("codesign");
        cmd.args(["--force", "--deep", "--sign", &identity]);
        if identity != "-" {
            cmd.args(["--options", "runtime", "--timestamp"]); // hardened runtime (needed for notarization)
        }
        let out = cmd
            .arg(&what)
            .output()
            .map_err(|e| format!("codesign: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "codesign failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(format!(
            "Signed {} ({})",
            what.display(),
            if identity == "-" {
                "ad-hoc".to_string()
            } else {
                identity
            }
        ))
    } else if target == BuildTarget::WindowsX64 || (target == BuildTarget::Host && cfg!(windows)) {
        let exe = packaged_executable(dir, settings, target);
        let mut cmd = Command::new("signtool");
        cmd.args([
            "sign",
            "/fd",
            "SHA256",
            "/tr",
            "http://timestamp.digicert.com",
            "/td",
            "SHA256",
        ]);
        if identity == "-" {
            cmd.arg("/a");
        } else {
            cmd.args(["/n", &identity]);
        }
        let out = cmd
            .arg(&exe)
            .output()
            .map_err(|e| format!("signtool: {e} (install the Windows SDK)"))?;
        if !out.status.success() {
            return Err(format!(
                "signtool failed: {}",
                String::from_utf8_lossy(&out.stdout).trim()
            ));
        }
        Ok(format!("Signed {}", exe.display()))
    } else {
        Err("code signing isn't used on this platform".into())
    }
}

/// Notarize a signed macOS bundle with `notarytool` and staple the ticket.
pub fn notarize(dir: &Path, settings: &ProjectSettings) -> Result<String, String> {
    let app = dir.join(format!("{}.app", app_name(&settings.project.name)));
    let zip = dir.with_extension("notarize.zip");
    run_tool(
        Command::new("ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&app)
            .arg(&zip),
        "ditto",
    )?;
    let r = run_tool(
        Command::new("xcrun")
            .args(["notarytool", "submit"])
            .arg(&zip)
            .args([
                "--keychain-profile",
                settings.build.notary_profile.trim(),
                "--wait",
            ]),
        "notarytool",
    );
    let _ = std::fs::remove_file(&zip);
    r?;
    run_tool(
        Command::new("xcrun").args(["stapler", "staple"]).arg(&app),
        "stapler",
    )?;
    Ok(format!("Notarized and stapled {}", app.display()))
}

fn run_tool(cmd: &mut Command, name: &str) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("{name}: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!("{name} failed: {}", text.trim()))
    }
}

/// Zip the package folder next to it (`<package>.zip`) with the platform's
/// own tools (ditto on macOS keeps bundles intact; zip / PowerShell elsewhere).
pub fn archive_package(dir: &Path) -> Result<PathBuf, String> {
    let zip = dir.with_extension("zip");
    let _ = std::fs::remove_file(&zip);
    let parent = dir.parent().ok_or("no parent folder")?;
    let name = dir.file_name().ok_or("bad package folder")?;
    if cfg!(target_os = "macos") {
        run_tool(
            Command::new("ditto")
                .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
                .arg(dir)
                .arg(&zip),
            "ditto",
        )?;
    } else if cfg!(windows) {
        run_tool(
            Command::new("powershell")
                .args(["-NoProfile", "-Command"])
                .arg(format!(
                    "Compress-Archive -Path '{}' -DestinationPath '{}' -Force",
                    dir.display(),
                    zip.display()
                )),
            "Compress-Archive",
        )?;
    } else {
        run_tool(
            Command::new("zip")
                .arg("-r")
                .arg("-q")
                .arg(&zip)
                .arg(name)
                .current_dir(parent),
            "zip",
        )?;
    }
    Ok(zip)
}

/// Assemble a package from a built executable. Returns the package folder.
pub fn package(
    assets_dir: &Path,
    settings: &ProjectSettings,
    exe: &Path,
    out_root: &Path,
    target: BuildTarget,
    profile: BuildProfile,
    log: &ConsoleLog,
) -> Result<PathBuf, String> {
    let dir = out_root.join(package_name(target, profile));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let strip = settings.build.strip_editor_files;
    let skip = move |p: &Path| {
        strip
            && (p.extension().is_some_and(|e| e == "becy")
                || p.file_name().is_some_and(|n| n == ".DS_Store"))
    };
    let (exe_dir, res_dir) = package_layout(&dir, settings, target);
    std::fs::create_dir_all(&exe_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;
    let files = copy_dir_filtered(assets_dir, &res_dir.join("assets"), &skip)
        .map_err(|e| format!("copying assets: {e}"))?;
    // The settings as they are now (even if not saved yet).
    settings.save(&res_dir.join("assets"))?;
    std::fs::write(
        res_dir.join("startup_scene.txt"),
        &settings.project.startup_scene,
    )
    .map_err(|e| e.to_string())?;
    if is_macos(target) && settings.build.macos_app_bundle {
        let contents = exe_dir.parent().unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            info_plist(settings, target.executable(false)),
        )
        .map_err(|e| e.to_string())?;
    }
    if target == BuildTarget::Web {
        let out = Command::new("wasm-bindgen")
            .args(["--target", "web", "--no-typescript", "--out-dir"])
            .arg(&dir)
            .arg(exe)
            .output()
            .map_err(|e| format!("wasm-bindgen: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "wasm-bindgen failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let html = format!(
            "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{}</title><style>body{{margin:0;background:#000}}canvas{{width:100vw;height:100vh;display:block}}</style></head>\n<body><script type=\"module\">import init from './player.js'; init();</script></body></html>\n",
            settings.project.name
        );
        std::fs::write(dir.join("index.html"), html).map_err(|e| e.to_string())?;
    } else {
        let name = exe.file_name().ok_or("bad executable path")?;
        std::fs::copy(exe, exe_dir.join(name)).map_err(|e| format!("{}: {e}", exe.display()))?;
    }
    log.push(
        LogLevel::Info,
        "build",
        format!("Packaged {files} asset files into {}", dir.display()),
    );
    Ok(dir)
}

/// Remembered crate counts per configuration (progress estimates).
fn stats_path(workspace: &Path) -> PathBuf {
    workspace.join("Library").join("build_stats.ron")
}

fn load_stats(workspace: &Path) -> std::collections::HashMap<String, usize> {
    std::fs::read_to_string(stats_path(workspace))
        .ok()
        .and_then(|t| ron::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_stats(workspace: &Path, key: String, n: usize) {
    let mut m = load_stats(workspace);
    m.insert(key, n);
    if let Ok(t) = ron::to_string(&m) {
        let _ = std::fs::create_dir_all(workspace.join("Library"));
        let _ = std::fs::write(stats_path(workspace), t);
    }
}

// ================================================================ jobs

fn stream_stderr(
    log: ConsoleLog,
    status: BuildStatus,
    r: impl std::io::Read + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(r).lines().map_while(Result::ok) {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("Compiling ") {
                let krate = rest.split_whitespace().next().unwrap_or("").to_string();
                status.update(|j| j.current = krate);
            }
            let level = if t.starts_with("error") {
                LogLevel::Error
            } else if t.starts_with("warning") {
                LogLevel::Warn
            } else {
                LogLevel::Debug
            };
            log.push(level, "cargo", line);
        }
    })
}

/// Start a build in the background (`run_after`: launch it when done).
pub fn start_build(
    log: ConsoleLog,
    status: BuildStatus,
    workspace: PathBuf,
    assets_dir: PathBuf,
    settings: ProjectSettings,
    run_after: bool,
) {
    start_build_with_steps(
        log,
        status,
        workspace,
        assets_dir,
        settings,
        run_after,
        Vec::new(),
    );
}

/// Run plugin build steps of one stage; the first error fails the build.
pub fn run_steps(steps: &[BuildStep], stage: BuildStage, ctx: &BuildContext) -> Result<(), String> {
    for s in steps.iter().filter(|s| s.stage == stage) {
        ctx.log.push(
            LogLevel::Info,
            "build",
            format!("Build step: {} ({})", s.name, s.owner),
        );
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (s.run)(ctx))) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(format!("Build step '{}' ({}) failed: {e}", s.name, s.owner)),
            Err(_) => return Err(format!("Build step '{}' ({}) panicked", s.name, s.owner)),
        }
    }
    Ok(())
}

/// [`start_build`] plus plugin build steps.
#[allow(clippy::too_many_arguments)]
pub fn start_build_with_steps(
    log: ConsoleLog,
    status: BuildStatus,
    workspace: PathBuf,
    assets_dir: PathBuf,
    settings: ProjectSettings,
    run_after: bool,
    steps: Vec<BuildStep>,
) {
    if status.busy.swap(true, Ordering::SeqCst) {
        log.error("A build is already running");
        return;
    }
    let (profile, target) = (settings.build.profile, settings.build.target);
    *status.job.lock_ok() = Some(BuildJob::new(profile, target));
    std::thread::spawn(move || {
        let fail = |status: &BuildStatus, msg: String| {
            log.push(LogLevel::Error, "build", msg.clone());
            status.update(|j| {
                j.stage = Stage::Failed;
                j.message = msg;
                j.elapsed = Some(j.started.elapsed());
            });
            status.busy.store(false, Ordering::SeqCst);
        };
        // 1. Toolchain.
        let installed = Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output()
            .map(|o| parse_installed_targets(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default();
        let has_wasm_bindgen = Command::new("wasm-bindgen")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if let Some(missing) = missing_requirements(target, &installed, has_wasm_bindgen) {
            return fail(&status, missing);
        }
        let mut ctx = BuildContext {
            workspace: workspace.clone(),
            assets_dir: assets_dir.clone(),
            package_dir: None,
            profile,
            target,
            settings: settings.clone(),
            log: log.clone(),
        };
        if let Err(e) = run_steps(&steps, BuildStage::BeforeCompile, &ctx) {
            return fail(&status, e);
        }
        // 2. Compile.
        let key = package_name(target, profile);
        let expected = load_stats(&workspace).get(&key).copied();
        status.update(|j| {
            j.stage = Stage::Compiling;
            j.expected_crates = expected;
        });
        let args = cargo_args(profile, target);
        log.push(
            LogLevel::Info,
            "build",
            format!("$ cargo {}", args.join(" ")),
        );
        let child = Command::new("cargo")
            .args(&args)
            .current_dir(&workspace)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return fail(&status, format!("Failed to start cargo: {e}")),
        };
        let err_thread = stream_stderr(log.clone(), status.clone(), child.stderr.take().unwrap());
        let mut exe: Option<PathBuf> = None;
        for line in BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
        {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            match v.get("reason").and_then(|r| r.as_str()) {
                Some("compiler-artifact") => {
                    let name = v
                        .pointer("/target/name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string();
                    if name == "player" {
                        exe = v
                            .get("executable")
                            .and_then(|e| e.as_str())
                            .map(PathBuf::from)
                            .or(exe.take());
                    }
                    status.update(|j| {
                        j.crates_compiled += 1;
                        j.current = name;
                    });
                }
                Some("compiler-message") => {
                    let level = v
                        .pointer("/message/level")
                        .and_then(|l| l.as_str())
                        .unwrap_or("");
                    let rendered = v
                        .pointer("/message/rendered")
                        .and_then(|r| r.as_str())
                        .unwrap_or("")
                        .to_string();
                    match level {
                        "error" => {
                            log.push(LogLevel::Error, "cargo", rendered.clone());
                            status.update(|j| j.errors.push(rendered));
                        }
                        "warning" => status.update(|j| j.warnings += 1),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let _ = err_thread.join();
        if !ok {
            let n = status.job().map(|j| j.errors.len()).unwrap_or(0);
            return fail(&status, format!("Compilation failed ({n} errors)"));
        }
        let compiled = status.job().map(|j| j.crates_compiled).unwrap_or(0);
        save_stats(&workspace, key, compiled);
        // 3. Package.
        status.update(|j| j.stage = Stage::Packaging);
        let exe = exe.unwrap_or_else(|| artifact_path(&workspace, profile, target));
        let out_root = workspace.join(&settings.build.output_dir);
        let dir = match package(
            &assets_dir,
            &settings,
            &exe,
            &out_root,
            target,
            profile,
            &log,
        ) {
            Ok(d) => d,
            Err(e) => return fail(&status, format!("Packaging failed: {e}")),
        };
        ctx.package_dir = Some(dir.clone());
        if let Err(e) = run_steps(&steps, BuildStage::AfterPackage, &ctx) {
            return fail(&status, e);
        }
        // Sign, notarize, archive (after plugins added their files).
        if settings.build.sign {
            status.update(|j| j.message = "Signing…".into());
            match sign_package(&dir, &settings, target) {
                Ok(m) => log.push(LogLevel::Info, "build", m),
                Err(e) => return fail(&status, format!("Signing failed: {e}")),
            }
            if is_macos(target)
                && !settings.build.notary_profile.trim().is_empty()
                && settings.build.macos_app_bundle
            {
                status.update(|j| j.message = "Notarizing (this takes a few minutes)…".into());
                match notarize(&dir, &settings) {
                    Ok(m) => log.push(LogLevel::Info, "build", m),
                    Err(e) => return fail(&status, format!("Notarization failed: {e}")),
                }
            }
        }
        if settings.build.archive {
            match archive_package(&dir) {
                Ok(z) => log.push(LogLevel::Info, "build", format!("Archived {}", z.display())),
                Err(e) => return fail(&status, format!("Archiving failed: {e}")),
            }
        }
        status.update(|j| j.output = Some(dir.clone()));
        log.push(
            LogLevel::Info,
            "build",
            format!("✅ Build complete: {}", dir.display()),
        );
        // 4. Run.
        if run_after && target != BuildTarget::Web {
            status.update(|j| j.stage = Stage::Running);
            let packaged = packaged_executable(&dir, &settings, target);
            match Command::new(&packaged)
                .current_dir(packaged.parent().unwrap_or(&dir))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(mut game) => {
                    let a = stream_game(log.clone(), game.stdout.take().unwrap());
                    let b = stream_game(log.clone(), game.stderr.take().unwrap());
                    let code = game.wait().ok().and_then(|s| s.code());
                    let _ = (a.join(), b.join());
                    log.push(
                        LogLevel::Info,
                        "build",
                        format!(
                            "Game exited ({})",
                            code.map(|c| c.to_string())
                                .unwrap_or_else(|| "signal".into())
                        ),
                    );
                }
                Err(e) => log.push(
                    LogLevel::Error,
                    "build",
                    format!("Could not start the game: {e}"),
                ),
            }
        }
        status.update(|j| {
            j.stage = Stage::Done;
            j.elapsed = Some(j.started.elapsed());
        });
        status.busy.store(false, Ordering::SeqCst);
    });
}

fn stream_game(
    log: ConsoleLog,
    r: impl std::io::Read + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(r).lines().map_while(Result::ok) {
            let level = if line.contains("ERROR") {
                LogLevel::Error
            } else if line.contains("WARN") {
                LogLevel::Warn
            } else {
                LogLevel::Info
            };
            log.push(level, "game", line);
        }
    })
}

/// Launch the standalone player on the current (saved) scene with `cargo run` (quick test, Debug).
pub fn run_player(log: ConsoleLog, status: BuildStatus, root: PathBuf, scene: PathBuf) {
    if status.busy.swap(true, Ordering::SeqCst) {
        log.error("A build is already running");
        return;
    }
    std::thread::spawn(move || {
        let args = ["run", "-p", "player", "--"];
        log.push(
            LogLevel::Info,
            "build",
            format!("$ cargo {} {}", args.join(" "), scene.display()),
        );
        let res = Command::new("cargo")
            .args(args)
            .arg(&scene)
            .current_dir(&root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match res {
            Ok(mut child) => {
                let a = stream_game(log.clone(), child.stdout.take().unwrap());
                let b = stream_game(log.clone(), child.stderr.take().unwrap());
                let ok = child.wait().map(|s| s.success()).unwrap_or(false);
                let _ = (a.join(), b.join());
                if ok {
                    log.info("Player exited")
                } else {
                    log.error("Player exited with an error")
                }
            }
            Err(e) => log.error(format!("Failed to start cargo: {e}")),
        }
        status.busy.store(false, Ordering::SeqCst);
    });
}
