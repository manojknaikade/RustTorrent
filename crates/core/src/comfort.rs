//! Things that make the app pleasant to live with: a short history of speeds, totals
//! over the app's whole life, knowing when a download finishes, and what to do then.
//!
//! The engine worker owns one [`Tracker`] and feeds it what it sees each second. Nothing
//! here talks to the engine except [`piece_map`].
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::model::{State, TorrentView};

/// How far back the speed history goes, in seconds.
pub const HISTORY_SECS: u64 = 300;
/// How many finished downloads the snapshot remembers.
const KEEP_FINISHED: usize = 20;
/// The most cells a piece map has, however many pieces the torrent has.
pub const MAP_CELLS: usize = 400;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    Dark,
    Light,
    /// Follow the system.
    #[default]
    System,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WhenAllDone {
    #[default]
    Nothing,
    Quit,
    /// Put the computer to sleep.
    Sleep,
    /// Shut the computer down. Other apps can still refuse, as with the system's own command.
    ShutDown,
}

/// The program that puts the computer to sleep or shuts it down, with its arguments.
/// `None` for the choices that are not about power, or on a system without one.
pub fn power_command(when: WhenAllDone) -> Option<Vec<&'static str>> {
    let words: &[&str] = match when {
        WhenAllDone::Nothing | WhenAllDone::Quit => return None,
        // `pmset` needs no administrator rights for sleep. The shut-down goes through
        // System Events so other apps are asked to quit and can save their work.
        WhenAllDone::Sleep if cfg!(target_os = "macos") => &["pmset", "sleepnow"],
        WhenAllDone::ShutDown if cfg!(target_os = "macos") => {
            &["osascript", "-e", "tell application \"System Events\" to shut down"]
        }
        WhenAllDone::Sleep if cfg!(target_os = "windows") => &["rundll32.exe", "powrprof.dll,SetSuspendState", "0,1,0"],
        WhenAllDone::ShutDown if cfg!(target_os = "windows") => &["shutdown", "/s", "/t", "0"],
        WhenAllDone::Sleep => &["systemctl", "suspend"],
        WhenAllDone::ShutDown => &["systemctl", "poweroff"],
    };
    Some(words.to_vec())
}

/// Puts the computer to sleep or shuts it down. Does not wait for the command.
pub fn power(when: WhenAllDone) -> Result<(), String> {
    let Some(words) = power_command(when) else {
        return Ok(());
    };
    let mut child = std::process::Command::new(words[0])
        .args(&words[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run {}: {e}", words[0]))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct ComfortSettings {
    /// Show a system notification when a download finishes.
    pub notify_finished: bool,
    /// Keep the computer from going to sleep while anything is being sent or received.
    pub keep_awake: bool,
    pub theme: Theme,
    /// A program to run when a download finishes, with its arguments, as the user typed it.
    /// The torrent's name and folder are passed to it. Empty runs nothing.
    pub on_finish_program: String,
    pub when_all_done: WhenAllDone,
    /// Columns of the torrent list the user has hidden, by their title.
    pub hidden_columns: Vec<String>,
    /// Show an icon in the menu bar, and keep running there when the window is closed.
    pub menu_bar: bool,
    /// macOS: take magnet links and `.torrent` files back when another app such as
    /// qBittorrent makes itself their default.
    pub keep_default_app: bool,
}

impl Default for ComfortSettings {
    fn default() -> Self {
        Self {
            notify_finished: true,
            keep_awake: true,
            theme: Theme::System,
            on_finish_program: String::new(),
            when_all_done: WhenAllDone::Nothing,
            hidden_columns: Vec::new(),
            menu_bar: false,
            keep_default_app: false,
        }
    }
}

/// Totals over the app's whole life, kept in the state file.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct AllTime {
    pub downloaded: u64,
    pub uploaded: u64,
    /// Seconds the app has been running.
    pub running_secs: u64,
    /// The highest total download speed seen, in bytes/s, and when (Unix seconds).
    pub peak_down: u64,
    pub peak_down_at: u64,
    /// The highest total upload speed seen, in bytes/s, and when (Unix seconds).
    pub peak_up: u64,
    pub peak_up_at: u64,
}

impl AllTime {
    /// Keeps the total speeds if either is a new peak. Returns true if one was.
    pub fn note_speeds(&mut self, at: u64, down: u64, up: u64) -> bool {
        let mut new = false;
        if down > self.peak_down {
            (self.peak_down, self.peak_down_at) = (down, at);
            new = true;
        }
        if up > self.peak_up {
            (self.peak_up, self.peak_up_at) = (up, at);
            new = true;
        }
        new
    }
}

/// Total download and upload speed over the last few minutes. Only changes are kept, so
/// the memory used is fixed and an idle app does not change at all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeedHistory {
    /// (second, bytes/s down, bytes/s up), oldest first, one entry per change.
    samples: VecDeque<(u64, u64, u64)>,
}

