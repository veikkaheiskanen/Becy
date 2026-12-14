//! Persistent asset database.
//!
//! **Identity.** Every asset gets an [`AssetUuid`] stored in a `.becy`
//! sidecar (`tree.png` → `tree.png.becy`). The UUID — not the path — is what
//! scenes reference, so assets can be renamed or moved freely.
//!
//! **Reconciliation.** The database is rebuilt from disk by a two-phase scan:
//! [`scan`] (pure, runs on a background thread: walk, stat, read metas, hash
//! only files whose size/mtime changed) and [`AssetDatabase::apply_scan`]
//! (fast, main thread: diff against known records). Renames are detected by
//! the sidecar's UUID when it moved with the file, or by content hash
//! when a file was renamed outside the editor without its sidecar.
//!
//! **Cache.** Records (hashes, import metadata, dependencies) are cached in
//! `<project>/Library/asset_db.ron` so startup doesn't rehash or reimport.

use becy_runtime::AssetUuid;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Sidecar extension. Not `.meta`: Bevy's `AssetServer` reads `<asset>.meta`
/// files as *its* loader settings, so that name is taken.
pub const META_EXT: &str = "becy";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum AssetKind {
    Scene,
    Prefab,
    Model,
    Texture,
    Material,
    Shader,
    Audio,
    Font,
    Animation,
    Script,
    Data,
    Other,
}

impl AssetKind {
    pub const ALL: [AssetKind; 12] = [
        AssetKind::Scene,
        AssetKind::Prefab,
        AssetKind::Model,
        AssetKind::Texture,
        AssetKind::Material,
        AssetKind::Shader,
        AssetKind::Audio,
        AssetKind::Font,
        AssetKind::Animation,
        AssetKind::Script,
        AssetKind::Data,
        AssetKind::Other,
    ];
    pub fn label(self) -> &'static str {
        match self {
            AssetKind::Scene => "Scene",
            AssetKind::Prefab => "Prefab",
            AssetKind::Model => "Model",
            AssetKind::Texture => "Texture",
            AssetKind::Material => "Material",
            AssetKind::Shader => "Shader",
            AssetKind::Audio => "Audio",
            AssetKind::Font => "Font",
            AssetKind::Animation => "Animation",
            AssetKind::Script => "Script",
            AssetKind::Data => "Data",
            AssetKind::Other => "File",
        }
    }
    /// The kind's icon (Phosphor; colour from [`crate::icons::asset`]).
    pub fn icon(self) -> &'static str {
        crate::icons::asset(self).0
    }
}

/// Contents of a `.becy` sidecar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetMeta {
    pub uuid: uuid::Uuid,
    #[serde(default)]
    pub importer: String,
    /// Importer settings (free-form, importer-defined).
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

