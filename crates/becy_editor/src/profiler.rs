//! Profiler: frame times, per-system CPU time (from Bevy's `trace` spans),
//! time per subsystem, GPU/render pass timings, process CPU and memory, and
//! asset memory estimates.
//!
//! **How system timing works**: with Bevy's `trace` feature every system
//! runs inside a `system` span (with its name). [`ProfilerLayer`] is a
//! tracing layer that times those spans; once per frame the editor folds the
//! totals into [`Profiler`] (moving averages, runs per second, history).
//! The layer is installed next to the console's log layer.

use becy_runtime::sync::LockExt as _;
use bevy::diagnostic::{DiagnosticPath, DiagnosticsStore};
use bevy::log::tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

// ================================================================ collection

/// Totals are kept in several independently locked parts, one per recording
/// thread (modulo [`SHARDS`]), so systems running in parallel never wait for
/// each other just because they are being timed.
const SHARDS: usize = 16;

/// system name → (total nanoseconds, runs) this frame.
type Totals = HashMap<Arc<str>, (u64, u32)>;

#[derive(Default)]
struct Shared {
    shards: [Mutex<Totals>; SHARDS],
    /// A timeline capture is running (checked without locking).
    capturing: AtomicBool,
    capture: Mutex<CaptureState>,
}

#[derive(Default)]
struct CaptureState {
    /// Capture a timeline of the next frame (set by "Capture frame").
    requested: bool,
    since: Option<Instant>,
    /// (system, thread, start, end) of the frame being captured.
    entries: Vec<(Arc<str>, std::thread::ThreadId, Instant, Instant)>,
    /// The last captured frame.
    last: Option<FrameCapture>,
}

/// This thread's shard.
fn shard_index() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local!(static INDEX: usize = NEXT.fetch_add(1, Ordering::Relaxed) % SHARDS);
    INDEX.try_with(|i| *i).unwrap_or(0)
}

/// One frame's systems on a timeline (flame chart).
#[derive(Clone, Debug, Default)]
pub struct FrameCapture {
    /// Frame length (ms).
    pub frame_ms: f32,
    /// Per thread lane: (system, start ms, end ms), sorted by start.
    pub lanes: Vec<Vec<(Arc<str>, f32, f32)>>,
}

/// Shared between the tracing layer (any thread) and the editor.
#[derive(Resource, Clone, Default)]
pub struct SpanTimings(Arc<Shared>);

impl SpanTimings {
    /// Record a finished system run (the layer does this; tests too).
    pub fn record(&self, name: &str, nanos: u64) {
        self.add(&Arc::from(name), nanos);
    }
    fn add(&self, name: &Arc<str>, nanos: u64) {
        let mut totals = self.0.shards[shard_index()].lock_ok();
        match totals.get_mut(name) {
            Some(e) => {
                e.0 += nanos;
                e.1 += 1;
            }
            None => {
                totals.insert(name.clone(), (nanos, 1));
            }
        }
    }
    /// Take this frame's totals and start a new frame.
    pub fn take_frame(&self) -> Vec<(Arc<str>, u64, u32)> {
        {
            let mut c = self.0.capture.lock_ok();
            let now = Instant::now();
            // Finish a capture spanning the frame that just ended; start one if asked.
            if let Some(since) = c.since.take() {
                self.0.capturing.store(false, Ordering::Relaxed);
                let entries = std::mem::take(&mut c.entries);
                c.last = Some(build_capture(since, now, entries));
            }
            if std::mem::take(&mut c.requested) {
                c.since = Some(now);
                self.0.capturing.store(true, Ordering::Relaxed);
            }
        }
        // One system can run on different threads within a frame: merge.
        let mut all = Totals::default();
        for shard in &self.0.shards {
            for (name, (ns, runs)) in shard.lock_ok().drain() {
                let e = all.entry(name).or_insert((0, 0));
                e.0 += ns;
                e.1 += runs;
            }
        }
        all.into_iter().map(|(k, (ns, n))| (k, ns, n)).collect()
    }
    /// Capture the next frame's timeline.
    pub fn request_capture(&self) {
        self.0.capture.lock_ok().requested = true;
    }
    pub fn last_capture(&self) -> Option<FrameCapture> {
        self.0.capture.lock_ok().last.clone()
    }
    /// Record a span for the capture (the layer does this; tests too).
    pub fn record_span(&self, name: &str, start: Instant, end: Instant) {
        self.add_span(name, start, end);
    }
    fn add_span(&self, name: &str, start: Instant, end: Instant) {
        if !self.0.capturing.load(Ordering::Relaxed) {
            return;
        }
        let mut c = self.0.capture.lock_ok();
        if c.since.is_some() {
            c.entries
                .push((Arc::from(name), std::thread::current().id(), start, end));
        }
    }
}

