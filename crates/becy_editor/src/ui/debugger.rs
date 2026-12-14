//! Runtime debugger: the whole ECS World as it is *now* — every entity
//! (scene, runtime-spawned, editor, engine), every system per schedule, and
//! registered message types. Any entity can be opened in the Inspector to see
//! and edit live component values (changes during a session revert on Stop).

use crate::runtime_session::{self, EntityCategory, PlaySession, is_engine_type};
use crate::state::*;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, Color32, RichText, Ui};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum View {
    #[default]
    Entities,
    Systems,
    Messages,
    Runtimes,
}

#[derive(Resource)]
struct DebuggerUi {
    view: View,
    search: String,
    show: [bool; 4], // Scene, Runtime, Editor, Engine
    game_systems_only: bool,
    /// Entity shown in the details pane.
    detail: Option<Entity>,
}

impl Default for DebuggerUi {
    fn default() -> Self {
        Self {
            view: View::Entities,
            search: String::new(),
            show: [true, true, false, false],
            game_systems_only: true,
            detail: None,
        }
    }
}

fn category_color(c: EntityCategory) -> Color32 {
    match c {
        EntityCategory::Scene => Color32::from_rgb(200, 200, 200),
        EntityCategory::Runtime => crate::theme::warning(),
        EntityCategory::Editor => crate::theme::info(),
        EntityCategory::Engine => crate::theme::muted(),
    }
}

/// Show an entity in the debugger's details pane (and the Debugger tab).
pub fn focus_entity(world: &mut World, e: Entity) {
    world.init_resource::<DebuggerUi>();
    let mut st = world.resource_mut::<DebuggerUi>();
    st.view = View::Entities;
    st.detail = Some(e);
    world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Debugger;
}

pub fn debugger_ui(world: &mut World, ui: &mut Ui) {
    world.init_resource::<DebuggerUi>();
    let mut st = world.remove_resource::<DebuggerUi>().unwrap();
    session_header(world, ui);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.view, View::Entities, "Entities");
        ui.selectable_value(&mut st.view, View::Systems, "Systems");
        ui.selectable_value(&mut st.view, View::Messages, "Messages");
        let n = world
            .resource::<crate::runtime_host::RuntimeManager>()
            .len();
        ui.selectable_value(&mut st.view, View::Runtimes, format!("Runtimes ({n})"));
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut st.search)
                .hint_text(format!("{}  Filter", crate::icons::MAGNIFYING_GLASS))
                .desired_width(160.0),
        );
    });
    ui.separator();
    match st.view {
        View::Entities => entities(world, ui, &mut st),
        View::Systems => systems(world, ui, &mut st),
        View::Messages => messages(world, ui, &st),
        View::Runtimes => super::runtimes::runtimes_ui(world, ui),
    }
    world.insert_resource(st);
}

fn session_header(world: &mut World, ui: &mut Ui) {
    let state = *world.resource::<State<PlayState>>().get();
    let clock = world.resource::<PlayClock>().clone();
    let virt = world.resource::<Time<Virtual>>().clone();
    ui.horizontal_wrapped(|ui| {
        let (txt, color) = match state {
            PlayState::Edit => ("EDIT", crate::theme::muted()),
            PlayState::Playing => ("PLAYING", crate::theme::success()),
            PlayState::Paused => ("PAUSED", crate::theme::attention()),
        };
        ui.label(RichText::new(txt).strong().color(color));
        match world.get_resource::<PlaySession>() {
            Some(s) => {
                let t = virt.elapsed().saturating_sub(s.virtual_start).as_secs_f64();
                ui.label(format!(
                    "{:?} session · game time {t:.3}s · {} frames · Δ {:.2} ms · scale {}×",
                    s.kind,
                    s.frames,
                    virt.delta_secs_f64() * 1000.0,
                    clock.time_scale
                ));
            }
            None => {
                ui.weak("No session — press Play or Simulate. In Edit mode game time is paused.");
            }
        }
    });
    if world.get_resource::<PlaySession>().is_some() {
        let spawned = runtime_session::runtime_spawned(world).len();
        ui.label(RichText::new(format!("{spawned} runtime-spawned entities (removed on Stop) · game resources restored on Stop")).small().color(category_color(EntityCategory::Runtime)));
    }
}

