//! "New Rust Script": templates for the common kinds of gameplay code.
//!
//! Scripts live in `<game crate>/src/scripts/`, one module per script, each
//! exposing `pub(super) fn plugin(app: &mut App)` (Bevy's module-plugin
//! pattern). The editor regenerates `scripts/mod.rs` to include every script,
//! and the game crate adds `scripts::plugin` once — so new scripts are wired
//! in without editing any other file.

use super::RustProject;
use crate::state::*;
use bevy::prelude::*;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptKind {
    Component,
    System,
    Plugin,
    Resource,
    Message,
    State,
    GameplayController,
    AiController,
    ShaderMaterial,
}

impl ScriptKind {
    pub const ALL: [ScriptKind; 9] = [
        ScriptKind::Component,
        ScriptKind::System,
        ScriptKind::Plugin,
        ScriptKind::Resource,
        ScriptKind::Message,
        ScriptKind::State,
        ScriptKind::GameplayController,
        ScriptKind::AiController,
        ScriptKind::ShaderMaterial,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ScriptKind::Component => "Component",
            ScriptKind::System => "System",
            ScriptKind::Plugin => "Plugin",
            ScriptKind::Resource => "Resource",
            ScriptKind::Message => "Message (event)",
            ScriptKind::State => "Game State",
            ScriptKind::GameplayController => "Gameplay Controller",
            ScriptKind::AiController => "AI Controller",
            ScriptKind::ShaderMaterial => "Shader Material",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            ScriptKind::Component => "Data you attach to objects + a system that uses it",
            ScriptKind::System => "Logic that runs every frame during play",
            ScriptKind::Plugin => "A group of systems and setup",
            ScriptKind::Resource => "Game-wide data (score, settings), reset when play starts",
            ScriptKind::Message => "Something that happened, sent by one system and read by others",
            ScriptKind::State => "Game phases (menu, playing, game over) with enter/exit logic",
            ScriptKind::GameplayController => "Keyboard-driven movement and jumping",
            ScriptKind::AiController => "Idle / chase behaviour toward a target",
            ScriptKind::ShaderMaterial => {
                "A custom shader (assets/shaders, live reload) + a component that applies it"
            }
        }
    }
    pub fn default_name(self) -> &'static str {
        match self {
            ScriptKind::Component => "Collectible",
            ScriptKind::System => "Gravity",
            ScriptKind::Plugin => "Combat",
            ScriptKind::Resource => "Score",
            ScriptKind::Message => "PlayerDied",
            ScriptKind::State => "GamePhase",
            ScriptKind::GameplayController => "CharacterController",
            ScriptKind::AiController => "EnemyAi",
            ScriptKind::ShaderMaterial => "Hologram",
        }
    }
}

pub fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

const KEYWORDS: &[&str] = &[
    "Self",
    "Box",
    "Option",
    "Result",
    "String",
    "Vec",
    "Default",
    "Component",
    "Resource",
    "Plugin",
    "App",
    "World",
    "Entity",
    "Transform",
    "Name",
];

/// Script names must be `UpperCamelCase` Rust identifiers.
pub fn validate_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let first = chars.next().ok_or("name is empty")?;
    if !first.is_ascii_uppercase() {
        return Err("start with an uppercase letter (UpperCamelCase, e.g. EnemySpawner)".into());
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("use only letters and digits".into());
    }
    if KEYWORDS.contains(&name) {
        return Err(format!("`{name}` clashes with a Bevy/Rust type"));
    }
    Ok(())
}

pub fn render(kind: ScriptKind, name: &str) -> String {
    let snake = snake_case(name);
    let t = match kind {
        ScriptKind::Component => COMPONENT,
        ScriptKind::System => SYSTEM,
        ScriptKind::Plugin => PLUGIN,
        ScriptKind::Resource => RESOURCE,
        ScriptKind::Message => MESSAGE,
        ScriptKind::State => STATE,
        ScriptKind::GameplayController => CONTROLLER,
        ScriptKind::AiController => AI,
        ScriptKind::ShaderMaterial => SHADER_MATERIAL,
    };
    t.replace("{Name}", name).replace("{name}", &snake)
}