#[derive(Default)]
struct NameVisitor(Option<String>);

impl bevy::log::tracing::field::Visit for NameVisitor {
    fn record_str(&mut self, field: &bevy::log::tracing::field::Field, value: &str) {
        if field.name() == "name" {
            self.0 = Some(value.to_string());
        }
    }
    fn record_debug(
        &mut self,
        field: &bevy::log::tracing::field::Field,
        value: &dyn std::fmt::Debug,
    ) {
        if field.name() == "name" && self.0.is_none() {
            self.0 = Some(format!("{value:?}").trim_matches('"').to_string());
        }
    }
}

/// Times Bevy's per-system spans.
pub struct ProfilerLayer(pub SpanTimings);

/// Kept on the system's own span, so entering and leaving it needs no lookup
/// in anything shared.
struct SystemSpan {
    name: Arc<str>,
    /// When it was entered (a system runs once at a time).
    entered: Option<Instant>,
}

impl<S: bevy::log::tracing::Subscriber + for<'a> LookupSpan<'a>> Layer<S> for ProfilerLayer {
    fn on_new_span(
        &self,
        attrs: &bevy::log::tracing::span::Attributes<'_>,
        id: &bevy::log::tracing::span::Id,
        ctx: Context<'_, S>,
    ) {
        if attrs.metadata().name() != "system" {
            return;
        }
        let mut v = NameVisitor::default();
        attrs.record(&mut v);
        if let (Some(name), Some(span)) = (v.0, ctx.span(id)) {
            span.extensions_mut().insert(SystemSpan {
                name: Arc::from(name.as_str()),
                entered: None,
            });
        }
    }
    fn on_enter(&self, id: &bevy::log::tracing::span::Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        if span.metadata().name() != "system" {
            return;
        }
        if let Some(s) = span.extensions_mut().get_mut::<SystemSpan>() {
            s.entered = Some(Instant::now());
        }
    }
    fn on_exit(&self, id: &bevy::log::tracing::span::Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        if span.metadata().name() != "system" {
            return;
        }
        let Some((name, start)) = span
            .extensions_mut()
            .get_mut::<SystemSpan>()
            .and_then(|s| Some((s.name.clone(), s.entered.take()?)))
        else {
            return;
        };
        let end = Instant::now();
        self.0.add(&name, (end - start).as_nanos() as u64);
        self.0.add_span(&name, start, end);
    }
}

/// Turn raw spans into lanes: one per thread, nested spans stacked below.
pub fn build_capture(
    start: Instant,
    end: Instant,
    entries: Vec<(Arc<str>, std::thread::ThreadId, Instant, Instant)>,
) -> FrameCapture {
    let ms = |t: Instant| t.saturating_duration_since(start).as_secs_f32() * 1000.0;
    let mut threads: Vec<std::thread::ThreadId> = Vec::new();
    let mut by_thread: Vec<Vec<(Arc<str>, f32, f32)>> = Vec::new();
    for (name, thread, s, e) in entries {
        let i = match threads.iter().position(|t| *t == thread) {
            Some(i) => i,
            None => {
                threads.push(thread);
                by_thread.push(Vec::new());
                threads.len() - 1
            }
        };
        by_thread[i].push((name, ms(s), ms(e)));
    }
    // Split each thread into lanes where spans don't overlap (nesting stacks).
    let mut lanes: Vec<Vec<(Arc<str>, f32, f32)>> = Vec::new();
    for mut spans in by_thread {
        spans.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut thread_lanes: Vec<Vec<(Arc<str>, f32, f32)>> = Vec::new();
        for s in spans {
            match thread_lanes
                .iter_mut()
                .find(|l| l.last().is_none_or(|x| x.2 <= s.1))
            {
                Some(l) => l.push(s),
                None => thread_lanes.push(vec![s]),
            }
        }
        lanes.extend(thread_lanes);
    }
    lanes.sort_by_key(|l| std::cmp::Reverse(l.len()));
    FrameCapture {
        frame_ms: ms(end),
        lanes,
    }
}