fn entities(world: &mut World, ui: &mut Ui, st: &mut DebuggerUi) {
    ui.horizontal(|ui| {
        for (i, c) in [
            EntityCategory::Scene,
            EntityCategory::Runtime,
            EntityCategory::Editor,
            EntityCategory::Engine,
        ]
        .into_iter()
        .enumerate()
        {
            ui.toggle_value(
                &mut st.show[i],
                RichText::new(c.label()).color(category_color(c)),
            );
        }
    });
    let q = st.search.to_lowercase();
    let mut rows: Vec<(Entity, EntityCategory, String, usize)> = Vec::new();
    let all: Vec<Entity> = world.iter_entities().map(|e| e.id()).collect();
    for e in all {
        let cat = runtime_session::categorize(world, e);
        let idx = cat as usize;
        if !st.show[idx] {
            continue;
        }
        let name = world
            .get::<Name>(e)
            .map(|n| n.to_string())
            .unwrap_or_default();
        let n = world.inspect_entity(e).map(|i| i.count()).unwrap_or(0);
        if !q.is_empty() {
            let comp_match = world
                .inspect_entity(e)
                .map(|mut it| it.any(|(_, i)| i.name().to_string().to_lowercase().contains(&q)))
                .unwrap_or(false);
            if !name.to_lowercase().contains(&q) && !comp_match && !format!("{e}").contains(&q) {
                continue;
            }
        }
        rows.push((e, cat, name, n));
    }
    rows.sort_by_key(|r| (r.1 as u8, r.0.index()));
    ui.weak(format!("{} entities (click to inspect live)", rows.len()));
    let mut inspect = None;
    let mut detail = st.detail;
    ui.columns(2, |cols| {
    let ui = &mut cols[0];
    egui::ScrollArea::vertical().id_salt("dbg_entities").auto_shrink([false, false]).show_rows(ui, 18.0, rows.len(), |ui, range| {
        for (e, cat, name, n) in &rows[range] {
            ui.horizontal(|ui| {
                ui.add_sized([70.0, 16.0], egui::Label::new(RichText::new(format!("{e}")).monospace().small()));
                ui.add_sized([60.0, 16.0], egui::Label::new(RichText::new(cat.label()).small().color(category_color(*cat))));
                let label = if name.is_empty() { RichText::new("‹unnamed›").weak() } else { RichText::new(name) };
                let r = ui.add(egui::Button::selectable(detail == Some(*e), label).frame_when_inactive(false));
                if r.clicked() {
                    detail = Some(*e);
                }
                if r.double_clicked() {
                    inspect = Some(*e);
                }
                ui.weak(format!("{n} components"));
            });
        }
    });
    let ui = &mut cols[1];
    match detail.filter(|e| world.get_entity(*e).is_ok()) {
        Some(e) => {
            // (a column stretches what is put in it directly)
            if ui.horizontal(|ui| ui.button("Open in Inspector")).inner.clicked() {
                inspect = Some(e);
            }
            entity_details(world, ui, e);
        }
        None => {
            ui.horizontal_wrapped(|ui| ui.weak("Click an entity to see its components, systems that touch it, hierarchy and assets. Double-click to open it in the Inspector."));
        }
    }
    });
    st.detail = detail;
    if let Some(e) = inspect {
        runtime_session::inspect_entity(world, e);
    }
}