impl SpeedHistory {
    /// Whether these speeds differ from the last ones kept, so `push` would change anything.
    pub fn changes(&self, down: u64, up: u64) -> bool {
        self.samples.back().is_none_or(|&(_, d, u)| d != down || u != up)
    }

    pub fn push(&mut self, at: u64, down: u64, up: u64) {
        match self.samples.back_mut() {
            Some(&mut (_, d, u)) if d == down && u == up => return,
            Some(last) if last.0 == at => *last = (at, down, up),
            _ => self.samples.push_back((at, down, up)),
        }
        // Keep the newest sample older than the window: it tells the speed at its start.
        while self.samples.len() > 1 && self.samples[1].0 + HISTORY_SECS <= at {
            self.samples.pop_front();
        }
        while self.samples.len() > HISTORY_SECS as usize + 1 {
            self.samples.pop_front();
        }
    }

    /// The speed in each of the last `secs` seconds up to `now`, oldest first.
    pub fn series(&self, now: u64, secs: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::with_capacity(secs as usize);
        let mut i = 0;
        let mut current = (0, 0);
        for at in now.saturating_sub(secs.saturating_sub(1))..=now {
            while i < self.samples.len() && self.samples[i].0 <= at {
                current = (self.samples[i].1, self.samples[i].2);
                i += 1;
            }
            out.push(current);
        }
        out
    }
}

/// One download that finished while the app was running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    /// Counts up from 1, so a front end can tell which ones it has already seen.
    pub id: u64,
    pub key: String,
    pub name: String,
    pub folder: String,
}

/// Which pieces of one torrent are done, and how many peers have them, squeezed into at
/// most [`MAP_CELLS`] cells.
#[derive(Clone, Debug, PartialEq)]
pub struct PieceMap {
    pub key: String,
    pub pieces: u32,
    /// How much of each cell is done, 0 to 255.
    pub cells: Vec<u8>,
    /// For each cell, the fewest connected peers that have any one piece in it (capped at
    /// 255). Empty when the torrent is not running.
    pub available: Vec<u8>,
    /// For each cell, whether a piece in it is being downloaded right now. Empty when the
    /// torrent is not running.
    pub active: Vec<bool>,
    /// Copies of the whole torrent among connected peers, as qBittorrent counts them:
    /// the rarest piece's count, plus the share of pieces seen more often than that.
    /// None when the torrent is not running.
    pub copies: Option<f32>,
    /// Pieces still needed that no connected peer has.
    pub missing: u32,
    /// The most peers that have any one piece, to scale the availability colours.
    pub most: u16,
}

/// The pieces that fall into cell `c` of `cells`, out of `n`.
pub fn cell_range(c: usize, n: usize, cells: usize) -> std::ops::Range<usize> {
    let start = c * n / cells;
    start..((c + 1) * n / cells).max(start + 1)
}

/// Squeezes one flag per piece into at most `cells` cells.
pub fn squeeze(have: &[bool], cells: usize) -> Vec<u8> {
    let n = have.len();
    let cells = cells.min(n);
    (0..cells)
        .map(|c| {
            let r = cell_range(c, n, cells);
            let done = have[r.clone()].iter().filter(|&&h| h).count();
            (done * 255 / r.len()) as u8
        })
        .collect()
}

