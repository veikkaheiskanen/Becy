//! Asset pipeline runtime: filesystem watcher → debounced background scan →
//! reconcile → async imports → database/cache/manifest updates.
//!
//! Nothing here blocks the frame: scanning (which hashes changed files) runs
//! on the IO task pool, importing on the async-compute pool; the main thread
//! only applies finished results.

use super::db::*;
use super::importers::{ImportContext, ImportOutput, ImporterRegistry, Thumbnail};
use crate::state::{ConsoleLog, EditorDocument, LogLevel};
use becy_runtime::{AssetManifest, AssetUuid};
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Where the editor keeps derived, regenerable data (like Unity's `Library/`).
pub fn library_dir(project_root: &std::path::Path) -> PathBuf {
    project_root.join("Library")
}

#[derive(Resource)]
pub struct AssetPipeline {
    pub assets_dir: PathBuf,
    pub library: PathBuf,
    scan_task: Option<Task<ScanResult>>,
    dirty_since: Option<Instant>,
    rescan_after_current: bool,
    pending: VecDeque<AssetUuid>,
    running: Vec<(AssetUuid, u64, Task<Result<ImportOutput, String>>)>,
    pub max_parallel: usize,
    cache_dirty_since: Option<Instant>,
    /// Number of completed scans (tests/UI).
    pub scans_completed: u64,
    pub last_changes: Vec<AssetChange>,
    pub watcher_error: Option<String>,
}

impl AssetPipeline {
    pub fn new(project_root: &std::path::Path) -> Self {
        Self {
            assets_dir: project_root.join("assets"),
            library: library_dir(project_root),
            scan_task: None,
            dirty_since: Some(Instant::now() - Duration::from_secs(1)),
            rescan_after_current: false,
            pending: VecDeque::new(),
            running: Vec::new(),
            max_parallel: 4,
            cache_dirty_since: None,
            scans_completed: 0,
            last_changes: Vec::new(),
            watcher_error: None,
        }
    }
    pub fn thumbnail_path(&self, id: AssetUuid) -> PathBuf {
        self.library
            .join("thumbnails")
            .join(format!("{}.png", id.uuid()))
    }
    pub fn trash_dir(&self) -> PathBuf {
        self.library.join("Trash")
    }
    pub fn cache_path(&self) -> PathBuf {
        self.library.join("asset_db.ron")
    }
    /// Request a rescan soon (after file operations or watcher events).
    pub fn mark_dirty(&mut self) {
        if self.scan_task.is_some() {
            self.rescan_after_current = true;
        } else {
            self.dirty_since.get_or_insert_with(Instant::now);
        }
    }
    pub fn is_busy(&self) -> bool {
        self.scan_task.is_some()
            || !self.running.is_empty()
            || !self.pending.is_empty()
            || self.dirty_since.is_some()
    }
    pub fn queue_len(&self) -> usize {
        self.running.len() + self.pending.len()
    }
    pub fn reimport(&mut self, id: AssetUuid) {
        if !self.pending.contains(&id) {
            self.pending.push_back(id);
        }
    }
}

/// Filesystem watcher (non-send on some platforms).
pub struct AssetWatcher {
    _watcher: notify::RecommendedWatcher,
}

#[derive(Resource)]
pub struct WatcherEvents(pub crossbeam_channel::Receiver<notify::Result<notify::Event>>);

pub fn setup(world: &mut World) {
    let root = world.resource::<EditorDocument>().project_root.clone();
    let mut pipeline = AssetPipeline::new(&root);
    let log = world.resource::<ConsoleLog>().clone();
    let _ = std::fs::create_dir_all(&pipeline.assets_dir);
    let mut db = AssetDatabase::new(pipeline.assets_dir.clone());
    match db.load_cache(&pipeline.cache_path()) {
        Ok(n) => log.push(
            LogLevel::Debug,
            "asset",
            format!("Loaded {n} cached asset records"),
        ),
        Err(_) => log.push(
            LogLevel::Info,
            "asset",
            "No asset cache yet; full import will run",
        ),
    }
    world.insert_resource(db.manifest());
    world.insert_resource(db);

    // Watcher: events go through a channel; the main thread only sets a dirty flag.
    let (tx, rx) = crossbeam_channel::unbounded();
    use notify::Watcher;
    match notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })
    .and_then(|mut w| {
        w.watch(&pipeline.assets_dir, notify::RecursiveMode::Recursive)
            .map(|_| w)
    }) {
        Ok(w) => {
            world.insert_non_send(AssetWatcher { _watcher: w });
            world.insert_resource(WatcherEvents(rx));
        }
        Err(e) => {
            let msg =
                format!("File watcher unavailable ({e}); use Rescan to pick up external changes");
            log.push(LogLevel::Warn, "asset", msg.clone());
            pipeline.watcher_error = Some(msg);
        }
    }
    world.insert_resource(pipeline);
}

