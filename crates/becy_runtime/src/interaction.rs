//! Interaction and inventory: the Gameplay entries of the component library.
//!
//! * [`Interactor`]: who can interact (the player). Uses the **Interact**
//!   input action (Project Settings › Input) when `player_input` is on;
//!   game code can also call [`request_interaction`].
//! * [`Interactable`]: doors, levers, NPCs, chests. The nearest one in range
//!   becomes the interactor's [`InteractionFocus`] (with its prompt, for a
//!   HUD); interacting writes an [`Interacted`] message.
//! * [`Pickup`]: an item in the world. Collected into the interactor's
//!   [`Inventory`] on interaction, or on touch when `auto_collect` is set;
//!   writes [`ItemCollected`] and removes the pickup object.
//! * Interacting with an [`Interactable`] that has an [`Inventory`] (a
//!   chest) moves its items into the interactor's inventory.
//! * [`Inventory`]: item stacks with an optional slot limit, authored in the
//!   Inspector (starting items) and changed by the game at runtime.
//!
//! All of it runs in [`crate::GameplaySet`] (Play / Simulate and the player).

use crate::inspect::{ComponentCategory, InspectorRange};
use bevy::prelude::*;

/// Can interact with [`Interactable`]s and collect [`Pickup`]s.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct Interactor {
    /// Interact with the Interact input action.
    pub player_input: bool,
    /// Extra reach added to each interactable's radius.
    #[reflect(@InspectorRange::new(0.0, 10.0))]
    pub reach: f32,
}

impl Default for Interactor {
    fn default() -> Self {
        Self {
            player_input: true,
            reach: 0.0,
        }
    }
}

/// Something an [`Interactor`] can use.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct Interactable {
    /// Shown while in range, e.g. "Open door".
    pub prompt: String,
    /// Distance at which it can be used.
    #[reflect(@InspectorRange::new(0.1, 20.0))]
    pub radius: f32,
    pub enabled: bool,
    /// Disable after the first use.
    pub once: bool,
    /// Only usable with a clear line to it (no collider in between).
    #[reflect(default)]
    pub line_of_sight: bool,
}

impl Default for Interactable {
    fn default() -> Self {
        Self {
            prompt: "Use".into(),
            radius: 1.5,
            enabled: true,
            once: false,
            line_of_sight: false,
        }
    }
}

/// Is the straight line from `from` to `to` free of colliders (other than
/// the two objects themselves)?
pub fn clear_line(
    q: &avian3d::prelude::SpatialQuery,
    from: Vec3,
    to: Vec3,
    ignore: [Entity; 2],
) -> bool {
    let d = to - from;
    let len = d.length();
    let Ok(dir) = Dir3::new(d) else { return true };
    let filter = avian3d::prelude::SpatialQueryFilter::from_excluded_entities(ignore);
    q.cast_ray(from, dir, (len - 0.05).max(0.0), true, &filter)
        .is_none()
}

/// An item lying in the world.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct Pickup {
    /// Item id, e.g. "coin" or "key_red".
    pub item: String,
    #[reflect(@InspectorRange::new(1.0, 999.0))]
    pub count: u32,
    /// Collect by walking into it (within `radius`), without pressing Interact.
    pub auto_collect: bool,
    #[reflect(@InspectorRange::new(0.1, 10.0))]
    pub radius: f32,
}

impl Default for Pickup {
    fn default() -> Self {
        Self {
            item: "coin".into(),
            count: 1,
            auto_collect: true,
            radius: 0.8,
        }
    }
}

#[derive(Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub struct ItemStack {
    pub item: String,
    pub count: u32,
}

/// Items carried by an object.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct Inventory {
    pub items: Vec<ItemStack>,
    /// Maximum number of different items (0 = unlimited).
    pub slots: u32,
}

impl Inventory {
    pub fn count(&self, item: &str) -> u32 {
        self.items
            .iter()
            .filter(|s| s.item == item)
            .map(|s| s.count)
            .sum()
    }
    pub fn has(&self, item: &str, count: u32) -> bool {
        self.count(item) >= count
    }
    /// Add items; false (and nothing added) when a new stack wouldn't fit.
    pub fn add(&mut self, item: &str, count: u32) -> bool {
        if let Some(s) = self.items.iter_mut().find(|s| s.item == item) {
            s.count += count;
            return true;
        }
        if self.slots > 0 && self.items.len() as u32 >= self.slots {
            return false;
        }
        self.items.push(ItemStack {
            item: item.into(),
            count,
        });
        true
    }
    /// Remove items; false (and nothing removed) if there aren't enough.
    pub fn remove(&mut self, item: &str, count: u32) -> bool {
        let Some(i) = self
            .items
            .iter()
            .position(|s| s.item == item && s.count >= count)
        else {
            return false;
        };
        self.items[i].count -= count;
        if self.items[i].count == 0 {
            self.items.remove(i);
        }
        true
    }
}

/// The interactable an interactor would use now (runtime only).
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct InteractionFocus {
    pub target: Option<Entity>,
    pub prompt: String,
}

/// Interactors that asked to interact this frame (game code / on-screen buttons).
#[derive(Resource, Default)]
pub struct InteractionRequests(pub Vec<Entity>);

/// Ask `interactor` to interact with its focus this frame.
pub fn request_interaction(world: &mut World, interactor: Entity) {
    world
        .resource_mut::<InteractionRequests>()
        .0
        .push(interactor);
}