impl AssetMeta {
    pub fn asset_uuid(&self) -> AssetUuid {
        let (a, b) = self.uuid.as_u64_pair();
        AssetUuid(a, b)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ImportStatus {
    Pending,
    Importing,
    Imported,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetRecord {
    pub uuid: AssetUuid,
    /// Relative to the assets folder, `/`-separated.
    pub path: String,
    pub kind: AssetKind,
    pub importer: String,
    pub importer_version: u32,
    pub hash: u64,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub modified: u64,
    /// Nanosecond mtime, used for change detection (seconds are too coarse:
    /// a same-size edit within one second would go unnoticed).
    #[serde(default)]
    pub mtime_ns: u64,
    pub settings: BTreeMap<String, String>,
    pub status: ImportStatus,
    /// Hash of the content the current metadata was produced from.
    pub imported_hash: Option<u64>,
    pub metadata: BTreeMap<String, String>,
    /// Resolved dependencies (by UUID).
    pub dependencies: Vec<AssetUuid>,
    /// Dependencies that could not be resolved to an asset (paths as written).
    pub missing_dependencies: Vec<String>,
    pub has_thumbnail: bool,
}

impl AssetRecord {
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
    }
    pub fn needs_import(&self, importer_version: u32) -> bool {
        self.imported_hash != Some(self.hash)
            || self.importer_version != importer_version
            || matches!(self.status, ImportStatus::Pending)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AssetChange {
    Added(AssetUuid),
    Modified(AssetUuid),
    Removed {
        uuid: AssetUuid,
        path: String,
    },
    Moved {
        uuid: AssetUuid,
        from: String,
        to: String,
    },
}

// =====================================================================
// Scanning (pure; safe to run on a background thread)
// =====================================================================

#[derive(Clone, Debug)]
pub struct ScannedFile {
    pub path: String,
    pub size: u64,
    pub modified: u64,
    pub mtime_ns: u64,
    pub hash: u64,
    pub meta: Option<AssetMeta>,
    /// The sidecar existed but could not be parsed.
    pub meta_error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub files: Vec<ScannedFile>,
    pub folders: BTreeSet<String>,
    /// Sidecars whose asset no longer exists: (sidecar path, meta).
    pub orphan_metas: Vec<(String, AssetMeta)>,
    pub errors: Vec<String>,
}

/// Known (size, mtime in ns) → hash, so unchanged files are not re-read.
pub type HashCache = HashMap<String, (u64, u64, u64)>;

/// FNV-1a 64-bit: tiny, fast, and stable across Rust versions (unlike `DefaultHasher`).
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub fn is_ignored(rel: &str) -> bool {
    // Bevy's own `<asset>.meta` loader settings are part of their asset, not assets.
    rel.split('/').any(|c| c.starts_with('.'))
        || rel == becy_runtime::assets::MANIFEST_FILE
        || rel.ends_with(".meta")
}

pub fn meta_path_for(abs: &Path) -> PathBuf {
    let mut s = abs.as_os_str().to_owned();
    s.push(".");
    s.push(META_EXT);
    PathBuf::from(s)
}

pub fn rel_path(root: &Path, abs: &Path) -> Option<String> {
    let rel = abs.strip_prefix(root).ok()?;
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

pub fn read_meta(path: &Path) -> Result<Option<AssetMeta>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => ron::from_str(&t)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn write_meta(asset_abs: &Path, meta: &AssetMeta) -> Result<(), String> {
    let text = ron::ser::to_string_pretty(meta, ron::ser::PrettyConfig::default())
        .map_err(|e| e.to_string())?;
    becy_runtime::fsio::write_atomic(meta_path_for(asset_abs), text).map_err(|e| e.to_string())
}

fn mtime_ns(md: &std::fs::Metadata) -> u64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Walk `root` and describe every asset file.
pub fn scan(root: &Path, cache: &HashCache) -> ScanResult {
    let mut out = ScanResult::default();
    let mut metas: Vec<(String, PathBuf)> = Vec::new();
    let mut assets: HashSet<String> = HashSet::new();
    for entry in walkdir::WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| !e.file_name().to_string_lossy().starts_with('.'))
    {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                out.errors.push(e.to_string());
                continue;
            }
        };
        let Some(rel) = rel_path(root, entry.path()) else {
            continue;
        };
        if is_ignored(&rel) {
            continue;
        }
        if entry.file_type().is_dir() {
            out.folders.insert(rel);
            continue;
        }
        if rel.ends_with(&format!(".{META_EXT}")) {
            metas.push((rel, entry.path().to_path_buf()));
            continue;
        }
        let md = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                out.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let (size, mtime) = (md.len(), mtime_ns(&md));
        let modified = mtime / 1_000_000_000;
        let hash = match cache.get(&rel) {
            Some((s, m, h)) if *s == size && *m == mtime && mtime != 0 => *h,
            _ => match std::fs::read(entry.path()) {
                Ok(bytes) => content_hash(&bytes),
                Err(e) => {
                    out.errors.push(format!("{rel}: {e}"));
                    continue;
                }
            },
        };
        let (meta, meta_error) = match read_meta(&meta_path_for(entry.path())) {
            Ok(m) => (m, None),
            Err(e) => (None, Some(e)),
        };
        assets.insert(rel.clone());
        out.files.push(ScannedFile {
            path: rel,
            size,
            modified,
            mtime_ns: mtime,
            hash,
            meta,
            meta_error,
        });
    }
    for (rel, abs) in metas {
        let asset = &rel[..rel.len() - META_EXT.len() - 1];
        if !assets.contains(asset) {
            if let Ok(Some(m)) = read_meta(&abs) {
                out.orphan_metas.push((rel, m));
            }
        }
    }
    out.files.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

// =====================================================================
// Database
// =====================================================================

#[derive(Resource, Default)]
pub struct AssetDatabase {
    pub root: PathBuf,
    records: HashMap<AssetUuid, AssetRecord>,
    by_path: HashMap<String, AssetUuid>,
    pub folders: BTreeSet<String>,
    /// Bumped whenever anything changes (cheap cache invalidation for UIs).
    pub revision: u64,
    pub scan_errors: Vec<String>,
}

/// Decides the kind/importer for a path. Provided by the importer registry.
pub trait Classifier {
    fn classify(&self, path: &str) -> (AssetKind, String, u32);
}

impl AssetDatabase {
    pub fn new(root: PathBuf) -> Self {
        Self { root, ..default() }
    }

    pub fn get(&self, id: AssetUuid) -> Option<&AssetRecord> {
        self.records.get(&id)
    }
    pub fn get_mut(&mut self, id: AssetUuid) -> Option<&mut AssetRecord> {
        self.revision += 1;
        self.records.get_mut(&id)
    }
    pub fn by_path(&self, path: &str) -> Option<&AssetRecord> {
        self.by_path.get(path).and_then(|id| self.records.get(id))
    }
    pub fn uuid_of(&self, path: &str) -> Option<AssetUuid> {
        self.by_path.get(path).copied()
    }
    pub fn records(&self) -> impl Iterator<Item = &AssetRecord> {
        self.records.values()
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn abs_path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
    /// Assets that depend on `id` (reverse dependencies).
    pub fn dependents(&self, id: AssetUuid) -> Vec<AssetUuid> {
        let mut v: Vec<AssetUuid> = self
            .records
            .values()
            .filter(|r| r.dependencies.contains(&id))
            .map(|r| r.uuid)
            .collect();
        v.sort();
        v
    }
    pub fn hash_cache(&self) -> HashCache {
        self.records
            .values()
            .map(|r| (r.path.clone(), (r.size, r.mtime_ns, r.hash)))
            .collect()
    }
    pub fn manifest(&self) -> becy_runtime::AssetManifest {
        let mut m = becy_runtime::AssetManifest::default();
        for r in self.records.values() {
            m.paths.insert(r.uuid, r.path.clone());
        }
        m
    }

    fn insert(&mut self, r: AssetRecord) {
        self.by_path.insert(r.path.clone(), r.uuid);
        self.records.insert(r.uuid, r);
    }

    /// Reconcile the database with a scan. Writes missing sidecar files and
    /// moves orphaned ones. Returns what changed.
    pub fn apply_scan(
        &mut self,
        scan: ScanResult,
        classifier: &dyn Classifier,
    ) -> Vec<AssetChange> {
        let mut changes = Vec::new();
        let mut seen: HashSet<AssetUuid> = HashSet::new();
        let on_disk: HashSet<&str> = scan.files.iter().map(|f| f.path.as_str()).collect();
        // Records whose file vanished: candidates for hash-based rename matching.
        let mut vanished: Vec<AssetUuid> = self
            .records
            .values()
            .filter(|r| !on_disk.contains(r.path.as_str()))
            .map(|r| r.uuid)
            .collect();
        vanished.sort();
        let mut orphans: HashMap<AssetUuid, String> = scan
            .orphan_metas
            .iter()
            .map(|(p, m)| (m.asset_uuid(), p.clone()))
            .collect();
        self.scan_errors = scan.errors.clone();

        // When a file was copied together with its sidecar, two files claim one
        // UUID. The one still at the record's known path keeps it.
        let mut files: Vec<&ScannedFile> = scan.files.iter().collect();
        files.sort_by_key(|f| {
            let at_home = f
                .meta
                .as_ref()
                .and_then(|m| self.records.get(&m.asset_uuid()))
                .is_some_and(|r| r.path == f.path);
            (!at_home, f.path.clone())
        });

        for f in files {
            if let Some(e) = &f.meta_error {
                self.scan_errors
                    .push(format!("Invalid meta (a new id will be assigned): {e}"));
            }
            let abs = self.root.join(&f.path);
            let (kind, importer, _version) = classifier.classify(&f.path);
            // 1. Identity from the sidecar (if unique).
            let mut uuid = f
                .meta
                .as_ref()
                .map(|m| m.asset_uuid())
                .filter(|u| !seen.contains(u));
            let duplicate_meta = f.meta.is_some() && uuid.is_none();
            // 2. Known path whose sidecar went missing.
            if uuid.is_none() && !duplicate_meta {
                uuid = self
                    .by_path
                    .get(&f.path)
                    .copied()
                    .filter(|u| !seen.contains(u));
            }
            // 3. Renamed outside the editor without its sidecar: same content as a vanished record.
            if uuid.is_none() && !duplicate_meta {
                if let Some(pos) = vanished
                    .iter()
                    .position(|u| self.records[u].hash == f.hash && !seen.contains(u))
                {
                    uuid = Some(vanished.remove(pos));
                }
            }
            let is_new = uuid.is_none_or(|u| !self.records.contains_key(&u));
            let uuid = uuid.unwrap_or_else(AssetUuid::new_v4);
            seen.insert(uuid);
            vanished.retain(|u| *u != uuid);

            // Keep the sidecar in sync with the identity we chose.
            let settings = f
                .meta
                .as_ref()
                .map(|m| m.settings.clone())
                .unwrap_or_default();
            let wanted = AssetMeta {
                uuid: uuid.uuid(),
                importer: importer.clone(),
                settings: settings.clone(),
            };
            if f.meta.as_ref() != Some(&wanted) {
                if let Some(orphan) = orphans.remove(&uuid) {
                    let _ = std::fs::remove_file(self.root.join(orphan));
                }
                if let Err(e) = write_meta(&abs, &wanted) {
                    self.scan_errors
                        .push(format!("{}: could not write meta: {e}", f.path));
                }
            }

            if is_new {
                self.insert(AssetRecord {
                    uuid,
                    path: f.path.clone(),
                    kind,
                    importer,
                    importer_version: 0, // set by the import pipeline
                    hash: f.hash,
                    size: f.size,
                    modified: f.modified,
                    mtime_ns: f.mtime_ns,
                    settings,
                    status: ImportStatus::Pending,
                    imported_hash: None,
                    metadata: BTreeMap::new(),
                    dependencies: Vec::new(),
                    missing_dependencies: Vec::new(),
                    has_thumbnail: false,
                });
                changes.push(AssetChange::Added(uuid));
                continue;
            }
            let rec = self.records.get_mut(&uuid).unwrap();
            if rec.path != f.path {
                let from = std::mem::replace(&mut rec.path, f.path.clone());
                if self.by_path.get(&from) == Some(&uuid) {
                    self.by_path.remove(&from);
                }
                self.by_path.insert(f.path.clone(), uuid);
                changes.push(AssetChange::Moved {
                    uuid,
                    from,
                    to: f.path.clone(),
                });
            }
            let rec = self.records.get_mut(&uuid).unwrap();
            rec.kind = kind;
            if rec.importer != importer || rec.settings != settings {
                rec.importer = importer;
                rec.settings = settings;
                rec.status = ImportStatus::Pending;
            }
            if rec.hash != f.hash {
                rec.hash = f.hash;
                rec.status = ImportStatus::Pending;
                changes.push(AssetChange::Modified(uuid));
            }
            rec.size = f.size;
            rec.modified = f.modified;
            rec.mtime_ns = f.mtime_ns;
        }

        // Anything not seen is gone.
        let gone: Vec<AssetUuid> = self
            .records
            .keys()
            .filter(|u| !seen.contains(u))
            .copied()
            .collect();
        for u in gone {
            let r = self.records.remove(&u).unwrap();
            if self.by_path.get(&r.path) == Some(&u) {
                self.by_path.remove(&r.path);
            }
            changes.push(AssetChange::Removed {
                uuid: u,
                path: r.path,
            });
        }
        self.folders = scan.folders;
        if !changes.is_empty() {
            self.revision += 1;
        }
        changes
    }

    /// Resolve importer-reported dependency paths (relative to the asset) to UUIDs.
    pub fn resolve_dependencies(&mut self, id: AssetUuid, paths: &[String], uuids: &[AssetUuid]) {
        let Some(rec) = self.records.get(&id) else {
            return;
        };
        let folder = rec.folder().to_string();
        let mut deps: Vec<AssetUuid> = uuids.to_vec();
        let mut missing = Vec::new();
        for p in paths {
            let joined = normalize(&if folder.is_empty() {
                p.clone()
            } else {
                format!("{folder}/{p}")
            });
            match self
                .by_path
                .get(&joined)
                .or_else(|| self.by_path.get(&normalize(p)))
            {
                Some(u) => deps.push(*u),
                None => missing.push(p.clone()),
            }
        }
        for u in uuids {
            if !self.records.contains_key(u) {
                missing.push(format!("asset {}", u.short()));
            }
        }
        deps.sort();
        deps.dedup();
        let rec = self.records.get_mut(&id).unwrap();
        rec.dependencies = deps;
        rec.missing_dependencies = missing;
        self.revision += 1;
    }

    // ------------------------------------------------------------- file operations
    // Editor-initiated changes move the sidecar together with the file, so
    // identity is preserved deterministically (no hash matching needed).

    pub fn rename(&mut self, id: AssetUuid, new_rel: &str) -> Result<(), String> {
        let rec = self.records.get(&id).ok_or("unknown asset")?;
        let new_rel = normalize(new_rel);
        if new_rel.is_empty() || new_rel.ends_with('/') {
            return Err("invalid name".into());
        }
        if self.by_path.contains_key(&new_rel) || self.root.join(&new_rel).exists() {
            return Err(format!("{new_rel} already exists"));
        }
        let (from_abs, to_abs) = (self.root.join(&rec.path), self.root.join(&new_rel));
        if let Some(dir) = to_abs.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&from_abs, &to_abs).map_err(|e| e.to_string())?;
        let _ = std::fs::rename(meta_path_for(&from_abs), meta_path_for(&to_abs));
        let rec = self.records.get_mut(&id).unwrap();
        let from = std::mem::replace(&mut rec.path, new_rel.clone());
        self.by_path.remove(&from);
        self.by_path.insert(new_rel, id);
        self.revision += 1;
        Ok(())
    }

    /// Move a folder (files and sidecars move together; ids are preserved).
    pub fn rename_folder(&mut self, from: &str, to: &str) -> Result<(), String> {
        let (from, to) = (normalize(from), normalize(to));
        if to.is_empty() || to.starts_with(&format!("{from}/")) {
            return Err("cannot move a folder into itself".into());
        }
        let (a, b) = (self.root.join(&from), self.root.join(&to));
        if b.exists() {
            return Err(format!("{to} already exists"));
        }
        if let Some(dir) = b.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&a, &b).map_err(|e| e.to_string())?;
        let prefix = format!("{from}/");
        let ids: Vec<AssetUuid> = self
            .records
            .values()
            .filter(|r| r.path.starts_with(&prefix))
            .map(|r| r.uuid)
            .collect();
        for id in ids {
            let rec = self.records.get_mut(&id).unwrap();
            let new = format!("{to}/{}", &rec.path[prefix.len()..]);
            let old = std::mem::replace(&mut rec.path, new.clone());
            self.by_path.remove(&old);
            self.by_path.insert(new, id);
        }
        self.revision += 1;
        Ok(())
    }

    /// Copy an asset; the copy gets a new identity.
    pub fn duplicate(&mut self, id: AssetUuid) -> Result<String, String> {
        let rec = self.records.get(&id).ok_or("unknown asset")?.clone();
        let (stem, ext) = split_name(rec.file_name());
        let folder = rec.folder();
        let mut n = 1;
        let new_rel = loop {
            let name = format!("{stem} {n}{ext}");
            let p = if folder.is_empty() {
                name
            } else {
                format!("{folder}/{name}")
            };
            if !self.root.join(&p).exists() {
                break p;
            }
            n += 1;
        };
        std::fs::copy(self.root.join(&rec.path), self.root.join(&new_rel))
            .map_err(|e| e.to_string())?;
        Ok(new_rel)
    }

    /// Move an asset (and its sidecar) to `<project>/Library/Trash/<timestamp>/`.
    /// Nothing is permanently deleted.
    pub fn trash(&mut self, id: AssetUuid, trash_dir: &Path) -> Result<PathBuf, String> {
        let rec = self.records.get(&id).ok_or("unknown asset")?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let dest = trash_dir.join(stamp.to_string()).join(&rec.path);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let src = self.root.join(&rec.path);
        move_file(&src, &dest)?;
        let _ = move_file(&meta_path_for(&src), &meta_path_for(&dest));
        let rec = self.records.remove(&id).unwrap();
        self.by_path.remove(&rec.path);
        self.revision += 1;
        Ok(dest)
    }

    // ------------------------------------------------------------- persistence

    pub fn save_cache(&self, path: &Path) -> Result<(), String> {
        let mut recs: Vec<&AssetRecord> = self.records.values().collect();
        recs.sort_by(|a, b| a.path.cmp(&b.path));
        let text = ron::ser::to_string_pretty(&recs, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        becy_runtime::fsio::write_atomic(path, text).map_err(|e| e.to_string())
    }

    /// Load cached records. They are re-validated by the next scan.
    pub fn load_cache(&mut self, path: &Path) -> Result<usize, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let recs: Vec<AssetRecord> = ron::from_str(&text).map_err(|e| e.to_string())?;
        let n = recs.len();
        for mut r in recs {
            if matches!(r.status, ImportStatus::Importing) {
                r.status = ImportStatus::Pending;
            }
            self.insert(r);
        }
        self.revision += 1;
        Ok(n)
    }
}

fn move_file(src: &Path, dest: &Path) -> Result<(), String> {
    match std::fs::rename(src, dest) {
        Ok(()) => Ok(()),
        // Cross-device: copy + remove.
        Err(_) => std::fs::copy(src, dest)
            .and_then(|_| std::fs::remove_file(src))
            .map_err(|e| e.to_string()),
    }
}

/// `a/./b/../c` → `a/c`, backslashes → `/`.
pub fn normalize(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split(['/', '\\']) {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    parts.join("/")
}

/// ("tree", ".png"); compound extensions like ".scn.ron" stay together.
pub fn split_name(name: &str) -> (&str, &str) {
    match name.find('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}