fn systems(world: &mut World, ui: &mut Ui, st: &mut DebuggerUi) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut st.game_systems_only, "Game systems only");
        if ui
            .button("↻ Refresh")
            .on_hover_text("Re-read schedules (access and ordering)")
            .clicked()
        {
            world
                .resource_mut::<crate::introspect::SystemCatalog>()
                .refresh();
        }
        ui.weak("ms = average per frame (profiler) · runs/s · reads/writes and ordering on expand");
    });
    let Some(infos) = world
        .get_resource::<crate::introspect::SystemCatalog>()
        .and_then(|c| c.infos.clone())
    else {
        ui.weak("Collecting systems…");
        return;
    };
    let q = st.search.to_lowercase();
    let profiler = world.get_resource::<crate::profiler::Profiler>();
    let fps = profiler
        .map(|p| p.frame_summary().0)
        .unwrap_or(0.0)
        .max(1.0);
    let mut groups: std::collections::BTreeMap<String, Vec<&crate::introspect::SystemInfo>> =
        Default::default();
    for s in infos
        .iter()
        .filter(|s| !st.game_systems_only || !is_engine_type(&s.name))
        .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q))
    {
        groups.entry(s.schedule.clone()).or_default().push(s);
    }
    let total: usize = groups.values().map(|g| g.len()).sum();
    ui.weak(format!("{total} systems in {} schedules", groups.len()));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (label, list) in groups {
                egui::CollapsingHeader::new(format!("{label} ({})", list.len()))
                    .default_open(st.game_systems_only)
                    .show(ui, |ui| {
                        for s in list {
                            let stat = profiler.and_then(|p| p.systems.get(&s.name));
                            let color = if is_engine_type(&s.name) {
                                crate::theme::muted()
                            } else {
                                category_color(EntityCategory::Runtime)
                            };
                            let timing = stat
                                .map(|t| {
                                    format!("{:6.3} ms {:5.0}/s", t.avg_ms, t.runs_per_frame * fps)
                                })
                                .unwrap_or_else(|| "      –".into());
                            egui::CollapsingHeader::new(
                                RichText::new(format!(
                                    "{timing}  {}",
                                    crate::introspect::short(&s.name)
                                ))
                                .monospace()
                                .small()
                                .color(color),
                            )
                            .id_salt((&s.schedule, &s.name))
                            .show(ui, |ui| {
                                ui.label(RichText::new(&s.name).small().weak());
                                if s.exclusive {
                                    ui.label("Exclusive: needs the whole World (runs alone)");
                                } else if s.unbounded {
                                    ui.label("Accesses every component (e.g. EntityRef queries)");
                                }
                                let names = |ids: &[bevy::ecs::component::ComponentId]| {
                                    ids.iter()
                                        .map(|c| crate::introspect::component_name(world, *c))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                };
                                if !s.reads.is_empty() {
                                    ui.label(format!("Reads: {}", names(&s.reads)));
                                }
                                if !s.writes.is_empty() {
                                    ui.label(
                                        RichText::new(format!("Writes: {}", names(&s.writes)))
                                            .color(crate::theme::warning()),
                                    );
                                }
                                if !s.after.is_empty() {
                                    ui.label(format!("After: {}", s.after.join(", ")));
                                }
                                if !s.before.is_empty() {
                                    ui.label(format!("Before: {}", s.before.join(", ")));
                                }
                            });
                        }
                    });
            }
        });
}

/// Entity debugger: components (with sizes), hierarchy, systems, assets.
fn entity_details(world: &mut World, ui: &mut Ui, e: Entity) {
    let name = world
        .get::<Name>(e)
        .map(|n| n.to_string())
        .unwrap_or_else(|| "‹unnamed›".into());
    ui.label(RichText::new(format!("{name}  ({e})")).strong());
    if let Some(t) = world.get::<GlobalTransform>(e) {
        let (s, r, p) = t.to_scale_rotation_translation();
        let (x, y, z) = r.to_euler(EulerRot::XYZ);
        ui.label(
            RichText::new(format!(
                "world pos {:.2} {:.2} {:.2} · rot {:.0}° {:.0}° {:.0}° · scale {:.2}",
                p.x,
                p.y,
                p.z,
                x.to_degrees(),
                y.to_degrees(),
                z.to_degrees(),
                s.x
            ))
            .small(),
        );
    }
    let parent = world.get::<ChildOf>(e).map(|c| c.parent());
    let children: Vec<Entity> = world
        .get::<Children>(e)
        .map(|c| c.iter().collect())
        .unwrap_or_default();
    let label = |w: &World, x: Entity| {
        w.get::<Name>(x)
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("{x}"))
    };
    if let Some(p) = parent {
        ui.label(RichText::new(format!("Parent: {}", label(world, p))).small());
    }
    if !children.is_empty() {
        let list: Vec<String> = children.iter().take(12).map(|c| label(world, *c)).collect();
        ui.label(
            RichText::new(format!(
                "Children ({}): {}{}",
                children.len(),
                list.join(", "),
                if children.len() > 12 { ", …" } else { "" }
            ))
            .small(),
        );
    }
    egui::ScrollArea::vertical().id_salt("dbg_detail").auto_shrink([false, false]).show(ui, |ui| {
        egui::CollapsingHeader::new("Components").default_open(true).show(ui, |ui| {
            let comps: Vec<(String, usize)> = world.inspect_entity(e).map(|it| it.map(|(_, i)| (crate::introspect::short(&i.name().to_string()), i.layout().size())).collect()).unwrap_or_default();
            for (n, size) in comps {
                ui.label(RichText::new(format!("{n}  ({size} B)")).small().monospace());
            }
        });
        egui::CollapsingHeader::new("Systems touching it").default_open(false).show(ui, |ui| {
            let Some(infos) = world.get_resource::<crate::introspect::SystemCatalog>().and_then(|c| c.infos.clone()) else {
                ui.weak("Collecting systems…");
                return;
            };
            let touching = crate::introspect::systems_touching(world, e, &infos);
            ui.weak(format!("{} systems read or write its components", touching.len()));
            for (s, writes) in touching.iter().take(200) {
                let tag = if *writes { RichText::new("W").color(crate::theme::warning()) } else { RichText::new("R").weak() };
                ui.horizontal(|ui| {
                    ui.label(tag.monospace());
                    ui.label(RichText::new(format!("{} · {}", s.schedule, crate::introspect::short(&s.name))).small());
                });
            }
            let everything = crate::introspect::systems_touching_everything(&infos);
            egui::CollapsingHeader::new(format!("+ {} systems with whole-world access", everything.len()))
                .id_salt("whole_world_systems")
                .show(ui, |ui| {
                    ui.weak("Exclusive (&mut World) or unbounded systems can read or write any entity, this one included.");
                    for s in everything.iter().take(300) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if s.exclusive { "X" } else { "*" }).monospace().color(crate::theme::info())).on_hover_text(if s.exclusive { "exclusive system" } else { "unbounded access" });
                            ui.label(RichText::new(format!("{} · {}", s.schedule, crate::introspect::short(&s.name))).small());
                        });
                    }
                });
        });
        egui::CollapsingHeader::new("Assets").default_open(true).show(ui, |ui| {
            let assets = crate::introspect::entity_assets(world, e);
            if assets.is_empty() {
                ui.weak("none");
            }
            for (what, path) in assets {
                ui.label(RichText::new(format!("{what}: {path}")).small());
            }
        });
    });
}

