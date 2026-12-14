//! Animation tools: the Animation panel (timeline, curves, events, preview)
//! and the state-machine editor for [`Animator`].
//!
//! * **Target**: the selected object, or its nearest ancestor with an
//!   [`Animator`]. Track paths are relative to it, by name.
//! * **Preview**: scrubbing or playing poses the objects directly. The
//!   original values are kept and put back exactly when the preview ends;
//!   it also ends before Play and before saving, so a preview pose is never
//!   saved or snapshotted.
//! * **Keying**: *Key transform* keys the selected object's transform at
//!   the playhead; *+ Track* adds any animatable field (f32, vectors,
//!   rotations, colours) of the target or a descendant; the row's diamond button
//!   keys its current value. Edits are undoable [`WriteClip`] commands
//!   (dragging a key is one step).
//! * **State machine**: states as draggable nodes, transitions as arrows,
//!   parameters, and the selected item's settings; live state and parameter
//!   controls while playing. Edits are undoable component edits.

use crate::assets::animation::{self as clips, edit_clip};
use crate::history::{self, SetComponent};
use crate::state::*;
use crate::ui::reflect_ui::{ReflectCx, edit_default};
use becy_runtime::AssetUuid;
use becy_runtime::animation::{
    ANY_STATE, AnimParam, AnimState, Animator, AnimatorState, ClipDesc, ClipEvent, ClipRef,
    Interpolation, KeyValue, Motion, ParamValue, Transition,
};
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy_egui::egui::{
    self, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2 as EVec2,
};
use std::any::TypeId;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PanelMode {
    #[default]
    Timeline,
    StateMachine,
}

#[derive(Clone, Debug)]
enum Drag {
    Scrub,
    Key {
        track: usize,
        time: f32,
        before: ClipDesc,
    },
    Event {
        index: usize,
        before: ClipDesc,
    },
    Node {
        state: usize,
    },
    Pan,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SmSelection {
    None,
    State(usize),
    Transition(usize),
}

/// The Animation panel's state.
#[derive(Resource)]
pub struct AnimationEditor {
    pub clip: Option<AssetUuid>,
    pub time: f32,
    pub playing: bool,
    pub looping: bool,
    pub mode: PanelMode,
    /// Snap key drags to this step (seconds); hold Shift for free movement.
    pub snap: f32,
    selected_track: Option<usize>,
    /// (track, key time) — by time so it survives re-sorting.
    selected_key: Option<(usize, f32)>,
    selected_event: Option<usize>,
    drag: Option<Drag>,
    sm: SmSelection,
    sm_pan: EVec2,
    /// Visible time range of the timeline (seconds); `None` = the whole clip.
    pub view: Option<(f32, f32)>,
    /// Record: while previewing, edits to the animated objects become keys
    /// at the playhead (instead of being reverted when the preview ends).
    pub record: bool,
}

impl AnimationEditor {
    /// Select a track (its curves show in the curve view).
    pub fn select_track(&mut self, track: Option<usize>) {
        self.selected_track = track;
        self.selected_key = None;
    }
}

impl Default for AnimationEditor {
    fn default() -> Self {
        Self {
            clip: None,
            time: 0.0,
            playing: false,
            looping: true,
            mode: PanelMode::Timeline,
            snap: 1.0 / 30.0,
            selected_track: None,
            selected_key: None,
            selected_event: None,
            drag: None,
            sm: SmSelection::None,
            sm_pan: EVec2::ZERO,
            view: None,
            record: false,
        }
    }
}

/// Values overwritten by the preview, to restore exactly.
#[derive(Resource, Default)]
pub struct AnimationPreview {
    /// The animated root being previewed.
    pub root: Option<Entity>,
    originals: Vec<(Entity, TypeId, Box<dyn PartialReflect>)>,
    /// Re-apply on the next frame (time or clip changed).
    pub dirty: bool,
    /// Values as posed (keyed properties, and every Transform under the
    /// root), to tell the user's edits apart while recording.
    posed: Vec<(Entity, String, String, KeyValue)>,
}

impl AnimationPreview {
    pub fn is_active(&self) -> bool {
        self.root.is_some()
    }
}

pub struct AnimationEditorPlugin;

impl Plugin for AnimationEditorPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (tick_preview, draw_skeletons, write_back_controllers),
        );
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<AnimationEditor>()
        .init_resource::<AnimationPreview>()
        .init_resource::<clips::ClipCache>();
}

// ============================================================ model helpers

/// The object an animation applies to: the nearest ancestor-or-self with an
/// [`Animator`], else `e` itself.
pub fn animated_root(world: &World, e: Entity) -> Entity {
    let mut cur = Some(e);
    while let Some(x) = cur {
        if world.get::<Animator>(x).is_some() {
            return x;
        }
        cur = world.get::<ChildOf>(x).map(|c| c.parent());
    }
    e
}

/// Name path of `e` below `root` ("" = root).
pub fn path_of(world: &World, root: Entity, e: Entity) -> Option<String> {
    let mut parts = Vec::new();
    let mut cur = e;
    while cur != root {
        parts.push(world.get::<Name>(cur)?.as_str().to_string());
        cur = world.get::<ChildOf>(cur)?.parent();
    }
    parts.reverse();
    Some(parts.join("/"))
}

/// The object at `path` below `root`.
pub fn resolve_path(world: &World, root: Entity, path: &str) -> Option<Entity> {
    let mut cur = root;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        cur = world
            .get::<Children>(cur)?
            .iter()
            .find(|c| world.get::<Name>(*c).is_some_and(|n| n.as_str() == part))?;
    }
    Some(cur)
}

fn component_info(world: &World, type_path: &str) -> Option<(TypeId, ReflectComponent)> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let reg = registry.get_with_type_path(type_path)?;
    Some((reg.type_id(), reg.data::<ReflectComponent>()?.clone()))
}

/// Current value of `component.field` on `e`.
pub fn read_property(world: &World, e: Entity, component: &str, field: &str) -> Option<KeyValue> {
    let (_, rc) = component_info(world, component)?;
    let value = rc.reflect(world.get_entity(e).ok()?)?;
    let f: &dyn PartialReflect = if field.is_empty() {
        value.as_partial_reflect()
    } else {
        value.reflect_path(field).ok()?
    };
    KeyValue::read(f)
}

/// Set `component.field` on `e` (no undo; used by the preview).
pub fn write_property(
    world: &mut World,
    e: Entity,
    component: &str,
    field: &str,
    v: &KeyValue,
) -> bool {
    let Some((_, rc)) = component_info(world, component) else {
        return false;
    };
    let Ok(mut em) = world.get_entity_mut(e) else {
        return false;
    };
    let Some(mut value) = rc.reflect_mut(&mut em) else {
        return false;
    };
    let f: &mut dyn PartialReflect = if field.is_empty() {
        value.as_partial_reflect_mut()
    } else {
        match value.reflect_path_mut(field) {
            Ok(f) => f,
            Err(_) => return false,
        }
    };
    v.write(f)
}

/// Animatable fields of an object's components: (component type path, field, current value).
pub fn animatable_properties(world: &World, e: Entity) -> Vec<(String, String, KeyValue)> {
    let mut out = Vec::new();
    let Ok(entity) = world.get_entity(e) else {
        return out;
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    let filter = becy_runtime::persistence_filter();
    for cid in entity.archetype().components() {
        let Some(tid) = world.components().get_info(*cid).and_then(|i| i.type_id()) else {
            continue;
        };
        if !filter.is_allowed_by_id(tid) || tid == TypeId::of::<EditorId>() {
            continue;
        }
        let Some(reg) = registry.get(tid) else {
            continue;
        };
        let Some(rc) = reg.data::<ReflectComponent>() else {
            continue;
        };
        let Some(value) = rc.reflect(entity) else {
            continue;
        };
        let path = reg.type_info().type_path().to_string();
        if let Some(v) = KeyValue::read(value.as_partial_reflect()) {
            out.push((path.clone(), String::new(), v));
        }
        if let bevy::reflect::ReflectRef::Struct(s) = value.reflect_ref() {
            for i in 0..s.field_len() {
                if let (Some(name), Some(f)) = (s.name_at(i), s.field_at(i)) {
                    if let Some(v) = KeyValue::read(f) {
                        out.push((path.clone(), name.to_string(), v));
                    }
                }
            }
        }
        if let bevy::reflect::ReflectRef::TupleStruct(s) = value.reflect_ref() {
            for i in 0..s.field_len() {
                if let Some(v) = s.field(i).and_then(KeyValue::read) {
                    out.push((path.clone(), i.to_string(), v));
                }
            }
        }
    }
    out.sort_by(|a, b| (short(&a.0), &a.1).cmp(&(short(&b.0), &b.1)));
    out
}

fn short(type_path: &str) -> &str {
    type_path.rsplit("::").next().unwrap_or(type_path)
}

pub const TRANSFORM: &str = "bevy_transform::components::transform::Transform";

/// Key the current value of `component.field` of `e` at `time` (undoable).
pub fn key_property(
    world: &mut World,
    clip_id: AssetUuid,
    root: Entity,
    e: Entity,
    component: &str,
    field: &str,
    time: f32,
) -> Result<(), String> {
    let path = path_of(world, root, e)
        .ok_or("the object is not under the animated root (or a parent has no name)")?;
    let value =
        read_property(world, e, component, field).ok_or("the property is not animatable")?;
    let before = clips::clip(world, clip_id)?;
    let mut after = before.clone();
    after.set_key(&path, component, field, time, value)?;
    edit_clip(world, clip_id, before, after, "Add key", false)
}

/// Key translation, rotation and scale of `e` (one undo step).
pub fn key_transform(
    world: &mut World,
    clip_id: AssetUuid,
    root: Entity,
    e: Entity,
    time: f32,
) -> Result<(), String> {
    let path = path_of(world, root, e).ok_or("the object is not under the animated root")?;
    let t = *world.get::<Transform>(e).ok_or("no Transform")?;
    let before = clips::clip(world, clip_id)?;
    let mut after = before.clone();
    after.set_key(
        &path,
        TRANSFORM,
        "translation",
        time,
        KeyValue::Vec3(t.translation),
    )?;
    after.set_key(
        &path,
        TRANSFORM,
        "rotation",
        time,
        KeyValue::Quat(t.rotation),
    )?;
    after.set_key(&path, TRANSFORM, "scale", time, KeyValue::Vec3(t.scale))?;
    edit_clip(world, clip_id, before, after, "Key transform", false)
}

// ============================================================ preview

/// Pose the objects under `root` as `clip` at `time`. Originals are kept the
/// first time each component is touched.
pub fn apply_preview(world: &mut World, root: Entity, clip: &ClipDesc, time: f32) {
    let mut preview = world
        .remove_resource::<AnimationPreview>()
        .unwrap_or_default();
    if preview.root != Some(root) {
        restore(world, &mut preview);
        preview.root = Some(root);
    }
    for track in &clip.tracks {
        let (Some(e), Some(v)) = (resolve_path(world, root, &track.target), track.sample(time))
        else {
            continue;
        };
        let Some((tid, rc)) = component_info(world, &track.component) else {
            continue;
        };
        if !preview
            .originals
            .iter()
            .any(|(oe, ot, _)| *oe == e && *ot == tid)
        {
            let Some(orig) = world
                .get_entity(e)
                .ok()
                .and_then(|em| rc.reflect(em))
                .and_then(|r| r.reflect_clone().ok())
            else {
                continue;
            };
            preview
                .originals
                .push((e, tid, orig.into_partial_reflect()));
        }
        write_property(world, e, &track.component, &track.field, &v);
    }
    preview.dirty = false;
    preview.posed = posed_values(world, root, clip);
    world.insert_resource(preview);
}

/// Current values of the clip's properties and of every Transform under `root`.
fn posed_values(
    world: &World,
    root: Entity,
    clip: &ClipDesc,
) -> Vec<(Entity, String, String, KeyValue)> {
    let mut out: Vec<(Entity, String, String, KeyValue)> = Vec::new();
    let push = |e: Entity, c: &str, f: &str, out: &mut Vec<(Entity, String, String, KeyValue)>| {
        if out
            .iter()
            .any(|(oe, oc, of, _)| *oe == e && oc == c && of == f)
        {
            return;
        }
        if let Some(v) = read_property(world, e, c, f) {
            out.push((e, c.to_string(), f.to_string(), v));
        }
    };
    for track in &clip.tracks {
        if let Some(e) = resolve_path(world, root, &track.target) {
            push(e, &track.component, &track.field, &mut out);
        }
    }
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if world.get::<Transform>(e).is_some() {
            for f in ["translation", "rotation", "scale"] {
                push(e, TRANSFORM, f, &mut out);
            }
        }
        if let Some(ch) = world.get::<Children>(e) {
            stack.extend(ch.iter().filter(|c| world.get::<Name>(*c).is_some()));
        }
    }
    out
}

