//! Notices when the app is updated while it runs.
//!
//! Installing a new version over a running copy (dragging it into Applications, a Homebrew
//! upgrade) replaces the program on disk, but the running copy goes on with the old code
//! until it is started again, and only the files it reads later come from the new version.
//! This watches the program file and, once it has changed, the window offers a restart.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// How often the program file is looked at.
const EVERY: Duration = Duration::from_secs(5);

/// What tells one program file from another without reading it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    /// A copy that replaces the file usually gets a new inode, even with the same size and
    /// date.
    #[cfg(unix)]
    inode: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        inode: std::os::unix::fs::MetadataExt::ino(&meta),
    })
}

/// The program file as it was when the app started.
struct Original {
    exe: PathBuf,
    at_start: Stamp,
}

impl Original {
    fn of(exe: PathBuf) -> Option<Self> {
        let at_start = stamp(&exe)?;
        Some(Self { exe, at_start })
    }

    /// Whether the file is now another one. A missing file is not, yet: it may be in the
    /// middle of being copied in.
    fn replaced(&self) -> bool {
        stamp(&self.exe).is_some_and(|now| now != self.at_start)
    }
}

pub struct Watch {
    /// Read only to restart, which needs a Unix shell.
    #[cfg_attr(not(unix), allow(dead_code))]
    exe: Option<PathBuf>,
    replaced: Arc<AtomicBool>,
}

impl Watch {
    /// Watches the program file from a thread of its own, so an idle window need not wake
    /// to look. `on_replaced` runs once, when the file has changed: it should wake the window.
    pub fn start(on_replaced: impl Fn() + Send + 'static) -> Self {
        let exe = std::env::current_exe().ok();
        let replaced = Arc::new(AtomicBool::new(false));
        if let Some(original) = exe.clone().and_then(Original::of) {
            let flag = Arc::clone(&replaced);
            let spawned = std::thread::Builder::new()
                .name("rusttorrent-update-watch".into())
                .spawn(move || {
                    while !original.replaced() {
                        std::thread::sleep(EVERY);
                    }
                    flag.store(true, Ordering::Relaxed);
                    on_replaced();
                });
            if let Err(e) = spawned {
                eprintln!("Not watching for updates: {e}");
            }
        }
        Self { exe, replaced }
    }

    /// Whether a new version was installed over this running copy.
    pub fn replaced(&self) -> bool {
        self.replaced.load(Ordering::Relaxed)
    }

    /// Arranges for the app to be opened again once this copy has ended: a small shell
    /// waits for this process to go, then starts the new version. A new copy started
    /// before this one ends would find the data folder still taken.
    #[cfg(unix)]
    pub fn relaunch_after_exit(&self) -> std::io::Result<()> {
        let exe = self
            .exe
            .as_deref()
            .ok_or_else(|| std::io::Error::other("the app's own file is not known"))?;
        let mut open = Vec::new();
        // Inside a Mac app, open the app (so macOS starts it as one), not the bare program.
        match exe
            .ancestors()
            .nth(3)
            .filter(|a| a.extension().is_some_and(|e| e == "app"))
        {
            Some(bundle) if cfg!(target_os = "macos") => {
                open.push(PathBuf::from("/usr/bin/open"));
                open.push(bundle.to_path_buf());
            }
            _ => open.push(exe.to_path_buf()),
        }
        std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(r#"while kill -0 "$0" 2>/dev/null; do sleep 0.2; done; exec "$@""#)
            .arg(std::process::id().to_string())
            .args(open)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_a_replaced_file() {
        let dir = std::env::temp_dir().join(format!("rusttorrent-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("program");
        std::fs::write(&file, b"old").unwrap();
        let original = Original::of(file.clone()).unwrap();
        assert!(!original.replaced(), "unchanged");

        // As an installer does: a new file put in the old one's place.
        let new = dir.join("program.new");
        std::fs::write(&new, b"newer").unwrap();
        std::fs::rename(&new, &file).unwrap();
        assert!(original.replaced());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_file_is_not_an_update() {
        let dir = std::env::temp_dir().join(format!("rusttorrent-update-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("program");
        std::fs::write(&file, b"old").unwrap();
        let original = Original::of(file.clone()).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(!original.replaced());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
