# MCP and AI integration

Becy runs a local Model Context Protocol (MCP) server. An AI client can inspect, edit, run, screenshot and debug the open project through the same undoable commands a person uses. The client does not generate code and hope it works; it calls the editor.

Applies to Becy 1.0.0.

## Requirements

- Becy 1.0.0, with the project open.
- An MCP client: Claude Desktop, Codex, Claude Code, Cursor, or any client that supports the protocol.
- No cloud account for Becy. The server listens on loopback only.

## Enable the server

1. Open the project in Becy.
2. Open **Settings (gear) > MCP / AI Integration…**.
3. Choose **Start MCP Server**.
4. Optional: tick **Start with the editor** to start it automatically for this project. It is off by default.
5. Choose **Test Connection** to check `initialize` and `tools/list` against the live server.

The settings are stored per project in `Library/mcp/settings.ron`. The bearer token is in `Library/mcp/token`, with mode 0600. `Library/` is local state and stays out of version control.

## Connect Claude Desktop

1. In the MCP window, choose **Copy Claude Desktop Configuration**.
2. Open `~/Library/Application Support/Claude/claude_desktop_config.json` on macOS. On Windows it is `%APPDATA%\Claude\claude_desktop_config.json`.
3. Paste the configuration. It looks like this:

```json
{
  "mcpServers": {
    "becy": {
      "command": "/Applications/Becy.app/Contents/MacOS/becy",
      "args": [
        "--mcp-bridge",
        "/Users/you/Games/MyGame"
      ]
    }
  }
}
```

4. Restart the client.
5. Ask the client to list its tools, or call `becy_status`.

The copied configuration contains this editor's real executable path and the project path, so use the copy from Becy rather than the example above.

## Connect Codex

Choose **Copy Codex Configuration** in Becy. The copied TOML looks like this:

```toml
[mcp_servers.becy]
command = "/Applications/Becy.app/Contents/MacOS/becy"
args = ["--mcp-bridge", "/Users/you/Games/MyGame"]
startup_timeout_sec = 20
tool_timeout_sec = 330
```

Paste it into `~/.codex/config.toml` and restart Codex. The timeout is 330 seconds because a screenshot, build or approval can take longer than a normal request.

## Connect over HTTP

Clients that support Streamable HTTP can skip the bridge. Choose **Copy HTTP Configuration** in Becy. It contains the loopback URL and a bearer token:

```json
{
  "mcpServers": {
    "becy": {
      "type": "http",
      "url": "http://127.0.0.1:<port>/mcp",
      "headers": {
        "Authorization": "Bearer <token>"
      }
    }
  }
}
```

Use the URL and token from the copy button. The server binds to `127.0.0.1` only and checks the `Origin` header.

## How the bridge works

The client launches:

```sh
<path-to-becy> --mcp-bridge <project-folder>
```

This process is a small stdio bridge. It does not start Bevy or the editor; it starts in milliseconds. It forwards JSON-RPC from stdin to the running editor's local HTTP endpoint, using the port and token in `<project>/Library/mcp/endpoint.json`, and writes replies to stdout.

If Becy is not running, or the server is off, the bridge still answers `initialize` and exposes a `becy_status` tool. The tool explains how to open the project and start the server. Other calls return `BECY_NOT_RUNNING`.

## Tools

The server exposes 85 tools in 13 categories. Examples:

| Category | Tools |
|---|---|
| PROJECT | `get_context` (start here), `get_capabilities`, `get_project_info` |
| SCENE | `inspect_scene`, `list_scenes`, `open_scene`, `new_scene`, `save_scene`, `undo`, `redo`, `get_change_history` |
| ENTITY | `inspect_entity`, `find_entities`, `find_entities_in_region`, `create_entity`, `delete_entities`, `reparent_entity`, `set_transform` |
| COMPONENT | `add_component`, `remove_component`, `set_component_property`, `list_component_types`, `describe_component_type` |
| PREFAB | `instantiate_prefab`, `create_prefab`, `apply_prefab_overrides`, `revert_prefab_overrides`, `unpack_prefab` |
| ASSET | `search_assets`, `inspect_asset`, `get_asset_preview`, `assign_asset` |
| VIEWPORT | `capture_viewport`, `capture_viewport_region`, `capture_game_window`, `capture_game_region`, `select_entities`, `focus_entity`, `set_camera_view` |
| DEBUG | `get_debug_layers`, `set_debug_layers`, `validate_scene`, `validate_project`, `diagnose_scene_issue`, `diagnose_runtime_issue`, `investigate_visual_issue`, `get_logs` |
| RUNTIME | `get_runtime_state`, `play`, `simulate`, `pause`, `resume`, `step`, `stop`, `set_time_scale`, `watch_property`, `read_watches` |
| PROFILING | `get_performance` |
| WORKFLOW | transactions, `apply_operations`, `preview_operations`, `set_task`, `create_gameplay_entity`, `setup_camera`, `place_objects`, `snap_to_ground` |
| CODE | `search_source`, `read_source_file`, `find_definition`, `open_source_file`, `cargo_run_task`, `get_cargo_status` |
| BUILD | `get_build_status`, `prepare_build`, `start_build` |