/// Record mode: key every posed property the user changed since the last
/// pose (one merged undo step per gesture). Returns how many were keyed.
pub fn record_changes(world: &mut World) -> usize {
    let (Some(root), Some(clip_id)) = (
        world.resource::<AnimationPreview>().root,
        world.resource::<AnimationEditor>().clip,
    ) else {
        return 0;
    };
    let time = world.resource::<AnimationEditor>().time;
    let changed: Vec<(Entity, String, String, KeyValue)> = world
        .resource::<AnimationPreview>()
        .posed
        .iter()
        .filter_map(|(e, c, f, v)| {
            read_property(world, *e, c, f)
                .filter(|now| now != v)
                .map(|now| (*e, c.clone(), f.clone(), now))
        })
        .collect();
    if changed.is_empty() {
        return 0;
    }
    let Ok(before) = clips::clip(world, clip_id) else {
        return 0;
    };
    let mut after = before.clone();
    let mut n = 0;
    for (e, c, f, v) in &changed {
        if let Some(path) = path_of(world, root, *e) {
            if after.set_key(&path, c, f, time, *v).is_ok() {
                n += 1;
            }
        }
    }
    if n > 0 {
        if let Err(e) = edit_clip(world, clip_id, before, after, "Record keys", true) {
            world.resource::<ConsoleLog>().error(e);
        }
        // The keys are the new pose; refresh what's "posed".
        world.resource_mut::<AnimationPreview>().dirty = true;
    }
    n
}

fn restore(world: &mut World, preview: &mut AnimationPreview) {
    let registry = world.resource::<AppTypeRegistry>().clone();
    for (e, tid, value) in preview.originals.drain(..) {
        let rc = registry
            .read()
            .get(tid)
            .and_then(|r| r.data::<ReflectComponent>().cloned());
        if let (Some(rc), Ok(mut em)) = (rc, world.get_entity_mut(e)) {
            rc.apply(&mut em, value.as_ref());
        }
    }
    preview.root = None;
}

/// End the preview and put every previewed value back.
pub fn end_preview(world: &mut World) {
    let Some(mut preview) = world.remove_resource::<AnimationPreview>() else {
        return;
    };
    restore(world, &mut preview);
    world.insert_resource(preview);
    if let Some(mut ed) = world.get_resource_mut::<AnimationEditor>() {
        ed.playing = false;
    }
}

/// Start previewing the current clip on `root`.
pub fn start_preview(world: &mut World, root: Entity) {
    let Some(mut p) = world.get_resource_mut::<AnimationPreview>() else {
        return;
    };
    if p.root != Some(root) {
        p.root = Some(root);
        p.dirty = true;
    }
}

fn tick_preview(world: &mut World) {
    let Some(root) = world
        .get_resource::<AnimationPreview>()
        .and_then(|p| p.root)
    else {
        return;
    };
    let editing = crate::ops::is_editing(world);
    let clip_id = world.resource::<AnimationEditor>().clip;
    if !editing || world.get_entity(root).is_err() || clip_id.is_none() {
        end_preview(world);
        return;
    }
    let clip = match clips::clip(world, clip_id.unwrap()) {
        Ok(c) => c,
        Err(_) => return end_preview(world),
    };
    let dt = world.resource::<Time<Real>>().delta_secs();
    if world.resource::<AnimationEditor>().record && !world.resource::<AnimationEditor>().playing {
        record_changes(world);
    }
    let mut dirty = world.resource::<AnimationPreview>().dirty;
    {
        let mut ed = world.resource_mut::<AnimationEditor>();
        if ed.playing {
            ed.time += dt;
            if ed.time > clip.duration {
                if ed.looping {
                    ed.time = ed.time.rem_euclid(clip.duration.max(1e-3));
                } else {
                    ed.time = clip.duration;
                    ed.playing = false;
                }
            }
            dirty = true;
        }
    }
    if dirty {
        let t = world.resource::<AnimationEditor>().time;
        apply_preview(world, root, &clip, t);
    }
}

/// Open a clip in the Animation panel.
pub fn open_clip(world: &mut World, id: AssetUuid) {
    end_preview(world);
    let mut ed = world.resource_mut::<AnimationEditor>();
    ed.clip = Some(id);
    ed.time = 0.0;
    ed.selected_track = None;
    ed.selected_key = None;
    ed.selected_event = None;
    ed.view = None;
    ed.mode = PanelMode::Timeline;
    world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Animation;
}

/// Bones of selected skinned meshes.
fn draw_skeletons(
    mut gizmos: Gizmos,
    selection: Res<Selection>,
    roots: Query<(&EditorId, Entity)>,
    children: Query<&Children>,
    skins: Query<&bevy::mesh::skinning::SkinnedMesh>,
    transforms: Query<&GlobalTransform>,
    parents: Query<&ChildOf>,
) {
    if selection.is_empty() {
        return;
    }
    for (id, root) in &roots {
        if !selection.contains(*id) {
            continue;
        }
        for d in children.iter_descendants(root) {
            let Ok(skin) = skins.get(d) else { continue };
            let joints: std::collections::HashSet<Entity> = skin.joints.iter().copied().collect();
            for j in &skin.joints {
                let (Ok(gt), Ok(p)) = (transforms.get(*j), parents.get(*j)) else {
                    continue;
                };
                if joints.contains(&p.parent()) {
                    if let Ok(pgt) = transforms.get(p.parent()) {
                        gizmos.line(
                            pgt.translation(),
                            gt.translation(),
                            Color::srgb(0.3, 0.9, 1.0),
                        );
                    }
                }
                gizmos.sphere(
                    Isometry3d::from_translation(gt.translation()),
                    0.02,
                    Color::srgb(0.3, 0.9, 1.0),
                );
            }
        }
    }
}

// ============================================================ panel

const NAME_W: f32 = 230.0;
const RULER_H: f32 = 22.0;
const EVENTS_H: f32 = 18.0;
const ROW_H: f32 = 20.0;
const KEY_COLOR: Color32 = Color32::from_rgb(230, 200, 90);
const SEL_COLOR: Color32 = Color32::from_rgb(110, 190, 255);
const PLAYHEAD: Color32 = Color32::from_rgb(240, 80, 80);

/// The Animation tab.
pub fn panel_ui(world: &mut World, ui: &mut Ui) {
    let selected = primary_entity(world);
    let preview_root = world.resource::<AnimationPreview>().root;
    let root = preview_root.or(selected.map(|e| animated_root(world, e)));
    let mut mode = world.resource::<AnimationEditor>().mode;
    ui.horizontal(|ui| {
        ui.selectable_value(&mut mode, PanelMode::Timeline, format!("{i_timer}  Timeline", i_timer = crate::icons::TIMER));
        ui.selectable_value(&mut mode, PanelMode::StateMachine, format!("{i_git_fork}  State machine", i_git_fork = crate::icons::GIT_FORK));
        ui.separator();
        match root {
            Some(r) => {
                let name = world.get::<Name>(r).map(|n| n.as_str().to_string()).unwrap_or_else(|| "object".into());
                let has_animator = world.get::<Animator>(r).is_some();
                ui.label(RichText::new(format!("{i_target}  {name}", i_target = crate::icons::TARGET)).strong())
                    .on_hover_text("Animated root: the selected object or its nearest ancestor with an Animator. Track paths are relative to it.");
                if has_animator {
                    ui.weak("(Animator)");
                }
            }
            None => {
                ui.weak("Select an object to animate");
            }
        }
    });
    if mode != world.resource::<AnimationEditor>().mode {
        world.resource_mut::<AnimationEditor>().mode = mode;
    }
    ui.separator();
    match mode {
        PanelMode::Timeline => timeline_panel(world, ui, root, selected),
        PanelMode::StateMachine => match root {
            Some(r) => state_machine_panel(world, ui, r),
            None => {
                ui.weak("Select an object with an Animator (or add one).");
            }
        },
    }
}

