//! Built-in gameplay building blocks that need no physics engine.
//!
//! - [`SpawnPoint`]: a tagged location games look up at runtime.
//! - [`TriggerVolume`]: a box or sphere that reports when entities marked
//!   [`TriggerActivator`] enter or leave it, as [`TriggerEntered`] /
//!   [`TriggerExited`] messages.

use crate::inspect::ComponentCategory;
use bevy::ecs::entity::EntityHashSet;
use bevy::prelude::*;

/// A place where something (the player, enemies, pickups…) can be spawned.
/// Find them at runtime with `Query<(&SpawnPoint, &GlobalTransform)>`.
#[derive(Component, Reflect, Clone, Default, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct SpawnPoint {
    /// What spawns here, e.g. "player" or "enemy".
    pub tag: String,
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum TriggerShape {
    Box { half_extents: Vec3 },
    Sphere { radius: f32 },
}

impl Default for TriggerShape {
    fn default() -> Self {
        TriggerShape::Box {
            half_extents: Vec3::splat(1.0),
        }
    }
}

/// An invisible volume that reports entities entering and leaving it.
/// Messages are written in `PostUpdate`, so gameplay systems read them in
/// the next frame's `Update`.
#[derive(Component, Reflect, Clone, Default, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct TriggerVolume {
    pub shape: TriggerShape,
    /// Only activators with this tag count (empty = any activator).
    pub filter_tag: String,
    #[reflect(ignore)]
    inside: EntityHashSet,
}

impl TriggerVolume {
    pub fn new(shape: TriggerShape) -> Self {
        Self { shape, ..default() }
    }
    /// Only react to activators with this tag.
    pub fn with_filter(mut self, tag: impl Into<String>) -> Self {
        self.filter_tag = tag.into();
        self
    }
    pub fn contains_point(&self, trigger: &GlobalTransform, point: Vec3) -> bool {
        // Test in the trigger's local space (respects rotation and scale).
        let local = trigger.affine().inverse().transform_point3(point);
        match self.shape {
            TriggerShape::Box { half_extents } => local.abs().cmple(half_extents).all(),
            TriggerShape::Sphere { radius } => local.length() <= radius,
        }
    }
    /// Entities currently inside.
    pub fn occupants(&self) -> impl Iterator<Item = Entity> + '_ {
        self.inside.iter().copied()
    }
}

/// Marks entities that can set off triggers (e.g. the player).
#[derive(Component, Reflect, Clone, Default, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct TriggerActivator {
    pub tag: String,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerEntered {
    pub trigger: Entity,
    pub activator: Entity,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerExited {
    pub trigger: Entity,
    pub activator: Entity,
}

pub(crate) fn update_triggers(
    mut triggers: Query<(Entity, &mut TriggerVolume, &GlobalTransform)>,
    activators: Query<(Entity, &TriggerActivator, &GlobalTransform)>,
    mut entered: MessageWriter<TriggerEntered>,
    mut exited: MessageWriter<TriggerExited>,
) {
    for (t, mut volume, tgt) in &mut triggers {
        let mut now = EntityHashSet::default();
        for (a, act, agt) in &activators {
            if a == t || (!volume.filter_tag.is_empty() && act.tag != volume.filter_tag) {
                continue;
            }
            if volume.contains_point(tgt, agt.translation()) {
                now.insert(a);
            }
        }
        for a in now.iter().filter(|a| !volume.inside.contains(*a)) {
            entered.write(TriggerEntered {
                trigger: t,
                activator: *a,
            });
        }
        for a in volume.inside.iter().filter(|a| !now.contains(*a)) {
            exited.write(TriggerExited {
                trigger: t,
                activator: *a,
            });
        }
        if volume.inside != now {
            volume.inside = now;
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<SpawnPoint>()
        .register_type::<TriggerShape>()
        .register_type::<TriggerVolume>()
        .register_type::<TriggerActivator>()
        .add_message::<TriggerEntered>()
        .add_message::<TriggerExited>()
        // After transform propagation, so positions are this frame's (a freshly
        // spawned activator would otherwise sit at the origin for one frame).
        .add_systems(
            PostUpdate,
            update_triggers
                .after(TransformSystems::Propagate)
                .run_if(crate::gameplay_should_run),
        );
}
