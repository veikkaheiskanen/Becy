//! Settings ▸ MCP / AI Integration: server status and controls, one-click
//! client configuration, permissions, pending approvals, the AI task and the
//! audit log. Approvals also pop up on their own while pending.

use super::{EndpointInfo, McpState, ServerStatus, bridge, start_server, stop_server};
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText};

pub fn windows(world: &mut World, ctx: &egui::Context) {
    approvals_window(world, ctx);
    let mut open = world.resource::<McpState>().ui_open;
    if !open {
        return;
    }
    crate::ui::window::MacWindow::new("becy_mcp_window", "MCP / AI Integration")
        .size(640.0, 640.0)
        .scroll()
        .show(ctx, &mut open, |ui| panel(world, ui));
    if !open {
        world.resource_mut::<McpState>().ui_open = false;
    }
}

fn copy_button(ui: &mut egui::Ui, label: &str, text: String, hint: &str) {
    let r = ui.button(label).on_hover_text(hint);
    if r.clicked() {
        ui.ctx().copy_text(text);
    }
}

fn panel(world: &mut World, ui: &mut egui::Ui) {
    let (status, settings, clients, root, token) = {
        let s = world.resource::<McpState>();
        (
            s.status.clone(),
            s.settings.clone(),
            s.clients.clone(),
            s.project_root.clone(),
            s.token.clone(),
        )
    };
    let running = matches!(status, ServerStatus::Running { .. });
    ui.label(RichText::new("Let AI clients (Claude Desktop, Codex, …) see and operate this editor: inspect and edit the scene, run the game, take screenshots, debug — through Becy's own undoable editor commands.").weak());
    ui.add_space(6.0);
    egui::Grid::new("mcp_status")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            ui.label("MCP Status:");
            match &status {
                ServerStatus::Running { .. } => ui.label(
                    RichText::new(format!(
                        "{i_record}  Running",
                        i_record = crate::icons::RECORD
                    ))
                    .color(crate::theme::success()),
                ),
                ServerStatus::Stopped => ui.label(
                    RichText::new(format!(
                        "{i_circle}  Stopped",
                        i_circle = crate::icons::CIRCLE
                    ))
                    .weak(),
                ),
                ServerStatus::Failed(e) => ui.label(
                    RichText::new(format!("{i_x}  Failed: {e}", i_x = crate::icons::X))
                        .color(crate::theme::error()),
                ),
            };
            ui.end_row();
            ui.label("Endpoint:");
            match &status {
                ServerStatus::Running { port } => {
                    ui.monospace(format!("http://127.0.0.1:{port}/mcp"))
                }
                _ => ui.label(RichText::new("—").weak()),
            };
            ui.end_row();
            ui.label("Transport:");
            ui.label("stdio bridge (desktop clients) → Streamable HTTP on localhost only");
            ui.end_row();
            ui.label("Authentication:");
            ui.label(if settings.require_auth {
                "bearer token (project-local, in Library/mcp)"
            } else {
                "OFF — any local process can connect"
            });
            ui.end_row();
            ui.label("Connected clients:");
            if clients.is_empty() {
                ui.label(RichText::new("none yet").weak());
            } else {
                ui.vertical(|ui| {
                    for c in &clients {
                        let ago = c
                            .last_seen
                            .map(|t| format!("{}s ago", t.elapsed().as_secs()))
                            .unwrap_or_default();
                        ui.label(format!(
                            "{} {} · {} requests · {ago}",
                            c.name, c.version, c.requests
                        ));
                    }
                });
            }
            ui.end_row();
            ui.label("Available tools:");
            ui.label(format!(
                "{} tools in {} categories, {} resources",
                super::tools::all().len(),
                super::tools::Category::ALL.len(),
                super::resources::RESOURCES.len()
            ));
            ui.end_row();
        });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!running, egui::Button::new("Start MCP Server"))
            .clicked()
        {
            start_server(world);
        }
        if ui
            .add_enabled(running, egui::Button::new("Stop MCP Server"))
            .clicked()
        {
            stop_server(world);
        }
        if ui
            .add_enabled(running, egui::Button::new("Restart MCP Server"))
            .clicked()
        {
            start_server(world);
        }
        let mut enabled = settings.enabled;
        if ui
            .checkbox(&mut enabled, "Start with the editor")
            .on_hover_text("Explicit opt-in, per project")
            .changed()
        {
            let mut s = world.resource_mut::<McpState>();
            s.settings.enabled = enabled;
            let _ = s.save_settings();
        }
    });

    ui.add_space(crate::design::space::LG);
    crate::design::section_header(ui, "Connect a client");
    let exe = bridge::bridge_command();
    let endpoint = EndpointInfo::read(&root);
    match &exe {
        Some(exe) => {
            ui.horizontal_wrapped(|ui| {
                copy_button(
                    ui,
                    "Copy Claude Desktop Configuration",
                    bridge::claude_desktop_config(exe, &root),
                    &format!(
                        "Paste into {} (merge into \"mcpServers\"), then restart Claude Desktop.",
                        bridge::claude_config_location()
                    ),
                );
                copy_button(
                    ui,
                    "Copy Codex Configuration",
                    bridge::codex_config(exe, &root),
                    "Paste into ~/.codex/config.toml, then restart Codex.",
                );
            });
            ui.label(
                RichText::new(format!(
                    "Both launch this editor binary as a small stdio bridge:\n{} {} \"{}\"",
                    exe.display(),
                    bridge::BRIDGE_FLAG,
                    root.display()
                ))
                .small()
                .weak(),
            );
        }
        None => {
            ui.label("The editor executable path is unknown; use the HTTP configuration.");
        }
    }
    ui.horizontal_wrapped(|ui| {
        match (&endpoint, running) {
            (Some(ep), true) => {
                copy_button(ui, "Copy HTTP Configuration", bridge::http_config(&root, &ep.url(), &ep.token), "For clients with Streamable HTTP support (Claude Code, Cursor…). Contains the token: keep it private.");
                copy_button(ui, "Copy Codex HTTP Configuration", bridge::codex_http_config(&root, &ep.url()), "Codex via HTTP; set BECY_MCP_TOKEN to the token (Copy Token).");
                copy_button(ui, "Copy Token", ep.token.clone(), "The bearer token for HTTP clients");
            }
            _ => {
                ui.label(RichText::new("Start the server for HTTP configurations.").weak());
            }
        }
    });
    ui.horizontal(|ui| {
        let test = world.resource::<McpState>().test_result.clone();
        if ui
            .add_enabled(running, egui::Button::new("Test Connection"))
            .clicked()
        {
            if let ServerStatus::Running { port } = status {
                *test.lock_ok() = Some("testing…".into());
                let token = token.clone();
                let t2 = test.clone();
                std::thread::spawn(move || {
                    let r = super::server::test_connection(port, &token);
                    *t2.lock_ok() = Some(match r {
                        Ok(s) => s,
                        Err(e) => format!("FAILED: {e}"),
                    });
                });
            }
        }
        if let Some(r) = test.lock_ok().as_ref() {
            ui.label(r);
        }
    });

    ui.add_space(crate::design::space::LG);
    crate::design::section_header(ui, "Permissions");
    let mut s = settings.clone();
    ui.checkbox(
        &mut true.clone(),
        "Read: inspect, search, screenshot, profile, debug (always on)",
    );
    ui.checkbox(
        &mut s.allow_edit,
        "Edit: create, modify, move, configure, save, play",
    );
    ui.checkbox(
        &mut s.allow_dangerous,
        "Dangerous: prefab source changes, builds/packaging (each still needs approval)",
    );
    ui.checkbox(
        &mut s.confirm_dangerous,
        "Ask me before dangerous or large operations",
    );
    ui.horizontal(|ui| {
        ui.label("Ask before deleting more than");
        ui.add(egui::DragValue::new(&mut s.bulk_delete_threshold).range(1..=1000));
        ui.label("objects");
    });
    ui.checkbox(
        &mut s.require_auth,
        "Require the token (restart the server to apply)",
    );
    ui.checkbox(
        &mut s.audit_to_file,
        "Write the audit log to Library/mcp/audit.jsonl",
    );
    ui.horizontal(|ui| {
        ui.label("Port:");
        ui.add(egui::DragValue::new(&mut s.port).range(1024..=65000));
        ui.label(RichText::new("(next free port is used if taken)").weak());
    });
    if s != settings {
        let mut st = world.resource_mut::<McpState>();
        st.settings = s;
        let _ = st.save_settings();
    }

    let task = world.resource::<McpState>().task.clone();
    if !task.task.is_empty() || !task.changes.is_empty() {
        ui.add_space(crate::design::space::LG);
        crate::design::section_header(ui, "Current AI task");
        if !task.task.is_empty() {
            ui.label(format!("{}  [{}]", task.task, task.status));
        }
        if !task.relevant_entities.is_empty() {
            ui.label(
                RichText::new(format!("Entities: {}", task.relevant_entities.join(", "))).small(),
            );
        }
        for c in task.changes.iter().rev().take(6) {
            ui.label(RichText::new(format!("• {c}")).small());
        }
        if let Some(r) = &task.result {
            ui.label(RichText::new(format!("Result: {r}")).strong());
        }
    }

    ui.separator();
    ui.collapsing("Audit log", |ui| {
        let entries: Vec<super::AuditEntry> = world
            .resource::<McpState>()
            .audit
            .iter()
            .rev()
            .take(60)
            .cloned()
            .collect();
        if entries.is_empty() {
            ui.label(RichText::new("No MCP operations yet.").weak());
        }
        egui::Grid::new("mcp_audit")
            .striped(true)
            .num_columns(5)
            .show(ui, |ui| {
                for e in entries {
                    ui.label(RichText::new(&e.client).small());
                    ui.label(RichText::new(&e.tool).small().monospace());
                    ui.label(RichText::new(&e.target).small());
                    ui.label(RichText::new(&e.change).small());
                    ui.label(if e.result == "success" {
                        RichText::new(crate::icons::CHECK).small()
                    } else {
                        RichText::new(crate::icons::X)
                            .small()
                            .color(crate::theme::error())
                    });
                    ui.end_row();
                }
            });
    });
}