fn clip_assets(world: &World) -> Vec<(AssetUuid, String)> {
    let Some(db) = world.get_resource::<crate::assets::AssetDatabase>() else {
        return Vec::new();
    };
    let mut v: Vec<_> = db
        .records()
        .filter(|r| r.kind == crate::assets::AssetKind::Animation)
        .map(|r| (r.uuid, r.path.clone()))
        .collect();
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

fn log_err(world: &World, r: Result<(), String>) {
    if let Err(e) = r {
        world.resource::<ConsoleLog>().error(e);
    }
}

#[allow(clippy::too_many_lines)]
fn timeline_panel(world: &mut World, ui: &mut Ui, root: Option<Entity>, selected: Option<Entity>) {
    let mut ed_clip = world.resource::<AnimationEditor>().clip;
    let manifest_path = |w: &World, id: AssetUuid| {
        w.resource::<becy_runtime::AssetManifest>()
            .path(id)
            .map(str::to_string)
    };
    let mut new_clip = false;
    let mut add_animator = false;
    let previewing = world.resource::<AnimationPreview>().is_active();
    let (mut time, mut playing, mut looping) = {
        let ed = world.resource::<AnimationEditor>();
        (ed.time, ed.playing, ed.looping)
    };
    let mut preview_on = previewing;
    let clip_list = clip_assets(world);
    let clip = ed_clip.and_then(|id| clips::clip(world, id).ok());
    let mut duration = clip.as_ref().map(|c| c.duration).unwrap_or(1.0);
    let mut key_transform_now = false;
    ui.horizontal(|ui| {
        let current = ed_clip
            .and_then(|id| manifest_path(world, id))
            .unwrap_or_else(|| "‹no clip›".into());
        egui::ComboBox::from_id_salt("anim_clip")
            .width(220.0)
            .selected_text(format!(
                "{i_film_strip}  {current}",
                i_film_strip = crate::icons::FILM_STRIP
            ))
            .show_ui(ui, |ui| {
                for (id, path) in &clip_list {
                    ui.selectable_value(&mut ed_clip, Some(*id), path);
                }
            });
        if ui
            .button("+ New clip")
            .on_hover_text("Create an animation clip in assets/animations")
            .clicked()
        {
            new_clip = true;
        }
        if let (Some(r), Some(_)) = (root, ed_clip) {
            if world.get::<Animator>(r).is_none()
                && ui
                    .button("Add Animator")
                    .on_hover_text("Play this clip on the object in Play mode")
                    .clicked()
            {
                add_animator = true;
            }
        }
        if clip.is_some() {
            ui.separator();
            ui.label("Length");
            ui.add(
                egui::DragValue::new(&mut duration)
                    .speed(0.01)
                    .range(0.05..=600.0)
                    .suffix(" s"),
            );
            let zoomed = world.resource::<AnimationEditor>().view.is_some();
            if ui
                .add_enabled(zoomed, egui::Button::new("Fit").small())
                .on_hover_text("Show the whole clip (⌘/Ctrl + wheel zooms, Shift + wheel pans)")
                .clicked()
            {
                world.resource_mut::<AnimationEditor>().view = None;
            }
        }
    });
    if new_clip {
        let name = root
            .and_then(|r| world.get::<Name>(r))
            .map(|n| n.as_str().to_string())
            .unwrap_or_else(|| "Clip".into());
        if let Some((_, id)) =
            clips::create_clip_asset(world, "animations", &name, &ClipDesc::default())
        {
            open_clip(world, id);
            return;
        }
    }
    if ed_clip != world.resource::<AnimationEditor>().clip {
        if let Some(id) = ed_clip {
            open_clip(world, id);
        }
        return;
    }
    if add_animator {
        if let (Some(r), Some(id)) = (root, ed_clip) {
            if let Some(eid) = world.get::<EditorId>(r).copied() {
                if let Ok(mut cmd) = SetComponent::typed(world, eid, Animator::single(id)) {
                    cmd.label = "Add Animator".into();
                    let _ = history::execute(world, cmd);
                }
            }
        }
    }
    let (Some(clip_id), Some(mut clip)) = (ed_clip, clip) else {
        ui.weak("Choose or create a clip. Clips are assets (.anim.ron): tracks of keyframes on any animatable field, plus events.");
        return;
    };
    if (duration - clip.duration).abs() > 1e-6 {
        let before = clip.clone();
        clip.duration = duration;
        {
            let r = edit_clip(world, clip_id, before, clip.clone(), "Clip length", true);
            log_err(world, r);
        }
    }

    // ---------------- transport
    let mut props_menu: Option<(Entity, String, String)> = None;
    ui.horizontal(|ui| {
        if ui.button(crate::icons::SKIP_BACK).on_hover_text("Go to start").clicked() {
            time = 0.0;
            preview_on = true;
        }
        let play_label = if playing { crate::icons::PAUSE } else { crate::icons::PLAY };
        if ui.button(play_label).on_hover_text("Play the clip in the scene view (preview)").clicked() {
            playing = !playing;
            preview_on = true;
        }
        if ui.button(crate::icons::SKIP_FORWARD).on_hover_text("Go to end").clicked() {
            time = clip.duration;
            preview_on = true;
        }
        ui.checkbox(&mut looping, "Loop");
        ui.add(egui::DragValue::new(&mut time).speed(0.01).range(0.0..=clip.duration).suffix(" s").max_decimals(3));
        let preview_text = if preview_on {
            RichText::new("Preview (on)").color(crate::theme::error()).strong()
        } else {
            RichText::new("Preview")
        };
        ui.toggle_value(&mut preview_on, preview_text)
            .on_hover_text("Pose the objects at the playhead. Ending the preview (or Play / Save) restores their values.");
        let mut rec = world.resource::<AnimationEditor>().record;
        let rec_text = if rec { RichText::new(format!("{i_record}  Record", i_record = crate::icons::RECORD)).color(crate::theme::error()).strong() } else { RichText::new(format!("{i_record}  Record", i_record = crate::icons::RECORD)) };
        if ui.toggle_value(&mut rec, rec_text).on_hover_text("While previewing, edits to the animated objects (move, rotate, Inspector) become keys at the playhead").changed() {
            world.resource_mut::<AnimationEditor>().record = rec;
            if rec {
                preview_on = true;
            }
        }
        ui.separator();
        let can_key = root.is_some() && selected.is_some();
        if ui
            .add_enabled(can_key, egui::Button::new("Key transform"))
            .on_hover_text("Key the selected object's position, rotation and scale at the playhead")
            .clicked()
        {
            key_transform_now = true;
        }
        if let Some(r) = root {
            ui.menu_button("+ Track", |ui| {
                // The root and its named descendants.
                let mut objects = vec![(r, String::new())];
                let mut i = 0;
                while i < objects.len() {
                    let (e, p) = objects[i].clone();
                    if let Some(ch) = world.get::<Children>(e) {
                        for c in ch.iter() {
                            if let Some(n) = world.get::<Name>(c) {
                                if world.get::<SceneObject>(c).is_some() || world.get::<becy_runtime::ModelContent>(c).is_some() {
                                    let path = if p.is_empty() { n.as_str().to_string() } else { format!("{p}/{}", n.as_str()) };
                                    objects.push((c, path));
                                }
                            }
                        }
                    }
                    i += 1;
                }
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    for (e, path) in objects {
                        let label = if path.is_empty() {
                            world.get::<Name>(e).map(|n| format!("{} (root)", n.as_str())).unwrap_or_else(|| "(root)".into())
                        } else {
                            path.clone()
                        };
                        ui.menu_button(label, |ui| {
                            for (comp, field, v) in animatable_properties(world, e) {
                                let text = if field.is_empty() {
                                    short(&comp).to_string()
                                } else {
                                    format!("{}.{field}", short(&comp))
                                };
                                if ui.button(format!("{text}  ({})", v.kind())).clicked() {
                                    props_menu = Some((e, comp, field));
                                    ui.close();
                                }
                            }
                        });
                    }
                });
            });
        }
    });
    if let Some((e, comp, field)) = props_menu {
        if let Some(r) = root {
            {
                let r = key_property(world, clip_id, r, e, &comp, &field, time);
                log_err(world, r);
            }
            clip = clips::clip(world, clip_id).unwrap_or(clip);
        }
    }
    if key_transform_now {
        if let (Some(r), Some(s)) = (root, selected) {
            {
                let r = key_transform(world, clip_id, r, s, time);
                log_err(world, r);
            }
            clip = clips::clip(world, clip_id).unwrap_or(clip);
        }
    }

    // ---------------- timeline canvas
    let rows = clip.tracks.len();
    let height = RULER_H + EVENTS_H + ROW_H * rows.max(1) as f32 + 6.0;
    let mut actions: Vec<TimelineAction> = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("timeline_scroll")
        .max_height((ui.available_height() - 110.0).max(80.0))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .show(ui, |ui| {
            let width = ui.available_width();
            let (resp, painter) =
                ui.allocate_painter(EVec2::new(width, height), Sense::click_and_drag());
            let rect = resp.rect;
            let x0 = rect.left() + NAME_W + 10.0;
            let x1 = rect.right() - 10.0;
            let dur = clip.duration.max(1e-3);
            // Zoom (⌘/Ctrl + wheel, around the cursor) and pan (Shift + wheel or horizontal scroll).
            let (mut vs, mut ve) = world
                .resource::<AnimationEditor>()
                .view
                .unwrap_or((0.0, dur));
            if resp.hovered() {
                let (scroll, zoom_mod, shift) = ui.input(|i| {
                    (
                        i.smooth_scroll_delta,
                        i.modifiers.command,
                        i.modifiers.shift,
                    )
                });
                let span = (ve - vs).max(1e-3);
                if zoom_mod && scroll.y != 0.0 {
                    let pivot = resp
                        .hover_pos()
                        .map(|p| vs + ((p.x - x0) / (x1 - x0)).clamp(0.0, 1.0) * span)
                        .unwrap_or((vs + ve) * 0.5);
                    let factor = (1.0 - scroll.y * 0.003).clamp(0.5, 2.0);
                    let new_span = (span * factor).clamp(0.02, dur);
                    vs = pivot - (pivot - vs) * new_span / span;
                    ve = vs + new_span;
                } else if shift && scroll.y != 0.0 || scroll.x != 0.0 {
                    let dx = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                    let shift_t = -dx / (x1 - x0) * span;
                    vs += shift_t;
                    ve += shift_t;
                }
                // Keep the window inside the clip.
                let span = (ve - vs).clamp(0.02, dur);
                vs = vs.clamp(0.0, (dur - span).max(0.0));
                ve = vs + span;
                let full = vs <= 1e-4 && (ve - dur).abs() <= 1e-4;
                world.resource_mut::<AnimationEditor>().view =
                    if full { None } else { Some((vs, ve)) };
            }
            let span = (ve - vs).max(1e-3);
            let t2x = |t: f32| x0 + (t - vs) / span * (x1 - x0);
            let x2t = |x: f32| (vs + (x - x0) / (x1 - x0) * span).clamp(0.0, dur);
            let painter = painter.with_clip_rect(rect);
            let visuals = ui.visuals().clone();
            painter.rect_filled(rect, 0.0, visuals.extreme_bg_color);
            // Ruler
            let px_per_s = (x1 - x0) / span;
            let step = [
                0.005, 0.01, 0.02, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0,
            ]
            .into_iter()
            .find(|s| s * px_per_s >= 55.0)
            .unwrap_or(60.0);
            let mut t = (vs / step).floor() * step;
            while t <= ve + 1e-4 {
                let x = t2x(t);
                painter.line_segment(
                    [
                        Pos2::new(x, rect.top() + RULER_H - 7.0),
                        Pos2::new(x, rect.bottom()),
                    ],
                    Stroke::new(1.0, visuals.faint_bg_color.gamma_multiply(1.6)),
                );
                painter.text(
                    Pos2::new(x + 2.0, rect.top() + 2.0),
                    egui::Align2::LEFT_TOP,
                    format!("{t:.2}"),
                    FontId::proportional(10.0),
                    visuals.weak_text_color(),
                );
                t += step;
            }
            painter.text(
                Pos2::new(rect.left() + 6.0, rect.top() + 3.0),
                egui::Align2::LEFT_TOP,
                "time (s)",
                FontId::proportional(11.0),
                visuals.weak_text_color(),
            );
            // Events row
            let ev_y = rect.top() + RULER_H;
            painter.text(
                Pos2::new(rect.left() + 6.0, ev_y + 2.0),
                egui::Align2::LEFT_TOP,
                "Events  (double-click to add)",
                FontId::proportional(11.0),
                visuals.weak_text_color(),
            );
            let sel_event = world.resource::<AnimationEditor>().selected_event;
            for (i, ev) in clip.events.iter().enumerate() {
                let x = t2x(ev.time);
                let c = if sel_event == Some(i) {
                    SEL_COLOR
                } else {
                    Color32::from_rgb(170, 140, 255)
                };
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(x - 5.0, ev_y + 3.0),
                        Pos2::new(x + 5.0, ev_y + 3.0),
                        Pos2::new(x, ev_y + 13.0),
                    ],
                    c,
                    Stroke::NONE,
                ));
                painter.text(
                    Pos2::new(x + 6.0, ev_y + 2.0),
                    egui::Align2::LEFT_TOP,
                    &ev.name,
                    FontId::proportional(10.0),
                    c,
                );
            }
            // Track rows
            let (sel_track, sel_key) = {
                let ed = world.resource::<AnimationEditor>();
                (ed.selected_track, ed.selected_key)
            };
            for (r, track) in clip.tracks.iter().enumerate() {
                let y = ev_y + EVENTS_H + r as f32 * ROW_H;
                let row =
                    Rect::from_min_size(Pos2::new(rect.left(), y), EVec2::new(rect.width(), ROW_H));
                if sel_track == Some(r) {
                    painter.rect_filled(row, 0.0, visuals.selection.bg_fill.gamma_multiply(0.35));
                } else if r % 2 == 1 {
                    painter.rect_filled(row, 0.0, visuals.faint_bg_color);
                }
                let missing =
                    root.is_none_or(|rt| resolve_path(world, rt, &track.target).is_none());
                let color = if missing {
                    Color32::from_rgb(220, 120, 90)
                } else {
                    visuals.text_color()
                };
                painter.text(
                    Pos2::new(rect.left() + 6.0, y + 3.0),
                    egui::Align2::LEFT_TOP,
                    track.label(),
                    FontId::proportional(11.5),
                    color,
                );
                // Row buttons, painted (the UI font has no diamond / cross glyphs): key now, delete track.
                let (kc, cy) = (Pos2::new(x0 - 38.0, y + ROW_H * 0.5), y + ROW_H * 0.5);
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        kc + EVec2::new(0.0, -5.0),
                        kc + EVec2::new(5.0, 0.0),
                        kc + EVec2::new(0.0, 5.0),
                        kc + EVec2::new(-5.0, 0.0),
                    ],
                    Color32::TRANSPARENT,
                    Stroke::new(1.3, KEY_COLOR),
                ));
                let xc = Pos2::new(x0 - 21.0, cy);
                let xs = Stroke::new(1.3, visuals.weak_text_color());
                painter.line_segment([xc + EVec2::new(-4.0, -4.0), xc + EVec2::new(4.0, 4.0)], xs);
                painter.line_segment([xc + EVec2::new(-4.0, 4.0), xc + EVec2::new(4.0, -4.0)], xs);
                for k in &track.keys {
                    let x = t2x(k.time);
                    let sel =
                        sel_key.is_some_and(|(st, stime)| st == r && (stime - k.time).abs() < 1e-5);
                    let c = if sel { SEL_COLOR } else { KEY_COLOR };
                    let cy = y + ROW_H * 0.5;
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(x, cy - 5.5),
                            Pos2::new(x + 5.5, cy),
                            Pos2::new(x, cy + 5.5),
                            Pos2::new(x - 5.5, cy),
                        ],
                        c,
                        Stroke::new(1.0, Color32::BLACK),
                    ));
                }
            }
            if rows == 0 {
                painter.text(
                    Pos2::new(rect.left() + 6.0, ev_y + EVENTS_H + 3.0),
                    egui::Align2::LEFT_TOP,
                    "No tracks: use Key transform or + Track",
                    FontId::proportional(11.5),
                    visuals.weak_text_color(),
                );
            }
            // Playhead
            let px = t2x(time);
            painter.line_segment(
                [Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())],
                Stroke::new(2.0, PLAYHEAD),
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(px - 6.0, rect.top()),
                    Pos2::new(px + 6.0, rect.top()),
                    Pos2::new(px, rect.top() + 9.0),
                ],
                PLAYHEAD,
                Stroke::NONE,
            ));

            // ---- interaction
            let shift = ui.input(|i| i.modifiers.shift);
            let snap = world.resource::<AnimationEditor>().snap;
            let snap_t = |t: f32| {
                if shift || snap <= 0.0 {
                    t
                } else {
                    (t / snap).round() * snap
                }
            };
            let row_at = |y: f32| -> Option<usize> {
                let r = ((y - (ev_y + EVENTS_H)) / ROW_H).floor();
                (r >= 0.0 && (r as usize) < rows).then_some(r as usize)
            };
            let key_hit = |r: usize, x: f32| {
                clip.tracks[r]
                    .keys
                    .iter()
                    .map(|k| k.time)
                    .find(|t| (t2x(*t) - x).abs() <= 6.0)
            };
            let event_hit = |x: f32| {
                clip.events
                    .iter()
                    .position(|e| (t2x(e.time) - x).abs() <= 6.0)
            };
            if let Some(p) = resp.interact_pointer_pos() {
                if resp.drag_started() || resp.clicked() || resp.double_clicked() {
                    let in_names = p.x < x0;
                    if p.y < ev_y {
                        actions.push(TimelineAction::StartDrag(Drag::Scrub));
                        actions.push(TimelineAction::SetTime(x2t(p.x)));
                    } else if p.y < ev_y + EVENTS_H {
                        match event_hit(p.x) {
                            Some(i) => {
                                actions.push(TimelineAction::SelectEvent(Some(i)));
                                actions.push(TimelineAction::StartDrag(Drag::Event {
                                    index: i,
                                    before: clip.clone(),
                                }));
                            }
                            None if resp.double_clicked() && !in_names => {
                                actions.push(TimelineAction::AddEvent(snap_t(x2t(p.x))))
                            }
                            None => actions.push(TimelineAction::SelectEvent(None)),
                        }
                    } else if let Some(r) = row_at(p.y) {
                        if in_names {
                            if resp.clicked() && p.x > x0 - 46.0 && p.x < x0 - 30.0 {
                                actions.push(TimelineAction::KeyTrack(r));
                            } else if resp.clicked() && p.x >= x0 - 28.0 && p.x < x0 - 12.0 {
                                actions.push(TimelineAction::DeleteTrack(r));
                            } else {
                                actions.push(TimelineAction::SelectTrack(r));
                            }
                        } else {
                            match key_hit(r, p.x) {
                                Some(kt) => {
                                    actions.push(TimelineAction::SelectKey(r, kt));
                                    if resp.drag_started() {
                                        actions.push(TimelineAction::StartDrag(Drag::Key {
                                            track: r,
                                            time: kt,
                                            before: clip.clone(),
                                        }));
                                    }
                                }
                                None if resp.double_clicked() => {
                                    actions.push(TimelineAction::KeyTrackAt(r, snap_t(x2t(p.x))))
                                }
                                None => {
                                    actions.push(TimelineAction::SelectTrack(r));
                                    actions.push(TimelineAction::SetTime(x2t(p.x)));
                                }
                            }
                        }
                    }
                }
                if resp.dragged() {
                    actions.push(TimelineAction::DragTo(x2t(p.x), snap_t(x2t(p.x))));
                }
            }
            if resp.drag_stopped() {
                actions.push(TimelineAction::EndDrag);
            }
            resp.context_menu(|ui| {
                if ui.button("Delete selected key").clicked() {
                    actions.push(TimelineAction::DeleteKey);
                    ui.close();
                }
                if ui.button("Delete selected event").clicked() {
                    actions.push(TimelineAction::DeleteEvent);
                    ui.close();
                }
                if ui.button("Add event at playhead").clicked() {
                    actions.push(TimelineAction::AddEvent(time));
                    ui.close();
                }
            });
        });

    // Apply UI state first (time, play, preview).
    {
        let mut ed = world.resource_mut::<AnimationEditor>();
        let changed = (ed.time - time).abs() > 1e-6;
        ed.time = time.clamp(0.0, clip.duration);
        ed.playing = playing;
        ed.looping = looping;
        if changed {
            world.resource_mut::<AnimationPreview>().dirty = true;
        }
    }
    for a in actions {
        run_timeline_action(world, a, clip_id, root);
    }
    match (preview_on, previewing, root) {
        (true, false, Some(r)) => start_preview(world, r),
        (false, true, _) => end_preview(world),
        _ => {}
    }
    if world.resource::<AnimationPreview>().is_active() {
        world.resource_mut::<AnimationPreview>().dirty = true;
    }

    // ---------------- curve + inspector
    let clip = clips::clip(world, clip_id).unwrap_or(clip);
    ui.separator();
    ui.horizontal_top(|ui| {
        let w = (ui.available_width() - 330.0).max(200.0);
        ui.allocate_ui(EVec2::new(w, 96.0), |ui| curve_view(world, ui, &clip));
        ui.separator();
        ui.vertical(|ui| key_inspector(world, ui, clip_id, &clip, root));
    });
    if let Some(problems) = problems_for(world, clip_id) {
        for p in problems {
            ui.colored_label(
                crate::theme::warning(),
                format!("{i_warning}  {p}", i_warning = crate::icons::WARNING),
            );
        }
    }
}