// ================================================================ analysis

/// Which part of the engine a system belongs to (by its crate).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Subsystem {
    Gameplay,
    Physics,
    Animation,
    Rendering,
    Audio,
    Assets,
    Ui,
    Editor,
    Engine,
}

impl Subsystem {
    pub const ALL: [Subsystem; 9] = [
        Subsystem::Gameplay,
        Subsystem::Physics,
        Subsystem::Animation,
        Subsystem::Rendering,
        Subsystem::Audio,
        Subsystem::Assets,
        Subsystem::Ui,
        Subsystem::Editor,
        Subsystem::Engine,
    ];
    pub fn of(system: &str) -> Subsystem {
        let s = system.trim_start_matches('<');
        let krate = s.split("::").next().unwrap_or(s);
        match krate {
            "avian3d" | "bevy_transform_interpolation" => Subsystem::Physics,
            "bevy_animation" => Subsystem::Animation,
            "bevy_render" | "bevy_pbr" | "bevy_core_pipeline" | "bevy_camera" | "bevy_light"
            | "bevy_mesh" | "bevy_sprite" | "bevy_sprite_render" | "bevy_gizmos"
            | "bevy_gizmos_render" | "bevy_post_process" | "bevy_anti_alias" | "bevy_image"
            | "bevy_material" | "bevy_shader" => Subsystem::Rendering,
            "bevy_audio" => Subsystem::Audio,
            "bevy_asset" | "bevy_gltf" => Subsystem::Assets,
            "bevy_ui" | "bevy_ui_render" | "bevy_text" | "bevy_ui_widgets" => Subsystem::Ui,
            "becy_editor" | "bevy_egui" | "game_editor" => Subsystem::Editor,
            "becy_runtime" => {
                if s.contains("::physics") {
                    Subsystem::Physics
                } else if s.contains("::animation") {
                    Subsystem::Animation
                } else if s.contains("::audio") {
                    Subsystem::Audio
                } else if s.contains("::ui") {
                    Subsystem::Ui
                } else {
                    Subsystem::Gameplay
                }
            }
            k if k.starts_with("bevy") => Subsystem::Engine,
            _ => Subsystem::Gameplay,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Subsystem::Gameplay => "Gameplay / ECS",
            Subsystem::Physics => "Physics",
            Subsystem::Animation => "Animation",
            Subsystem::Rendering => "Rendering (CPU)",
            Subsystem::Audio => "Audio",
            Subsystem::Assets => "Assets",
            Subsystem::Ui => "UI",
            Subsystem::Editor => "Editor",
            Subsystem::Engine => "Engine (other)",
        }
    }
}

/// Running statistics of one system.
#[derive(Clone, Debug, Default)]
pub struct SystemStat {
    /// Average milliseconds per frame (exponential moving average).
    pub avg_ms: f32,
    /// Worst frame in the recent window.
    pub max_ms: f32,
    /// Runs per frame (average).
    pub runs_per_frame: f32,
    pub last_seen_frame: u64,
}

const HISTORY: usize = 600;

/// The profiler's results (updated once per frame).
#[derive(Resource)]
pub struct Profiler {
    pub enabled: bool,
    pub paused: bool,
    /// Frame times (ms), newest last.
    pub frames: VecDeque<f32>,
    pub systems: HashMap<String, SystemStat>,
    /// ms per subsystem, newest last (same length as `frames`).
    pub subsystems: VecDeque<HashMap<Subsystem, f32>>,
    pub frame: u64,
    /// Whether any system span was seen (needs Bevy's `trace` feature + the layer).
    pub spans_available: bool,
    /// The Profiler panel's current tab.
    pub tab: ProfilerTab,
}

impl Default for Profiler {
    fn default() -> Self {
        Self {
            enabled: true,
            paused: false,
            frames: VecDeque::new(),
            systems: HashMap::default(),
            subsystems: VecDeque::new(),
            frame: 0,
            spans_available: false,
            tab: ProfilerTab::Frame,
        }
    }
}

