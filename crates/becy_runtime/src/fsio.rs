//! Crash-safe file writes.
//!
//! `std::fs::write` truncates the file first: a crash, a full disk or a power
//! cut in the middle leaves the user with half a scene. Everything Becy saves
//! goes through this module instead: the new content is written to a hidden
//! temporary file next to the target and renamed over it, so the target is
//! always either the complete old content or the complete new content.
//!
//! * [`write_durable`]: user documents (scenes, prefabs, assets, project
//!   settings). Flushed to the disk before the rename, so the content also
//!   survives a power cut.
//! * [`write_atomic`]: caches, preferences and other files written often.
//!   Never torn by a crash of the editor, without the cost of a disk flush.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Replace `path` with `content`, flushed to disk. See the module docs.
pub fn write_durable(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    write(path.as_ref(), content.as_ref(), true)
}

/// Replace `path` with `content`. See the module docs.
pub fn write_atomic(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    write(path.as_ref(), content.as_ref(), false)
}

/// A name no other writer uses. It starts with a dot, so the asset scan and
/// the file watcher ignore it, and fits any file system's name limit.
fn temp_path(target: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    #[cfg(target_family = "wasm")]
    let pid = 0;
    #[cfg(not(target_family = "wasm"))]
    let pid = std::process::id();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(".becy-{pid}-{n}.tmp"))
}

fn write(path: &Path, content: &[u8], durable: bool) -> io::Result<()> {
    // Through a symlink: replace what it points to, not the link.
    let target = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path)?,
        _ => path.to_path_buf(),
    };
    let existing = std::fs::metadata(&target).ok().map(|m| m.permissions());
    // Renaming over a read-only file would succeed on Unix; saving must not
    // bypass the protection (a file checked in as read-only, say).
    if existing.as_ref().is_some_and(|p| p.readonly()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    let temp = temp_path(&target);
    let written = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        if let Some(p) = existing {
            f.set_permissions(p)?;
        }
        f.write_all(content)?;
        if durable {
            f.sync_all()?;
        }
        drop(f);
        replace(&temp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Rename over the target. On Windows another process (an indexer, a virus
/// scanner) may hold it open for a moment, so retry briefly there.
fn replace(temp: &Path, target: &Path) -> io::Result<()> {
    let mut tries = if cfg!(windows) { 5 } else { 1 };
    loop {
        match std::fs::rename(temp, target) {
            Ok(()) => return Ok(()),
            Err(e) => {
                tries -= 1;
                if tries == 0 {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            let d = std::env::temp_dir().join(format!("becy_fsio_{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                .collect();
            v.sort();
            v
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creates_and_replaces_without_leftovers() {
        let d = Dir::new();
        let p = d.0.join("a.scn.ron");
        write_durable(&p, "one").unwrap();
        write_durable(&p, "two, longer").unwrap();
        write_atomic(&p, "3").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "3");
        assert_eq!(d.names(), ["a.scn.ron"]);
    }

    #[test]
    fn a_failed_write_keeps_the_old_content() {
        let d = Dir::new();
        let p = d.0.join("a");
        write_durable(&p, "keep me").unwrap();
        let mut perm = std::fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&p, perm.clone()).unwrap();
        assert!(write_durable(&p, "lost").is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "keep me");
        assert_eq!(d.names(), ["a"]);
        assert!(write_atomic(d.0.join("missing/a"), "x").is_err());
        // A directory can't be replaced by a file.
        std::fs::create_dir(d.0.join("dir")).unwrap();
        assert!(write_atomic(d.0.join("dir"), "x").is_err());
        assert_eq!(d.names(), ["a", "dir"]);
    }

    #[test]
    fn concurrent_writers_never_tear() {
        let d = Dir::new();
        let p = d.0.join("a");
        std::thread::scope(|s| {
            for c in ["a", "b", "c", "d"] {
                let p = &p;
                s.spawn(move || {
                    for _ in 0..50 {
                        write_atomic(p, c.repeat(20_000)).unwrap();
                    }
                });
            }
            for _ in 0..200 {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    assert_eq!(t.len(), 20_000);
                    assert!(t.bytes().all(|b| b == t.as_bytes()[0]));
                }
            }
        });
        assert_eq!(d.names(), ["a"]);
    }

    #[cfg(unix)]
    #[test]
    fn keeps_symlinks_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let d = Dir::new();
        let real = d.0.join("real");
        std::fs::write(&real, "x").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link = d.0.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_durable(&link, "y").unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "y");
        assert_eq!(
            std::fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}
