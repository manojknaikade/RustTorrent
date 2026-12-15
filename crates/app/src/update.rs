//! Notices when the app is updated while it runs.
//!
//! Installing a new version over a running copy (dragging it into Applications, a Homebrew
//! upgrade) replaces the program on disk, but the running copy goes on with the old code
//! until it is started again, and only the files it reads later come from the new version.
//! This watches the program file and, once it has changed, the window offers a restart.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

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

pub struct Watch {
    exe: Option<PathBuf>,
    at_start: Option<Stamp>,
    checked: Instant,
    replaced: bool,
}

impl Default for Watch {
    fn default() -> Self {
        let exe = std::env::current_exe().ok();
        Self::of(exe)
    }
}

impl Watch {
    fn of(exe: Option<PathBuf>) -> Self {
        let at_start = exe.as_deref().and_then(stamp);
        Self {
            exe,
            at_start,
            checked: Instant::now(),
            replaced: false,
        }
    }

    /// Whether the program on disk is no longer the one running. Looks at the file at most
    /// every few seconds; once it has changed, stays true.
    pub fn replaced(&mut self) -> bool {
        if self.replaced || self.at_start.is_none() || self.checked.elapsed() < EVERY {
            return self.replaced;
        }
        self.checked = Instant::now();
        // Missing for a moment while the new version is copied in: look again later.
        if let Some(now) = self.exe.as_deref().and_then(stamp) {
            self.replaced = Some(now) != self.at_start;
        }
        self.replaced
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
        let mut watch = Watch::of(Some(file.clone()));
        watch.checked -= EVERY;
        assert!(!watch.replaced(), "unchanged");

        // As an installer does: a new file put in the old one's place.
        let new = dir.join("program.new");
        std::fs::write(&new, b"newer").unwrap();
        std::fs::rename(&new, &file).unwrap();
        assert!(!watch.replaced(), "not looked at again so soon");
        watch.checked -= EVERY;
        assert!(watch.replaced());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_file_is_not_an_update() {
        let dir = std::env::temp_dir().join(format!("rusttorrent-update-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("program");
        std::fs::write(&file, b"old").unwrap();
        let mut watch = Watch::of(Some(file.clone()));
        std::fs::remove_file(&file).unwrap();
        watch.checked -= EVERY;
        assert!(!watch.replaced());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