impl Profiler {
    /// Fold one frame of measurements in.
    pub fn add_frame(&mut self, frame_ms: f32, systems: Vec<(Arc<str>, u64, u32)>) {
        if self.paused {
            return;
        }
        self.frame += 1;
        push_bounded(&mut self.frames, frame_ms);
        let mut per_sub: HashMap<Subsystem, f32> = HashMap::default();
        if !systems.is_empty() {
            self.spans_available = true;
        }
        for (name, ns, runs) in systems {
            let ms = ns as f32 / 1.0e6;
            *per_sub.entry(Subsystem::of(&name)).or_insert(0.0) += ms;
            // (no name is allocated for a system already known)
            if !self.systems.contains_key(&*name) {
                self.systems.insert(name.to_string(), SystemStat::default());
            }
            let Some(st) = self.systems.get_mut(&*name) else {
                continue;
            };
            let a = 0.1;
            st.avg_ms = if st.last_seen_frame == 0 {
                ms
            } else {
                st.avg_ms + (ms - st.avg_ms) * a
            };
            st.runs_per_frame = if st.last_seen_frame == 0 {
                runs as f32
            } else {
                st.runs_per_frame + (runs as f32 - st.runs_per_frame) * a
            };
            st.max_ms = if self.frame % 120 == 0 {
                ms
            } else {
                st.max_ms.max(ms)
            };
            st.last_seen_frame = self.frame;
        }
        // Systems that didn't run this frame decay towards zero.
        let frame = self.frame;
        for st in self.systems.values_mut() {
            if st.last_seen_frame != frame {
                st.avg_ms *= 0.9;
                st.runs_per_frame *= 0.9;
            }
        }
        push_bounded(&mut self.subsystems, per_sub);
    }
    /// (average, 1%-low FPS, worst frame ms) over the history.
    pub fn frame_summary(&self) -> (f32, f32, f32) {
        if self.frames.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let avg = self.frames.iter().sum::<f32>() / self.frames.len() as f32;
        let mut sorted: Vec<f32> = self.frames.iter().copied().collect();
        sorted.sort_by(|a, b| b.total_cmp(a));
        let k = (sorted.len() / 100).max(1);
        let low = sorted[..k].iter().sum::<f32>() / k as f32;
        (1000.0 / avg.max(1e-3), 1000.0 / low.max(1e-3), sorted[0])
    }
    /// Systems by average time, slowest first.
    pub fn top_systems(&self, n: usize) -> Vec<(String, SystemStat)> {
        let mut v: Vec<(String, SystemStat)> = self
            .systems
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect();
        v.sort_by(|a, b| b.1.avg_ms.total_cmp(&a.1.avg_ms));
        v.truncate(n);
        v
    }
    /// Average ms per subsystem over the last `frames` frames.
    pub fn subsystem_average(&self, frames: usize) -> Vec<(Subsystem, f32)> {
        let n = self.subsystems.len().min(frames).max(1);
        let mut out: Vec<(Subsystem, f32)> = Subsystem::ALL
            .iter()
            .map(|s| {
                (
                    *s,
                    self.subsystems
                        .iter()
                        .rev()
                        .take(n)
                        .map(|m| m.get(s).copied().unwrap_or(0.0))
                        .sum::<f32>()
                        / n as f32,
                )
            })
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }
}

fn push_bounded<T>(v: &mut VecDeque<T>, x: T) {
    v.push_back(x);
    while v.len() > HISTORY {
        v.pop_front();
    }
}

fn collect(
    timings: Option<Res<SpanTimings>>,
    mut profiler: ResMut<Profiler>,
    time: Res<Time<Real>>,
) {
    let systems = timings.map(|t| t.take_frame()).unwrap_or_default();
    if profiler.enabled {
        profiler.add_frame(time.delta_secs() * 1000.0, systems);
    }
}

// ================================================================ memory

/// Estimated memory of loaded assets (CPU-side copies; GPU memory is similar for textures/meshes).
#[derive(Clone, Debug, Default)]
pub struct AssetMemory {
    pub textures: (usize, u64),
    pub meshes: (usize, u64),
    pub materials: usize,
    pub audio: (usize, u64),
    pub animation_clips: usize,
}

