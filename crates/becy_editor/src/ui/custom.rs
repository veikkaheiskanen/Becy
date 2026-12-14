//! Custom inspectors: per-type Inspector UI registered by the project or by
//! editor plugins, e.g. a health bar for `Health`.
//!
//! Contract: return `true` only when the *user* changed the value. Never
//! normalize or clamp data merely because it is drawn — that would edit
//! scenes behind the user's back (and e.g. erase prefab overrides).
//!
//! ```ignore
//! app.register_inspector::<Health>(|ui, health, cx, id| {
//!     ui.add(egui::ProgressBar::new(health.current / health.maximum));
//!     becy_editor::ui::reflect_ui::edit_default(ui, health, cx, id) // the normal fields too
//! });
//! ```

use super::reflect_ui::ReflectCx;
use bevy::prelude::*;
use bevy::reflect::FromReflect;
use bevy_egui::egui::{self, Ui};
use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

pub type InspectorFn =
    Arc<dyn Fn(&mut Ui, &mut dyn PartialReflect, &ReflectCx, egui::Id) -> bool + Send + Sync>;

#[derive(Resource, Default, Clone)]
pub struct InspectorRegistry {
    inspectors: HashMap<TypeId, InspectorFn>,
}

impl InspectorRegistry {
    pub fn get(&self, t: TypeId) -> Option<&InspectorFn> {
        self.inspectors.get(&t)
    }
    pub fn len(&self) -> usize {
        self.inspectors.len()
    }
    pub fn is_empty(&self) -> bool {
        self.inspectors.is_empty()
    }
    /// Register a typed inspector. The closure receives the concrete value and
    /// returns whether it changed it.
    pub fn register<T: Reflect + FromReflect>(
        &mut self,
        f: impl Fn(&mut Ui, &mut T, &ReflectCx, egui::Id) -> bool + Send + Sync + 'static,
    ) {
        let wrapped: InspectorFn = Arc::new(move |ui, value, cx, id| {
            if let Some(v) = value.try_downcast_mut::<T>() {
                return f(ui, v, cx, id);
            }
            // Dynamic representation (e.g. freshly deserialized): round-trip.
            let Some(mut v) = T::from_reflect(value) else {
                return super::reflect_ui::edit_default(ui, value, cx, id);
            };
            let changed = f(ui, &mut v, cx, id);
            if changed {
                value.apply(v.as_partial_reflect());
            }
            changed
        });
        self.inspectors.insert(TypeId::of::<T>(), wrapped);
    }
}