pub fn poll_watcher(
    events: Option<Res<WatcherEvents>>,
    mut pipeline: ResMut<AssetPipeline>,
    log: Res<ConsoleLog>,
) {
    let Some(events) = events else { return };
    let mut relevant = false;
    for ev in events.0.try_iter() {
        match ev {
            Ok(ev) => {
                let ours = ev.paths.iter().all(|p| {
                    // The manifest we write, and hidden files (a save's temporary
                    // file, see `becy_runtime::fsio`).
                    rel_path(&pipeline.assets_dir, p).is_some_and(|r| {
                        r == becy_runtime::assets::MANIFEST_FILE
                            || r.split('/').any(|c| c.starts_with('.'))
                    })
                });
                if !ours && !matches!(ev.kind, notify::EventKind::Access(_)) {
                    relevant = true;
                }
            }
            Err(e) => log.push(LogLevel::Warn, "asset", format!("watcher: {e}")),
        }
    }
    if relevant {
        pipeline.mark_dirty();
    }
}

const DEBOUNCE: Duration = Duration::from_millis(250);

pub fn drive_scans(world: &mut World) {
    let registry = world.resource::<ImporterRegistry>().clone();
    let mut pipeline = world.remove_resource::<AssetPipeline>().unwrap();
    let log = world.resource::<ConsoleLog>().clone();

    // Finish a running scan.
    if let Some(task) = pipeline.scan_task.as_mut() {
        if let Some(result) = check_ready(task) {
            pipeline.scan_task = None;
            pipeline.scans_completed += 1;
            let mut db = world.resource_mut::<AssetDatabase>();
            let changes = db.apply_scan(result, &registry);
            for e in db.scan_errors.clone() {
                log.push(LogLevel::Warn, "asset", e);
            }
            let to_import: Vec<AssetUuid> = db
                .records()
                .filter(|r| {
                    let version = registry
                        .by_name(&r.importer)
                        .map(|i| i.version())
                        .unwrap_or(1);
                    r.needs_import(version) && !matches!(r.status, ImportStatus::Importing)
                })
                .map(|r| r.uuid)
                .collect();
            let paths_changed = changes
                .iter()
                .any(|c| !matches!(c, AssetChange::Modified(_)));
            let db_manifest = paths_changed.then(|| db.manifest());
            for c in &changes {
                let msg = match c {
                    AssetChange::Added(u) => {
                        format!("+ {}", db.get(*u).map(|r| r.path.as_str()).unwrap_or("?"))
                    }
                    AssetChange::Modified(u) => {
                        format!("~ {}", db.get(*u).map(|r| r.path.as_str()).unwrap_or("?"))
                    }
                    AssetChange::Removed { path, .. } => format!("− {path}"),
                    AssetChange::Moved { from, to, .. } => format!("→ {from}  ⇒  {to}"),
                };
                log.push(LogLevel::Info, "asset", msg);
            }
            // Hot-reload modified assets that Bevy has loaded.
            let modified: Vec<String> = changes
                .iter()
                .filter_map(|c| {
                    if let AssetChange::Modified(u) = c {
                        db.get(*u).map(|r| r.path.clone())
                    } else {
                        None
                    }
                })
                .collect();
            // New files whose earlier load failed (e.g. a shader referenced
            // before it was written) are loaded now.
            let added: Vec<String> = changes
                .iter()
                .filter_map(|c| {
                    if let AssetChange::Added(u) = c {
                        db.get(*u).map(|r| r.path.clone())
                    } else {
                        None
                    }
                })
                .collect();
            for id in to_import {
                pipeline.reimport(id);
            }
            if let Some(m) = db_manifest {
                if let Err(e) = m.save(&pipeline.assets_dir) {
                    log.push(
                        LogLevel::Error,
                        "asset",
                        format!("Could not write asset manifest: {e}"),
                    );
                }
                world.insert_resource::<AssetManifest>(m);
            }
            if !modified.is_empty() || !added.is_empty() {
                let server = world.resource::<AssetServer>().clone();
                for p in modified {
                    server.reload(p);
                }
                for p in added {
                    let failed = server
                        .get_path_ids(p.clone())
                        .into_iter()
                        .any(|id| server.load_state(id).is_failed());
                    if failed {
                        server.reload(p);
                    }
                }
            }
            if !changes.is_empty() {
                pipeline.cache_dirty_since.get_or_insert_with(Instant::now);
            }
            pipeline.last_changes = changes;
            if std::mem::take(&mut pipeline.rescan_after_current) {
                pipeline.dirty_since = Some(Instant::now());
            }
        }
    }

    // Start a scan once events have settled.
    if pipeline.scan_task.is_none()
        && pipeline
            .dirty_since
            .is_some_and(|t| t.elapsed() >= DEBOUNCE)
    {
        pipeline.dirty_since = None;
        let root = pipeline.assets_dir.clone();
        let cache = world.resource::<AssetDatabase>().hash_cache();
        pipeline.scan_task = Some(IoTaskPool::get().spawn(async move { scan(&root, &cache) }));
    }

    // Persist the record cache (debounced).
    if pipeline
        .cache_dirty_since
        .is_some_and(|t| t.elapsed() > Duration::from_secs(1))
    {
        pipeline.cache_dirty_since = None;
        if let Err(e) = world
            .resource::<AssetDatabase>()
            .save_cache(&pipeline.cache_path())
        {
            log.push(
                LogLevel::Warn,
                "asset",
                format!("Could not save asset cache: {e}"),
            );
        }
    }
    world.insert_resource(pipeline);
}