pub fn asset_memory(world: &World) -> AssetMemory {
    let mut m = AssetMemory::default();
    if let Some(images) = world.get_resource::<Assets<Image>>() {
        for (_, img) in images.iter() {
            m.textures.0 += 1;
            let bytes = img
                .data
                .as_ref()
                .map(|d| d.len() as u64)
                .unwrap_or_else(|| {
                    let s = img.texture_descriptor.size;
                    (s.width as u64)
                        * (s.height as u64)
                        * (s.depth_or_array_layers as u64)
                        * img
                            .texture_descriptor
                            .format
                            .block_copy_size(None)
                            .unwrap_or(4) as u64
                });
            m.textures.1 += bytes;
        }
    }
    if let Some(meshes) = world.get_resource::<Assets<Mesh>>() {
        for (_, mesh) in meshes.iter() {
            m.meshes.0 += 1;
            let verts: u64 = mesh
                .attributes()
                .map(|(_, values)| values.get_bytes().len() as u64)
                .sum();
            let idx = mesh
                .indices()
                .map(|i| {
                    (i.len()
                        * if matches!(i, bevy::mesh::Indices::U16(_)) {
                            2
                        } else {
                            4
                        }) as u64
                })
                .unwrap_or(0);
            m.meshes.1 += verts + idx;
        }
    }
    m.materials = world
        .get_resource::<Assets<StandardMaterial>>()
        .map(|a| a.len())
        .unwrap_or(0);
    if let Some(audio) = world.get_resource::<Assets<bevy::audio::AudioSource>>() {
        for (_, a) in audio.iter() {
            m.audio.0 += 1;
            m.audio.1 += a.bytes.len() as u64;
        }
    }
    m.animation_clips = world
        .get_resource::<Assets<bevy::animation::AnimationClip>>()
        .map(|a| a.len())
        .unwrap_or(0);
    m
}