fn problems_for(world: &World, clip_id: AssetUuid) -> Option<Vec<String>> {
    let path = world
        .resource::<becy_runtime::AssetManifest>()
        .path(clip_id)?
        .to_string();
    let server = world.resource::<AssetServer>();
    let handle = server.get_handle::<ClipDesc>(path)?;
    world
        .resource::<becy_runtime::animation::ClipLibrary>()
        .problems
        .get(&handle.id())
        .cloned()
        .filter(|p| !p.is_empty())
}

enum TimelineAction {
    SetTime(f32),
    StartDrag(Drag),
    DragTo(f32, f32),
    EndDrag,
    SelectTrack(usize),
    SelectKey(usize, f32),
    SelectEvent(Option<usize>),
    KeyTrack(usize),
    KeyTrackAt(usize, f32),
    DeleteTrack(usize),
    DeleteKey,
    AddEvent(f32),
    DeleteEvent,
}

fn run_timeline_action(
    world: &mut World,
    a: TimelineAction,
    clip_id: AssetUuid,
    root: Option<Entity>,
) {
    match a {
        TimelineAction::SetTime(t) => {
            world.resource_mut::<AnimationEditor>().time = t;
            world.resource_mut::<AnimationPreview>().dirty = true;
        }
        TimelineAction::StartDrag(d) => world.resource_mut::<AnimationEditor>().drag = Some(d),
        TimelineAction::EndDrag => {
            world.resource_mut::<AnimationEditor>().drag = None;
            history::commit_gesture(world);
        }
        TimelineAction::DragTo(raw, snapped) => {
            let drag = world.resource::<AnimationEditor>().drag.clone();
            match drag {
                Some(Drag::Scrub) => {
                    world.resource_mut::<AnimationEditor>().time = raw;
                    world.resource_mut::<AnimationPreview>().dirty = true;
                }
                Some(Drag::Key {
                    track,
                    time,
                    before,
                }) => {
                    let mut after = before.clone();
                    let Some(k) = after
                        .tracks
                        .get_mut(track)
                        .and_then(|t| t.key_at(time, 1e-5).map(|k| (t, k)))
                    else {
                        return;
                    };
                    let (t, k) = k;
                    let new_time = snapped.clamp(0.0, before.duration);
                    // Don't stack two keys at one time.
                    if t.keys
                        .iter()
                        .enumerate()
                        .any(|(i, o)| i != k && (o.time - new_time).abs() < 1e-5)
                    {
                        return;
                    }
                    t.keys[k].time = new_time;
                    t.sort();
                    {
                        let r = edit_clip(world, clip_id, before, after, "Move key", true);
                        log_err(world, r);
                    }
                    world.resource_mut::<AnimationEditor>().selected_key = Some((track, new_time));
                }
                Some(Drag::Event { index, before }) => {
                    let mut after = before.clone();
                    if let Some(e) = after.events.get_mut(index) {
                        e.time = snapped.clamp(0.0, before.duration);
                    }
                    {
                        let r = edit_clip(world, clip_id, before, after, "Move event", true);
                        log_err(world, r);
                    }
                }
                _ => {}
            }
        }
        TimelineAction::SelectTrack(r) => {
            let mut ed = world.resource_mut::<AnimationEditor>();
            ed.selected_track = Some(r);
            ed.selected_key = None;
        }
        TimelineAction::SelectKey(r, t) => {
            let mut ed = world.resource_mut::<AnimationEditor>();
            ed.selected_track = Some(r);
            ed.selected_key = Some((r, t));
            ed.selected_event = None;
        }
        TimelineAction::SelectEvent(i) => {
            let mut ed = world.resource_mut::<AnimationEditor>();
            ed.selected_event = i;
            if i.is_some() {
                ed.selected_key = None;
            }
        }
        TimelineAction::KeyTrack(r) => {
            let t = world.resource::<AnimationEditor>().time;
            key_track(world, clip_id, root, r, t);
        }
        TimelineAction::KeyTrackAt(r, t) => key_track(world, clip_id, root, r, t),
        TimelineAction::DeleteTrack(r) => {
            let Ok(before) = clips::clip(world, clip_id) else {
                return;
            };
            let mut after = before.clone();
            if r < after.tracks.len() {
                after.tracks.remove(r);
            }
            {
                let r = edit_clip(world, clip_id, before, after, "Delete track", false);
                log_err(world, r);
            }
            let mut ed = world.resource_mut::<AnimationEditor>();
            ed.selected_track = None;
            ed.selected_key = None;
        }
        TimelineAction::DeleteKey => {
            let Some((r, t)) = world.resource::<AnimationEditor>().selected_key else {
                return;
            };
            let Ok(before) = clips::clip(world, clip_id) else {
                return;
            };
            let mut after = before.clone();
            if let Some(track) = after.tracks.get_mut(r) {
                track.keys.retain(|k| (k.time - t).abs() > 1e-5);
                if track.keys.is_empty() {
                    after.tracks.remove(r);
                }
            }
            {
                let r = edit_clip(world, clip_id, before, after, "Delete key", false);
                log_err(world, r);
            }
            world.resource_mut::<AnimationEditor>().selected_key = None;
        }
        TimelineAction::AddEvent(t) => {
            let Ok(before) = clips::clip(world, clip_id) else {
                return;
            };
            let mut after = before.clone();
            let n = after.events.len() + 1;
            after.events.push(ClipEvent {
                time: t,
                name: format!("event{n}"),
            });
            after.events.sort_by(|a, b| a.time.total_cmp(&b.time));
            let idx = after
                .events
                .iter()
                .position(|e| e.name == format!("event{n}"));
            {
                let r = edit_clip(world, clip_id, before, after, "Add event", false);
                log_err(world, r);
            }
            world.resource_mut::<AnimationEditor>().selected_event = idx;
        }
        TimelineAction::DeleteEvent => {
            let Some(i) = world.resource::<AnimationEditor>().selected_event else {
                return;
            };
            let Ok(before) = clips::clip(world, clip_id) else {
                return;
            };
            let mut after = before.clone();
            if i < after.events.len() {
                after.events.remove(i);
            }
            {
                let r = edit_clip(world, clip_id, before, after, "Delete event", false);
                log_err(world, r);
            }
            world.resource_mut::<AnimationEditor>().selected_event = None;
        }
    }
    world.resource_mut::<AnimationPreview>().dirty = true;
}