pub fn drive_imports(world: &mut World) {
    let registry = world.resource::<ImporterRegistry>().clone();
    let type_registry = world.resource::<AppTypeRegistry>().0.clone();
    let server = world.get_resource::<AssetServer>().cloned();
    let log = world.resource::<ConsoleLog>().clone();
    let mut pipeline = world.remove_resource::<AssetPipeline>().unwrap();

    // Start jobs.
    while pipeline.running.len() < pipeline.max_parallel {
        let Some(id) = pipeline.pending.pop_front() else {
            break;
        };
        let mut db = world.resource_mut::<AssetDatabase>();
        let Some(rec) = db.get_mut(id) else { continue };
        rec.status = ImportStatus::Importing;
        let (rel, hash, settings) = (rec.path.clone(), rec.hash, rec.settings.clone());
        let abs = pipeline.assets_dir.join(&rel);
        let importer = registry.for_path(&rel);
        let thumb_path = pipeline.thumbnail_path(id);
        let (type_registry, server) = (type_registry.clone(), server.clone());
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let bytes = std::fs::read(&abs).map_err(|e| format!("read failed: {e}"))?;
            let ctx = ImportContext {
                rel_path: &rel,
                abs_path: &abs,
                bytes: &bytes,
                settings: &settings,
                registry: &type_registry,
                asset_server: server.as_ref(),
            };
            let out = importer.import(&ctx)?;
            if let Some(t) = &out.thumbnail {
                write_thumbnail(&thumb_path, t)?;
            }
            Ok(out)
        });
        pipeline.running.push((id, hash, task));
    }

    // Collect finished jobs.
    let mut finished = Vec::new();
    pipeline
        .running
        .retain_mut(|(id, hash, task)| match check_ready(task) {
            Some(r) => {
                finished.push((*id, *hash, r));
                false
            }
            None => true,
        });
    for (id, hash, result) in finished {
        let mut db = world.resource_mut::<AssetDatabase>();
        let Some(rec) = db.get_mut(id) else { continue };
        let version = registry
            .by_name(&rec.importer)
            .map(|i| i.version())
            .unwrap_or(1);
        match result {
            Ok(out) => {
                rec.status = ImportStatus::Imported;
                rec.imported_hash = Some(hash);
                rec.importer_version = version;
                rec.metadata = out.metadata;
                rec.has_thumbnail = out.thumbnail.is_some();
                db.resolve_dependencies(id, &out.dependency_paths, &out.dependency_uuids);
                if let Some(r) = db.get(id) {
                    if !r.missing_dependencies.is_empty() {
                        log.push(
                            LogLevel::Warn,
                            "asset",
                            format!(
                                "{}: missing dependencies: {}",
                                r.path,
                                r.missing_dependencies.join(", ")
                            ),
                        );
                    }
                }
            }
            Err(e) => {
                let path = rec.path.clone();
                rec.status = ImportStatus::Failed(e.clone());
                rec.imported_hash = Some(hash);
                rec.importer_version = version;
                log.push(
                    LogLevel::Error,
                    "asset",
                    format!("Import failed: {path}: {e}"),
                );
            }
        }
        world.resource_mut::<super::ThumbnailCache>().invalidate(id);
        pipeline.cache_dirty_since.get_or_insert_with(Instant::now);
    }
    world.insert_resource(pipeline);
}