/// Squeezes one peer count per piece into at most `cells` cells, keeping each cell's
/// lowest count: a cell is only as available as its rarest piece.
pub fn squeeze_min(counts: &[u16], cells: usize) -> Vec<u8> {
    let n = counts.len();
    let cells = cells.min(n);
    (0..cells)
        .map(|c| {
            counts[cell_range(c, n, cells)]
                .iter()
                .copied()
                .min()
                .unwrap_or(0)
                .min(255) as u8
        })
        .collect()
}

/// Marks the cells (of at most `cells`, over `n` pieces) that hold one of `pieces`.
pub fn squeeze_any(pieces: &[u32], n: usize, cells: usize) -> Vec<bool> {
    let cells = cells.min(n);
    let mut out = vec![false; cells];
    if cells == 0 {
        return out;
    }
    for &p in pieces {
        let p = p as usize;
        if p < n {
            // The last cell that starts at or before p: c * n / cells <= p.
            out[((p + 1) * cells - 1) / n] = true;
        }
    }
    out
}

/// Distributed copies, as qBittorrent shows them: the lowest count, plus the share of
/// pieces with more than that.
pub fn distributed_copies(counts: &[u16]) -> f32 {
    let Some(&min) = counts.iter().min() else {
        return 0.0;
    };
    let above = counts.iter().filter(|&&c| c > min).count();
    min as f32 + above as f32 / counts.len() as f32
}

/// The piece map of a torrent, if the engine has it (it does once the torrent's details
/// are known, whether it is running or paused).
pub(crate) fn piece_map(session: &Arc<librqbit::Session>, handle: &librqbit::ManagedTorrent) -> Option<PieceMap> {
    let api = librqbit::Api::new(session.clone(), None);
    let (bits, len) = api
        .api_dump_haves(librqbit::api::TorrentIdOrHash::Hash(handle.info_hash()))
        .ok()?;
    let n = len as usize;
    let have: Vec<bool> = (0..n).map(|i| bits.get(i).is_some_and(|b| *b)).collect();
    let live = handle.live();
    let counts = live.as_ref().map(|l| l.piece_availability()).filter(|c| c.len() == n);
    let inflight = live.as_ref().map(|l| l.inflight_pieces()).unwrap_or_default();
    let missing = counts.as_ref().map_or(0, |c| {
        c.iter().zip(&have).filter(|(&c, &h)| c == 0 && !h).count() as u32
    });
    Some(PieceMap {
        key: handle.info_hash().as_string(),
        pieces: len,
        cells: squeeze(&have, MAP_CELLS),
        available: counts.as_deref().map(|c| squeeze_min(c, MAP_CELLS)).unwrap_or_default(),
        active: if live.is_some() {
            squeeze_any(&inflight, n, MAP_CELLS)
        } else {
            Vec::new()
        },
        copies: counts.as_deref().map(distributed_copies),
        missing,
        // Capped like `available`, so the strongest colour can be reached.
        most: counts
            .as_deref()
            .and_then(|c| c.iter().copied().max())
            .unwrap_or(0)
            .min(255),
    })
}

/// Splits a command line into the program and its arguments, the way a shell would for
/// plain words, double quotes, single quotes and backslashes. Nothing else is special:
/// the line is never given to a shell.
pub fn split_command(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => match chars.next() {
                Some(n @ ('"' | '\\')) => word.push(n),
                Some(n) => {
                    word.push('\\');
                    word.push(n);
                }
                None => word.push('\\'),
            },
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    word.push(n);
                }
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            (None, c) => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// The program and arguments to run when a download finishes. `%N` and `%F` in an
/// argument are replaced by the torrent's name and folder; if neither appears anywhere,
/// the name and folder are added at the end.
pub fn finish_command(line: &str, name: &str, folder: &str) -> Vec<String> {
    let words = split_command(line);
    if words.is_empty() {
        return words;
    }
    if words.iter().any(|w| w.contains("%N") || w.contains("%F")) {
        words
            .into_iter()
            .map(|w| w.replace("%N", name).replace("%F", folder))
            .collect()
    } else {
        let mut words = words;
        words.push(name.to_owned());
        words.push(folder.to_owned());
        words
    }
}