/// Key a track's property with the object's current value at `t`.
fn key_track(world: &mut World, clip_id: AssetUuid, root: Option<Entity>, r: usize, t: f32) {
    let Some(root) = root else { return };
    let Ok(clip) = clips::clip(world, clip_id) else {
        return;
    };
    let Some(track) = clip.tracks.get(r).cloned() else {
        return;
    };
    let Some(e) = resolve_path(world, root, &track.target) else {
        return world.resource::<ConsoleLog>().error(format!(
            "No object at '{}' below the animated root",
            track.target
        ));
    };
    {
        let r = key_property(world, clip_id, root, e, &track.component, &track.field, t);
        log_err(world, r);
    }
    world.resource_mut::<AnimationEditor>().selected_key = Some((r, t));
}

/// Value curves of the selected track (one line per channel).
fn curve_view(world: &mut World, ui: &mut Ui, clip: &ClipDesc) {
    let (sel, time) = {
        let ed = world.resource::<AnimationEditor>();
        (ed.selected_track, ed.time)
    };
    let (resp, painter) =
        ui.allocate_painter(EVec2::new(ui.available_width(), 92.0), Sense::hover());
    let rect = resp.rect;
    let visuals = ui.visuals().clone();
    painter.rect_filled(
        rect,
        crate::design::radius::CORNER as f32,
        visuals.extreme_bg_color,
    );
    let Some(track) = sel.and_then(|i| clip.tracks.get(i)) else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Select a track to see its curves",
            FontId::proportional(12.0),
            visuals.weak_text_color(),
        );
        return;
    };
    let Some(first) = track.keys.first() else {
        return;
    };
    let names = first.value.channel_names();
    let n = 160;
    let dur = clip.duration.max(1e-3);
    let samples: Vec<Vec<f32>> = (0..=n)
        .map(|i| {
            track
                .sample(dur * i as f32 / n as f32)
                .map(|v| v.channels())
                .unwrap_or_default()
        })
        .collect();
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for s in &samples {
        for v in s {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
    }
    if (hi - lo).abs() < 1e-4 {
        lo -= 1.0;
        hi += 1.0;
    }
    let pad = (hi - lo) * 0.1;
    let (lo, hi) = (lo - pad, hi + pad);
    let inner = rect.shrink2(EVec2::new(36.0, 8.0));
    let pos = |t: f32, v: f32| {
        Pos2::new(
            inner.left() + t / dur * inner.width(),
            inner.bottom() - (v - lo) / (hi - lo) * inner.height(),
        )
    };
    painter.text(
        Pos2::new(rect.left() + 2.0, inner.top()),
        egui::Align2::LEFT_TOP,
        format!("{hi:.2}"),
        FontId::proportional(9.5),
        visuals.weak_text_color(),
    );
    painter.text(
        Pos2::new(rect.left() + 2.0, inner.bottom()),
        egui::Align2::LEFT_BOTTOM,
        format!("{lo:.2}"),
        FontId::proportional(9.5),
        visuals.weak_text_color(),
    );
    let colors = [
        Color32::from_rgb(235, 90, 90),
        Color32::from_rgb(110, 210, 110),
        Color32::from_rgb(100, 150, 255),
        Color32::from_rgb(200, 200, 200),
    ];
    for (c, name) in names.iter().enumerate() {
        let pts: Vec<Pos2> = samples
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.get(c).map(|v| pos(dur * i as f32 / n as f32, *v)))
            .collect();
        painter.add(egui::Shape::line(
            pts,
            Stroke::new(1.6, colors[c % colors.len()]),
        ));
        painter.text(
            Pos2::new(inner.right() - 70.0 + c as f32 * 16.0, rect.top() + 2.0),
            egui::Align2::LEFT_TOP,
            *name,
            FontId::proportional(10.0),
            colors[c % colors.len()],
        );
        for k in &track.keys {
            if let Some(v) = k.value.channels().get(c) {
                painter.circle_filled(pos(k.time, *v), 3.0, colors[c % colors.len()]);
            }
        }
    }
    let x = pos(time, lo).x;
    painter.line_segment(
        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
        Stroke::new(1.0, PLAYHEAD),
    );
    painter.text(
        Pos2::new(inner.left(), rect.top() + 2.0),
        egui::Align2::LEFT_TOP,
        track.label(),
        FontId::proportional(10.5),
        visuals.text_color(),
    );
}

/// The selected key's or event's settings.
fn key_inspector(
    world: &mut World,
    ui: &mut Ui,
    clip_id: AssetUuid,
    clip: &ClipDesc,
    _root: Option<Entity>,
) {
    let (sel_key, sel_event) = {
        let ed = world.resource::<AnimationEditor>();
        (ed.selected_key, ed.selected_event)
    };
    ui.set_width(310.0);
    if let Some(i) = sel_event.filter(|i| *i < clip.events.len()) {
        ui.label(RichText::new("Event").strong());
        let mut ev = clip.events[i].clone();
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("Name");
            changed |= ui.text_edit_singleline(&mut ev.name).changed();
        });
        ui.horizontal(|ui| {
            ui.label("Time");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut ev.time)
                        .speed(0.01)
                        .range(0.0..=clip.duration)
                        .suffix(" s"),
                )
                .changed();
        });
        ui.weak("Fires AnimationMarker / AnimationEventFired in Play mode.");
        let delete = ui.button("Delete event").clicked();
        if changed {
            let mut after = clip.clone();
            after.events[i] = ev;
            {
                let r = edit_clip(world, clip_id, clip.clone(), after, "Edit event", true);
                log_err(world, r);
            }
        }
        if delete {
            run_timeline_action(world, TimelineAction::DeleteEvent, clip_id, None);
        }
        return;
    }
    let Some((r, t)) = sel_key else {
        ui.weak("Click a key to edit it. The outlined diamond on a track row keys its current value; the cross deletes the track.\nDouble-click a track row to add a key there, or the events row to add an event.\nDrag keys to retime them (Shift: no snapping).");
        return;
    };
    let Some(k) = clip.tracks.get(r).and_then(|tr| tr.key_at(t, 1e-5)) else {
        return;
    };
    let mut key = clip.tracks[r].keys[k];
    ui.label(RichText::new(format!("Key · {}", clip.tracks[r].label())).strong());
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("Time");
        changed |= ui
            .add(
                egui::DragValue::new(&mut key.time)
                    .speed(0.01)
                    .range(0.0..=clip.duration)
                    .suffix(" s"),
            )
            .changed();
    });
    ui.horizontal(|ui| {
        ui.label("Interpolation");
        egui::ComboBox::from_id_salt("key_interp")
            .selected_text(key.interpolation.label())
            .show_ui(ui, |ui| {
                for i in Interpolation::ALL {
                    // Picking Bézier again keeps the current handles.
                    if ui
                        .selectable_label(key.interpolation.same_kind(i), i.label())
                        .clicked()
                        && !key.interpolation.same_kind(i)
                    {
                        key.interpolation = i;
                        changed = true;
                    }
                }
            });
    });
    if let Interpolation::Bezier { x1, y1, x2, y2 } = &mut key.interpolation {
        changed |= bezier_editor(ui, x1, y1, x2, y2);
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    {
        let registry = registry.read();
        let cx = ReflectCx::new(&registry, &[], &[]);
        // The value's own editor (vector drags, colour picker, Euler angles…).
        let inner_changed = match &mut key.value {
            KeyValue::F32(v) => ui.add(egui::DragValue::new(v).speed(0.01)).changed(),
            other => {
                let mut boxed: Box<dyn PartialReflect> = match other {
                    KeyValue::Vec2(v) => Box::new(*v),
                    KeyValue::Vec3(v) => Box::new(*v),
                    KeyValue::Vec4(v) => Box::new(*v),
                    KeyValue::Quat(v) => Box::new(*v),
                    KeyValue::Color(v) => Box::new(*v),
                    KeyValue::F32(_) => unreachable!(),
                };
                let ch = crate::ui::reflect_ui::edit(
                    ui,
                    boxed.as_mut(),
                    &cx,
                    egui::Id::new(("key_value", r, k)),
                );
                if ch {
                    if let Some(v) = KeyValue::read(boxed.as_ref()) {
                        *other = v;
                    }
                }
                ch
            }
        };
        changed |= inner_changed;
    }
    let delete = ui.button("Delete key").clicked();
    if changed {
        let mut after = clip.clone();
        let tr = &mut after.tracks[r];
        if tr
            .keys
            .iter()
            .enumerate()
            .all(|(i, o)| i == k || (o.time - key.time).abs() > 1e-5)
        {
            tr.keys[k] = key;
            tr.sort();
            {
                let r = edit_clip(world, clip_id, clip.clone(), after, "Edit key", true);
                log_err(world, r);
            }
            world.resource_mut::<AnimationEditor>().selected_key = Some((r, key.time));
        }
    }
    if delete {
        run_timeline_action(world, TimelineAction::DeleteKey, clip_id, None);
    }
}