/// Pending dangerous operations: shown on top until decided.
fn approvals_window(world: &mut World, ctx: &egui::Context) {
    let pending: Vec<super::Approval> = world
        .resource::<McpState>()
        .approvals
        .iter()
        .filter(|a| a.decision.is_none() && a.created.elapsed() < super::APPROVAL_TIMEOUT)
        .cloned()
        .collect();
    if pending.is_empty() {
        return;
    }
    let mut decisions = Vec::new();
    // A request from outside is answered, not closed: no lights.
    let width = 460.0_f32.min(ctx.content_rect().width() - 40.0);
    egui::Area::new(egui::Id::new("becy_mcp_approvals"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 72.0])
        .show(ctx, |ui| {
            crate::ui::window::frame(ui.visuals()).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                let (bar, _) = ui.allocate_exact_size(
                    egui::vec2(width, crate::ui::window::BAR),
                    egui::Sense::hover(),
                );
                crate::ui::window::title_bar(
                    ui,
                    egui::Id::new("becy_mcp_approvals"),
                    bar,
                    "AI wants to make a change",
                    true,
                    false,
                    crate::ui::window::Lights::NONE,
                );
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(crate::ui::window::PAD as i8))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = crate::design::space::SM;
                        ui.set_width(ui.available_width());
                        for a in &pending {
                            crate::design::card(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!("{} asks to {}", a.client, a.summary))
                                        .strong(),
                                );
                                ui.label(
                                    RichText::new(format!("tool: {}", a.tool))
                                        .small()
                                        .monospace(),
                                );
                                for w in &a.warnings {
                                    ui.label(
                                        RichText::new(format!(
                                            "{i_warning}  {w}",
                                            i_warning = crate::icons::WARNING
                                        ))
                                        .color(crate::theme::warning()),
                                    );
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "Waiting {}s / {}s",
                                        a.created.elapsed().as_secs(),
                                        super::APPROVAL_TIMEOUT.as_secs()
                                    ))
                                    .small()
                                    .weak(),
                                );
                                crate::ui::window::dialog_buttons(ui, |ui| {
                                    if crate::design::primary_button(ui, "Allow").clicked() {
                                        decisions.push((a.id, true));
                                    }
                                    if crate::design::secondary_button(ui, "Deny").clicked() {
                                        decisions.push((a.id, false));
                                    }
                                });
                            });
                        }
                    });
            });
        });
    let mut st = world.resource_mut::<McpState>();
    for (id, allow) in decisions {
        st.decide(id, allow);
    }
}
