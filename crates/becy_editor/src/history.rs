//! Editor command architecture and undo/redo history.
//!
//! Every scene mutation is an [`EditorCommand`] with `execute`/`undo`/`redo`.
//! Commands address objects by stable [`EditorId`] (never by `Entity`, since
//! undo and play-mode restores reallocate entities) and store *reflected*
//! before/after data, so they work for any registered component type.
//!
//! Commands are grouped into [`Transaction`]s, the unit of undo. A gesture
//! (dragging a gizmo, scrubbing a slider, typing in a field) opens one
//! transaction; repeated edits of the same property inside it are merged, so
//! 100 drag frames become a single undo step.

use crate::state::{ConsoleLog, EditorDocument, Selection};
use becy_runtime::prelude::*;
use becy_runtime::{persistence_filter, restore_scene, snapshot_scene};
use bevy::prelude::*;
use bevy::world_serialization::{DynamicWorld, DynamicWorldBuilder};
use std::any::{Any, TypeId};

pub type CommandResult = Result<(), String>;

/// A reversible editor operation.
pub trait EditorCommand: Send + Sync + 'static {
    fn label(&self) -> String;
    fn execute(&mut self, world: &mut World) -> CommandResult;
    fn undo(&mut self, world: &mut World) -> CommandResult;
    /// Re-apply after an undo. Defaults to `execute`.
    fn redo(&mut self, world: &mut World) -> CommandResult {
        self.execute(world)
    }
    /// Fold a later command into this one (inside a transaction). Return true
    /// if merged; `next` has already been executed.
    fn try_merge(&mut self, _next: &dyn EditorCommand) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any;
}

/// A group of commands undone/redone as one step.
pub struct Transaction {
    pub label: String,
    pub commands: Vec<Box<dyn EditorCommand>>,
    pub selection_before: Vec<EditorId>,
    pub selection_after: Vec<EditorId>,
    /// Closed automatically when the pointer/keyboard gesture ends.
    pub gesture: bool,
}

#[derive(Resource, Default)]
pub struct EditorHistory {
    pub undo: Vec<Transaction>,
    pub redo: Vec<Transaction>,
    pub open: Option<Transaction>,
    /// Bumped on every change; lets UIs cache derived data cheaply.
    pub revision: u64,
    /// While > 0, [`commit`] keeps the open transaction open: an outer owner
    /// (an MCP transaction) groups operations that commit internally (e.g.
    /// placing an asset) into one atomic, cancellable step. See [`hold`].
    pub hold: u32,
}

pub const HISTORY_LIMIT: usize = 200;

impl EditorHistory {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|t| t.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|t| t.label.as_str())
    }
}

fn recording(world: &World) -> bool {
    crate::ops::is_editing(world)
}

fn report(world: &World, label: &str, r: &CommandResult) {
    if let Err(e) = r {
        if let Some(log) = world.get_resource::<ConsoleLog>() {
            log.error(format!("{label} failed: {e}"));
        }
    }
}

fn selection(world: &World) -> Vec<EditorId> {
    world
        .get_resource::<Selection>()
        .map(|s| s.ids().to_vec())
        .unwrap_or_default()
}

/// Open a transaction explicitly (e.g. at gizmo drag start).
pub fn begin(world: &mut World, label: impl Into<String>) {
    begin_inner(world, label.into(), false);
}

fn begin_inner(world: &mut World, label: String, gesture: bool) {
    let sel = selection(world);
    let mut h = world.resource_mut::<EditorHistory>();
    if h.open.is_some() {
        return;
    }
    h.open = Some(Transaction {
        label,
        commands: Vec::new(),
        selection_before: sel.clone(),
        selection_after: sel,
        gesture,
    });
}

/// Close the open transaction and push it onto the undo stack.
pub fn commit(world: &mut World) {
    if world.resource::<EditorHistory>().hold > 0 {
        return;
    }
    let sel = selection(world);
    let mut h = world.resource_mut::<EditorHistory>();
    let Some(mut t) = h.open.take() else { return };
    if t.commands.is_empty() {
        return;
    }
    t.selection_after = sel;
    h.undo.push(t);
    if h.undo.len() > HISTORY_LIMIT {
        h.undo.remove(0);
    }
    h.redo.clear();
    h.revision += 1;
}

