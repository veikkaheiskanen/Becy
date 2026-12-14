//! ASSET tools: search the project's content, inspect metadata and
//! dependencies, preview images, and assign assets to objects. The AI
//! should reuse existing content before creating anything new.

use super::*;
use crate::assets::{AssetDatabase, AssetKind, AssetRecord, ImportStatus};
use crate::mcp::{ImageData, McpState, Outcome, Reply, capture, query, reflect_json};
use becy_runtime::AssetUuid;

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "search_assets",
            category: Category::Asset,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Search the project's assets (fuzzy on path/name) by kind and folder. Returns path, kind, size/dimensions metadata, import status and whether a preview exists. Search BEFORE creating meshes/materials/prefabs: reuse what exists.",
            params: const {
                &[
                    opt("query", Ty::Str, "words to match, e.g. 'rock', 'stone mat'"),
                    opt(
                        "kind",
                        Ty::Enum(&[
                            "Scene",
                            "Prefab",
                            "Model",
                            "Texture",
                            "Material",
                            "Shader",
                            "Audio",
                            "Font",
                            "Animation",
                            "Script",
                            "Data",
                            "Other",
                        ]),
                        "asset kind",
                    ),
                    opt("folder", Ty::Str, "folder prefix, e.g. props/"),
                    opt("offset", Ty::Int, "pagination offset"),
                    opt("limit", Ty::Int, "max results (default 30)"),
                ]
            },
            returns: "{ total, assets: [{ path, kind, uuid, metadata, has_preview, status }] }",
            example: "{\"query\": \"rock\", \"kind\": \"Model\"}",
            handler: search,
            risk: None,
        },
        ToolDef {
            name: "inspect_asset",
            category: Category::Asset,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Details of one asset: metadata (dimensions, vertex counts…), import status/errors, importer settings, dependencies (incl. missing ones), dependents, and the objects in the open scene(s) that use it.",
            params: const {
                &[
                    req("asset", Ty::Str, "asset path (relative to assets/) or UUID"),
                    opt(
                        "used_by_limit",
                        Ty::Int,
                        "max scene users listed (default 30)",
                    ),
                ]
            },
            returns: "{ asset, dependencies, missing_dependencies, dependents, used_by }",
            example: "{\"asset\": \"materials/stone.mat.ron\"}",
            handler: inspect,
            risk: None,
        },
        ToolDef {
            name: "get_asset_preview",
            category: Category::Asset,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "A small preview image of an asset (texture contents, or the baked thumbnail of models, prefabs, materials, scenes) so you can choose content visually.",
            params: const {
                &[
                    req("asset", Ty::Str, "asset path or UUID"),
                    opt(
                        "max_size",
                        Ty::Int,
                        "longest side in pixels (default 256, max 1024)",
                    ),
                ]
            },
            returns: "image + { asset, width, height }",
            example: "{\"asset\": \"textures/bark.png\"}",
            handler: preview,
            risk: None,
        },
        ToolDef {
            name: "assign_asset",
            category: Category::Asset,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Use an asset on an object the way dragging it onto the object in the editor does: a Material becomes the object's MaterialRef, a Texture becomes its material's base colour texture. For other asset fields use set_component_property with the asset path.",
            params: const {
                &[
                    req("entity", Ty::Str, "target object"),
                    req("asset", Ty::Str, "material or texture path"),
                ]
            },
            returns: "{ entity, asset }",
            example: "{\"entity\": \"House\", \"asset\": \"materials/brick.mat.ron\"}",
            handler: assign,
            risk: None,
        },
    ]
}

fn kind_of(s: &str) -> Option<AssetKind> {
    AssetKind::ALL
        .into_iter()
        .find(|k| format!("{k:?}").eq_ignore_ascii_case(s) || k.label().eq_ignore_ascii_case(s))
}

fn db(world: &World) -> Result<&AssetDatabase, ToolError> {
    world
        .get_resource::<AssetDatabase>()
        .ok_or_else(|| ToolError::new("UNAVAILABLE", "The asset database is not loaded"))
}

fn has_preview(world: &World, r: &AssetRecord) -> bool {
    r.kind == AssetKind::Texture || r.has_thumbnail || thumb_path(world, r.uuid).is_file()
}

fn thumb_path(world: &World, id: AssetUuid) -> std::path::PathBuf {
    let root = world.resource::<McpState>().project_root.clone();
    crate::assets::pipeline::library_dir(&root)
        .join("thumbnails")
        .join(format!("{}.png", id.uuid()))
}

pub fn record_json(world: &World, r: &AssetRecord) -> Value {
    let mut v = json!({
        "path": r.path,
        "uuid": r.uuid.uuid().to_string(),
        "kind": format!("{:?}", r.kind),
        "size_bytes": r.size,
        "has_preview": has_preview(world, r),
    });
    if !r.metadata.is_empty() {
        v["metadata"] = json!(r.metadata);
    }
    match &r.status {
        ImportStatus::Failed(e) => v["status"] = json!({ "failed": e }),
        ImportStatus::Imported => {}
        other => v["status"] = json!(format!("{other:?}")),
    }
    if !r.missing_dependencies.is_empty() {
        v["missing_dependencies"] = json!(r.missing_dependencies);
    }
    v
}