`get_context` is the recommended first call. It describes the project, the open scene and the current selection.

The client can also read resources:

`becy://context`, `becy://capabilities`, `becy://guide`, `becy://project`, `becy://scene/current`, `becy://scene/entities`, `becy://selection`, `becy://assets`, `becy://runtime`, `becy://diagnostics`, `becy://build`, `becy://history`, `becy://task`, `becy://audit`, `becy://entity/{id}`, `becy://asset/{path}`.

Prompts: `becy_workflow`, `fix_visual_bug`, `build_scene`, `debug_gameplay`.

## What editing through MCP guarantees

- **Every scene change is an editor command.** It is undoable, labelled `AI: …` in the history, marks the scene dirty, and respects prefab overrides and locked scenes.
- **Every mutating call is atomic.** It runs inside a held history transaction and is cancelled on error. The reply includes a list of changes.
- **Transactions group calls.** `begin_transaction` / `commit_transaction` / `rollback_transaction` make one undo step. `apply_operations` is an atomic batch with `$alias` references. `preview_operations` is a dry run that reports problems and restores the scene, selection and dirty flag.
- **Play mode is separate.** An edit during Play affects the running game only, is flagged `runtime_only`, and is discarded on Stop.
- **Errors are structured.** They carry a code, a message, a suggestion and details. For example, `COMPONENT_NOT_FOUND` lists the components the entity does have.

A useful pattern for an AI client:

1. `get_context`
2. `inspect_scene` and `find_entities`
3. `preview_operations`
4. `apply_operations`
5. `capture_viewport`
6. `undo` if the result is wrong

## Permissions and approvals

The MCP window has three permission levels:

| Level | Default | Covers |
|---|---|---|
| Read | On | Inspection, queries, screenshots, logs |
| Edit | On | Scene edits, component edits, undoable commands |
| Dangerous | Off | Prefab source edits, destructive or bulk changes, builds |

Dangerous tools, large deletions and bulk edits, and discarding unsaved changes wait for **Allow** or **Deny** in Becy. The threshold for bulk changes is configurable. A denied request returns `USER_DENIED`; an unanswered one returns `CONFIRMATION_TIMEOUT`.

Every call is recorded in the audit log: time, client, tool, target, change and result. The log is in the window and in `Library/mcp/audit.jsonl`.

## Security

- The server is off until you enable it for a project.
- It binds to `127.0.0.1` only.
- Requests need the per-project bearer token. The token file is mode 0600 and lives under `Library/`, which is git-ignored.
- Origin checks block DNS-rebinding style requests from web pages.
- Request size and time limits apply.
- There is no shell tool. Source access is read-only and restricted to the project root. `target/`, `Library/`, `dist/`, `.git` and `.env` are excluded.
- Cargo runs through the editor's task runner with fixed commands.
- Scene paths through MCP must stay inside the project's `assets/` folder.

The server is a local control surface. It does not send your project or credentials to a remote service. Your MCP client may process tool results remotely according to its own policy.

## Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| Client says `BECY_NOT_RUNNING` | Becy is closed, or the server is off | Open the project and choose **Start MCP Server**, then retry |
| `Becy rejected the token` | Token changed or the config is from another project | Copy the configuration again from the MCP window |
| `Test Connection` fails | Server not started, or the client was launched from a stale binary | Start the server, check the endpoint file, and copy the config again |
| Tools list is empty | Client cache | Restart the client or re-list tools |
| Edit returns `USER_DENIED` | A person denied the approval | Ask for approval, or change the permission level deliberately |
| Edit returns `CONFIRMATION_TIMEOUT` | Nobody answered in Becy | Approve in the Becy window and retry |
| HTTP client gets 401 | Missing or wrong bearer token | Use the token from **Copy HTTP Configuration** |
| AI cannot read a source file | Path outside the workspace, or an excluded folder | Ask for a path inside the project; `target/`, `Library/`, `dist/`, `.git` and `.env` are blocked |
| Approval prompt never appears | Window is behind another window | Bring Becy to the front |

The bridge writes nothing to the project. The editor writes the endpoint file, token, settings and audit log under `Library/mcp/`.

## Limitations

- MCP controls one open project and one editor. Two editors must not share the same `Library/` at the same time.
- The editor must be running for tools other than `becy_status`.
- The feature set is the editor's own command set. If a feature has no editor command, it has no MCP tool.
- The AI model is not included. Becy supplies the tools, not the model or the client.
- Streamable HTTP support depends on the client. The stdio bridge works with clients that launch a local command.

## Related

- [Debugging and profiling](debugging-and-profiling.md)
- [Rust scripting](rust-scripting.md)
- [Troubleshooting](troubleshooting.md)
