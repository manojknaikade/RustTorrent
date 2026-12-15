//! One copy of the app per data folder. Two copies would share the state file and both
//! try to listen on the same ports, so the second one's engine fails to start (the DHT's
//! saved port is already taken). The first copy holds a lock on a file in the data
//! folder for as long as it runs; the system lets go of it when the process ends, even
//! after a crash.
//!
//! A second copy gives its links (magnets, `.torrent` files) to the first through files
//! in the data folder, which the first copy picks up: this works on every system and for
//! any build.
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const LOCK_FILE: &str = "rusttorrent.lock";
const HANDOFF_DIR: &str = "handoff";

/// Keeps the data folder claimed while it lives.
pub struct InstanceLock {
    _file: File,
}

pub enum Instance {
    /// This is the only copy using the folder.
    First(InstanceLock),
    /// Another copy holds the folder; its process id, if it wrote one.
    Running { pid: Option<u32> },
}

/// Claims `data_dir` for this process. If another copy holds it, keeps trying for up to
/// `wait`, so a copy that is still quitting has time to finish.
pub fn claim(data_dir: &Path, wait: Duration) -> std::io::Result<Instance> {
    std::fs::create_dir_all(data_dir)?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join(LOCK_FILE))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                file.set_len(0)?;
                file.rewind()?;
                write!(file, "{}", std::process::id())?;
                file.flush()?;
                return Ok(Instance::First(InstanceLock { _file: file }));
            }
            Err(TryLockError::WouldBlock) if start.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::WouldBlock) => {
                let mut text = String::new();
                let _ = file.read_to_string(&mut text);
                return Ok(Instance::Running {
                    pid: text.trim().parse().ok(),
                });
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// Leaves `links` for the copy that holds `data_dir`, one file per call. The file is
/// written under another name and then renamed, so it is never read half written.
pub fn send_links(data_dir: &Path, links: &[String]) -> std::io::Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    let dir = data_dir.join(HANDOFF_DIR);
    std::fs::create_dir_all(&dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("{nanos:024}-{}", std::process::id());
    let partial = dir.join(format!(".{name}.partial"));
    std::fs::write(&partial, links.join("\n"))?;
    std::fs::rename(&partial, dir.join(format!("{name}.links")))
}

/// Takes the links other copies have left, oldest first, and removes their files.
pub fn receive_links(data_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(data_dir.join(HANDOFF_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "links"))
        .collect();
    files.sort();
    let mut links = Vec::new();
    for file in files {
        if let Ok(text) = std::fs::read_to_string(&file) {
            if std::fs::remove_file(&file).is_ok() {
                links.extend(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned));
            }
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_finds_the_first_until_it_ends() {
        let dir = std::env::temp_dir().join(format!("rt-instance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = match claim(&dir, Duration::ZERO).unwrap() {
            Instance::First(lock) => lock,
            Instance::Running { .. } => panic!("the folder was free"),
        };
        match claim(&dir, Duration::from_millis(250)).unwrap() {
            Instance::Running { pid } => assert_eq!(pid, Some(std::process::id())),
            Instance::First(_) => panic!("two copies held the folder"),
        }
        drop(first);
        assert!(matches!(claim(&dir, Duration::ZERO).unwrap(), Instance::First(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn links_left_by_a_second_copy_reach_the_first_once_in_order() {
        let dir = std::env::temp_dir().join(format!("rt-handoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(receive_links(&dir).is_empty());
        send_links(&dir, &[]).unwrap();
        send_links(&dir, &["magnet:?xt=urn:btih:aa".into(), "/tmp/b.torrent".into()]).unwrap();
        send_links(&dir, &["magnet:?xt=urn:btih:cc".into()]).unwrap();
        assert_eq!(
            receive_links(&dir),
            ["magnet:?xt=urn:btih:aa", "/tmp/b.torrent", "magnet:?xt=urn:btih:cc"]
        );
        assert!(receive_links(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
