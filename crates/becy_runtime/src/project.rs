//! Project settings: one file, `assets/project.ron`, read by the editor and
//! shipped with the game. Categories: Project, Rendering, Input, Audio,
//! Physics, Gameplay, Build, Plugins.
//!
//! At runtime the settings are applied when they change: master volume,
//! fixed timestep, MSAA on game cameras, and the input map. The player also
//! uses them for its window (title, size, mode, vsync) and startup scene.

use crate::input::InputMap;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const PROJECT_FILE: &str = "project.ron";

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct ProjectInfo {
    pub name: String,
    pub version: String,
    pub company: String,
    /// Scene the game starts with (relative to `assets/`).
    pub startup_scene: String,
    /// Crate holding gameplay code: New Rust Script writes to its `src/scripts`.
    pub game_crate: String,
    /// Package that builds this project's editor (reload builds it).
    pub editor_package: String,
    /// Package of the standalone game (builds, `cargo run`).
    pub player_package: String,
}

impl Default for ProjectInfo {
    fn default() -> Self {
        Self {
            name: "Becy Game".into(),
            version: "1.0.0".into(),
            company: String::new(),
            startup_scene: "scenes/main.scn.ron".into(),
            game_crate: "crates/game".into(),
            editor_package: "becy".into(),
            player_package: "player".into(),
        }
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Clone)]
pub enum WindowModeSetting {
    #[default]
    Windowed,
    BorderlessFullscreen,
    Fullscreen,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Clone)]
pub enum MsaaSetting {
    Off,
    X2,
    #[default]
    X4,
    X8,
}

