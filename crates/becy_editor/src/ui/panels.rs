//! Console and resource browser. (The asset browser lives in `asset_browser.rs`.)

use super::reflect_ui::{ReflectCx, edit};
use crate::state::*;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};

// ------------------------------------------------------------ console

/// Console filter state (kept between frames).
#[derive(Resource, Clone)]
pub struct ConsoleView {
    pub levels: [bool; 4], // Debug, Info, Warn, Error
    pub sources: Vec<(LogSource, bool)>,
    pub search: String,
    pub timestamps: bool,
    pub locations: bool,
}

impl Default for ConsoleView {
    fn default() -> Self {
        Self {
            levels: [false, true, true, true],
            sources: LogSource::ALL.iter().map(|s| (*s, true)).collect(),
            search: String::new(),
            timestamps: true,
            locations: false,
        }
    }
}

impl ConsoleView {
    pub fn shows(&self, l: &LogLine) -> bool {
        self.shows_lower(l, &self.search.to_lowercase())
    }
    /// [`Self::shows`] with the search text already lower-cased (once for a
    /// whole list).
    fn shows_lower(&self, l: &LogLine, q: &str) -> bool {
        let lvl = match l.level {
            LogLevel::Trace | LogLevel::Debug => self.levels[0],
            LogLevel::Info => self.levels[1],
            LogLevel::Warn => self.levels[2],
            LogLevel::Error => self.levels[3],
        };
        lvl && self
            .sources
            .iter()
            .find(|(s, _)| *s == l.source)
            .is_none_or(|(_, on)| *on)
            && (q.is_empty()
                || l.message.to_lowercase().contains(q)
                || l.target.to_lowercase().contains(q))
    }
}

/// `mm:ss.mmm` since editor start.
pub fn format_time(t: f64) -> String {
    let ms = (t * 1000.0) as u64;
    format!(
        "{:02}:{:02}.{:03}",
        ms / 60_000,
        (ms / 1000) % 60,
        ms % 1000
    )
}

/// One line as plain text (for copying).
pub fn line_text(l: &LogLine) -> String {
    let lvl = match l.level {
        LogLevel::Trace | LogLevel::Debug => "DEBUG",
        LogLevel::Info => "INFO",
        LogLevel::Warn => "WARNING",
        LogLevel::Error => "ERROR",
    };
    let loc = l
        .location
        .as_ref()
        .map(|(f, n)| format!(" ({f}:{n})"))
        .unwrap_or_default();
    let rep = if l.count > 1 {
        format!(" ×{}", l.count)
    } else {
        String::new()
    };
    format!(
        "[{}] {lvl} {} {}: {}{rep}{loc}",
        format_time(l.time),
        l.source.label(),
        l.target,
        l.message
    )
}

