//! Problems panel: cargo diagnostics (errors/warnings) grouped by file;
//! click to open the code at that line. Also the Rust workflow actions:
//! check / clippy / test / fmt, New Rust Script, and Reload with new code.

use crate::rust::cargo::{CargoCommand, CargoTasks, Severity};
use crate::rust::templates::{self, ScriptKind};
use crate::state::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, Color32, RichText, Ui};
use std::path::PathBuf;

#[derive(Resource)]
struct ProblemsUi {
    show_warnings: bool,
    expanded: Option<usize>,
}

impl Default for ProblemsUi {
    fn default() -> Self {
        Self {
            show_warnings: true,
            expanded: None,
        }
    }
}

/// "New Rust Script" dialog state.
#[derive(Resource, Default)]
pub struct NewScriptDialog {
    pub open: bool,
    pub kind: Option<ScriptKind>,
    pub name: String,
    pub error: Option<String>,
}

fn severity_color(s: Severity) -> Color32 {
    match s {
        Severity::Error => crate::theme::error(),
        Severity::Warning => crate::theme::warning(),
        Severity::Note => crate::theme::info(),
    }
}

pub fn problems_ui(world: &mut World, ui: &mut Ui) {
    world.init_resource::<ProblemsUi>();
    let mut st = world.remove_resource::<ProblemsUi>().unwrap();
    let tasks = world.resource::<CargoTasks>().clone();
    let mut run: Option<CargoCommand> = None;
    let mut open: Option<(PathBuf, usize, usize)> = None;
    ui.horizontal_wrapped(|ui| {
        let busy = tasks.running();
        for c in [CargoCommand::Check, CargoCommand::Clippy, CargoCommand::Test, CargoCommand::Fmt] {
            let label = match c {
                CargoCommand::Check => "Check",
                CargoCommand::Clippy => "Clippy",
                CargoCommand::Test => "Test",
                CargoCommand::Fmt => "Format",
                _ => c.label(),
            };
            if ui.add_enabled(busy.is_none(), egui::Button::new(label)).on_hover_text(format!("cargo {}", c.label())).clicked() {
                run = Some(c);
            }
        }
        ui.separator();
        if ui.button("New Rust Script…").clicked() {
            world.resource_mut::<NewScriptDialog>().open = true;
        }
        if ui.button("Reload Editor with New Code").on_hover_text("Build this project's editor and restart into it; the session (including unsaved changes) is restored").clicked() {
            crate::session::request_reload(world);
        }
        ui.separator();
        let mut cos = tasks.check_on_save;
        if ui.checkbox(&mut cos, "Check on save").changed() {
            world.resource_mut::<CargoTasks>().check_on_save = cos;
        }
        ui.checkbox(&mut st.show_warnings, "Warnings");
        if let Some((c, t)) = busy {
            ui.spinner();
            ui.label(format!("cargo {} · {:.0}s", c.label(), t.as_secs_f32()));
        }
    });
    ui.separator();
    runtime_problems(world, ui);
    lsp_section(world, ui, &mut open);
    let Some(result) = tasks.problems() else {
        if let Some((f, l, c)) = open.take() {
            crate::rust::open_in_editor(world, &f, l, c);
        }
        ui.weak("No results yet. Saving a .rs file runs `cargo check` automatically.");
        world.insert_resource(st);
        return;
    };
    ui.horizontal(|ui| {
        let (e, w) = (
            result.count(Severity::Error),
            result.count(Severity::Warning),
        );
        let head = if result.success {
            RichText::new(format!("cargo {} succeeded", result.command.label()))
                .color(crate::theme::success())
        } else {
            RichText::new(format!("cargo {} FAILED", result.command.label()))
                .color(severity_color(Severity::Error))
        };
        ui.label(head.strong());
        ui.weak(format!(
            "{e} errors · {w} warnings · {:.1}s",
            result.duration.as_secs_f32()
        ));
        for s in &result.summary {
            ui.label(RichText::new(s).small().monospace());
        }
    });
    let ws = world
        .get_resource::<crate::rust::RustProject>()
        .map(|p| p.workspace.clone())
        .unwrap_or_default();
    // Per-test results of the last `cargo test`.
    if let Some(t) = tasks
        .last_of(CargoCommand::Test)
        .filter(|t| !t.tests.is_empty())
    {
        use crate::rust::cargo::TestStatus;
        let (pass, fail, ign) = (
            t.tests
                .iter()
                .filter(|x| x.status == TestStatus::Passed)
                .count(),
            t.tests
                .iter()
                .filter(|x| x.status == TestStatus::Failed)
                .count(),
            t.tests
                .iter()
                .filter(|x| x.status == TestStatus::Ignored)
                .count(),
        );
        egui::CollapsingHeader::new(
            RichText::new(format!(
                "Tests: {pass} passed · {fail} failed · {ign} ignored"
            ))
            .color(if fail > 0 {
                crate::theme::error()
            } else {
                crate::theme::success()
            }),
        )
        .id_salt("test_results")
        .default_open(fail > 0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("tests_scroll")
                .max_height(240.0)
                .show(ui, |ui| {
                    let mut sorted = t.tests.clone();
                    sorted.sort_by_key(|x| {
                        (
                            x.status != TestStatus::Failed,
                            x.status != TestStatus::Passed,
                            x.name.clone(),
                        )
                    });
                    for x in &sorted {
                        let (mark, color) = match x.status {
                            TestStatus::Passed => (crate::icons::CHECK, crate::theme::success()),
                            TestStatus::Failed => (crate::icons::X, crate::theme::error()),
                            TestStatus::Ignored => ("–", crate::theme::muted()),
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(mark).color(color));
                            ui.label(RichText::new(&x.name).monospace().small());
                            if let Some((f, line)) = &x.location {
                                let rel = f.strip_prefix(&ws).unwrap_or(f).display().to_string();
                                if ui
                                    .link(RichText::new(format!("{rel}:{line}")).small())
                                    .clicked()
                                {
                                    open = Some((f.clone(), *line, 1));
                                }
                            }
                        });
                        if x.status == TestStatus::Failed && !x.output.is_empty() {
                            ui.label(
                                RichText::new(&x.output)
                                    .monospace()
                                    .small()
                                    .color(crate::theme::muted()),
                            );
                        }
                    }
                });
        });
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, d) in result.diagnostics.iter().enumerate() {
                if d.severity == Severity::Warning && !st.show_warnings {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(match d.severity {
                            Severity::Error => "error",
                            Severity::Warning => "warning",
                            Severity::Note => "note",
                        })
                        .color(severity_color(d.severity))
                        .monospace(),
                    );
                    if let Some(f) = &d.file {
                        let rel = f.strip_prefix(&ws).unwrap_or(f).display().to_string();
                        if ui
                            .link(
                                RichText::new(format!("{rel}:{}:{}", d.line, d.column)).monospace(),
                            )
                            .on_hover_text("Open in your code editor")
                            .clicked()
                        {
                            open = Some((f.clone(), d.line, d.column));
                        }
                    }
                    let r = ui.add(egui::Label::new(&d.message).sense(egui::Sense::click()));
                    if r.clicked() {
                        st.expanded = if st.expanded == Some(i) {
                            None
                        } else {
                            Some(i)
                        };
                    }
                    if let Some(code) = &d.code {
                        ui.weak(code);
                    }
                });
                if st.expanded == Some(i) {
                    ui.add(egui::Label::new(RichText::new(&d.rendered).monospace().small()).wrap());
                }
            }
        });
    world.insert_resource(st);
    if let Some(c) = run {
        crate::rust::cargo::run(world, c);
    }
    if let Some((f, l, c)) = open {
        crate::rust::open_in_editor(world, &f, l, c);
    }
}

