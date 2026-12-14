//! Where the editor opens: an explicit path, the current folder, or the
//! Starter project shipped with the editor.
//!
//! The bundled project is read-only in practice (it lives inside the `.app`,
//! and writing there breaks its signature). On first launch it is copied to
//! `~/Documents/Becy Projects/Starter`, which the editor opens and edits.

use std::path::{Path, PathBuf};

/// The inputs to project resolution. Kept explicit so tests can use temp
/// folders instead of the real environment.
pub struct Inputs {
    pub arg: Option<PathBuf>,
    pub env: Option<PathBuf>,
    pub cwd: PathBuf,
    pub exe: PathBuf,
    pub home: Option<PathBuf>,
}

impl Inputs {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        Self {
            arg: std::env::args().nth(1).map(PathBuf::from),
            env: std::env::var_os("BECY_PROJECT_DIR").map(PathBuf::from),
            cwd: std::env::current_dir().unwrap_or_default(),
            exe: std::env::current_exe().unwrap_or_default(),
            home,
        }
    }
}

fn is_project(dir: &Path) -> bool {
    dir.join("assets").join("project.ron").is_file()
}

/// The Starter project inside an app bundle, or next to the executable.
fn bundled_sample(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    // macOS: Contents/MacOS/becy -> Contents/Resources/SampleProject.
    if let Some(contents) = dir.parent() {
        let res = contents.join("Resources").join("SampleProject");
        if is_project(&res) {
            return Some(res);
        }
        // The release keeps the project beside Becy.app, not inside it, so the
        // app can be signed and the project stays writable.
        if let Some(app) = contents.parent().and_then(|a| a.parent()) {
            let beside = app.join("Samples").join("Starter");
            if is_project(&beside) {
                return Some(beside);
            }
        }
    }
    // Windows / Linux: Samples/Starter, SampleProject or Starter next to the
    // editor.
    for name in ["Samples/Starter", "SampleProject", "Starter"] {
        let p = dir.join(name);
        if is_project(&p) {
            return Some(p);
        }
    }
    None
}

/// Copy `src` into `dst` (which must not exist). Returns any I/O error.
fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// A writable copy of the bundled project in the user's Documents folder.
/// Falls back to the bundled path when no copy is possible.
fn prepare_sample(sample: &Path, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return sample.to_path_buf();
    };
    let base = home.join("Documents").join("Becy Projects");
    let dest = base.join("Starter");
    if is_project(&dest) {
        return dest;
    }
    // Never overwrite an existing folder that is not a Becy project.
    if dest.exists() || std::fs::create_dir_all(&base).is_err() {
        return sample.to_path_buf();
    }
    match copy_tree(sample, &dest) {
        Ok(()) => dest,
        Err(e) => {
            eprintln!("Could not copy the Starter project: {e}. Using the bundled copy.");
            sample.to_path_buf()
        }
    }
}

pub fn resolve(input: &Inputs) -> PathBuf {
    if let Some(arg) = &input.arg {
        return arg.clone();
    }
    if let Some(dir) = input.env.as_ref().filter(|d| is_project(d)) {
        return dir.clone();
    }
    if is_project(&input.cwd) {
        return input.cwd.clone();
    }
    if let Some(sample) = bundled_sample(&input.exe) {
        return prepare_sample(&sample, input.home.as_deref());
    }
    input.cwd.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "becy-app-project-root-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn project(dir: &Path) {
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("assets/project.ron"), "(project: ())").unwrap();
    }

    #[test]
    fn explicit_argument_wins() {
        let root = temp("arg");
        let arg = root.join("somewhere");
        let input = Inputs {
            arg: Some(arg.clone()),
            env: None,
            cwd: root.clone(),
            exe: root.join("becy"),
            home: Some(root.clone()),
        };
        assert_eq!(resolve(&input), arg);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn current_folder_with_a_project_wins_over_the_sample() {
        let root = temp("cwd");
        project(&root.join("cwd"));
        let input = Inputs {
            arg: None,
            env: None,
            cwd: root.join("cwd"),
            exe: root.join("bin/becy"),
            home: Some(root.clone()),
        };
        assert_eq!(resolve(&input), root.join("cwd"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn bundled_sample_is_copied_to_documents() {
        let root = temp("bundle");
        let app = root.join("Becy.app/Contents");
        let sample = app.join("Resources/SampleProject");
        project(&sample);
        std::fs::write(
            sample.join("assets/startup_scene.txt"),
            "scenes/starter.scn.ron",
        )
        .unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let input = Inputs {
            arg: None,
            env: None,
            cwd: root.clone(),
            exe: app.join("MacOS/becy"),
            home: Some(home.clone()),
        };
        let got = resolve(&input);
        assert_eq!(got, home.join("Documents/Becy Projects/Starter"));
        assert!(got.join("assets/startup_scene.txt").is_file());
        // A second launch reuses the copy.
        let again = Inputs {
            arg: None,
            env: None,
            cwd: root.clone(),
            exe: app.join("MacOS/becy"),
            home: Some(home),
        };
        assert_eq!(resolve(&again), got);
        std::fs::remove_dir_all(root).ok();
    }
}