// ============================================================ state machine

const NODE_SIZE: EVec2 = EVec2::new(150.0, 44.0);
const ANY_POS: EVec2 = EVec2::new(20.0, 20.0);

/// Undoable edit of the Animator (continuous edits merge).
fn set_animator(world: &mut World, root: Entity, after: Animator, label: &str, gesture: bool) {
    let Some(id) = world.get::<EditorId>(root).copied() else {
        return;
    };
    match SetComponent::typed(world, id, after) {
        Ok(mut cmd) => {
            cmd.label = label.into();
            let r = if gesture {
                history::execute_gesture(world, cmd)
            } else {
                history::execute(world, cmd)
            };
            {
                let r = r;
                log_err(world, r);
            }
        }
        Err(e) => world.resource::<ConsoleLog>().error(e),
    }
}

/// Shared controller status: which asset this animator uses (edits are saved
/// to it and reach every object using it), or a button to make one.
fn controller_bar(world: &mut World, ui: &mut Ui, root: Entity) {
    let Some(animator) = world.get::<Animator>(root).cloned() else {
        return;
    };
    let path = animator.controller.and_then(|id| {
        world
            .resource::<becy_runtime::AssetManifest>()
            .path(id)
            .map(str::to_string)
    });
    ui.horizontal(|ui| {
        match &path {
            Some(p) => {
                let users = world.query::<&Animator>().iter(world).filter(|a| a.controller == animator.controller).count();
                ui.label(RichText::new(format!("{i_link}  Shared controller: {p}", i_link = crate::icons::LINK)).color(crate::theme::info())).on_hover_text(format!("Used by {users} object(s). Edits here are saved to the asset and apply to all of them."));
                if ui.small_button("Detach").on_hover_text("Keep this state machine on this object only").clicked() {
                    let mut a = animator.clone();
                    a.controller = None;
                    set_animator(world, root, a, "Detach controller", false);
                }
            }
            None => {
                if ui.small_button("Save as shared controller…").on_hover_text("Write this state machine to assets/animations/<name>.controller.ron so other objects can use it").clicked() {
                    let name = world.get::<Name>(root).map(|n| n.as_str().to_string()).unwrap_or_else(|| "Animator".into());
                    match create_controller_asset(world, "animations", &name, &animator) {
                        Ok(id) => {
                            let mut a = animator.clone();
                            a.controller = Some(id);
                            set_animator(world, root, a, "Use shared controller", false);
                        }
                        Err(e) => world.resource::<ConsoleLog>().error(format!("Save controller: {e}")),
                    }
                }
            }
        }
    });
}

/// Write `animator`'s state machine to a new `.controller.ron` asset.
pub fn create_controller_asset(
    world: &mut World,
    folder: &str,
    stem: &str,
    animator: &Animator,
) -> Result<AssetUuid, String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let text = becy_runtime::animation::controller_to_ron(animator, &registry.read())?;
    let root = world
        .resource::<crate::assets::AssetPipeline>()
        .assets_dir
        .clone();
    let mut n = 0;
    let rel = loop {
        let name = if n == 0 {
            format!("{stem}.{}", becy_runtime::animation::CONTROLLER_EXTENSION)
        } else {
            format!(
                "{stem} {n}.{}",
                becy_runtime::animation::CONTROLLER_EXTENSION
            )
        };
        let rel = format!("{folder}/{name}");
        if !root.join(&rel).exists() {
            break rel;
        }
        n += 1;
    };
    let abs = root.join(&rel);
    if let Some(d) = abs.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    becy_runtime::fsio::write_durable(&abs, text).map_err(|e| e.to_string())?;
    let uuid = uuid::Uuid::new_v4();
    crate::assets::db::write_meta(
        &abs,
        &crate::assets::db::AssetMeta {
            uuid,
            importer: "data".into(),
            settings: Default::default(),
        },
    )?;
    world
        .resource_mut::<crate::assets::AssetPipeline>()
        .mark_dirty();
    let (a, b) = uuid.as_u64_pair();
    let id = AssetUuid(a, b);
    world
        .resource_mut::<becy_runtime::AssetManifest>()
        .paths
        .insert(id, rel.clone());
    world
        .resource::<ConsoleLog>()
        .info(format!("Created shared controller {rel}"));
    Ok(id)
}