/// Open a transaction that nested [`commit`]s cannot close; finish it with
/// [`release`] (commit) or [`cancel`]. Returns false if one is already open.
pub fn hold(world: &mut World, label: impl Into<String>) -> bool {
    if world.resource::<EditorHistory>().open.is_some() {
        return false;
    }
    begin_inner(world, label.into(), false);
    world.resource_mut::<EditorHistory>().hold += 1;
    true
}

/// Commit a transaction opened with [`hold`].
pub fn release(world: &mut World) {
    let mut h = world.resource_mut::<EditorHistory>();
    h.hold = h.hold.saturating_sub(1);
    commit(world);
}

/// Abort the open transaction, undoing what it already did.
pub fn cancel(world: &mut World) {
    {
        let mut h = world.resource_mut::<EditorHistory>();
        h.hold = h.hold.saturating_sub(1);
    }
    let Some(mut t) = world.resource_mut::<EditorHistory>().open.take() else {
        return;
    };
    for c in t.commands.iter_mut().rev() {
        let r = c.undo(world);
        report(world, &c.label(), &r);
    }
    world
        .resource_mut::<Selection>()
        .set_many(t.selection_before);
}

fn push(world: &mut World, cmd: Box<dyn EditorCommand>) {
    let dirty = recording(world);
    if !dirty {
        return; // Play mode: applied live, never recorded (restored on Stop).
    }
    if let Some(mut doc) = world.get_resource_mut::<EditorDocument>() {
        doc.dirty = true;
    }
    let sel = selection(world);
    let mut h = world.resource_mut::<EditorHistory>();
    h.revision += 1;
    if let Some(open) = h.open.as_mut() {
        if open
            .commands
            .iter_mut()
            .rev()
            .any(|c| c.try_merge(cmd.as_ref()))
        {
            return;
        }
        open.commands.push(cmd);
        return;
    }
    let label = cmd.label();
    h.undo.push(Transaction {
        label,
        commands: vec![cmd],
        selection_before: sel.clone(),
        selection_after: sel,
        gesture: false,
    });
    if h.undo.len() > HISTORY_LIMIT {
        h.undo.remove(0);
    }
    h.redo.clear();
}

/// Execute a command and record it (into the open transaction if any).
pub fn execute(world: &mut World, mut cmd: impl EditorCommand) -> CommandResult {
    let r = cmd.execute(world);
    report(world, &cmd.label(), &r);
    if r.is_ok() {
        push(world, Box::new(cmd));
    }
    r
}

/// Execute as part of a continuous gesture: opens a transaction that
/// [`end_gesture_if_idle`] closes when the user lets go.
pub fn execute_gesture(world: &mut World, cmd: impl EditorCommand) -> CommandResult {
    if world.resource::<EditorHistory>().open.is_none() {
        begin_inner(world, cmd.label(), true);
    }
    execute(world, cmd)
}

/// Record a command whose effect has already been applied to the world.
pub fn record(world: &mut World, cmd: impl EditorCommand) {
    push(world, Box::new(cmd));
}

/// Called once per frame by the UI: closes gesture transactions once the
/// pointer is released and no text field has focus.
pub fn end_gesture_if_idle(world: &mut World, busy: bool) {
    let close = world
        .resource::<EditorHistory>()
        .open
        .as_ref()
        .is_some_and(|t| t.gesture)
        && !busy;
    if close {
        commit(world);
    }
}

/// Close an open gesture now (e.g. when a drag ends).
pub fn commit_gesture(world: &mut World) {
    end_gesture_if_idle(world, false);
}

pub fn undo(world: &mut World) {
    if !recording(world) {
        return;
    }
    if world.resource::<EditorHistory>().hold > 0 {
        if let Some(log) = world.get_resource::<ConsoleLog>() {
            log.warn("An AI (MCP) transaction is open: finish or roll it back before undo");
        }
        return;
    }
    commit(world);
    let Some(mut t) = world.resource_mut::<EditorHistory>().undo.pop() else {
        return;
    };
    for c in t.commands.iter_mut().rev() {
        let r = c.undo(world);
        report(world, &format!("Undo {}", c.label()), &r);
    }
    world
        .resource_mut::<Selection>()
        .set_many(t.selection_before.clone());
    if let Some(log) = world.get_resource::<ConsoleLog>() {
        log.info(format!("Undo: {}", t.label));
    }
    crate::feedback::report(
        world,
        crate::design::Tone::Neutral,
        crate::icons::ARROW_U_UP_LEFT,
        format!("Undo {}", t.label),
    );
    let mut h = world.resource_mut::<EditorHistory>();
    h.redo.push(t);
    h.revision += 1;
    world.resource_mut::<EditorDocument>().dirty = true;
}

