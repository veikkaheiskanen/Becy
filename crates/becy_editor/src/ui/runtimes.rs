//! Debugger ▸ Runtimes: every runtime the editor hosts (`runtime_host`),
//! its state, lifecycle controls, and inspection through the runtime
//! boundary (entities, components, game resources) — the editor asks the
//! runtime; it never reaches into another World.

use crate::runtime_host::{self, RuntimeManager};
use crate::state::*;
use becy_runtime::host::{Isolation, RuntimeCommand, RuntimeConfig, RuntimeId, RuntimeState};
use bevy::prelude::*;
use bevy_egui::egui::{self, Color32, RichText, Ui};

#[derive(Resource, Default)]
struct RuntimesUi {
    selected: Option<RuntimeId>,
    filter: String,
}

fn state_color(s: &RuntimeState) -> Color32 {
    match s {
        RuntimeState::Running => crate::theme::success(),
        RuntimeState::Paused | RuntimeState::Ready | RuntimeState::Created => {
            crate::theme::warning()
        }
        RuntimeState::Crashed(_) | RuntimeState::Failed(_) => crate::theme::error(),
        RuntimeState::Stopped => crate::theme::muted(),
    }
}

pub fn runtimes_ui(world: &mut World, ui: &mut Ui) {
    world.init_resource::<RuntimesUi>();
    let mut st = world.remove_resource::<RuntimesUi>().unwrap();
    let mut actions: Vec<(RuntimeId, Option<RuntimeCommand>)> = Vec::new(); // None = destroy
    let mut select_in_editor: Option<becy_runtime::EditorId> = None;
    let mut launch: Option<RuntimeConfig> = None;

    ui.horizontal_wrapped(|ui| {
        ui.label("New runtime:");
        if ui.button("Isolated World (headless)").on_hover_text("The current scene (unsaved edits included) in its own Bevy World on its own thread, built from the game's runtime plugins. Disposable; a panic is contained.").clicked() {
            launch = Some(RuntimeConfig::headless());
        }
        if ui.button("Player process (window)").on_hover_text("cargo run -p player on the current scene, controlled from here (Pause/Step/Inspect/Stop).").clicked() {
            launch = Some(RuntimeConfig::standalone());
        }
        if ui.button("Player process (headless)").on_hover_text("The player without a window or renderer (server-style).").clicked() {
            launch = Some(RuntimeConfig { presentation: becy_runtime::host::Presentation::Headless, ..RuntimeConfig::standalone() });
        }
    });
    ui.separator();

    let mgr = world.resource::<RuntimeManager>();
    if mgr.is_empty() {
        ui.weak("No runtimes. Play / Simulate create the primary runtime in the editor World; the buttons above create isolated ones.");
    }
    let primary = mgr.primary;
    let rows: Vec<_> = mgr
        .hosts()
        .iter()
        .map(|h| {
            (
                h.id,
                h.config.describe(),
                h.state.clone(),
                h.frame,
                h.performance,
                h.isolation(),
            )
        })
        .collect();
    for (id, desc, state, frame, perf, iso) in rows {
        ui.horizontal(|ui| {
            let sel = st.selected == Some(id);
            if ui
                .selectable_label(sel, RichText::new(format!("{id}")).strong())
                .clicked()
            {
                st.selected = Some(id);
                actions.push((id, Some(RuntimeCommand::ListEntities)));
            }
            ui.label(desc);
            if primary == Some(id) {
                ui.label(RichText::new("primary").small().weak());
            }
            ui.label(RichText::new(state.label()).color(state_color(&state)));
            ui.weak(format!("frame {frame}"));
            if let Some((fps, n, r)) = perf {
                ui.weak(format!("{fps:.0} fps · {n} entities · {r} resources"));
            }
            let live = state.is_live() || state == RuntimeState::Ready;
            if ui
                .add_enabled(
                    live,
                    egui::Button::new(if state == RuntimeState::Running {
                        crate::icons::PAUSE
                    } else {
                        crate::icons::PLAY
                    }),
                )
                .clicked()
            {
                actions.push((
                    id,
                    Some(if state == RuntimeState::Running {
                        RuntimeCommand::Pause
                    } else {
                        RuntimeCommand::Start
                    }),
                ));
            }
            if ui
                .add_enabled(live, egui::Button::new(crate::icons::SKIP_FORWARD))
                .on_hover_text("Step one frame")
                .clicked()
            {
                actions.push((id, Some(RuntimeCommand::Step(1))));
            }
            if ui
                .add_enabled(
                    live,
                    egui::Button::new(format!(
                        "{i_skip_forward}F",
                        i_skip_forward = crate::icons::SKIP_FORWARD
                    )),
                )
                .on_hover_text("Step one fixed update (physics tick)")
                .clicked()
            {
                actions.push((id, Some(RuntimeCommand::StepFixed(1))));
            }
            if iso != Isolation::Embedded
                && ui
                    .add_enabled(
                        live,
                        egui::Button::new(crate::icons::ARROW_COUNTER_CLOCKWISE),
                    )
                    .on_hover_text("Reset: reload the scene and start again")
                    .clicked()
            {
                actions.push((id, Some(RuntimeCommand::Reset)));
            }
            if ui
                .button(crate::icons::STOP)
                .on_hover_text("Stop and destroy the runtime (the editor stays)")
                .clicked()
            {
                actions.push((id, None));
            }
        });
        if let RuntimeState::Crashed(m) | RuntimeState::Failed(m) = &state {
            ui.colored_label(
                crate::theme::error(),
                format!("{i_warning}  {m}", i_warning = crate::icons::WARNING),
            );
        }
    }

    if let Some(id) = st
        .selected
        .filter(|id| world.resource::<RuntimeManager>().get(*id).is_some())
    {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Runtime {id}")).strong());
            if ui.button("⟳ Entities").clicked() {
                actions.push((id, Some(RuntimeCommand::ListEntities)));
            }
            if ui.button("⟳ Resources").clicked() {
                actions.push((id, Some(RuntimeCommand::ListResources)));
            }
            ui.add(
                egui::TextEdit::singleline(&mut st.filter)
                    .hint_text(format!(
                        "{i_magnifying_glass}  Filter",
                        i_magnifying_glass = crate::icons::MAGNIFYING_GLASS
                    ))
                    .desired_width(140.0),
            );
        });
        let editor_world = format!("{:?}", world.id());
        let mgr = world.resource::<RuntimeManager>();
        let host = mgr.get(id).unwrap();
        // Lifecycle diagnostics: which World is which, and this instance's session.
        ui.label(
            RichText::new(format!(
                "Editor World {editor_world} · Runtime World {} · session {:016x} · created {:.1}s ago · started {}",
                host.world_id.clone().unwrap_or_else(|| "?".into()),
                host.session,
                host.created_at.elapsed().as_secs_f32(),
                host.started_at.map(|t| format!("{:.1}s ago", t.elapsed().as_secs_f32())).unwrap_or_else(|| "—".into()),
            ))
            .small()
            .weak(),
        );
        let q = st.filter.to_lowercase();
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical()
                .id_salt("rt_entities")
                .max_height(260.0)
                .show(&mut cols[0], |ui| {
                    for e in host.entities.iter().filter(|e| {
                        q.is_empty() || e.name.as_deref().unwrap_or("").to_lowercase().contains(&q)
                    }) {
                        let label = format!(
                            "{} {}",
                            if e.scene_object {
                                crate::icons::RECORD
                            } else {
                                crate::icons::CIRCLE
                            },
                            e.name
                                .clone()
                                .unwrap_or_else(|| format!("Entity {}", e.entity))
                        );
                        let selected = host
                            .inspected
                            .as_ref()
                            .is_some_and(|d| d.summary.entity == e.entity);
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(selected, label)
                                .on_hover_text(format!(
                                    "Runtime entity {} · {} components",
                                    e.entity, e.components
                                ))
                                .clicked()
                            {
                                actions.push((id, Some(RuntimeCommand::InspectEntity(e.entity))));
                            }
                            // Runtime entity → scene identity → the editor's object.
                            if let Some((hi, lo)) = e.scene_id
                                && ui
                                    .small_button(crate::icons::CROSSHAIR)
                                    .on_hover_text("Select the authored object in the editor")
                                    .clicked()
                            {
                                select_in_editor = Some(becy_runtime::EditorId(hi, lo));
                            }
                        });
                    }
                    if !host.resources.is_empty() {
                        ui.separator();
                        ui.label(RichText::new("Game resources").strong());
                        for r in &host.resources {
                            ui.label(
                                RichText::new(crate::introspect::short(&r.type_path))
                                    .small()
                                    .strong(),
                            );
                            ui.label(
                                RichText::new(r.value.clone().unwrap_or_default())
                                    .small()
                                    .monospace(),
                            );
                        }
                    }
                });
            egui::ScrollArea::vertical()
                .id_salt("rt_detail")
                .max_height(260.0)
                .show(&mut cols[1], |ui| match &host.inspected {
                    Some(d) => {
                        ui.label(
                            RichText::new(
                                d.summary
                                    .name
                                    .clone()
                                    .unwrap_or_else(|| format!("Entity {}", d.summary.entity)),
                            )
                            .strong(),
                        );
                        for c in &d.components {
                            ui.label(
                                RichText::new(crate::introspect::short(&c.type_path))
                                    .small()
                                    .strong(),
                            );
                            if let Some(v) = &c.value {
                                ui.label(RichText::new(v).small().monospace());
                            }
                        }
                    }
                    None => {
                        ui.weak("Select an entity.");
                    }
                });
        });
        let recent: Vec<String> = host
            .events
            .iter()
            .rev()
            .take(8)
            .map(|e| format!("{e:?}"))
            .collect();
        egui::CollapsingHeader::new("Recent events")
            .id_salt("rt_events")
            .show(ui, |ui| {
                for e in recent {
                    ui.label(RichText::new(e).small().monospace());
                }
            });
    }

    world.insert_resource(st);
    if let Some(id) = select_in_editor {
        if world
            .resource::<becy_runtime::EntityIndex>()
            .get(id)
            .is_some()
        {
            world.resource_mut::<Selection>().set(id);
        } else {
            world
                .resource::<ConsoleLog>()
                .warn("That object no longer exists in the editor's scene");
        }
    }
    if let Some(config) = launch {
        // Isolated runtimes get the editor's current scene (unsaved edits included).
        match runtime_host::create(world, config) {
            Ok(id) => {
                world.resource_mut::<RuntimesUi>().selected = Some(id);
            }
            Err(e) => world
                .resource::<ConsoleLog>()
                .error(format!("Could not create runtime: {e}")),
        }
    }
    for (id, cmd) in actions {
        match cmd {
            Some(c) => runtime_host::command(world, id, c),
            None if world.resource::<RuntimeManager>().primary == Some(id) => {
                crate::ops::stop(world)
            }
            None => runtime_host::destroy(world, id),
        }
    }
}