#[derive(Message, Clone, Debug, PartialEq)]
pub struct Interacted {
    pub interactor: Entity,
    pub target: Entity,
}

#[derive(Message, Clone, Debug, PartialEq)]
pub struct ItemCollected {
    pub collector: Entity,
    pub item: String,
    pub count: u32,
}

/// World positions are computed in `PostUpdate`: an object spawned this
/// frame still has the default (origin) one, so it's skipped for a frame.
fn placed(gt: &Ref<GlobalTransform>) -> bool {
    !gt.is_added()
}

/// Nearest enabled interactable in range becomes the focus.
fn update_focus(
    mut commands: Commands,
    interactors: Query<(
        Entity,
        &Interactor,
        Ref<GlobalTransform>,
        Option<&InteractionFocus>,
    )>,
    targets: Query<(Entity, &Interactable, Ref<GlobalTransform>)>,
    spatial: Option<avian3d::prelude::SpatialQuery>,
) {
    for (e, who, gt, focus) in &interactors {
        if !placed(&gt) {
            continue;
        }
        let p = gt.translation();
        let best = targets
            .iter()
            .filter(|(t, i, tg)| *t != e && i.enabled && placed(tg))
            .map(|(t, i, tg)| (t, i, tg.translation().distance(p)))
            .filter(|(_, i, d)| *d <= i.radius + who.reach)
            .filter(|(t, i, _)| {
                !i.line_of_sight
                    || spatial.as_ref().is_none_or(|q| {
                        targets
                            .get(*t)
                            .is_ok_and(|(_, _, tg)| clear_line(q, p, tg.translation(), [e, *t]))
                    })
            })
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let next = InteractionFocus {
            target: best.map(|b| b.0),
            prompt: best.map(|b| b.1.prompt.clone()).unwrap_or_default(),
        };
        if focus != Some(&next) {
            commands.entity(e).insert(next);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn interact(
    mut commands: Commands,
    actions: Option<Res<crate::input::ActionState>>,
    mut requests: ResMut<InteractionRequests>,
    interactors: Query<(Entity, &Interactor, Option<&InteractionFocus>)>,
    mut targets: Query<&mut Interactable>,
    pickups: Query<&Pickup>,
    mut inventories: Query<&mut Inventory>,
    mut interacted: MessageWriter<Interacted>,
    mut collected: MessageWriter<ItemCollected>,
) {
    let pressed = actions
        .as_deref()
        .is_some_and(|a| a.just_pressed("Interact"));
    let requested = std::mem::take(&mut requests.0);
    for (e, who, focus) in &interactors {
        if !((who.player_input && pressed) || requested.contains(&e)) {
            continue;
        }
        let Some(target) = focus.and_then(|f| f.target) else {
            continue;
        };
        let Ok(mut it) = targets.get_mut(target) else {
            continue;
        };
        if !it.enabled {
            continue;
        }
        if it.once {
            it.enabled = false;
        }
        interacted.write(Interacted {
            interactor: e,
            target,
        });
        if let Ok(p) = pickups.get(target) {
            collect(
                &mut commands,
                e,
                target,
                p,
                &mut inventories,
                &mut collected,
            );
        } else if let Ok([mut mine, mut theirs]) = inventories.get_many_mut([e, target]) {
            // Containers (chests): take everything that fits.
            for stack in theirs.items.clone() {
                if mine.add(&stack.item, stack.count) {
                    theirs.remove(&stack.item, stack.count);
                    collected.write(ItemCollected {
                        collector: e,
                        item: stack.item,
                        count: stack.count,
                    });
                }
            }
        }
    }
}

fn collect(
    commands: &mut Commands,
    who: Entity,
    pickup_entity: Entity,
    p: &Pickup,
    inventories: &mut Query<&mut Inventory>,
    collected: &mut MessageWriter<ItemCollected>,
) -> bool {
    if let Ok(mut inv) = inventories.get_mut(who) {
        if !inv.add(&p.item, p.count) {
            return false; // full: the pickup stays
        }
    }
    collected.write(ItemCollected {
        collector: who,
        item: p.item.clone(),
        count: p.count,
    });
    commands.entity(pickup_entity).despawn();
    true
}

/// Pickups with `auto_collect` are collected by touch.
fn auto_collect(
    mut commands: Commands,
    interactors: Query<(Entity, Ref<GlobalTransform>), With<Interactor>>,
    pickups: Query<(Entity, &Pickup, Ref<GlobalTransform>)>,
    mut inventories: Query<&mut Inventory>,
    mut collected: MessageWriter<ItemCollected>,
) {
    let mut taken = Vec::new();
    for (pe, p, pgt) in &pickups {
        if !p.auto_collect || taken.contains(&pe) || !placed(&pgt) {
            continue;
        }
        let pos = pgt.translation();
        if let Some((who, _)) = interactors
            .iter()
            .filter(|(_, gt)| placed(gt))
            .map(|(e, gt)| (e, gt.translation().distance(pos)))
            .filter(|(_, d)| *d <= p.radius)
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            if collect(&mut commands, who, pe, p, &mut inventories, &mut collected) {
                taken.push(pe);
            }
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<Interactor>()
        .register_type::<Interactable>()
        .register_type::<Pickup>()
        .register_type::<ItemStack>()
        .register_type::<Inventory>()
        .init_resource::<InteractionRequests>()
        .add_message::<Interacted>()
        .add_message::<ItemCollected>()
        .add_systems(
            Update,
            (update_focus, interact, auto_collect)
                .chain()
                .in_set(crate::GameplaySet),
        );
}