pub fn redo(world: &mut World) {
    if !recording(world) {
        return;
    }
    if world.resource::<EditorHistory>().hold > 0 {
        if let Some(log) = world.get_resource::<ConsoleLog>() {
            log.warn("An AI (MCP) transaction is open: finish or roll it back before redo");
        }
        return;
    }
    commit(world);
    let Some(mut t) = world.resource_mut::<EditorHistory>().redo.pop() else {
        return;
    };
    for c in t.commands.iter_mut() {
        let r = c.redo(world);
        report(world, &format!("Redo {}", c.label()), &r);
    }
    world
        .resource_mut::<Selection>()
        .set_many(t.selection_after.clone());
    if let Some(log) = world.get_resource::<ConsoleLog>() {
        log.info(format!("Redo: {}", t.label));
    }
    crate::feedback::report(
        world,
        crate::design::Tone::Neutral,
        crate::icons::ARROW_U_UP_RIGHT,
        format!("Redo {}", t.label),
    );
    let mut h = world.resource_mut::<EditorHistory>();
    h.undo.push(t);
    h.revision += 1;
    world.resource_mut::<EditorDocument>().dirty = true;
}

pub fn clear(world: &mut World) {
    let mut h = world.resource_mut::<EditorHistory>();
    h.undo.clear();
    h.redo.clear();
    h.open = None;
    h.hold = 0;
    h.revision += 1;
}

// =====================================================================
// Helpers
// =====================================================================

pub fn entity_of(world: &World, id: EditorId) -> Result<Entity, String> {
    world
        .resource::<EntityIndex>()
        .get(id)
        .ok_or_else(|| format!("object {} no longer exists", &id.uuid().to_string()[..8]))
}

fn component_data(
    world: &World,
    type_id: TypeId,
) -> Result<(ReflectComponent, bool, String), String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let reg = registry
        .get(type_id)
        .ok_or("type is not registered for reflection")?;
    let rc = reg
        .data::<ReflectComponent>()
        .ok_or_else(|| {
            format!(
                "{} is not a reflected Component",
                reg.type_info().type_path()
            )
        })?
        .clone();
    let mutable = world
        .components()
        .get_id(type_id)
        .and_then(|cid| world.components().get_info(cid))
        .map(|i| i.mutable())
        .unwrap_or(true);
    Ok((
        rc,
        mutable,
        reg.type_info().type_path_table().short_path().to_string(),
    ))
}

/// Read a component as an owned reflected value.
pub fn read_component(
    world: &World,
    entity: Entity,
    type_id: TypeId,
) -> Option<Box<dyn PartialReflect>> {
    let (rc, _, _) = component_data(world, type_id).ok()?;
    rc.reflect(world.entity(entity))
        .and_then(|v| v.reflect_clone().ok())
        .map(|v| v.into_partial_reflect())
}

fn write_component(
    world: &mut World,
    entity: Entity,
    type_id: TypeId,
    value: Option<&dyn PartialReflect>,
) -> CommandResult {
    let (rc, mutable, _) = component_data(world, type_id)?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut ewm = world.get_entity_mut(entity).map_err(|e| e.to_string())?;
    match value {
        Some(v) => {
            if mutable && rc.contains(&ewm) {
                rc.apply(&mut ewm, v);
            } else {
                rc.insert(&mut ewm, v, &registry);
            }
        }
        None => rc.remove(&mut ewm),
    }
    Ok(())
}

/// Owned copy of a reflected value (concrete clone if possible, else dynamic).
pub fn clone_value(v: &dyn PartialReflect) -> Option<Box<dyn PartialReflect>> {
    v.reflect_clone()
        .map(|b| b.into_partial_reflect())
        .or_else(|_| v.to_dynamic())
        .ok()
}

// =====================================================================
// SetComponent — add / remove / edit / reset / paste / rename / transform
// =====================================================================

/// Sets (or adds/removes) one reflected component on one object.
/// `before == None` means the component was absent (undo removes it);
/// `after == None` means remove it.
pub struct SetComponent {
    pub target: EditorId,
    pub type_id: TypeId,
    pub before: Option<Box<dyn PartialReflect>>,
    pub after: Option<Box<dyn PartialReflect>>,
    pub label: String,
}