fn write_thumbnail(path: &std::path::Path, t: &Thumbnail) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    image::save_buffer(path, &t.rgba, t.width, t.height, image::ColorType::Rgba8)
        .map_err(|e| format!("thumbnail: {e}"))
}

/// Blocking helper for tests and tools: scan + apply + import everything now.
pub fn import_all_blocking(
    db: &mut AssetDatabase,
    registry: &ImporterRegistry,
    type_registry: &bevy::reflect::TypeRegistryArc,
    server: Option<&AssetServer>,
) -> Vec<AssetChange> {
    let result = scan(&db.root.clone(), &db.hash_cache());
    let changes = db.apply_scan(result, registry);
    let ids: Vec<AssetUuid> = db
        .records()
        .filter(|r| {
            r.needs_import(
                registry
                    .by_name(&r.importer)
                    .map(|i| i.version())
                    .unwrap_or(1),
            )
        })
        .map(|r| r.uuid)
        .collect();
    for id in ids {
        let (rel, hash, settings) = {
            let r = db.get(id).unwrap();
            (r.path.clone(), r.hash, r.settings.clone())
        };
        let abs = db.abs_path(&rel);
        let importer = registry.for_path(&rel);
        let bytes = std::fs::read(&abs).unwrap_or_default();
        let ctx = ImportContext {
            rel_path: &rel,
            abs_path: &abs,
            bytes: &bytes,
            settings: &settings,
            registry: type_registry,
            asset_server: server,
        };
        let result = importer.import(&ctx);
        let rec = db.get_mut(id).unwrap();
        rec.imported_hash = Some(hash);
        rec.importer_version = importer.version();
        match result {
            Ok(out) => {
                rec.status = ImportStatus::Imported;
                rec.metadata = out.metadata;
                rec.has_thumbnail = out.thumbnail.is_some();
                db.resolve_dependencies(id, &out.dependency_paths, &out.dependency_uuids);
            }
            Err(e) => rec.status = ImportStatus::Failed(e),
        }
    }
    changes
}