fn messages(world: &mut World, ui: &mut Ui, st: &DebuggerUi) {
    let q = st.search.to_lowercase();
    let mut names: Vec<(String, bool)> = world
        .resource_entities()
        .iter()
        .filter_map(|(cid, _)| {
            world
                .components()
                .get_info(cid)
                .map(|i| i.name().to_string())
        })
        .filter_map(|n| {
            n.strip_prefix("bevy_ecs::message::messages::Messages<")
                .or_else(|| n.strip_prefix("bevy_ecs::message::Messages<"))
                .map(|s| s.trim_end_matches('>').to_string())
        })
        .filter(|n| q.is_empty() || n.to_lowercase().contains(&q))
        .map(|n| {
            let user = !is_engine_type(&n);
            (n, user)
        })
        .collect();
    names.sort_by(|a, b| (!a.1, &a.0).cmp(&(!b.1, &b.0)));
    // Recorded contents of the inspected types (becy_runtime::message_log).
    if let Some(log) = world.get_resource::<becy_runtime::message_log::MessageLog>() {
        let frame = log.frame;
        let entries: Vec<becy_runtime::message_log::LoggedMessage> = log
            .entries
            .iter()
            .rev()
            .filter(|e| {
                q.is_empty()
                    || e.kind.to_lowercase().contains(&q)
                    || e.text.to_lowercase().contains(&q)
            })
            .take(300)
            .cloned()
            .collect();
        let mut paused = log.paused;
        let mut clear = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Recent messages").strong());
            ui.weak(format!(
                "frame {frame} · {} recorded · {} inspected types",
                log.entries.len(),
                log.kinds.len()
            ));
            ui.toggle_value(&mut paused, format!("{}  Pause", crate::icons::PAUSE))
                .on_hover_text("Stop recording (keeps the list)");
            if ui.small_button("Clear").clicked() {
                clear = true;
            }
        });
        egui::ScrollArea::vertical().id_salt("message_contents").max_height(220.0).show(ui, |ui| {
            if entries.is_empty() {
                ui.weak("No messages yet (they're recorded while the game runs). Add your own types with app.inspect_messages::<T>().");
            }
            egui::Grid::new("message_grid").striped(true).num_columns(3).show(ui, |ui| {
                for e in &entries {
                    ui.label(RichText::new(format!("#{}", e.frame)).monospace().small().weak());
                    ui.label(RichText::new(e.kind).monospace().small().color(category_color(EntityCategory::Runtime)));
                    ui.add(egui::Label::new(RichText::new(&e.text).monospace().small()).truncate()).on_hover_text(&e.text);
                    ui.end_row();
                }
            });
        });
        let mut log = world.resource_mut::<becy_runtime::message_log::MessageLog>();
        log.paused = paused;
        if clear {
            log.entries.clear();
        }
        ui.separator();
    }
    ui.weak(format!(
        "{} registered message types (game types first)",
        names.len()
    ));
    egui::ScrollArea::vertical()
        .id_salt("message_types")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (n, user) in names {
                ui.label(RichText::new(n).monospace().small().color(if user {
                    category_color(EntityCategory::Runtime)
                } else {
                    crate::theme::muted()
                }));
            }
        });
}