fn search(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let kind = match s(a, "kind") {
        Some(k) => {
            Some(kind_of(k).ok_or_else(|| ToolError::invalid(format!("unknown kind '{k}'")))?)
        }
        None => None,
    };
    let folder = s(a, "folder").map(|f| f.trim_start_matches("assets/").to_lowercase());
    let q = s(a, "query").map(str::to_lowercase);
    let (offset, limit) = page(a, 30);
    let db = db(world)?;
    let mut hits: Vec<(i32, &AssetRecord)> = db
        .records()
        .filter(|r| kind.is_none_or(|k| r.kind == k))
        .filter(|r| {
            folder
                .as_ref()
                .is_none_or(|f| r.path.to_lowercase().starts_with(f))
        })
        .filter_map(|r| match &q {
            None => Some((0, r)),
            Some(q) => {
                // Every word must match somewhere; score by fuzzy match of the whole query.
                let path = r.path.to_lowercase();
                let words_ok = q.split_whitespace().all(|w| path.contains(w));
                let fuzzy = crate::commands::fuzzy_score(q, r.file_name());
                match (words_ok, fuzzy) {
                    (true, f) => Some((1000 + f.unwrap_or(0), r)),
                    (false, Some(f)) if f > 0 => Some((f, r)),
                    _ => None,
                }
            }
        })
        .collect();
    hits.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.1.path.cmp(&y.1.path)));
    let total = hits.len();
    let list: Vec<Value> = hits
        .iter()
        .skip(offset)
        .take(limit)
        .map(|(_, r)| record_json(world, r))
        .collect();
    let mut out = json!({ "total": total, "assets": list });
    if offset + limit < total {
        out["next_offset"] = json!(offset + limit);
    }
    if total == 0 {
        out["hint"] = json!(
            "Nothing matched. Try fewer words, another kind, or search_assets without a query to browse a folder."
        );
    }
    Ok(out.into())
}

fn record_for(world: &World, a: &Value) -> Result<AssetRecord, ToolError> {
    let id = reflect_json::parse_asset(world, &json!(rs(a, "asset")?))?;
    db(world)?
        .get(id)
        .cloned()
        .ok_or_else(|| ToolError::new("ASSET_NOT_FOUND", "asset not in the database"))
}

fn inspect(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let r = record_for(world, a)?;
    let limit = u(a, "used_by_limit", 30);
    let mut out = json!({ "asset": record_json(world, &r) });
    out["asset"]["importer"] = json!(r.importer);
    if !r.settings.is_empty() {
        out["asset"]["import_settings"] = json!(r.settings);
    }
    {
        let db = db(world)?;
        out["dependencies"] = Value::Array(
            r.dependencies
                .iter()
                .map(|d| {
                    db.get(*d)
                        .map(|x| json!(x.path))
                        .unwrap_or_else(|| json!(format!("missing:{}", d.uuid())))
                })
                .collect(),
        );
        out["dependents"] = Value::Array(
            db.dependents(r.uuid)
                .iter()
                .filter_map(|d| db.get(*d))
                .map(|x| json!({ "path": x.path, "kind": format!("{:?}", x.kind) }))
                .collect(),
        );
    }
    out["missing_dependencies"] = json!(r.missing_dependencies);
    // Objects in the open scenes that use it.
    let all = query::scene_entities(world, false);
    let path = r.path.clone();
    let mut users = Vec::new();
    let mut count = 0;
    for e in all {
        let uses: Vec<String> = crate::introspect::entity_assets(world, e)
            .into_iter()
            .filter(|(_, p)| *p == path)
            .map(|(k, _)| k)
            .collect();
        let instance = world
            .get::<becy_runtime::prefab::PrefabInstance>(e)
            .is_some_and(|i| i.prefab == r.uuid);
        let model = world
            .get::<becy_runtime::ModelInstance>(e)
            .is_some_and(|m| m.model == r.uuid);
        if !uses.is_empty() || instance || model {
            count += 1;
            if users.len() < limit {
                let mut u =
                    json!({ "id": query::entity_id(world, e), "name": query::name_of(world, e) });
                if !uses.is_empty() {
                    u["via"] = json!(uses);
                } else if instance {
                    u["via"] = json!("prefab instance");
                } else {
                    u["via"] = json!("model instance");
                }
                users.push(u);
            }
        }
    }
    out["used_by"] = json!({ "count": count, "objects": users });
    Ok(out.into())
}

fn preview(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let r = record_for(world, a)?;
    let max = u(a, "max_size", 256).clamp(16, 1024) as u32;
    let file = if r.kind == AssetKind::Texture {
        world.resource::<AssetDatabase>().abs_path(&r.path)
    } else {
        thumb_path(world, r.uuid)
    };
    if !file.is_file() {
        return Err(ToolError::new("PREVIEW_UNAVAILABLE", format!("No preview for {} yet", r.path)).hint("Thumbnails are baked in the background by the editor; inspect_asset gives the metadata meanwhile."));
    }
    let img = image::open(&file).map_err(|e| {
        ToolError::new(
            "PREVIEW_UNAVAILABLE",
            format!("cannot read {}: {e}", file.display()),
        )
    })?;
    let (png, w, h) = capture::encode_png(img.to_rgba8(), max)?;
    Ok(Outcome::Ready(Reply {
        data: json!({ "asset": r.path, "kind": format!("{:?}", r.kind), "width": w, "height": h }),
        images: vec![ImageData {
            png,
            width: w,
            height: h,
        }],
    }))
}

fn assign(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let (e, _) = query::resolve_editable(world, rs(a, "entity")?)?;
    let r = record_for(world, a)?;
    match r.kind {
        AssetKind::Material => crate::assets::material::assign_material(world, e, r.uuid),
        AssetKind::Texture => crate::assets::assign_texture(world, e, r.uuid),
        other => {
            return Err(ToolError::new("WRONG_ASSET_KIND", format!("{} is a {} asset", r.path, other.label()))
                .hint("assign_asset takes materials and textures. Use instantiate_prefab for prefabs/models, or set_component_property for other asset fields."))
        }
    }
    ok(
        format!("assigned {} to '{}'", r.path, query::name_of(world, e)),
        json!({ "entity": query::summary(world, e), "asset": r.path }),
    )
}