/// `scripts/mod.rs`: one module per script file that defines `plugin`.
pub fn render_mod(modules: &[String]) -> String {
    let mut s = String::from(
        "//! Generated by Becy from the files in this folder. Create scripts with\n//! Assets › New › Rust Script; files added by hand are picked up too, as long\n//! as they define `pub(super) fn plugin(app: &mut App)`.\n\nuse bevy::prelude::*;\n\n",
    );
    for m in modules {
        s.push_str(&format!("mod {m};\n"));
    }
    s.push_str("\npub fn plugin(app: &mut App) {\n");
    for m in modules {
        s.push_str(&format!("    {m}::plugin(app);\n"));
    }
    if modules.is_empty() {
        s.push_str("    let _ = app;\n");
    }
    s.push_str("}\n");
    s
}

/// Rewrite `scripts/mod.rs` from the files present.
pub fn regenerate_mod(dir: &std::path::Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut modules: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            (p.extension()? == "rs"
                && stem != "mod"
                && std::fs::read_to_string(&p).ok()?.contains("fn plugin("))
            .then_some(stem)
        })
        .collect();
    modules.sort();
    let text = render_mod(&modules);
    let path = dir.join("mod.rs");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
    }
    Ok(modules)
}

/// Create a script file, wire it in, open it, and start `cargo check`.
pub fn create_script(world: &mut World, kind: ScriptKind, name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let project = world
        .get_resource::<RustProject>()
        .cloned()
        .filter(|p| p.available)
        .ok_or("this project has no Cargo workspace")?;
    let lib = project.game_crate.join("src/lib.rs");
    let lib_text = std::fs::read_to_string(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    if !lib_text.contains("scripts::plugin") {
        return Err(format!(
            "{} must contain `mod scripts;` and `app.add_plugins(scripts::plugin)` once",
            lib.display()
        ));
    }
    let dir = project.scripts_dir();
    let file = dir.join(format!("{}.rs", snake_case(name)));
    if file.exists() {
        return Err(format!("{} already exists", file.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if kind == ScriptKind::ShaderMaterial {
        let assets = world
            .get_resource::<crate::assets::AssetPipeline>()
            .map(|p| p.assets_dir.clone())
            .unwrap_or_else(|| project.workspace.join("assets"));
        let shader = assets.join(shader_path(name));
        if shader.exists() {
            return Err(format!("{} already exists", shader.display()));
        }
        std::fs::create_dir_all(shader.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&shader, render_shader(name)).map_err(|e| e.to_string())?;
        world
            .resource::<ConsoleLog>()
            .info(format!("Created {}", shader.display()));
    }
    std::fs::write(&file, render(kind, name)).map_err(|e| e.to_string())?;
    regenerate_mod(&dir)?;
    world.resource::<ConsoleLog>().info(format!(
        "Created {} ({}) — compiling…",
        file.display(),
        kind.label()
    ));
    super::open_in_editor(world, &file, 1, 1);
    super::cargo::run(world, super::cargo::CargoCommand::Check);
    Ok(file)
}

const COMPONENT: &str = r#"//! {Name}: attach it to objects in the editor (Add Component ▸ Gameplay).

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.register_type::<{Name}>()
        .add_systems(Update, update_{name}.in_set(GameplaySet));
}

/// Describe what {Name} does: this text is shown in the editor.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone)]
pub struct {Name} {
    /// Turns per second.
    pub speed: f32,
}

impl Default for {Name} {
    fn default() -> Self {
        Self { speed: 0.5 }
    }
}

/// Runs every frame while the game plays. Replace with your own logic.
fn update_{name}(time: Res<Time>, mut query: Query<(&{Name}, &mut Transform)>) {
    for ({name}, mut transform) in &mut query {
        transform.rotate_y({name}.speed * std::f32::consts::TAU * time.delta_secs());
    }
}
"#;

const SYSTEM: &str = r#"//! {Name}: a system that runs every frame during play.

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(Update, {name}.in_set(GameplaySet));
}

fn {name}(time: Res<Time>, mut query: Query<(&Name, &mut Transform)>) {
    let dt = time.delta_secs();
    for (_name, mut transform) in &mut query {
        let _ = (dt, &mut transform); // your logic here
    }
}
"#;

const PLUGIN: &str = r#"//! {Name}: a group of related systems and setup.

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(GameStart, setup_{name})
        .add_systems(Update, update_{name}.in_set(GameplaySet));
}

/// Runs once when play starts.
fn setup_{name}() {
    info!("{Name} started");
}

/// Runs every frame during play.
fn update_{name}() {}
"#;

const RESOURCE: &str = r#"//! {Name}: game-wide data. Reset when play starts; restored by the editor on Stop.

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.register_type::<{Name}>()
        .init_resource::<{Name}>()
        .add_systems(GameStart, reset_{name});
}