/// Save edited state machines back to their shared controller (Edit mode).
fn write_back_controllers(
    world: &mut World,
    mut last: Local<std::collections::HashMap<AssetUuid, String>>,
) {
    if !crate::ops::is_editing(world) {
        return;
    }
    let changed: Vec<Animator> = world
        .query_filtered::<&Animator, Changed<Animator>>()
        .iter(world)
        .filter(|a| a.controller.is_some())
        .cloned()
        .collect();
    if changed.is_empty() {
        return;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    for a in changed {
        let id = a.controller.unwrap();
        let Some(path) = world
            .resource::<becy_runtime::AssetManifest>()
            .path(id)
            .map(str::to_string)
        else {
            continue;
        };
        let Ok(text) = becy_runtime::animation::controller_to_ron(&a, &registry.read()) else {
            continue;
        };
        if last.get(&id) == Some(&text) {
            continue;
        }
        let abs = world
            .resource::<crate::assets::AssetPipeline>()
            .assets_dir
            .join(&path);
        // Only write when the file differs (the asset sync copies it back unchanged).
        if std::fs::read_to_string(&abs).ok().as_deref() != Some(text.as_str()) {
            if let Err(e) = becy_runtime::fsio::write_atomic(&abs, &text) {
                world
                    .resource::<ConsoleLog>()
                    .error(format!("Saving {path}: {e}"));
                continue;
            }
        }
        last.insert(id, text);
    }
}

/// Rename a state and every transition that refers to it.
pub fn rename_state(animator: &mut Animator, index: usize, new_name: &str) {
    let old = animator.states[index].name.clone();
    animator.states[index].name = new_name.to_string();
    for t in &mut animator.transitions {
        if t.from == old {
            t.from = new_name.to_string();
        }
        if t.to == old {
            t.to = new_name.to_string();
        }
    }
    if animator.default_state == old {
        animator.default_state = new_name.to_string();
    }
}

/// Remove a state and its transitions.
pub fn delete_state(animator: &mut Animator, index: usize) {
    let name = animator.states.remove(index).name;
    animator
        .transitions
        .retain(|t| t.from != name && t.to != name);
    if animator.default_state == name {
        animator.default_state = animator
            .states
            .first()
            .map(|s| s.name.clone())
            .unwrap_or_default();
    }
}

fn unique_state_name(animator: &Animator, base: &str) -> String {
    let mut name = base.to_string();
    let mut i = 2;
    while animator.state_index(&name).is_some() {
        name = format!("{base} {i}");
        i += 1;
    }
    name
}

#[allow(clippy::too_many_lines)]
fn state_machine_panel(world: &mut World, ui: &mut Ui, root: Entity) {
    let Some(animator) = world.get::<Animator>(root).cloned() else {
        ui.weak("This object has no Animator.");
        if ui.button("Add Animator").clicked() {
            if let Some(id) = world.get::<EditorId>(root).copied() {
                let clip = world.resource::<AnimationEditor>().clip;
                let a = match clip {
                    Some(c) => Animator::single(c),
                    None => Animator {
                        states: vec![AnimState {
                            name: "Idle".into(),
                            ..default()
                        }],
                        ..default()
                    },
                };
                if let Ok(mut cmd) = SetComponent::typed(world, id, a) {
                    cmd.label = "Add Animator".into();
                    let _ = history::execute(world, cmd);
                }
            }
        }
        return;
    };
    controller_bar(world, ui, root);
    let live = world.get::<AnimatorState>(root).map(|s| {
        (
            s.current,
            s.fade_progress(),
            s.state_time,
            s.problems.clone(),
        )
    });
    let playing = !crate::ops::is_editing(world);
    let (sel, pan) = {
        let ed = world.resource::<AnimationEditor>();
        (ed.sm, ed.sm_pan)
    };
    let mut new_sel = sel;
    let mut new_pan = pan;
    let mut edited: Option<(Animator, &'static str, bool)> = None;
    let mut drag_cmd: Option<Drag> = None;
    let mut end_drag = false;

    ui.horizontal_top(|ui| {
        // ---------------- canvas
        let canvas_w = (ui.available_width() - 340.0).max(300.0);
        let canvas_h = ui.available_height().max(200.0);
        let (resp, painter) = ui.allocate_painter(EVec2::new(canvas_w, canvas_h), Sense::click_and_drag());
        let rect = resp.rect;
        let visuals = ui.visuals().clone();
        painter.rect_filled(rect, crate::design::radius::CORNER as f32, visuals.extreme_bg_color);
        let origin = rect.min.to_vec2() + pan + EVec2::new(20.0, 70.0);
        let node_rect = |s: &AnimState| Rect::from_min_size(Pos2::new(s.editor_position.x, s.editor_position.y) + origin, NODE_SIZE);
        let any_rect = Rect::from_min_size(rect.min + ANY_POS, EVec2::new(90.0, 26.0));
        let painter = painter.with_clip_rect(rect);
        // Grid
        let step = 40.0;
        let mut gx = rect.left() + (pan.x.rem_euclid(step));
        while gx < rect.right() {
            painter.line_segment([Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())], Stroke::new(1.0, visuals.faint_bg_color));
            gx += step;
        }
        let mut gy = rect.top() + (pan.y.rem_euclid(step));
        while gy < rect.bottom() {
            painter.line_segment([Pos2::new(rect.left(), gy), Pos2::new(rect.right(), gy)], Stroke::new(1.0, visuals.faint_bg_color));
            gy += step;
        }
        // "Any state" node
        let any_used = animator.transitions.iter().any(|t| t.from == ANY_STATE);
        painter.rect_filled(any_rect, crate::design::radius::CORNER as f32, Color32::from_rgb(60, 80, 70));
        painter.text(
            any_rect.center(),
            egui::Align2::CENTER_CENTER,
            "Any State",
            FontId::proportional(11.0),
            if any_used { Color32::WHITE } else { visuals.weak_text_color() },
        );
        // Transitions
        let center_of = |name: &str| -> Option<Pos2> {
            if name == ANY_STATE {
                return Some(any_rect.center());
            }
            animator.states.iter().find(|s| s.name == name).map(|s| node_rect(s).center())
        };
        let mut arrow_hits: Vec<(usize, Pos2, Pos2)> = Vec::new();
        for (i, t) in animator.transitions.iter().enumerate() {
            let (Some(a), Some(b)) = (center_of(&t.from), center_of(&t.to)) else { continue };
            let dir = (b - a).normalized();
            let side = EVec2::new(-dir.y, dir.x) * 7.0; // two-way transitions don't overlap
            let (a, b) = (a + side, b + side);
            let selected = sel == SmSelection::Transition(i);
            let color = if selected { SEL_COLOR } else { Color32::from_gray(190) };
            painter.line_segment([a, b], Stroke::new(if selected { 2.5 } else { 1.5 }, color));
            let mid = a + (b - a) * 0.5;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    mid + dir * 7.0,
                    mid - dir * 5.0 + EVec2::new(-dir.y, dir.x) * 5.0,
                    mid - dir * 5.0 - EVec2::new(-dir.y, dir.x) * 5.0,
                ],
                color,
                Stroke::NONE,
            ));
            arrow_hits.push((i, a, b));
        }
        // States
        for (i, s) in animator.states.iter().enumerate() {
            let r = node_rect(s);
            let is_default = animator.default_index() == Some(i);
            let is_live = live.as_ref().is_some_and(|l| l.0 == Some(i)) && playing;
            let fill = if is_live { Color32::from_rgb(50, 110, 60) } else { Color32::from_rgb(55, 60, 72) };
            painter.rect_filled(r, crate::design::radius::CORNER as f32, fill);
            let border = if sel == SmSelection::State(i) {
                Stroke::new(2.5, SEL_COLOR)
            } else if is_default {
                Stroke::new(2.0, Color32::from_rgb(240, 160, 60))
            } else {
                Stroke::new(1.0, Color32::from_gray(90))
            };
            painter.rect_stroke(r, 6.0, border, egui::StrokeKind::Inside);
            painter.text(
                r.center() - EVec2::new(0.0, 6.0),
                egui::Align2::CENTER_CENTER,
                &s.name,
                FontId::proportional(13.0),
                Color32::WHITE,
            );
            let sub = match &s.motion {
                Motion::Clip(c) => c
                    .clip
                    .and_then(|id| world.resource::<becy_runtime::AssetManifest>().path(id))
                    .map(|p| p.rsplit('/').next().unwrap_or(p).to_string())
                    .unwrap_or_else(|| "‹no clip›".into()),
                Motion::Blend1D { parameter, points } => format!("blend by {parameter} ({})", points.len()),
                Motion::Blend2D { x_parameter, y_parameter, points } => format!("blend by {x_parameter}, {y_parameter} ({})", points.len()),
            };
            painter.text(
                r.center() + EVec2::new(0.0, 10.0),
                egui::Align2::CENTER_CENTER,
                sub,
                FontId::proportional(10.0),
                Color32::from_gray(185),
            );
            if is_live {
                if let Some((_, fade, t, _)) = &live {
                    let prog = Rect::from_min_size(Pos2::new(r.left() + 4.0, r.bottom() - 5.0), EVec2::new((r.width() - 8.0) * fade.clamp(0.0, 1.0), 3.0));
                    painter.rect_filled(prog, 1.0, Color32::from_rgb(120, 230, 130));
                    painter.text(
                        Pos2::new(r.right() - 4.0, r.top() + 3.0),
                        egui::Align2::RIGHT_TOP,
                        format!("{t:.1}s"),
                        FontId::proportional(9.0),
                        Color32::from_gray(210),
                    );
                }
            }
        }
        painter.text(
            Pos2::new(rect.right() - 6.0, rect.bottom() - 4.0),
            egui::Align2::RIGHT_BOTTOM,
            "drag nodes · drag empty space to pan · right-click for actions · orange border = default state",
            FontId::proportional(10.0),
            visuals.weak_text_color(),
        );

        // ---- interaction
        let hit_state = |p: Pos2| animator.states.iter().position(|s| node_rect(s).contains(p));
        let hit_arrow = |p: Pos2| {
            arrow_hits
                .iter()
                .find(|(_, a, b)| {
                    let ab = *b - *a;
                    let t = ((p - *a).dot(ab) / ab.length_sq().max(1e-3)).clamp(0.0, 1.0);
                    (*a + ab * t - p).length() < 6.0
                })
                .map(|(i, _, _)| *i)
        };
        if let Some(p) = resp.interact_pointer_pos() {
            if resp.drag_started() {
                match hit_state(p) {
                    Some(i) => {
                        new_sel = SmSelection::State(i);
                        drag_cmd = Some(Drag::Node { state: i });
                    }
                    None => drag_cmd = Some(Drag::Pan),
                }
            } else if resp.clicked() || resp.secondary_clicked() {
                new_sel = match (hit_state(p), hit_arrow(p)) {
                    (Some(i), _) => SmSelection::State(i),
                    (None, Some(t)) => SmSelection::Transition(t),
                    _ if resp.secondary_clicked() => sel,
                    _ => SmSelection::None,
                };
            }
        }
        if resp.dragged() {
            let delta = resp.drag_delta();
            match world.resource::<AnimationEditor>().drag.clone() {
                Some(Drag::Node { state }) => {
                    let mut after = world.get::<Animator>(root).cloned().unwrap_or(animator.clone());
                    if let Some(s) = after.states.get_mut(state) {
                        s.editor_position += Vec2::new(delta.x, delta.y);
                        edited = Some((after, "Move state", true));
                    }
                }
                Some(Drag::Pan) => new_pan += delta,
                _ => {}
            }
        }
        if resp.drag_stopped() {
            end_drag = true;
        }
        let pointer = resp.hover_pos();
        resp.context_menu(|ui| {
            let at = pointer.map(|p| p - origin.to_pos2()).unwrap_or(EVec2::new(40.0, 40.0));
            match new_sel {
                SmSelection::State(i) if i < animator.states.len() => {
                    let name = animator.states[i].name.clone();
                    ui.label(RichText::new(&name).strong());
                    if ui.button("Set as default state").clicked() {
                        let mut a = animator.clone();
                        a.default_state = name.clone();
                        edited = Some((a, "Set default state", false));
                        ui.close();
                    }
                    ui.menu_button("Add transition to", |ui| {
                        for target in animator.states.iter().filter(|s| s.name != name) {
                            if ui.button(&target.name).clicked() {
                                let mut a = animator.clone();
                                a.transitions.push(Transition {
                                    from: name.clone(),
                                    to: target.name.clone(),
                                    ..default()
                                });
                                new_sel = SmSelection::Transition(a.transitions.len() - 1);
                                edited = Some((a, "Add transition", false));
                                ui.close();
                            }
                        }
                    });
                    if ui.button("Add transition from Any State").clicked() {
                        let mut a = animator.clone();
                        a.transitions.push(Transition {
                            from: ANY_STATE.into(),
                            to: name.clone(),
                            ..default()
                        });
                        new_sel = SmSelection::Transition(a.transitions.len() - 1);
                        edited = Some((a, "Add transition", false));
                        ui.close();
                    }
                    if ui.button("Delete state").clicked() {
                        let mut a = animator.clone();
                        delete_state(&mut a, i);
                        new_sel = SmSelection::None;
                        edited = Some((a, "Delete state", false));
                        ui.close();
                    }
                }
                SmSelection::Transition(i) if i < animator.transitions.len() => {
                    if ui.button("Delete transition").clicked() {
                        let mut a = animator.clone();
                        a.transitions.remove(i);
                        new_sel = SmSelection::None;
                        edited = Some((a, "Delete transition", false));
                        ui.close();
                    }
                }
                _ => {}
            }
            ui.separator();
            for (label, blend) in [("Add state", false), ("Add blend state", true)] {
                if ui.button(label).clicked() {
                    let mut a = animator.clone();
                    let name = unique_state_name(&a, if blend { "Blend" } else { "State" });
                    let motion = if blend {
                        Motion::Blend1D {
                            parameter: a
                                .parameters
                                .iter()
                                .find(|p| matches!(p.default, ParamValue::Float(_)))
                                .map(|p| p.name.clone())
                                .unwrap_or_else(|| "speed".into()),
                            points: Vec::new(),
                        }
                    } else {
                        Motion::Clip(ClipRef {
                            clip: world.resource::<AnimationEditor>().clip,
                            index: 0,
                        })
                    };
                    a.states.push(AnimState {
                        name,
                        motion,
                        editor_position: Vec2::new(at.x, at.y),
                        ..default()
                    });
                    new_sel = SmSelection::State(a.states.len() - 1);
                    edited = Some((a, "Add state", false));
                    ui.close();
                }
            }
        });

        // ---------------- side panel
        ui.separator();
        ui.vertical(|ui| {
            ui.set_width(330.0);
            egui::ScrollArea::vertical().id_salt("sm_side").show(ui, |ui| {
                let registry = world.resource::<AppTypeRegistry>().clone();
                let registry = registry.read();
                let assets = crate::ui::inspector::asset_entries(world);
                let cx = ReflectCx::new(&registry, &[], &assets);
                if let Some((_, _, _, problems)) = &live {
                    for p in problems {
                        ui.colored_label(crate::theme::warning(), format!("{i_warning}  {p}", i_warning = crate::icons::WARNING));
                    }
                }
                match new_sel {
                    SmSelection::State(i) if i < animator.states.len() => {
                        ui.label(RichText::new("State").strong());
                        let mut s = animator.states[i].clone();
                        let old_name = s.name.clone();
                        if edit_default(ui, &mut s, &cx, egui::Id::new(("sm_state", i))) {
                            let mut a = animator.clone();
                            if s.name != old_name && !s.name.is_empty() && a.state_index(&s.name).is_none() {
                                rename_state(&mut a, i, &s.name);
                            }
                            let name = a.states[i].name.clone();
                            a.states[i] = AnimState { name, ..s };
                            edited = Some((a, "Edit state", true));
                        }
                    }
                    SmSelection::Transition(i) if i < animator.transitions.len() => {
                        ui.label(RichText::new("Transition").strong());
                        ui.weak("from/to are state names; * = any state. Exit time is in plays of the source clip (1 = once).");
                        let mut t = animator.transitions[i].clone();
                        if edit_default(ui, &mut t, &cx, egui::Id::new(("sm_tr", i))) {
                            let mut a = animator.clone();
                            a.transitions[i] = t;
                            edited = Some((a, "Edit transition", true));
                        }
                    }
                    _ => {
                        ui.weak("Select a state or transition to edit it.");
                    }
                }
                ui.separator();
                ui.label(RichText::new("Parameters").strong());
                let mut params = animator.parameters.clone();
                if edit_default(ui, &mut params, &cx, egui::Id::new("sm_params")) {
                    let mut a = animator.clone();
                    a.parameters = params;
                    edited = Some((a, "Edit parameters", true));
                }
                if ui.small_button("+ Parameter").clicked() {
                    let mut a = animator.clone();
                    a.parameters.push(AnimParam {
                        name: format!("param{}", a.parameters.len() + 1),
                        default: ParamValue::Float(0.0),
                    });
                    edited = Some((a, "Add parameter", false));
                }
            });
            // Live parameter controls while playing.
            if playing {
                ui.separator();
                ui.label(RichText::new("Live").strong().color(crate::theme::success()));
                if let Some(mut st) = world.get_mut::<AnimatorState>(root) {
                    for p in &animator.parameters {
                        ui.horizontal(|ui| {
                            ui.label(&p.name);
                            match p.default {
                                ParamValue::Float(_) => {
                                    let mut v = st.float(&p.name);
                                    if ui.add(egui::DragValue::new(&mut v).speed(0.02)).changed() {
                                        st.set_float(&p.name, v);
                                    }
                                }
                                ParamValue::Bool(_) => {
                                    let mut v = st.bool(&p.name);
                                    if ui.checkbox(&mut v, "").changed() {
                                        st.set_bool(&p.name, v);
                                    }
                                }
                                ParamValue::Trigger => {
                                    if ui.button("Fire").clicked() {
                                        st.trigger(&p.name);
                                    }
                                }
                            }
                        });
                    }
                }
            }
        });
    });

    if let Some(d) = drag_cmd {
        world.resource_mut::<AnimationEditor>().drag = Some(d);
    }
    if let Some((a, label, gesture)) = edited {
        if a != animator {
            set_animator(world, root, a, label, gesture);
        }
    }
    if end_drag {
        world.resource_mut::<AnimationEditor>().drag = None;
        history::commit_gesture(world);
    }
    let mut ed = world.resource_mut::<AnimationEditor>();
    ed.sm = new_sel;
    ed.sm_pan = new_pan;
}