/// Entities per component type, most common first.
pub fn component_counts(world: &World) -> Vec<(String, usize)> {
    let mut counts: HashMap<bevy::ecs::component::ComponentId, usize> = HashMap::default();
    for arch in world.archetypes().iter() {
        let n = arch.len() as usize;
        if n == 0 {
            continue;
        }
        for c in arch.components() {
            *counts.entry(*c).or_insert(0) += n;
        }
    }
    let mut v: Vec<(String, usize)> = counts
        .into_iter()
        .filter_map(|(id, n)| {
            world
                .components()
                .get_info(id)
                .map(|i| (i.name().shortname().to_string(), n))
        })
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

pub fn human_bytes(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

// ================================================================ UI

/// A smoothed diagnostic; zero readings count as unavailable (some
/// platforms report 0 for process statistics).
fn diag(store: Option<&DiagnosticsStore>, path: &str) -> Option<f64> {
    store?
        .get(&DiagnosticPath::new(path.to_string()))?
        .smoothed()
        .filter(|v| *v > 0.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum ProfilerTab {
    #[default]
    Frame,
    Systems,
    Timeline,
    Memory,
}

/// The Profiler tab.
pub fn profiler_ui(world: &mut World, ui: &mut bevy_egui::egui::Ui) {
    use bevy_egui::egui::{self, Color32, RichText};
    let tab_id = egui::Id::new("profiler_tab");
    let mut tab = world.resource::<Profiler>().tab;
    let mut search: String = ui
        .data(|d| d.get_temp(tab_id.with("search")))
        .unwrap_or_default();
    {
        let mut p = world.resource_mut::<Profiler>();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut tab, ProfilerTab::Frame, "Frame");
            ui.selectable_value(&mut tab, ProfilerTab::Systems, "Systems");
            ui.selectable_value(&mut tab, ProfilerTab::Timeline, "Timeline");
            ui.selectable_value(&mut tab, ProfilerTab::Memory, "Memory");
            ui.separator();
            ui.checkbox(&mut p.enabled, "Record");
            ui.toggle_value(
                &mut p.paused,
                format!("{i_pause}  Freeze", i_pause = crate::icons::PAUSE),
            );
            if ui.button("Reset").clicked() {
                p.frames.clear();
                p.systems.clear();
                p.subsystems.clear();
            }
        });
    }
    world.resource_mut::<Profiler>().tab = tab;
    ui.separator();
    let store = world.get_resource::<DiagnosticsStore>();
    match tab {
        ProfilerTab::Frame => {
            let p = world.resource::<Profiler>();
            let (fps, low, worst) = p.frame_summary();
            let cpu = diag(store, "system/cpu_usage");
            let proc_mem = diag(store, "process/mem_usage");
            let proc_cpu = diag(store, "process/cpu_usage");
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{fps:.0} FPS")).strong());
                ui.label(format!("1% low {low:.0} FPS · worst {worst:.1} ms"));
                if let Some(c) = proc_cpu {
                    ui.separator();
                    ui.label(format!("process CPU {c:.0}%"));
                }
                if let Some(c) = cpu {
                    ui.label(format!("system CPU {c:.0}%"));
                }
                if let Some(m) = proc_mem {
                    ui.separator();
                    ui.label(format!("process memory {:.0} MB", m * 1024.0));
                }
            });
            // Frame-time graph (16.7 ms line = 60 FPS).
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 90.0), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(
                rect,
                crate::design::radius::CORNER as f32,
                crate::design::surfaces_of(ui).sunken,
            );
            let max = p.frames.iter().copied().fold(33.4f32, f32::max);
            let y = |ms: f32| rect.bottom() - ms / max * rect.height();
            painter.line_segment(
                [
                    egui::pos2(rect.left(), y(16.7)),
                    egui::pos2(rect.right(), y(16.7)),
                ],
                egui::Stroke::new(1.0, crate::theme::success().gamma_multiply(0.6)),
            );
            let n = p.frames.len().max(1);
            let pts: Vec<egui::Pos2> = p
                .frames
                .iter()
                .enumerate()
                .map(|(i, ms)| {
                    egui::pos2(
                        rect.left()
                            + i as f32 / HISTORY as f32 * rect.width()
                            + (HISTORY - n) as f32 / HISTORY as f32 * rect.width(),
                        y(*ms),
                    )
                })
                .collect();
            painter.add(egui::Shape::line(
                pts,
                egui::Stroke::new(1.3, crate::theme::info()),
            ));
            painter.text(
                rect.left_top() + egui::vec2(4.0, 2.0),
                egui::Align2::LEFT_TOP,
                format!("frame time (max {max:.1} ms; green = 60 FPS)"),
                egui::FontId::proportional(10.0),
                Color32::GRAY,
            );
            ui.add_space(4.0);
            ui.columns(2, |cols| {
                cols[0].label(RichText::new("CPU time per subsystem (avg ms, last 60 frames)").strong());
                if !p.spans_available {
                    cols[0].weak("No system spans recorded (needs Bevy's `trace` feature and the editor's profiler layer).");
                }
                let subs = p.subsystem_average(60);
                let total: f32 = subs.iter().map(|s| s.1).sum::<f32>().max(1e-3);
                for (s, ms) in subs {
                    cols[0].horizontal(|ui| {
                        ui.add_sized([120.0, 16.0], egui::Label::new(s.label()));
                        ui.add(egui::ProgressBar::new(ms / total).desired_width(140.0).text(format!("{ms:.2} ms")));
                    });
                }
                cols[1].label(RichText::new("GPU / render passes").strong());
                let passes: Vec<(String, f64)> = store
                    .map(|s| {
                        s.iter()
                            .filter(|d| d.path().as_str().starts_with("render/") && d.path().as_str().ends_with("elapsed_gpu"))
                            .filter_map(|d| d.smoothed().map(|v| (d.path().as_str().trim_start_matches("render/").trim_end_matches("/elapsed_gpu").to_string(), v)))
                            .collect()
                    })
                    .unwrap_or_default();
                if passes.is_empty() {
                    cols[1].weak("No GPU timestamps on this device/backend.");
                }
                for (name, ms) in passes.iter().take(12) {
                    cols[1].label(format!("{ms:6.2} ms  {name}"));
                }
            });
        }
        ProfilerTab::Systems => {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut search)
                        .hint_text(format!(
                            "{i_magnifying_glass}  Filter systems",
                            i_magnifying_glass = crate::icons::MAGNIFYING_GLASS
                        ))
                        .desired_width(200.0),
                );
                ui.weak("average ms per frame · worst recent · runs per second · subsystem");
            });
            let p = world.resource::<Profiler>();
            let fps = p.frame_summary().0.max(1.0);
            let q = search.to_lowercase();
            let list: Vec<(String, SystemStat)> = p
                .top_systems(usize::MAX)
                .into_iter()
                .filter(|(n, _)| q.is_empty() || n.to_lowercase().contains(&q))
                .take(300)
                .collect();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(ui, 18.0, list.len(), |ui, range| {
                    for (name, st) in &list[range] {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{:7.3}", st.avg_ms))
                                    .monospace()
                                    .color(if st.avg_ms > 1.0 {
                                        crate::theme::error()
                                    } else {
                                        ui.visuals().text_color()
                                    }),
                            );
                            ui.label(
                                RichText::new(format!("{:7.3}", st.max_ms))
                                    .monospace()
                                    .weak(),
                            );
                            ui.label(
                                RichText::new(format!("{:6.0}/s", st.runs_per_frame * fps))
                                    .monospace()
                                    .weak(),
                            );
                            ui.label(RichText::new(Subsystem::of(name).label()).small().weak());
                            ui.label(name);
                        });
                    }
                });
        }
        ProfilerTab::Timeline => timeline_ui(world, ui),
        ProfilerTab::Memory => {
            let mem = asset_memory(world);
            let counts = component_counts(world);
            let proc_mem = diag(store, "process/mem_usage");
            ui.columns(2, |cols| {
                let ui = &mut cols[0];
                ui.label(RichText::new("Assets (estimated)").strong());
                ui.label(format!(
                    "Textures: {} · {}",
                    mem.textures.0,
                    human_bytes(mem.textures.1)
                ));
                ui.label(format!(
                    "Meshes: {} · {}",
                    mem.meshes.0,
                    human_bytes(mem.meshes.1)
                ));
                ui.label(format!(
                    "Audio clips: {} · {}",
                    mem.audio.0,
                    human_bytes(mem.audio.1)
                ));
                ui.label(format!(
                    "Materials: {} · Animation clips: {}",
                    mem.materials, mem.animation_clips
                ));
                if let Some(m) = proc_mem {
                    ui.label(format!("Process memory: {:.0} MB", m * 1024.0));
                }
                ui.separator();
                ui.label(RichText::new("World").strong());
                ui.label(format!("Entities: {}", world.entities().count_spawned()));
                ui.label(format!("Archetypes: {}", world.archetypes().len()));
                ui.label(format!("Component types in use: {}", counts.len()));
                let ui = &mut cols[1];
                ui.label(RichText::new("Entities per component").strong());
                egui::ScrollArea::vertical()
                    .id_salt("comp_counts")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for (name, n) in counts.iter().take(200) {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("{n:6}")).monospace());
                                ui.label(name);
                            });
                        }
                    });
            });
        }
    }
    ui.data_mut(|d| d.insert_temp(tab_id.with("search"), search));
}