/// Inspect and edit it live in Resources / ECS while playing.
#[derive(Resource, Reflect, Clone, Default, Debug)]
#[reflect(Resource, Default)]
pub struct {Name} {
    pub value: i32,
}

fn reset_{name}(mut {name}: ResMut<{Name}>) {
    *{name} = {Name}::default();
}
"#;

const MESSAGE: &str = r#"//! {Name}: a message one system writes and others read.

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.add_message::<{Name}>()
        .add_systems(Update, on_{name}.in_set(GameplaySet));
}

#[derive(Message, Clone, Copy, Debug)]
pub struct {Name} {
    pub entity: Entity,
}

// Send it from any system:  `mut writer: MessageWriter<{Name}>` → `writer.write({Name} { entity })`.
fn on_{name}(mut reader: MessageReader<{Name}>) {
    for message in reader.read() {
        info!("{Name}: {:?}", message.entity);
    }
}
"#;

const STATE: &str = r#"//! {Name}: game phases with enter/exit logic.

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.init_state::<{Name}>()
        .add_systems(GameStart, |mut next: ResMut<NextState<{Name}>>| next.set({Name}::Playing))
        .add_systems(OnEnter({Name}::Playing), || info!("Playing"))
        .add_systems(OnEnter({Name}::GameOver), || info!("Game over"));
}

#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum {Name} {
    #[default]
    Menu,
    Playing,
    GameOver,
}
"#;

const CONTROLLER: &str = r#"//! {Name}: keyboard movement (WASD / arrows) and jumping (Space).

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.register_type::<{Name}>()
        .add_systems(Update, control_{name}.in_set(GameplaySet));
}

/// Moves the object it is attached to from keyboard input.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone)]
pub struct {Name} {
    pub speed: f32,
    pub jump_speed: f32,
    pub gravity: f32,
    #[reflect(ignore)]
    vertical_velocity: f32,
    #[reflect(ignore)]
    ground_y: Option<f32>,
}

impl Default for {Name} {
    fn default() -> Self {
        Self { speed: 5.0, jump_speed: 6.0, gravity: 18.0, vertical_velocity: 0.0, ground_y: None }
    }
}

fn control_{name}(time: Res<Time>, keys: Res<ButtonInput<KeyCode>>, mut query: Query<(&mut {Name}, &mut Transform)>) {
    let dt = time.delta_secs();
    let pressed = |a: KeyCode, b: KeyCode| keys.pressed(a) || keys.pressed(b);
    let mut dir = Vec3::ZERO;
    if pressed(KeyCode::KeyW, KeyCode::ArrowUp) { dir.z -= 1.0; }
    if pressed(KeyCode::KeyS, KeyCode::ArrowDown) { dir.z += 1.0; }
    if pressed(KeyCode::KeyA, KeyCode::ArrowLeft) { dir.x -= 1.0; }
    if pressed(KeyCode::KeyD, KeyCode::ArrowRight) { dir.x += 1.0; }
    for (mut c, mut t) in &mut query {
        let ground = *c.ground_y.get_or_insert(t.translation.y);
        t.translation += dir.normalize_or_zero() * c.speed * dt;
        let on_ground = t.translation.y <= ground + 1e-3;
        if on_ground && keys.just_pressed(KeyCode::Space) {
            c.vertical_velocity = c.jump_speed;
        }
        c.vertical_velocity -= c.gravity * dt;
        t.translation.y = (t.translation.y + c.vertical_velocity * dt).max(ground);
        if t.translation.y <= ground {
            c.vertical_velocity = 0.0;
        }
    }
}
"#;