impl MsaaSetting {
    pub fn to_bevy(self) -> Msaa {
        match self {
            MsaaSetting::Off => Msaa::Off,
            MsaaSetting::X2 => Msaa::Sample2,
            MsaaSetting::X4 => Msaa::Sample4,
            MsaaSetting::X8 => Msaa::Sample8,
        }
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct RenderingSettings {
    /// Window size (logical pixels) when windowed.
    pub resolution: UVec2,
    pub window_mode: WindowModeSetting,
    pub vsync: bool,
    pub resizable: bool,
    /// Anti-aliasing of game cameras.
    pub msaa: MsaaSetting,
}

impl Default for RenderingSettings {
    fn default() -> Self {
        Self {
            resolution: UVec2::new(1280, 720),
            window_mode: WindowModeSetting::Windowed,
            vsync: true,
            resizable: true,
            msaa: MsaaSetting::X4,
        }
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct AudioProjectSettings {
    /// Volume of everything (on top of the scene's mixer).
    pub master_volume: f32,
    /// Use one mixer for the whole project (below) instead of each scene's.
    pub project_mixer: bool,
    /// The project-wide mixer (edited in the Audio Mixer panel when on).
    #[reflect(@crate::inspect::Hidden)]
    pub mixer: Option<crate::audio::AudioMixer>,
}

impl Default for AudioProjectSettings {
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            project_mixer: false,
            mixer: None,
        }
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct PhysicsProjectSettings {
    /// Physics/fixed-update steps per second.
    pub fixed_timestep_hz: f64,
    /// Names of the collision layers (index = layer number, up to 32).
    pub layer_names: Vec<String>,
    /// Which layers collide: bit `j` of row `i` = layer `i` collides with
    /// layer `j` (kept symmetric). Missing rows collide with everything.
    #[reflect(@crate::inspect::Hidden)]
    pub layer_matrix: Vec<u32>,
    /// 2D mode: every body moves in the XY plane and turns only around Z
    /// (use the Rectangle / Circle / Capsule collider shapes). Characters
    /// move left / right and jump.
    #[reflect(default)]
    pub mode_2d: bool,
}

impl Default for PhysicsProjectSettings {
    fn default() -> Self {
        Self {
            fixed_timestep_hz: 64.0,
            layer_names: [
                "Default",
                "Player",
                "Enemy",
                "Projectile",
                "Pickup",
                "Environment",
            ]
            .map(String::from)
            .to_vec(),
            layer_matrix: Vec::new(),
            mode_2d: false,
        }
    }
}

impl PhysicsProjectSettings {
    /// Do layers `a` and `b` collide (per the matrix)?
    pub fn collides(&self, a: usize, b: usize) -> bool {
        let row = |i: usize| self.layer_matrix.get(i).copied().unwrap_or(u32::MAX);
        row(a) & (1 << b) != 0 && row(b) & (1 << a) != 0
    }
    /// Set a matrix cell (both directions).
    pub fn set_collides(&mut self, a: usize, b: usize, on: bool) {
        let n = a.max(b) + 1;
        if self.layer_matrix.len() < n {
            self.layer_matrix.resize(n, u32::MAX);
        }
        for (i, j) in [(a, b), (b, a)] {
            if on {
                self.layer_matrix[i] |= 1 << j;
            } else {
                self.layer_matrix[i] &= !(1 << j);
            }
        }
    }
    /// Collision filter for a collider on `memberships`, limited by the
    /// matrix: the layers that every one of its layers may collide with.
    pub fn filter_for(&self, memberships: u32) -> u32 {
        (0..32)
            .filter(|i| memberships & (1 << i) != 0)
            .fold(u32::MAX, |f, i| {
                f & self.layer_matrix.get(i).copied().unwrap_or(u32::MAX)
            })
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum SettingValue {
    Float(f32),
    Int(i64),
    Bool(bool),
    Text(String),
}

impl Default for SettingValue {
    fn default() -> Self {
        SettingValue::Float(0.0)
    }
}

/// A named game tuning value (player speed, starting lives…).
#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub struct GameValue {
    pub name: String,
    pub value: SettingValue,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct GameplaySettings {
    pub values: Vec<GameValue>,
}

impl GameplaySettings {
    pub fn get(&self, name: &str) -> Option<&SettingValue> {
        self.values
            .iter()
            .find(|v| v.name == name)
            .map(|v| &v.value)
    }
    pub fn float(&self, name: &str) -> Option<f32> {
        match self.get(name)? {
            SettingValue::Float(f) => Some(*f),
            SettingValue::Int(i) => Some(*i as f32),
            _ => None,
        }
    }
    pub fn int(&self, name: &str) -> Option<i64> {
        match self.get(name)? {
            SettingValue::Int(i) => Some(*i),
            _ => None,
        }
    }
    pub fn bool(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            SettingValue::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn text(&self, name: &str) -> Option<&str> {
        match self.get(name)? {
            SettingValue::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// Build configuration.
#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
#[reflect(Default, Clone)]
pub enum BuildProfile {
    /// Unoptimized with full debug info (fastest to compile).
    Debug,
    /// Optimized with line tables (iterate on real performance).
    #[default]
    Development,
    /// Optimized.
    Release,
    /// Fully optimized (LTO, one codegen unit), symbols stripped.
    Shipping,
}

impl BuildProfile {
    pub const ALL: [BuildProfile; 4] = [
        BuildProfile::Debug,
        BuildProfile::Development,
        BuildProfile::Release,
        BuildProfile::Shipping,
    ];
    /// Cargo profile name.
    pub fn cargo_profile(self) -> &'static str {
        match self {
            BuildProfile::Debug => "dev",
            BuildProfile::Development => "development",
            BuildProfile::Release => "release",
            BuildProfile::Shipping => "shipping",
        }
    }
    /// Folder under `target/[triple/]` cargo writes to.
    pub fn target_dir(self) -> &'static str {
        match self {
            BuildProfile::Debug => "debug",
            other => other.cargo_profile(),
        }
    }
}

/// Where the game runs.
#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
#[reflect(Default, Clone)]
pub enum BuildTarget {
    /// The machine the editor runs on.
    #[default]
    Host,
    WindowsX64,
    LinuxX64,
    MacOsArm64,
    MacOsX64,
    /// WebAssembly for browsers (needs `wasm-bindgen`).
    Web,
}

impl BuildTarget {
    pub const ALL: [BuildTarget; 6] = [
        BuildTarget::Host,
        BuildTarget::WindowsX64,
        BuildTarget::LinuxX64,
        BuildTarget::MacOsArm64,
        BuildTarget::MacOsX64,
        BuildTarget::Web,
    ];
    /// Rust target triple (`None` = host).
    pub fn triple(self) -> Option<&'static str> {
        match self {
            BuildTarget::Host => None,
            BuildTarget::WindowsX64 => Some("x86_64-pc-windows-msvc"),
            BuildTarget::LinuxX64 => Some("x86_64-unknown-linux-gnu"),
            BuildTarget::MacOsArm64 => Some("aarch64-apple-darwin"),
            BuildTarget::MacOsX64 => Some("x86_64-apple-darwin"),
            BuildTarget::Web => Some("wasm32-unknown-unknown"),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            BuildTarget::Host => "This machine",
            BuildTarget::WindowsX64 => "Windows (x64)",
            BuildTarget::LinuxX64 => "Linux (x64)",
            BuildTarget::MacOsArm64 => "macOS (Apple silicon)",
            BuildTarget::MacOsX64 => "macOS (Intel)",
            BuildTarget::Web => "Web (WebAssembly)",
        }
    }
    /// Executable file name of the player for this target.
    pub fn executable(self, host_windows: bool) -> &'static str {
        match self {
            BuildTarget::WindowsX64 => "player.exe",
            BuildTarget::Web => "player.wasm",
            BuildTarget::Host if host_windows => "player.exe",
            _ => "player",
        }
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct BuildSettings {
    pub profile: BuildProfile,
    pub target: BuildTarget,
    /// Output folder (relative to the project).
    pub output_dir: String,
    /// Leave editor-only files (`.becy` sidecars, thumbnails) out of packages.
    pub strip_editor_files: bool,
    /// macOS: package as `<Name>.app` (Contents/MacOS + Resources).
    pub macos_app_bundle: bool,
    /// Code-sign the package (macOS `codesign`, Windows `signtool`).
    pub sign: bool,
    /// Signing identity: macOS "Developer ID Application: …" or "-" for
    /// ad-hoc; Windows the certificate subject name (empty = auto).
    pub sign_identity: String,
    /// macOS notarization: a `notarytool` keychain profile (set up once with
    /// `xcrun notarytool store-credentials`). Empty = don't notarize.
    pub notary_profile: String,
    /// Also produce a `.zip` of the package (for distribution).
    pub archive: bool,
}

impl Default for BuildSettings {
    fn default() -> Self {
        Self {
            profile: BuildProfile::Development,
            target: BuildTarget::Host,
            output_dir: "dist".into(),
            strip_editor_files: true,
            macos_app_bundle: true,
            sign: false,
            sign_identity: "-".into(),
            notary_profile: String::new(),
            archive: false,
        }
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct PluginSettings {
    /// Load the project's editor extensions (custom inspectors, create
    /// entries, tools from the `game_editor` crate). Takes effect on restart.
    pub editor_extensions: bool,
    /// Ids of editor plugins that are switched off (Plugins window).
    pub disabled: Vec<String>,
    /// Minimum log level in shipped games ("error", "warn", "info", "debug").
    pub game_log_level: String,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            editor_extensions: true,
            disabled: Vec::new(),
            game_log_level: "info".into(),
        }
    }
}

/// All project settings (`assets/project.ron`).
#[derive(Resource, Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Resource, Default, Clone)]
#[serde(default)]
pub struct ProjectSettings {
    pub project: ProjectInfo,
    pub rendering: RenderingSettings,
    pub input: InputMap,
    pub audio: AudioProjectSettings,
    pub physics: PhysicsProjectSettings,
    pub gameplay: GameplaySettings,
    pub build: BuildSettings,
    pub plugins: PluginSettings,
}

impl ProjectSettings {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }
    /// Load `assets/project.ron` (defaults when missing; an error when invalid).
    pub fn load(assets_dir: &Path) -> Result<Self, String> {
        let path = assets_dir.join(PROJECT_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::from_ron(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
    pub fn save(&self, assets_dir: &Path) -> Result<(), String> {
        let path = assets_dir.join(PROJECT_FILE);
        std::fs::create_dir_all(assets_dir).map_err(|e| e.to_string())?;
        crate::fsio::write_durable(&path, self.to_ron()?)
            .map_err(|e| format!("{}: {e}", path.display()))
    }
    /// The game window described by the Rendering settings.
    pub fn window(&self) -> Window {
        use bevy::window::{MonitorSelection, PresentMode, VideoModeSelection, WindowMode};
        let r = &self.rendering;
        Window {
            title: self.project.name.clone(),
            resolution: (r.resolution.x.max(64), r.resolution.y.max(64)).into(),
            resizable: r.resizable,
            present_mode: if r.vsync {
                PresentMode::AutoVsync
            } else {
                PresentMode::AutoNoVsync
            },
            mode: match r.window_mode {
                WindowModeSetting::Windowed => WindowMode::Windowed,
                WindowModeSetting::BorderlessFullscreen => {
                    WindowMode::BorderlessFullscreen(MonitorSelection::Current)
                }
                WindowModeSetting::Fullscreen => {
                    WindowMode::Fullscreen(MonitorSelection::Current, VideoModeSelection::Current)
                }
            },
            ..default()
        }
    }
}

/// Apply settings that can change while running.
fn apply_settings(
    settings: Res<ProjectSettings>,
    mut input: ResMut<InputMap>,
    mut volume: Option<ResMut<GlobalVolume>>,
    mut fixed: ResMut<Time<Fixed>>,
    mut cameras: Query<(Entity, Option<&Msaa>), With<crate::GameCamera>>,
    mut commands: Commands,
    new_cams: Query<(), Added<crate::GameCamera>>,
) {
    if settings.is_changed() {
        if *input != settings.input {
            *input = settings.input.clone();
        }
        if let Some(v) = volume.as_mut() {
            v.volume = bevy::audio::Volume::Linear(settings.audio.master_volume.max(0.0));
        }
        let hz = settings.physics.fixed_timestep_hz.clamp(1.0, 1000.0);
        if (fixed.timestep().as_secs_f64() - 1.0 / hz).abs() > 1e-9 {
            fixed.set_timestep_hz(hz);
        }
    }
    if settings.is_changed() || !new_cams.is_empty() {
        let msaa = settings.rendering.msaa.to_bevy();
        for (e, current) in &mut cameras {
            if current != Some(&msaa) {
                commands.entity(e).insert(msaa);
            }
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<ProjectInfo>()
        .register_type::<WindowModeSetting>()
        .register_type::<MsaaSetting>()
        .register_type::<RenderingSettings>()
        .register_type::<AudioProjectSettings>()
        .register_type::<PhysicsProjectSettings>()
        .register_type::<SettingValue>()
        .register_type::<GameValue>()
        .register_type::<GameplaySettings>()
        .register_type::<BuildProfile>()
        .register_type::<BuildTarget>()
        .register_type::<BuildSettings>()
        .register_type::<PluginSettings>()
        .register_type::<ProjectSettings>();
    if !app.world().contains_resource::<ProjectSettings>() {
        app.init_resource::<ProjectSettings>();
    }
    app.add_systems(
        PreUpdate,
        apply_settings.before(crate::input::update_actions),
    );
}