/// Starts the program the user chose for finished downloads. Does not wait for it.
pub(crate) fn run_finish_program(line: &str, name: &str, folder: &Path) -> Result<(), String> {
    let words = finish_command(line, name, &folder.to_string_lossy());
    let Some((program, args)) = words.split_first() else {
        return Ok(());
    };
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run {program}: {e}"))?;
    // Collect it when it ends so it does not linger.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// True when nothing is left to download: no torrent is downloading, getting its details,
/// being checked, having its data moved, or waiting its turn with parts still missing.
pub fn nothing_left(torrents: &[TorrentView]) -> bool {
    !torrents.iter().any(|t| match t.state {
        State::Downloading | State::FetchingInfo | State::Checking | State::Moving => true,
        State::Queued | State::Scheduled | State::Blocked => t.done < t.total || t.total == 0,
        _ => false,
    })
}

/// What the engine worker keeps for this module.
pub(crate) struct Tracker {
    /// Shared with the snapshot; changed in place only when the speed changes.
    pub speeds: Arc<SpeedHistory>,
    /// Downloaded counter last seen per running torrent, to add only the difference.
    last_down: HashMap<String, u64>,
    /// Torrents seen downloading while the app runs; only these can "finish".
    downloading: HashSet<String>,
    pub finished: Vec<Finished>,
    next_id: u64,
    /// A download finished since "when all downloads finish" was last changed or acted on.
    armed: bool,
    /// How many times everything has finished; the front end acts when this goes up.
    pub all_done: u64,
    started: Instant,
    started_at: u64,
    /// Running time saved before this run.
    base_secs: u64,
    /// The highest total download and upload speeds seen since the app started.
    pub run_peak: (u64, u64),
}

impl Tracker {
    pub fn new(all_time: &AllTime) -> Self {
        Self {
            speeds: Arc::default(),
            last_down: HashMap::new(),
            downloading: HashSet::new(),
            finished: Vec::new(),
            next_id: 1,
            armed: false,
            all_done: 0,
            started: Instant::now(),
            started_at: crate::now_secs(),
            base_secs: all_time.running_secs,
            run_peak: (0, 0),
        }
    }

    /// Running time saved before this run, and when this run started.
    pub fn running(&self) -> (u64, u64) {
        (self.base_secs, self.started_at)
    }

    pub fn running_secs(&self) -> u64 {
        self.base_secs + self.started.elapsed().as_secs()
    }

    /// The difference since the last look at a running torrent's downloaded counter,
    /// which starts again from zero whenever the torrent restarts.
    pub fn count_download(&mut self, key: &str, current: Option<u64>) -> u64 {
        let Some(current) = current else {
            self.last_down.remove(key);
            return 0;
        };
        let last = self.last_down.insert(key.to_owned(), current).unwrap_or(0);
        if current >= last {
            current - last
        } else {
            current
        }
    }

    pub fn forget_counters(&mut self) {
        self.last_down.clear();
    }

    /// Notes what a torrent is doing; returns true the moment a download finishes.
    pub fn check_finish(&mut self, key: &str, live: bool, finished: bool) -> bool {
        if !live {
            return false;
        }
        if !finished {
            self.downloading.insert(key.to_owned());
            false
        } else {
            self.downloading.remove(key)
        }
    }

    pub fn add_finished(&mut self, key: String, name: String, folder: String) {
        self.finished.push(Finished {
            id: self.next_id,
            key,
            name,
            folder,
        });
        self.next_id += 1;
        self.armed = true;
        if self.finished.len() > KEEP_FINISHED {
            self.finished.remove(0);
        }
    }

    /// Called when the user changes what happens when all downloads finish: only
    /// downloads that finish after that count.
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    /// Counts up [`Tracker::all_done`] when a download has finished, nothing is left and
    /// something should happen. It then waits for the next finish, so the computer is not
    /// put to sleep again the moment it wakes.
    pub fn check_all_done(&mut self, when: WhenAllDone, torrents: &[TorrentView]) {
        if when != WhenAllDone::Nothing && self.armed && nothing_left(torrents) {
            self.all_done += 1;
            self.armed = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_keeps_changes_only() {
        let mut h = SpeedHistory::default();
        h.push(100, 5, 1);
        let before = h.clone();
        h.push(101, 5, 1);
        assert_eq!(h, before, "an unchanged speed must not change the history");
        h.push(103, 9, 2);
        assert_eq!(h.series(104, 6), vec![(0, 0), (5, 1), (5, 1), (5, 1), (9, 2), (9, 2)]);
    }

    #[test]
    fn history_says_when_a_speed_would_change_it() {
        let mut h = SpeedHistory::default();
        assert!(h.changes(0, 0), "an empty history takes the first speed");
        h.push(10, 5, 1);
        assert!(!h.changes(5, 1));
        assert!(h.changes(6, 1));
        assert!(h.changes(5, 2));
    }

    #[test]
    fn history_memory_is_fixed() {
        let mut h = SpeedHistory::default();
        for at in 0..10_000 {
            h.push(at, at % 7, at % 3);
        }
        assert!(h.samples.len() <= HISTORY_SECS as usize + 1);
        let s = h.series(9_999, HISTORY_SECS);
        assert_eq!(s.len(), HISTORY_SECS as usize);
        assert_eq!(s[HISTORY_SECS as usize - 1], (9_999 % 7, 9_999 % 3));
        // The window's first second still knows its speed.
        assert_eq!(s[0], ((9_999 - HISTORY_SECS + 1) % 7, (9_999 - HISTORY_SECS + 1) % 3));
    }

    #[test]
    fn split_handles_quotes() {
        assert_eq!(
            split_command(r#"/usr/bin/say "it is done" 'and \here' a\ b"#),
            vec!["/usr/bin/say", "it is done", r"and \here", "a b"]
        );
        assert_eq!(split_command(r#"  x ""  "#), vec!["x", ""]);
        assert!(split_command("   ").is_empty());
    }

    #[test]
    fn finish_command_adds_or_replaces() {
        assert_eq!(finish_command("notify", "Movie", "/d"), vec!["notify", "Movie", "/d"]);
        assert_eq!(
            finish_command("cp -r \"%F/%N\" /backup", "My file; rm -rf /", "/d"),
            vec!["cp", "-r", "/d/My file; rm -rf /", "/backup"]
        );
        assert!(finish_command("", "a", "b").is_empty());
    }

    #[test]
    fn squeeze_cells() {
        let have = [true, true, false, false, true, false];
        assert_eq!(squeeze(&have, 3), vec![255, 0, 127]);
        assert_eq!(squeeze(&have, 100), vec![255, 255, 0, 0, 255, 0]);
        assert!(squeeze(&[], 10).is_empty());
    }

    #[test]
    fn availability_keeps_the_rarest_piece_of_each_cell() {
        assert_eq!(squeeze_min(&[3, 1, 4, 0, 2, 2], 3), vec![1, 0, 2]);
        assert_eq!(squeeze_min(&[300, 2], 10), vec![255, 2]);
        assert!(squeeze_min(&[], 10).is_empty());
    }

    #[test]
    fn active_pieces_land_in_their_cell() {
        for n in [1, 5, 7, 100, 401, 1000] {
            for cells in [1, 3, 400] {
                let cells_used = cells.min(n);
                for p in 0..n {
                    let marks = squeeze_any(&[p as u32], n, cells);
                    let c = marks.iter().position(|&m| m).unwrap();
                    assert!(
                        cell_range(c, n, cells_used).contains(&p),
                        "n {n} cells {cells} piece {p}"
                    );
                    assert_eq!(marks.iter().filter(|&&m| m).count(), 1);
                }
            }
        }
        assert_eq!(squeeze_any(&[99], 5, 3), vec![false; 3]);
        assert!(squeeze_any(&[0], 5, 0).is_empty());
    }

    #[test]
    fn distributed_copies_count_like_qbittorrent() {
        assert_eq!(distributed_copies(&[2, 2, 2, 2]), 2.0);
        assert_eq!(distributed_copies(&[1, 2, 3, 1]), 1.5);
        assert_eq!(distributed_copies(&[0, 1]), 0.5);
        assert_eq!(distributed_copies(&[]), 0.0);
    }

    #[test]
    fn peaks_are_kept_apart_for_download_and_upload() {
        let mut a = AllTime::default();
        assert!(a.note_speeds(10, 500, 20));
        assert!(!a.note_speeds(11, 400, 20));
        assert!(a.note_speeds(12, 100, 90));
        assert_eq!(
            (a.peak_down, a.peak_down_at, a.peak_up, a.peak_up_at),
            (500, 10, 90, 12)
        );
        // A state file from before peaks were kept reads as no peaks yet.
        let old: AllTime = serde_json::from_str(r#"{"downloaded":5,"uploaded":6,"running_secs":7}"#).unwrap();
        assert_eq!((old.downloaded, old.peak_down, old.peak_up), (5, 0, 0));
    }

    #[test]
    fn finish_only_after_downloading() {
        let mut t = Tracker::new(&AllTime::default());
        // Already complete when first seen: not a new finish.
        assert!(!t.check_finish("a", true, true));
        // Seen downloading, then finished: one finish.
        assert!(!t.check_finish("b", true, false));
        assert!(!t.check_finish("b", false, false));
        assert!(t.check_finish("b", true, true));
        assert!(!t.check_finish("b", true, true));
    }

    #[test]
    fn download_counter_restarts() {
        let mut t = Tracker::new(&AllTime::default());
        assert_eq!(t.count_download("a", Some(100)), 100);
        assert_eq!(t.count_download("a", Some(150)), 50);
        assert_eq!(t.count_download("a", Some(20)), 20);
        assert_eq!(t.count_download("a", None), 0);
        assert_eq!(t.count_download("a", Some(5)), 5);
    }

    fn view(state: State, done: u64, total: u64) -> TorrentView {
        TorrentView::sample("k", state, done, total)
    }

    #[test]
    fn all_done_only_when_armed_and_nothing_left() {
        let mut t = Tracker::new(&AllTime::default());
        let seeding = [view(State::Seeding, 10, 10), view(State::Paused, 1, 10)];
        t.check_all_done(WhenAllDone::Quit, &seeding);
        assert_eq!(t.all_done, 0, "nothing finished yet");
        t.add_finished("k".into(), "n".into(), "/".into());
        t.check_all_done(WhenAllDone::Nothing, &seeding);
        assert_eq!(t.all_done, 0, "nothing to do");
        let busy = [view(State::Seeding, 10, 10), view(State::Queued, 1, 10)];
        t.check_all_done(WhenAllDone::Sleep, &busy);
        assert_eq!(t.all_done, 0);
        // A finished torrent still being moved out of the folder for unfinished downloads.
        let moving = [view(State::Seeding, 10, 10), view(State::Moving, 10, 10)];
        t.check_all_done(WhenAllDone::Sleep, &moving);
        assert_eq!(t.all_done, 0);
        t.check_all_done(WhenAllDone::Sleep, &seeding);
        assert_eq!(t.all_done, 1);
        // Once only: after waking, the computer is not put to sleep again.
        t.check_all_done(WhenAllDone::Sleep, &seeding);
        assert_eq!(t.all_done, 1);
        t.add_finished("k2".into(), "n".into(), "/".into());
        t.disarm();
        t.check_all_done(WhenAllDone::Quit, &seeding);
        assert_eq!(t.all_done, 1, "turned on after the finish");
    }

    #[test]
    fn power_commands() {
        assert_eq!(power_command(WhenAllDone::Nothing), None);
        assert_eq!(power_command(WhenAllDone::Quit), None);
        assert!(power_command(WhenAllDone::Sleep).is_some_and(|w| w.len() >= 2));
        if cfg!(target_os = "macos") {
            assert_eq!(power_command(WhenAllDone::Sleep), Some(vec!["pmset", "sleepnow"]));
            assert_eq!(power_command(WhenAllDone::ShutDown).unwrap()[0], "osascript");
        }
    }
}