const AI: &str = r#"//! {Name}: idles until a target (an object with `TriggerActivator`) comes
//! within `detection_radius`, then chases it.

use becy_runtime::prelude::*;
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.register_type::<{Name}>()
        .add_systems(Update, think_{name}.in_set(GameplaySet));
}

#[derive(Reflect, Clone, Copy, Default, Debug, PartialEq)]
pub enum {Name}State {
    #[default]
    Idle,
    Chasing,
}

#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone)]
pub struct {Name} {
    pub speed: f32,
    pub detection_radius: f32,
    /// Current decision (visible live in the Inspector while playing).
    pub state: {Name}State,
}

impl Default for {Name} {
    fn default() -> Self {
        Self { speed: 2.5, detection_radius: 6.0, state: {Name}State::Idle }
    }
}

fn think_{name}(time: Res<Time>, targets: Query<&GlobalTransform, With<TriggerActivator>>, mut agents: Query<(&mut {Name}, &mut Transform)>) {
    for (mut ai, mut t) in &mut agents {
        let nearest = targets
            .iter()
            .map(|g| g.translation())
            .min_by(|a, b| a.distance_squared(t.translation).total_cmp(&b.distance_squared(t.translation)));
        match nearest.filter(|p| p.distance(t.translation) <= ai.detection_radius) {
            Some(target) => {
                ai.state = {Name}State::Chasing;
                let to = (target - t.translation).with_y(0.0);
                if to.length() > 0.5 {
                    t.translation += to.normalize() * ai.speed * time.delta_secs();
                    t.look_to(to.normalize(), Vec3::Y);
                }
            }
            None => ai.state = {Name}State::Idle,
        }
    }
}
"#;

/// Asset path of the shader created with a Shader Material script.
pub fn shader_path(name: &str) -> String {
    format!("shaders/{}.wesl", snake_case(name))
}

pub fn render_shader(name: &str) -> String {
    SHADER_WESL
        .replace("{Name}", name)
        .replace("{name}", &snake_case(name))
}

const SHADER_MATERIAL: &str = r#"//! {Name}: a custom shader material.
//!
//! * The shader is `assets/shaders/{name}.wesl`. Edit and save it: objects
//!   using it update immediately (also during Play).
//! * Add the `{Name}` component to an object with a Mesh Shape
//!   (Add Component ▸ Rendering). Its fields are the shader's parameters;
//!   it replaces the object's normal material while present.
//! * To add a parameter: add a field to `{Name}`, pass it in `apply_{name}`
//!   (e.g. into `params.y`), and read it in the shader.
//! * **Variants**: `style` and `fresnel` select shader variants. They become
//!   shader defs (`SCANLINES`, `FRESNEL`) through `{Name}Key`, and the shader
//!   tests them with `@if(SCANLINES) { … }`. Each combination compiles once
//!   into its own pipeline; switching costs nothing per frame.

use becy_runtime::inspect::{ComponentCategory, InspectorRange};
use becy_runtime::prelude::*;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;

const SHADER: &str = "shaders/{name}.wesl";

pub(super) fn plugin(app: &mut App) {
    app.add_plugins(MaterialPlugin::<{Name}Material>::default())
        .register_type::<{Name}>()
        .register_type::<{Name}Style>()
        .add_systems(PostUpdate, apply_{name});
}

/// Renders the object with the {Name} shader.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Rendering"))]
pub struct {Name} {
    pub color: Color,
    /// Brightness (values above 1 glow when the environment has bloom).
    #[reflect(@InspectorRange::new(0.0, 20.0))]
    pub intensity: f32,
    /// How fast the pattern moves.
    #[reflect(@InspectorRange::new(0.0, 10.0))]
    pub speed: f32,
    /// Shader variant: the pattern.
    pub style: {Name}Style,
    /// Shader variant: brighter edges.
    pub fresnel: bool,
}

