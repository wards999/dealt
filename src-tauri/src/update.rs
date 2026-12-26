//! Puts a downloaded version in place of this one. See docs/decisions/0001-updates-on-request.md.

use mailcore::{Error, Result};
use std::path::{Path, PathBuf};

/// The program file on Windows, `Dealt.app` on a Mac.
fn own_path() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| Error::invalid(format!("Could not find the app's own file: {e}")))?;
    if cfg!(target_os = "macos") {
        let app = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
        return app.map(Path::to_path_buf).ok_or_else(|| Error::invalid("The app does not run from its bundle, so it cannot replace itself."));
    }
    Ok(exe)
}

fn beside(own: &Path, end: &str) -> PathBuf {
    let name = own.file_name().unwrap_or_default().to_string_lossy();
    own.with_file_name(format!(".{name}.{end}"))
}

fn remove(path: &Path) {
    let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
}

pub fn install(data: &[u8]) -> Result<()> {
    replace(&own_path()?, data)
}

/// A running program can be renamed, though not overwritten. Whatever fails, the
/// old version is back under its name.
fn replace(own: &Path, data: &[u8]) -> Result<()> {
    let (new, old) = (beside(own, "new"), beside(own, "old"));
    remove(&new);
    remove(&old);
    let swapped = unpack(data, &new).and_then(|()| {
        std::fs::rename(own, &old).map_err(|e| e.to_string())?;
        std::fs::rename(&new, own).map_err(|e| {
            let _ = std::fs::rename(&old, own);
            e.to_string()
        })
    });
    swapped.map_err(|e| {
        remove(&new);
        let folder = own.parent().unwrap_or(own).display();
        Error::invalid(format!("Dealt could not replace itself in {folder}, so nothing was changed. ({e})"))
    })
}

#[cfg(not(target_os = "macos"))]
fn unpack(data: &[u8], new: &Path) -> std::result::Result<(), String> {
    std::fs::write(new, data).map_err(|e| e.to_string())
}

/// Takes the app out of its disk image.
#[cfg(target_os = "macos")]
fn unpack(data: &[u8], new: &Path) -> std::result::Result<(), String> {
    use std::process::Command;
    let run = |command: &mut Command| match command.output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    };
    let work = std::env::temp_dir().join(format!("dealt-update-{}", mailcore::compose::random_token()));
    let (image, mount) = (work.join("dealt.dmg"), work.join("mount"));
    std::fs::create_dir(&work).and_then(|()| std::fs::write(&image, data)).map_err(|e| e.to_string())?;
    let done = run(Command::new("/usr/bin/hdiutil").args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"]).arg(&mount).arg(&image))
        .and_then(|()| {
            let copied = run(Command::new("/usr/bin/ditto").arg(mount.join("Dealt.app")).arg(new));
            let _ = run(Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(&mount));
            copied
        })
        .and_then(|()| run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(new)));
    // Never the folder as a whole: the image could still be mounted in it.
    let _ = std::fs::remove_file(&image);
    let _ = std::fs::remove_dir(&mount);
    let _ = std::fs::remove_dir(&work);
    done
}

/// The version before, which could not be removed while it was running.
pub fn clean_up() {
    if let Ok(own) = own_path() {
        remove(&beside(&own, "old"));
    }
}

/// Starts what is now in place of this app.
pub fn start_new() {
    let Ok(own) = own_path() else { return };
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let mut command = if cfg!(target_os = "macos") {
        let mut open = std::process::Command::new("/usr/bin/open");
        open.arg("-n").arg(own).arg("--args");
        open
    } else {
        std::process::Command::new(own)
    };
    let _ = command.args(arguments).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("dealt-test-{}", mailcore::compose::random_token()));
        std::fs::create_dir(&folder).unwrap();
        folder
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_new_file_takes_the_name_and_a_failure_changes_nothing() {
        let folder = folder();
        let own = folder.join("dealt.exe");
        std::fs::write(&own, "one").unwrap();
        replace(&own, b"two").unwrap();
        assert_eq!(std::fs::read(&own).unwrap(), b"two");
        assert_eq!(std::fs::read(beside(&own, "old")).unwrap(), b"one");
        replace(&own, b"three").unwrap();
        assert_eq!(std::fs::read(&own).unwrap(), b"three");
        assert!(!beside(&own, "new").exists());

        let missing = folder.join("other.exe");
        assert!(replace(&missing, b"x").is_err());
        assert!(!missing.exists() && !beside(&missing, "new").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// GitHub runs this with the disk image it has just built.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs DEALT_DMG"]
    fn the_app_in_a_disk_image_replaces_the_old_one() {
        let data = std::fs::read(std::env::var("DEALT_DMG").unwrap()).unwrap();
        let folder = folder();
        let own = folder.join("Dealt.app");
        std::fs::create_dir(&own).unwrap();
        std::fs::write(own.join("one"), "one").unwrap();
        assert!(replace(&own, b"no disk image").is_err());
        assert!(own.join("one").exists(), "a failure changes nothing");
        replace(&own, &data).unwrap();
        assert!(own.join("Contents/MacOS/dealt").exists() && !own.join("one").exists());
        assert!(beside(&own, "old").join("one").exists() && !beside(&own, "new").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