pub fn console_ui(world: &mut World, ui: &mut Ui) {
    let log = world.resource::<ConsoleLog>().clone();
    let mut view = world
        .get_resource::<ConsoleView>()
        .cloned()
        .unwrap_or_default();
    // Debug, Info, Warn, Error. The lock is never held while drawing:
    // drawing may log.
    let mut counts = [0usize; 4];
    for l in log.0.lock_ok().iter() {
        let i = match l.level {
            LogLevel::Trace | LogLevel::Debug => 0,
            LogLevel::Info => 1,
            LogLevel::Warn => 2,
            LogLevel::Error => 3,
        };
        counts[i] += l.count as usize;
    }
    let mut copy_all = false;
    ui.horizontal_wrapped(|ui| {
        if ui.button("Clear").clicked() {
            log.0.lock_ok().clear();
        }
        if ui
            .button("Copy")
            .on_hover_text("Copy the visible lines")
            .clicked()
        {
            copy_all = true;
        }
        ui.separator();
        ui.toggle_value(&mut view.levels[0], format!("DEBUG {}", counts[0]));
        ui.toggle_value(&mut view.levels[1], format!("INFO {}", counts[1]));
        ui.toggle_value(
            &mut view.levels[2],
            RichText::new(format!("{}  WARNING {}", crate::icons::WARNING, counts[2]))
                .color(crate::theme::warning()),
        );
        ui.toggle_value(
            &mut view.levels[3],
            RichText::new(format!("{}  ERROR {}", crate::icons::X_CIRCLE, counts[3]))
                .color(crate::theme::error()),
        );
        ui.separator();
        for (src, on) in view.sources.iter_mut() {
            ui.toggle_value(on, RichText::new(src.label()).small());
        }
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut view.search)
                .hint_text(format!("{}  Search", crate::icons::MAGNIFYING_GLASS))
                .desired_width(140.0),
        );
        ui.checkbox(&mut view.timestamps, "Time");
        ui.checkbox(&mut view.locations, "Source");
    });
    ui.separator();
    let query = view.search.to_lowercase();
    let visible: Vec<usize> = log
        .0
        .lock_ok()
        .iter()
        .enumerate()
        .filter(|(_, l)| view.shows_lower(l, &query))
        .map(|(i, _)| i)
        .collect();
    if copy_all {
        let text = {
            let lines = log.0.lock_ok();
            visible
                .iter()
                .filter_map(|i| lines.get(*i))
                .map(line_text)
                .collect::<Vec<_>>()
                .join("\n")
        };
        ui.ctx().copy_text(text);
    }
    let mut open: Option<(String, u32)> = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show_rows(ui, 18.0, visible.len(), |ui, range| {
            // Only the rows on screen are copied out.
            let rows: Vec<LogLine> = {
                let lines = log.0.lock_ok();
                visible[range]
                    .iter()
                    .filter_map(|i| lines.get(*i).cloned())
                    .collect()
            };
            for l in &rows {
                let (color, tag) = match l.level {
                    LogLevel::Error => (crate::theme::error(), "ERROR"),
                    LogLevel::Warn => (crate::theme::warning(), "WARN"),
                    LogLevel::Info => (ui.visuals().text_color(), "INFO"),
                    _ => (ui.visuals().weak_text_color(), "DEBUG"),
                };
                let resp = ui
                    .horizontal(|ui| {
                        if view.timestamps {
                            ui.label(
                                RichText::new(format_time(l.time))
                                    .small()
                                    .weak()
                                    .monospace(),
                            );
                        }
                        ui.label(RichText::new(tag).small().color(color).monospace());
                        ui.label(RichText::new(l.source.label()).small().weak());
                        if let Some(rt) = l.runtime {
                            ui.label(
                                RichText::new(format!("#{rt}"))
                                    .small()
                                    .color(crate::theme::warning()),
                            )
                            .on_hover_text(format!("From runtime #{rt}"));
                        }
                        let short = l.target.rsplit("::").next().unwrap_or(&l.target);
                        ui.label(RichText::new(short).small().weak())
                            .on_hover_text(&l.target);
                        // One line each, cut at the panel's edge (the rest on hover),
                        // with room kept for the repeat count and the source link.
                        let tail = if view.locations && l.location.is_some() {
                            170.0
                        } else {
                            0.0
                        } + if l.count > 1 { 44.0 } else { 0.0 };
                        ui.scope(|ui| {
                            ui.set_max_width((ui.available_width() - tail).max(80.0));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&l.message).color(color).monospace(),
                                )
                                .truncate(),
                            );
                        });
                        if l.count > 1 {
                            ui.label(RichText::new(format!("×{}", l.count)).small().strong());
                        }
                        if view.locations {
                            if let Some((f, n)) = &l.location {
                                let short = f.rsplit(['/', '\\']).next().unwrap_or(f);
                                if ui
                                    .link(RichText::new(format!("{short}:{n}")).small())
                                    .on_hover_text(format!("{f}:{n} — open in your code editor"))
                                    .clicked()
                                {
                                    open = Some((f.clone(), *n));
                                }
                            }
                        }
                    })
                    .response;
                resp.context_menu(|ui| {
                    if ui.button("Copy line").clicked() {
                        ui.ctx().copy_text(line_text(l));
                        ui.close();
                    }
                    if ui.button("Copy message").clicked() {
                        ui.ctx().copy_text(l.message.clone());
                        ui.close();
                    }
                    if let Some((f, n)) = &l.location {
                        if ui.button("Open source location").clicked() {
                            open = Some((f.clone(), *n));
                            ui.close();
                        }
                    }
                });
            }
        });
    if let Some((f, n)) = open {
        // Locations from this workspace are relative to the crate; resolve against the workspace.
        let path = std::path::PathBuf::from(&f);
        let path = if path.is_absolute() {
            path
        } else {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(&f)
        };
        crate::rust::open_in_editor(world, &path, n as usize, 1);
    }
    world.insert_resource(view);
}

// ------------------------------------------------------------ resources / ECS

pub fn resources_ui(world: &mut World, ui: &mut Ui) {
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let registry = registry_arc.read();
    ui.horizontal(|ui| {
        ui.label(format!("Entities: {}", world.entities().count_spawned()));
        ui.separator();
        ui.label(format!("Archetypes: {}", world.archetypes().len()));
        ui.separator();
        ui.label(format!("Reflected types: {}", registry.iter().count()));
    });
    ui.separator();
    let names = super::inspector::scene_entity_names(world);
    let assets = super::inspector::asset_entries(world);
    let custom = world
        .get_resource::<super::custom::InspectorRegistry>()
        .cloned();
    let layers = super::reflect_ui::project_layer_names(world);
    let cx = ReflectCx {
        custom: custom.as_ref(),
        layer_names: &layers,
        ..ReflectCx::new(&registry, &names, &assets)
    };
    // In Bevy 0.20 resources are components stored on dedicated entities,
    // so the same ReflectComponent path the inspector uses works here too.
    let mut regs: Vec<(String, std::any::TypeId, Entity, ReflectComponent, bool)> = world
        .resource_entities()
        .iter()
        .filter_map(|(cid, entity)| {
            let info = world.components().get_info(cid)?;
            let tid = info.type_id()?;
            let reg = registry.get(tid)?;
            let rc = reg.data::<ReflectComponent>()?.clone();
            Some((
                reg.type_info().type_path_table().short_path().to_string(),
                tid,
                entity,
                rc,
                info.mutable(),
            ))
        })
        .collect();
    regs.sort_by(|a, b| a.0.cmp(&b.0));
    ui.weak(format!("{} reflected resources (editable)", regs.len()));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (name, tid, entity, rc, mutable) in regs {
                let id = egui::Id::new(("resource", tid));
                let mut edited: Option<Box<dyn Reflect>> = None;
                egui::CollapsingHeader::new(&name)
                    .id_salt(id)
                    .show(ui, |ui| {
                        // Copied only while the section is open: some resources are large.
                        let Some(mut value) = rc
                            .reflect(world.entity(entity))
                            .and_then(|v| v.reflect_clone().ok())
                        else {
                            ui.weak("This resource can't be shown (it can't be copied).");
                            return;
                        };
                        let changed = ui
                            .add_enabled_ui(mutable, |ui| {
                                edit(ui, value.as_partial_reflect_mut(), &cx, id)
                            })
                            .inner;
                        if changed {
                            edited = Some(value);
                        }
                    });
                if let Some(value) = edited.filter(|_| mutable) {
                    rc.apply(&mut world.entity_mut(entity), value.as_partial_reflect());
                }
            }
        });
}