#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[reflect(Default, Clone)]
pub enum {Name}Style {
    /// Moving scan lines.
    #[default]
    Scanlines,
    /// A flat colour.
    Solid,
}

impl Default for {Name} {
    fn default() -> Self {
        Self { color: Color::srgb(0.2, 0.8, 1.0), intensity: 2.0, speed: 1.0, style: {Name}Style::Scanlines, fresnel: true }
    }
}

/// The GPU side: one uniform per binding in the shader, plus the variant key.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
#[bind_group_data({Name}Key)]
pub struct {Name}Material {
    #[uniform(0)]
    pub color: LinearRgba,
    /// x = speed (y, z, w are free for your own parameters).
    #[uniform(1)]
    pub params: Vec4,
    pub scanlines: bool,
    pub fresnel: bool,
}

/// Which shader variant to compile (keep it small: it's hashed per draw).
#[repr(C)]
#[derive(Eq, PartialEq, Hash, Copy, Clone)]
pub struct {Name}Key {
    scanlines: bool,
    fresnel: bool,
}

impl From<&{Name}Material> for {Name}Key {
    fn from(m: &{Name}Material) -> Self {
        Self { scanlines: m.scanlines, fresnel: m.fresnel }
    }
}

impl Material for {Name}Material {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn specialize(_pipeline: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, _layout: &MeshVertexBufferLayoutRef, key: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        // Shadow and depth-prepass pipelines have no fragment stage.
        let Some(fragment) = descriptor.fragment.as_mut() else { return Ok(()) };
        if key.bind_group_data.scanlines {
            fragment.shader_defs.push("SCANLINES".into());
        }
        if key.bind_group_data.fresnel {
            fragment.shader_defs.push("FRESNEL".into());
        }
        Ok(())
    }
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
}

/// Create / update the material when the component changes (in the editor
/// too, so edits show live), and hand the object back when it's removed.
fn apply_{name}(
    mut commands: Commands,
    mut materials: ResMut<Assets<{Name}Material>>,
    changed: Query<(Entity, &{Name}, Option<&MeshMaterial3d<{Name}Material>>), Changed<{Name}>>,
    mut removed: RemovedComponents<{Name}>,
) {
    for (entity, settings, existing) in &changed {
        let material = {Name}Material {
            color: settings.color.to_linear() * settings.intensity,
            params: Vec4::new(settings.speed, 0.0, 0.0, 0.0),
            scanlines: settings.style == {Name}Style::Scanlines,
            fresnel: settings.fresnel,
        };
        match existing {
            Some(handle) => {
                let _ = materials.insert(handle.id(), material);
            }
            None => {
                commands.entity(entity).insert((MeshMaterial3d(materials.add(material)), CustomMaterial));
            }
        }
    }
    for entity in removed.read() {
        if let Ok(mut e) = commands.get_entity(entity) {
            e.remove::<(MeshMaterial3d<{Name}Material>, CustomMaterial)>();
        }
    }
}
"#;

const SHADER_WESL: &str = r#"// {Name} shader (WESL, a superset of WGSL). Saved changes reload live.
// Bindings match `{Name}Material` in src/scripts/{name}.rs.

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::{globals, view};

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> color: vec4<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> params: vec4<f32>;

// Variants: SCANLINES and FRESNEL are shader defs set by `{Name}Key`
// (the component's `style` and `fresnel`); `@if(...)` keeps or drops code.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let speed = params.x;
    var lines = 1.0;
    @if(SCANLINES) {
        // Scan lines moving up the object.
        lines = 0.5 + 0.5 * sin(in.world_position.y * 24.0 - globals.time * speed * 6.0);
    }
    var edge = 0.0;
    @if(FRESNEL) {
        // Brighter edges.
        let to_eye = normalize(view.world_position - in.world_position.xyz);
        edge = pow(1.0 - abs(dot(normalize(in.world_normal), to_eye)), 2.0);
    }
    let alpha = clamp(0.2 + 0.35 * lines + edge, 0.0, 1.0) * color.a;
    return vec4<f32>(color.rgb * (0.5 + 0.5 * lines + edge), alpha);
}
"#;