/// Modal for creating a script from a template.
pub fn new_script_dialog(world: &mut World, ctx: &egui::Context) {
    world.init_resource::<NewScriptDialog>();
    if !world.resource::<NewScriptDialog>().open {
        return;
    }
    let mut d = world.remove_resource::<NewScriptDialog>().unwrap();
    let mut create = false;
    let dismissed =
        crate::ui::window::dialog(ctx, "new_script", "New Rust Script", 600.0, true, |ui| {
            ui.weak("Creates a module in the game crate's scripts/ folder and wires it in.");
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = crate::design::space::XXS;
            for k in ScriptKind::ALL {
                let on = d.kind == Some(k);
                let s = crate::design::surfaces_of(ui);
                // The whole row is the choice: name on the left, what it is beside it.
                let (rect, r) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 28.0),
                    egui::Sense::click(),
                );
                r.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, k.label())
                });
                let ht = crate::design::motion::hover(ui.ctx(), r.id, r.hovered() && !on);
                let c = egui::CornerRadius::same(crate::design::radius::CORNER);
                let p = ui.painter();
                p.rect_filled(
                    rect,
                    c,
                    if on {
                        ui.visuals().selection.bg_fill
                    } else {
                        s.border.gamma_multiply(0.6 * ht)
                    },
                );
                let dot = egui::pos2(rect.left() + 16.0, rect.center().y);
                p.circle_stroke(
                    dot,
                    6.0,
                    egui::Stroke::new(
                        1.5,
                        if on {
                            crate::theme::accent()
                        } else {
                            s.border_strong
                        },
                    ),
                );
                if on {
                    p.circle_filled(dot, 3.0, crate::theme::accent());
                }
                p.text(
                    egui::pos2(rect.left() + 32.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    k.label(),
                    egui::FontId::proportional(crate::design::font::BODY),
                    s.text_strong,
                );
                let mut job = egui::text::LayoutJob::simple_singleline(
                    k.description().to_string(),
                    egui::FontId::proportional(crate::design::font::SMALL),
                    s.text_weak,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 172.0);
                let g = p.layout_job(job);
                p.galley(
                    egui::pos2(rect.left() + 164.0, rect.center().y - g.size().y / 2.0),
                    g,
                    s.text_weak,
                );
                crate::ui::kit::focus_visible(ui, &r, rect.shrink(2.0));
                if r.clicked() {
                    d.kind = Some(k);
                    if d.name.is_empty()
                        || ScriptKind::ALL.iter().any(|x| x.default_name() == d.name)
                    {
                        d.name = k.default_name().to_string();
                    }
                }
            }
            ui.spacing_mut().item_spacing.y = crate::design::space::MD;
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Name");
                let r =
                    ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    create = true;
                }
            });
            if let Err(e) = templates::validate_name(&d.name) {
                if !d.name.is_empty() {
                    ui.colored_label(crate::theme::warning(), e);
                }
            } else {
                ui.weak(format!("→ scripts/{}.rs", templates::snake_case(&d.name)));
            }
            if let Some(e) = &d.error {
                ui.colored_label(crate::theme::error(), e);
            }
            crate::ui::window::dialog_buttons(ui, |ui| {
                let ok = d.kind.is_some() && templates::validate_name(&d.name).is_ok();
                if ui
                    .add_enabled_ui(ok, |ui| crate::design::primary_button(ui, "Create"))
                    .inner
                    .clicked()
                {
                    create = true;
                }
                if crate::design::secondary_button(ui, "Cancel").clicked() {
                    d.open = false;
                }
            });
        });
    if dismissed {
        d.open = false;
    }
    if create {
        if let Some(kind) = d.kind {
            match templates::create_script(world, kind, &d.name) {
                Ok(_) => {
                    d = NewScriptDialog::default();
                    world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Problems;
                }
                Err(e) => d.error = Some(e),
            }
        }
    }
    world.insert_resource(d);
}