pub struct ProfilerPlugin;

impl Plugin for ProfilerPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<bevy::diagnostic::SystemInformationDiagnosticsPlugin>() {
            app.add_plugins(bevy::diagnostic::SystemInformationDiagnosticsPlugin);
        }
        if !app.is_plugin_added::<bevy::render::diagnostic::RenderDiagnosticsPlugin>() {
            app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
        }
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<Profiler>().add_systems(First, collect);
}

/// Timeline (flame chart) of one captured frame: systems on their threads.
fn timeline_ui(world: &mut World, ui: &mut bevy_egui::egui::Ui) {
    use bevy_egui::egui::{self, Color32, RichText, Sense, Stroke};
    let Some(timings) = world.get_resource::<SpanTimings>().cloned() else {
        ui.weak("Span timing isn't available (needs the editor's tracing layer).");
        return;
    };
    ui.horizontal(|ui| {
        if ui
            .button(format!(
                "{i_record}  Capture frame",
                i_record = crate::icons::RECORD
            ))
            .on_hover_text("Record when every system of the next frame ran, on which thread")
            .clicked()
        {
            timings.request_capture();
        }
        ui.weak("⌘/Ctrl + wheel: zoom · drag: pan · hover: details");
    });
    let Some(cap) = timings.last_capture() else {
        ui.weak("No capture yet.");
        return;
    };
    let zoom_id = egui::Id::new("timeline_view");
    let (mut v0, mut v1): (f32, f32) = ui
        .data(|d| d.get_temp(zoom_id))
        .unwrap_or((0.0, cap.frame_ms.max(0.01)));
    ui.label(format!(
        "{:.2} ms frame · {} lanes · {} system runs",
        cap.frame_ms,
        cap.lanes.len(),
        cap.lanes.iter().map(|l| l.len()).sum::<usize>()
    ));
    let lane_h = 16.0;
    let height =
        (cap.lanes.len() as f32 * (lane_h + 2.0) + 20.0).min(ui.available_height().max(80.0));
    egui::ScrollArea::vertical()
        .id_salt("timeline_scroll")
        .max_height(height + 20.0)
        .show(ui, |ui| {
            let width = ui.available_width();
            let total_h = cap.lanes.len() as f32 * (lane_h + 2.0) + 18.0;
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(width, total_h), Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
            let span = (v1 - v0).max(0.001);
            if resp.hovered() {
                let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.modifiers.command));
                if zoom && scroll != 0.0 {
                    let pivot = resp
                        .hover_pos()
                        .map(|p| v0 + (p.x - rect.left()) / rect.width() * span)
                        .unwrap_or((v0 + v1) * 0.5);
                    let f = (1.0 - scroll * 0.003).clamp(0.5, 2.0);
                    v0 = pivot - (pivot - v0) * f;
                    v1 = pivot + (v1 - pivot) * f;
                }
            }
            if resp.dragged() {
                let dt = -resp.drag_delta().x / rect.width() * span;
                v0 += dt;
                v1 += dt;
            }
            if resp.double_clicked() {
                (v0, v1) = (0.0, cap.frame_ms.max(0.01));
            }
            let span = (v1 - v0).max(0.001);
            let x = |t: f32| rect.left() + (t - v0) / span * rect.width();
            // Ruler.
            let step = [0.01f32, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0]
                .into_iter()
                .find(|s| s / span * rect.width() >= 60.0)
                .unwrap_or(10.0);
            let mut t = (v0 / step).floor() * step;
            while t <= v1 {
                painter.line_segment(
                    [
                        egui::pos2(x(t), rect.top()),
                        egui::pos2(x(t), rect.bottom()),
                    ],
                    Stroke::new(1.0, ui.visuals().faint_bg_color.gamma_multiply(1.5)),
                );
                painter.text(
                    egui::pos2(x(t) + 2.0, rect.top() + 1.0),
                    egui::Align2::LEFT_TOP,
                    format!("{t:.2} ms"),
                    egui::FontId::proportional(9.0),
                    ui.visuals().weak_text_color(),
                );
                t += step;
            }
            let mut hovered: Option<(Arc<str>, f32, f32)> = None;
            for (li, lane) in cap.lanes.iter().enumerate() {
                let y = rect.top() + 16.0 + li as f32 * (lane_h + 2.0);
                for (name, s, e) in lane {
                    if *e < v0 || *s > v1 {
                        continue;
                    }
                    let r = egui::Rect::from_min_max(
                        egui::pos2(x(*s), y),
                        egui::pos2(x(*e).max(x(*s) + 1.0), y + lane_h),
                    );
                    let sub = Subsystem::of(name);
                    let hue = (sub as u32 as f32 * 0.13) % 1.0;
                    let col: Color32 = egui::ecolor::Hsva::new(hue, 0.55, 0.75, 1.0).into();
                    painter.rect_filled(r, 2.0, col);
                    if r.width() > 40.0 {
                        painter.text(
                            r.left_center() + egui::vec2(3.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            crate::introspect::short(name),
                            egui::FontId::proportional(10.0),
                            Color32::BLACK,
                        );
                    }
                    if resp.hover_pos().is_some_and(|p| r.contains(p)) {
                        hovered = Some((name.clone(), *s, *e));
                    }
                }
            }
            if let Some((name, s, e)) = hovered {
                resp.on_hover_text(
                    RichText::new(format!("{name}\n{:.3} ms (at {s:.3} ms)", e - s)).monospace(),
                );
            }
        });
    ui.data_mut(|d| d.insert_temp(zoom_id, (v0, v1)));
}