impl SetComponent {
    /// Capture `before` from the world automatically.
    pub fn new(
        world: &World,
        target: EditorId,
        type_id: TypeId,
        after: Option<Box<dyn PartialReflect>>,
    ) -> Result<Self, String> {
        let entity = entity_of(world, target)?;
        let before = read_component(world, entity, type_id);
        let (_, _, name) = component_data(world, type_id)?;
        let label = match (&before, &after) {
            (None, Some(_)) => format!("Add {name}"),
            (Some(_), None) => format!("Remove {name}"),
            _ => format!("Edit {name}"),
        };
        Ok(Self {
            target,
            type_id,
            before,
            after,
            label,
        })
    }

    pub fn typed<C: Component + Reflect>(
        world: &World,
        target: EditorId,
        value: C,
    ) -> Result<Self, String> {
        Self::new(world, target, TypeId::of::<C>(), Some(Box::new(value)))
    }
}

impl EditorCommand for SetComponent {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        let e = entity_of(world, self.target)?;
        write_component(world, e, self.type_id, self.after.as_deref())
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        let e = entity_of(world, self.target)?;
        write_component(world, e, self.type_id, self.before.as_deref())
    }
    fn try_merge(&mut self, next: &dyn EditorCommand) -> bool {
        let Some(n) = next.as_any().downcast_ref::<SetComponent>() else {
            return false;
        };
        if n.target != self.target
            || n.type_id != self.type_id
            || self.after.is_none()
            || n.after.is_none()
        {
            return false;
        }
        self.after = n.after.as_deref().and_then(clone_value);
        true
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Replace a scene-level resource (environment, metadata). Undoable;
/// continuous edits merge.
pub struct SetResource<T: Resource + Clone> {
    pub before: T,
    pub after: T,
    pub label: String,
}

impl<T: Resource + Clone> SetResource<T> {
    /// `before` is the current value (or default if missing).
    pub fn new(world: &World, after: T, label: impl Into<String>) -> Self
    where
        T: Default,
    {
        Self {
            before: world.get_resource::<T>().cloned().unwrap_or_default(),
            after,
            label: label.into(),
        }
    }
}

impl<T: Resource + Clone> EditorCommand for SetResource<T> {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        world.insert_resource(self.after.clone());
        Ok(())
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        world.insert_resource(self.before.clone());
        Ok(())
    }
    fn try_merge(&mut self, next: &dyn EditorCommand) -> bool {
        match next.as_any().downcast_ref::<SetResource<T>>() {
            Some(n) => {
                self.after = n.after.clone();
                true
            }
            None => false,
        }
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

// =====================================================================
// Spawn / Despawn — create, duplicate, instantiate, delete
// =====================================================================

/// Copy entities (and their descendants) into a standalone template.
/// The roots' `ChildOf` is stripped; parents are tracked by id instead.
pub fn extract_subtrees(world: &mut World, roots: &[Entity]) -> DynamicWorld {
    let mut entities = Vec::new();
    for r in roots {
        crate::ops::descendants(world, *r, &mut entities);
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut dw = DynamicWorldBuilder::from_world(world, &registry)
        .with_component_filter(persistence_filter())
        .deny_all_resources()
        .extract_entities(entities.into_iter())
        .build();
    becy_runtime::order_by_hierarchy(world, &mut dw);
    for d in dw.entities.iter_mut().filter(|d| roots.contains(&d.entity)) {
        d.components.retain(|c| {
            c.get_represented_type_info().map(|t| t.type_id()) != Some(TypeId::of::<ChildOf>())
        });
    }
    dw
}

/// Write a template into the world, keeping its `EditorId`s. Returns spawned entities.
pub fn spawn_template(world: &mut World, template: &DynamicWorld) -> Result<Vec<Entity>, String> {
    becy_runtime::write_scene(world, template)
}

/// Objects that exist after `execute` and are removed by `undo`.
pub struct SpawnObjects {
    pub label: String,
    pub roots: Vec<(EditorId, Option<EditorId>)>, // (root, parent)
    pub template: DynamicWorld,
}

impl SpawnObjects {
    /// Build from objects that were just spawned directly (use with [`record`]).
    pub fn capture(world: &mut World, label: impl Into<String>, roots: &[Entity]) -> Self {
        let ids = roots
            .iter()
            .filter_map(|r| {
                let id = *world.get::<EditorId>(*r)?;
                let parent = world
                    .get::<ChildOf>(*r)
                    .and_then(|p| world.get::<EditorId>(p.parent()).copied());
                Some((id, parent))
            })
            .collect();
        Self {
            label: label.into(),
            roots: ids,
            template: extract_subtrees(world, roots),
        }
    }
}

fn reattach(world: &mut World, roots: &[(EditorId, Option<EditorId>)]) {
    for (id, parent) in roots {
        if let (Ok(e), Some(p)) = (
            entity_of(world, *id),
            parent.and_then(|p| entity_of(world, p).ok()),
        ) {
            world.entity_mut(e).insert(ChildOf(p));
        }
    }
}

fn despawn_ids(world: &mut World, roots: &[(EditorId, Option<EditorId>)]) -> CommandResult {
    for (id, _) in roots {
        let e = entity_of(world, *id)?;
        world.entity_mut(e).despawn();
    }
    Ok(())
}

impl EditorCommand for SpawnObjects {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        spawn_template(world, &self.template)?;
        reattach(world, &self.roots);
        Ok(())
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        despawn_ids(world, &self.roots)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Deletes objects (with descendants); undo restores them with the same ids and parents.
pub struct DespawnObjects {
    pub roots: Vec<(EditorId, Option<EditorId>)>,
    pub saved: Option<DynamicWorld>,
}

impl DespawnObjects {
    pub fn new(world: &World, ids: &[EditorId]) -> Self {
        // Drop ids whose ancestor is also being deleted.
        let entities: Vec<(EditorId, Entity)> = ids
            .iter()
            .filter_map(|id| Some((*id, entity_of(world, *id).ok()?)))
            .collect();
        let roots = entities
            .iter()
            .filter(|(_, e)| {
                let mut cur = *e;
                while let Some(p) = world.get::<ChildOf>(cur) {
                    cur = p.parent();
                    if entities.iter().any(|(_, x)| *x == cur) {
                        return false;
                    }
                }
                true
            })
            .map(|(id, e)| {
                (
                    *id,
                    world
                        .get::<ChildOf>(*e)
                        .and_then(|p| world.get::<EditorId>(p.parent()).copied()),
                )
            })
            .collect();
        Self { roots, saved: None }
    }
}

impl EditorCommand for DespawnObjects {
    fn label(&self) -> String {
        if self.roots.len() == 1 {
            "Delete".into()
        } else {
            format!("Delete {} objects", self.roots.len())
        }
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        let entities = self
            .roots
            .iter()
            .map(|(id, _)| entity_of(world, *id))
            .collect::<Result<Vec<_>, _>>()?;
        self.saved = Some(extract_subtrees(world, &entities));
        despawn_ids(world, &self.roots)
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        let saved = self.saved.as_ref().ok_or("nothing saved")?;
        spawn_template(world, saved)?;
        reattach(world, &self.roots);
        Ok(())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

// =====================================================================
// Reparent
// =====================================================================

/// Change an object's parent, keeping its world-space transform.
pub struct Reparent {
    pub child: EditorId,
    pub new_parent: Option<EditorId>,
    old_parent: Option<Option<EditorId>>,
    old_transform: Option<Transform>,
    /// Scene memberships changed because the parent lives in another scene.
    old_scenes: Vec<(EditorId, crate::multiscene::SceneMember)>,
}

impl Reparent {
    pub fn new(child: EditorId, new_parent: Option<EditorId>) -> Self {
        Self {
            child,
            new_parent,
            old_parent: None,
            old_transform: None,
            old_scenes: Vec::new(),
        }
    }
}

fn is_ancestor(world: &World, ancestor: Entity, mut e: Entity) -> bool {
    loop {
        if e == ancestor {
            return true;
        }
        match world.get::<ChildOf>(e) {
            Some(p) => e = p.parent(),
            None => return false,
        }
    }
}

fn set_parent(world: &mut World, child: Entity, parent: Option<Entity>, keep_world: bool) {
    let child_global = world
        .get::<GlobalTransform>(child)
        .copied()
        .unwrap_or_default();
    let parent_global = parent
        .and_then(|p| world.get::<GlobalTransform>(p).copied())
        .unwrap_or_default();
    let mut ec = world.entity_mut(child);
    match parent {
        Some(p) => {
            ec.insert(ChildOf(p));
        }
        None => {
            ec.remove::<ChildOf>();
        }
    }
    if keep_world {
        ec.insert(child_global.reparented_to(&parent_global));
    }
}

impl EditorCommand for Reparent {
    fn label(&self) -> String {
        if self.new_parent.is_some() {
            "Reparent".into()
        } else {
            "Unparent".into()
        }
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        let child = entity_of(world, self.child)?;
        let parent = self.new_parent.map(|p| entity_of(world, p)).transpose()?;
        if let Some(p) = parent {
            if is_ancestor(world, child, p) {
                return Err("cannot parent an object to itself or its descendant".into());
            }
        }
        self.old_parent = Some(
            world
                .get::<ChildOf>(child)
                .and_then(|p| world.get::<EditorId>(p.parent()).copied()),
        );
        self.old_transform = world.get::<Transform>(child).copied();
        set_parent(world, child, parent, true);
        // Parenting into another open scene moves the subtree into that scene.
        self.old_scenes.clear();
        if let Some(target) =
            parent.and_then(|p| world.get::<crate::multiscene::SceneMember>(p).copied())
        {
            let mut subtree = Vec::new();
            crate::ops::descendants(world, child, &mut subtree);
            for e in subtree {
                if let (Some(id), Some(m)) = (
                    world.get::<EditorId>(e).copied(),
                    world.get::<crate::multiscene::SceneMember>(e).copied(),
                ) {
                    if m != target {
                        self.old_scenes.push((id, m));
                        world.entity_mut(e).insert(target);
                    }
                }
            }
        }
        Ok(())
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        let child = entity_of(world, self.child)?;
        let old = self
            .old_parent
            .flatten()
            .map(|p| entity_of(world, p))
            .transpose()?;
        set_parent(world, child, old, false);
        if let Some(t) = self.old_transform {
            world.entity_mut(child).insert(t);
        }
        for (id, m) in &self.old_scenes {
            if let Ok(e) = entity_of(world, *id) {
                world.entity_mut(e).insert(*m);
            }
        }
        Ok(())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

// =====================================================================
// Whole-scene replacement (New Scene); coarse but always correct.
// =====================================================================

pub struct ReplaceScene {
    pub label: String,
    pub before: Option<DynamicWorld>,
    pub after: DynamicWorld,
}

impl ReplaceScene {
    pub fn new(world: &mut World, label: impl Into<String>, after: DynamicWorld) -> Self {
        Self {
            label: label.into(),
            before: Some(snapshot_scene(world)),
            after,
        }
    }
}

impl EditorCommand for ReplaceScene {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        restore_scene(world, &self.after)
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        restore_scene(world, self.before.as_ref().ok_or("no snapshot")?)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

// =====================================================================
// Sibling order
// =====================================================================

/// Move an object to another position among its siblings (layout order for
/// UI in flow, list order in the Hierarchy).
pub struct SetSiblingIndex {
    pub child: EditorId,
    pub index: usize,
    old_index: Option<usize>,
}

impl SetSiblingIndex {
    pub fn new(child: EditorId, index: usize) -> Self {
        Self {
            child,
            index,
            old_index: None,
        }
    }
}

/// Position of `child` among its parent's children.
pub fn sibling_index(world: &World, child: Entity) -> Option<usize> {
    let parent = world.get::<ChildOf>(child)?.parent();
    world
        .get::<Children>(parent)?
        .iter()
        .position(|c| c == child)
}

fn move_to_index(world: &mut World, child: Entity, index: usize) -> CommandResult {
    let parent = world
        .get::<ChildOf>(child)
        .ok_or("the object has no parent")?
        .parent();
    let len = world.get::<Children>(parent).map(|c| c.len()).unwrap_or(0);
    let index = index.min(len.saturating_sub(1));
    world.entity_mut(parent).insert_children(index, &[child]);
    Ok(())
}

impl EditorCommand for SetSiblingIndex {
    fn label(&self) -> String {
        "Reorder".into()
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        let child = entity_of(world, self.child)?;
        self.old_index = Some(sibling_index(world, child).ok_or("the object has no parent")?);
        move_to_index(world, child, self.index)
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        let child = entity_of(world, self.child)?;
        move_to_index(world, child, self.old_index.unwrap_or(0))
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}