// ================================================================ Bézier easing editor

/// Edit a Bézier easing curve: drag the two tangent handles (x stays in
/// 0..1, y may overshoot), or type the values.
pub fn bezier_editor(ui: &mut Ui, x1: &mut f32, y1: &mut f32, x2: &mut f32, y2: &mut f32) -> bool {
    use egui::{Color32, Pos2, Stroke};
    let mut changed = false;
    let size = EVec2::new(160.0, 120.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    // y range -0.5..1.5 so overshoot is visible.
    let to = |x: f32, y: f32| {
        Pos2::new(
            rect.left() + 10.0 + x * (rect.width() - 20.0),
            rect.bottom() - 10.0 - (y + 0.5) / 2.0 * (rect.height() - 20.0),
        )
    };
    let from = |p: Pos2| {
        (
            (p.x - rect.left() - 10.0) / (rect.width() - 20.0),
            (rect.bottom() - 10.0 - p.y) / (rect.height() - 20.0) * 2.0 - 0.5,
        )
    };
    painter.rect_filled(
        rect,
        crate::design::radius::CORNER as f32,
        ui.visuals().extreme_bg_color,
    );
    painter.line_segment(
        [to(0.0, 0.0), to(1.0, 0.0)],
        Stroke::new(1.0, ui.visuals().faint_bg_color.gamma_multiply(2.0)),
    );
    painter.line_segment(
        [to(0.0, 1.0), to(1.0, 1.0)],
        Stroke::new(1.0, ui.visuals().faint_bg_color.gamma_multiply(2.0)),
    );
    let pts: Vec<Pos2> = (0..=48)
        .map(|i| i as f32 / 48.0)
        .map(|x| {
            to(
                x,
                becy_runtime::animation::cubic_bezier(*x1, *y1, *x2, *y2, x),
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        pts,
        Stroke::new(2.0, crate::theme::accent()),
    ));
    let handles = [(to(0.0, 0.0), to(*x1, *y1)), (to(1.0, 1.0), to(*x2, *y2))];
    for (anchor, h) in handles {
        painter.line_segment([anchor, h], Stroke::new(1.0, Color32::GRAY));
        painter.circle_filled(h, 5.0, crate::theme::info());
    }
    let grab_id = ui.id().with("bezier_grab");
    if resp.drag_started() {
        if let Some(p) = resp.interact_pointer_pos() {
            let which = if p.distance(handles[0].1) <= p.distance(handles[1].1) {
                1u8
            } else {
                2u8
            };
            ui.data_mut(|d| d.insert_temp(grab_id, which));
        }
    }
    if resp.dragged() {
        if let (Some(p), Some(which)) = (
            resp.interact_pointer_pos(),
            ui.data(|d| d.get_temp::<u8>(grab_id)),
        ) {
            let (x, y) = from(p);
            let (x, y) = (x.clamp(0.0, 1.0), y.clamp(-0.5, 1.5));
            if which == 1 {
                (*x1, *y1) = (x, y)
            } else {
                (*x2, *y2) = (x, y)
            }
            changed = true;
        }
    }
    ui.horizontal(|ui| {
        for (label, v, range) in [
            ("x1", &mut *x1, 0.0..=1.0),
            ("y1", &mut *y1, -1.0..=2.0),
            ("x2", &mut *x2, 0.0..=1.0),
            ("y2", &mut *y2, -1.0..=2.0),
        ] {
            ui.label(RichText::new(label).small());
            changed |= ui
                .add(
                    egui::DragValue::new(v)
                        .speed(0.01)
                        .range(range)
                        .max_decimals(2),
                )
                .changed();
        }
    });
    changed
}

// ================================================================ asset preview

/// One line per track for the clip preview: (label, key count, value range).
pub fn clip_summary(
    clip: &becy_runtime::animation::ClipDesc,
) -> Vec<(String, usize, Option<(f32, f32)>)> {
    clip.tracks
        .iter()
        .map(|t| {
            let values: Vec<f32> = t.keys.iter().flat_map(|k| k.value.channels()).collect();
            let range = values
                .iter()
                .copied()
                .fold(None, |acc: Option<(f32, f32)>, v| {
                    Some(acc.map_or((v, v), |(a, b)| (a.min(v), b.max(v))))
                });
            (t.label(), t.keys.len(), range)
        })
        .collect()
}

/// Asset preview of an `.anim.ron` clip: curves per track (each normalized
/// to its own range), event markers, and a looping playhead that shows the
/// sampled values. Opening it in the Animation panel edits it.
pub fn clip_preview_ui(
    ui: &mut bevy_egui::egui::Ui,
    clip: &becy_runtime::animation::ClipDesc,
    id: bevy_egui::egui::Id,
) {
    use bevy_egui::egui::{self, Color32, Stroke, pos2, vec2};
    let duration = clip.duration.max(0.001);
    let state_id = id.with("clip_preview_play");
    let mut playing: bool = ui.data(|d| d.get_temp(state_id)).unwrap_or(false);
    let t = if playing {
        (ui.input(|i| i.time) as f32) % duration
    } else {
        ui.data(|d| d.get_temp(id.with("t"))).unwrap_or(0.0f32)
    };
    ui.horizontal(|ui| {
        if ui
            .button(if playing {
                crate::icons::PAUSE
            } else {
                crate::icons::PLAY
            })
            .on_hover_text("Play the clip (loops)")
            .clicked()
        {
            playing = !playing;
        }
        ui.label(format!(
            "{:.2} s / {:.2} s · {} tracks · {} events",
            t,
            clip.duration,
            clip.tracks.len(),
            clip.events.len()
        ));
    });
    ui.data_mut(|d| d.insert_temp(state_id, playing));
    if playing {
        ui.ctx().request_repaint();
    }
    let palette = [
        Color32::from_rgb(230, 90, 90),
        Color32::from_rgb(110, 200, 110),
        Color32::from_rgb(100, 150, 240),
        Color32::from_rgb(220, 200, 90),
    ];
    let row_h = 34.0;
    let width = ui.available_width().max(120.0);
    for track in &clip.tracks {
        ui.label(egui::RichText::new(track.label()).small());
        let (rect, resp) =
            ui.allocate_exact_size(vec2(width, row_h), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(
            rect,
            crate::design::radius::CORNER as f32,
            ui.visuals().extreme_bg_color,
        );
        let channels = track
            .keys
            .first()
            .map(|k| k.value.channels().len())
            .unwrap_or(0);
        let (lo, hi) = track
            .keys
            .iter()
            .flat_map(|k| k.value.channels())
            .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
        let span = (hi - lo).max(1e-5);
        let to_pos = |time: f32, v: f32| {
            pos2(
                rect.left() + time / duration * rect.width(),
                rect.bottom() - 3.0 - (v - lo) / span * (rect.height() - 6.0),
            )
        };
        let steps = 64;
        for c in 0..channels {
            let pts: Vec<egui::Pos2> = (0..=steps)
                .filter_map(|i| {
                    let time = duration * i as f32 / steps as f32;
                    track.sample(time).map(|v| to_pos(time, v.channels()[c]))
                })
                .collect();
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.5, palette[c % palette.len()]),
            ));
        }
        for k in &track.keys {
            let x = rect.left() + k.time / duration * rect.width();
            painter.circle_filled(pos2(x, rect.bottom() - 2.0), 2.5, ui.visuals().text_color());
        }
        if resp.dragged() || resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let nt = ((p.x - rect.left()) / rect.width() * duration).clamp(0.0, duration);
                ui.data_mut(|d| {
                    d.insert_temp(id.with("t"), nt);
                    d.insert_temp(state_id, false);
                });
            }
        }
        let x = rect.left() + t / duration * rect.width();
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, crate::theme::accent()),
        );
        if let Some(v) = track.sample(t) {
            let vals: Vec<String> = v.channels().iter().map(|c| format!("{c:.2}")).collect();
            painter.text(
                rect.right_top() + vec2(-4.0, 2.0),
                egui::Align2::RIGHT_TOP,
                vals.join(", "),
                egui::FontId::monospace(10.0),
                ui.visuals().weak_text_color(),
            );
        }
    }
    if !clip.events.is_empty() {
        let (rect, _) = ui.allocate_exact_size(vec2(width, 14.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        for e in &clip.events {
            let x = rect.left() + e.time / duration * rect.width();
            painter.line_segment(
                [pos2(x, rect.top()), pos2(x, rect.bottom())],
                Stroke::new(2.0, crate::theme::info()),
            );
            painter.text(
                pos2(x + 3.0, rect.top()),
                egui::Align2::LEFT_TOP,
                &e.name,
                egui::FontId::proportional(10.0),
                crate::theme::info(),
            );
        }
    }
}