/// rust-analyzer's own diagnostics (when its language server is running).
fn lsp_section(world: &mut World, ui: &mut Ui, open: &mut Option<(PathBuf, usize, usize)>) {
    use crate::rust::analyzer_lsp::{LspDiagnostics, LspState};
    let Some(lsp) = world.get_resource::<LspDiagnostics>() else {
        return;
    };
    let state = lsp.state();
    if state == LspState::Off {
        return;
    }
    let diags = lsp.diagnostics();
    let title = match &state {
        LspState::Starting => "rust-analyzer: starting…".to_string(),
        LspState::Running { indexing: true } => format!(
            "rust-analyzer: {}… · {} problems",
            lsp.progress_title(),
            diags.len()
        ),
        LspState::Running { indexing: false } => format!(
            "rust-analyzer: {} errors · {} warnings · {} hints",
            lsp.count(Severity::Error),
            lsp.count(Severity::Warning),
            lsp.count(Severity::Note)
        ),
        LspState::Failed(e) => format!("rust-analyzer: {e}"),
        LspState::Off => unreachable!(),
    };
    let ws = world
        .get_resource::<crate::rust::RustProject>()
        .map(|p| p.workspace.clone())
        .unwrap_or_default();
    let color = if matches!(state, LspState::Failed(_))
        || diags.iter().any(|d| d.severity == Severity::Error)
    {
        crate::theme::error()
    } else {
        crate::theme::muted()
    };
    egui::CollapsingHeader::new(RichText::new(title).color(color))
        .id_salt("lsp_diags")
        .default_open(true)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("lsp_scroll")
                .max_height(200.0)
                .show(ui, |ui| {
                    for d in &diags {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(match d.severity {
                                    Severity::Error => "error",
                                    Severity::Warning => "warning",
                                    Severity::Note => "hint",
                                })
                                .color(severity_color(d.severity))
                                .monospace(),
                            );
                            if let Some(f) = &d.file {
                                let rel = f.strip_prefix(&ws).unwrap_or(f).display().to_string();
                                if ui
                                    .link(
                                        RichText::new(format!("{rel}:{}:{}", d.line, d.column))
                                            .monospace(),
                                    )
                                    .clicked()
                                {
                                    *open = Some((f.clone(), d.line, d.column));
                                }
                            }
                            let code = d
                                .code
                                .as_deref()
                                .map(|c| format!(" [{c}]"))
                                .unwrap_or_default();
                            ui.label(format!("{}{code}", d.message));
                        });
                    }
                });
        });
}

/// Failures reported by game runtimes (crashes, failed starts, errors,
/// asset failures), from `runtime_host`.
fn runtime_problems(world: &mut World, ui: &mut Ui) {
    use becy_runtime::host::RuntimeEvent;
    let mgr = world.resource::<crate::runtime_host::RuntimeManager>();
    let mut rows: Vec<(String, String, bool)> = Vec::new(); // (runtime, message, is_error)
    for (id, m) in mgr.failures.iter().rev() {
        rows.push((format!("{id}"), m.clone(), true));
    }
    for h in mgr.hosts() {
        for e in h.events.iter().rev().take(50) {
            match e {
                RuntimeEvent::Error(m) => rows.push((format!("{}", h.id), m.clone(), false)),
                RuntimeEvent::AssetError { path, error } => {
                    rows.push((format!("{}", h.id), format!("asset {path}: {error}"), false))
                }
                _ => {}
            }
        }
    }
    if rows.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(egui::RichText::new(format!("Runtime ({})", rows.len())).strong())
        .id_salt("runtime_problems")
        .default_open(true)
        .show(ui, |ui| {
            for (rt, msg, err) in rows {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(if err {
                            crate::icons::X
                        } else {
                            crate::icons::WARNING
                        })
                        .color(if err {
                            crate::theme::error()
                        } else {
                            crate::theme::warning()
                        }),
                    );
                    ui.label(egui::RichText::new(rt).small().weak());
                    ui.label(msg);
                });
            }
        });
    ui.separator();
}
