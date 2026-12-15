//! What a front end sees: a plain copy of the current state, with no engine types in it.
use std::sync::Arc;

use crate::arbiter::HoldReason;
use crate::feeds::{Feed, Item};
use crate::limits::{SlowReason, TorrentLimits};
use crate::net::Interface;
use crate::store::Settings;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum State {
    /// A link was added and its details (name, files) have not arrived yet.
    FetchingInfo,
    /// Checking files already on disk.
    Checking,
    /// Its data is being moved to another folder.
    Moving,
    Downloading,
    Seeding,
    /// Paused before the download finished.
    Paused,
    /// Waiting for a free place among the downloads.
    Queued,
    /// Stopped by the schedule until transfers are allowed again.
    Scheduled,
    /// Finished and not seeding.
    Completed,
    /// Wants to run, but all traffic is blocked because the chosen network interface is
    /// not connected.
    Blocked,
    Error,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::FetchingInfo => "Fetching info",
            State::Checking => "Checking",
            State::Moving => "Moving",
            State::Downloading => "Downloading",
            State::Seeding => "Seeding",
            State::Paused => "Paused",
            State::Queued => "Queued",
            State::Scheduled => "Off by schedule",
            State::Completed => "Completed",
            State::Blocked => "Blocked",
            State::Error => "Error",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FileMeta {
    pub name: String,
    pub len: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PeerView {
    pub addr: String,
    pub client: String,
    pub connection: &'static str,
    pub downloaded: u64,
    pub uploaded: u64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct TorrentView {
    /// The torrent's info-hash in hex, or `pending:<n>` while details are being fetched.
    pub key: String,
    /// The name the list shows: the user's own if they gave one, else the torrent's.
    pub name: String,
    /// The torrent's own name, which its files and folder on disk are named by.
    pub own_name: String,
    pub state: State,
    pub error: Option<String>,
    pub total: u64,
    pub done: u64,
    /// Uploaded over the torrent's whole life.
    pub uploaded: u64,
    pub down_bps: u64,
    pub up_bps: u64,
    pub peers_live: u32,
    pub peers_seen: u32,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub save_path: String,
    pub added_at: u64,
    /// Why the app is holding the torrent back although the user wants it running.
    pub held: Option<HoldReason>,
    /// Place in the download queue, from 1. `None` once finished.
    pub queue_pos: Option<u32>,
    /// This torrent's own ratio limit in percent, if it has one. 0 means no limit.
    pub ratio_limit_pct: Option<u32>,
    pub files: Arc<Vec<FileMeta>>,
    /// Bytes done per file, same order as `files`.
    pub file_done: Vec<u64>,
    /// Indexes of the files chosen for download. `None` means all of them.
    pub selected: Option<Vec<usize>>,
    pub trackers: Arc<Vec<String>>,
    /// Filled only for the torrent the front end is showing details for.
    pub peers: Vec<PeerView>,
    /// Downloads even when the queue is full.
    pub force_start: bool,
    pub limits: TorrentLimits,
    /// This torrent's own speed limits in KiB/s. 0 means no limit of its own.
    pub down_limit_kib: u32,
    pub up_limit_kib: u32,
    /// Files set to high or low priority.
    pub priorities: crate::priority::FilePriorities,
    /// Downloads each file from its start to its end, so a video can be played early.
    /// Off picks pieces at random, which shares them better in a thin swarm.
    pub in_order: bool,
}

impl TorrentView {
    /// A torrent with nothing set but these, for tests.
    #[cfg(test)]
    pub(crate) fn sample(key: &str, state: State, done: u64, total: u64) -> Self {
        Self {
            key: key.into(),
            name: "n".into(),
            own_name: "n".into(),
            state,
            error: None,
            total,
            done,
            uploaded: 0,
            down_bps: 0,
            up_bps: 0,
            peers_live: 0,
            peers_seen: 0,
            category: None,
            tags: Vec::new(),
            save_path: String::new(),
            added_at: 0,
            held: None,
            queue_pos: None,
            ratio_limit_pct: None,
            files: Arc::default(),
            file_done: Vec::new(),
            selected: None,
            trackers: Arc::default(),
            peers: Vec::new(),
            force_start: false,
            limits: Default::default(),
            down_limit_kib: 0,
            up_limit_kib: 0,
            priorities: Default::default(),
            in_order: true,
        }
    }

    pub fn progress(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f64 / self.total as f64) as f32
        }
    }

    pub fn is_pending(&self) -> bool {
        self.key.starts_with("pending:")
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Notice {
    /// Seconds since 1970.
    pub at: u64,
    pub text: String,
    pub error: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FeedView {
    pub feed: Feed,
    /// When the feed was last read, in seconds since 1970. 0 if never.
    pub checked_at: u64,
    pub error: Option<String>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Snapshot {
    /// False until the engine has started.
    pub ready: bool,
    /// Set when the engine could not start at all. The app can show this and nothing else.
    pub fatal: Option<String>,
    pub torrents: Vec<TorrentView>,
    pub down_bps: u64,
    pub up_bps: u64,
    /// Shared with the engine and replaced only when the settings change.
    pub settings: Arc<Settings>,
    /// The schedule is stopping all transfers right now.
    pub schedule_off: bool,
    pub feeds: Arc<Vec<FeedView>>,
    /// Recent messages, oldest first.
    pub notices: Arc<Vec<Notice>>,
    /// Set while the engine is stopped and nothing is sent or received: says why.
    pub blocked: Option<String>,
    /// Set by the watchdog when the engine has stopped answering: says what it was doing.
    pub stalled: Option<String>,
    /// The network interfaces that are connected right now.
    pub interfaces: Vec<Interface>,
    /// The remote-control page is being served right now.
    pub remote_on: bool,
    /// Why the remote-control page could not be served.
    pub remote_error: Option<String>,
    /// Torrents the add dialog asked about, with their files once known.
    pub inspected: Vec<crate::manage::Inspection>,
    /// Whether slow mode is on, and why.
    pub slow: Option<SlowReason>,
    /// What the running engine uses: the port in use and how many ranges are blocked.
    pub network: crate::network::NetworkStatus,
    /// The torrent file being created, or the last one created.
    pub making: Option<crate::make::MakeView>,
    /// What each torrent's file says about itself, by key. Missing until the details
    /// of a link have arrived.
    pub details: Arc<std::collections::HashMap<String, crate::make::Details>>,
    /// Total speeds over the last few minutes.
    pub speeds: Arc<crate::comfort::SpeedHistory>,
    /// Totals over the app's whole life. Its running time is as of when this run started.
    pub all_time: crate::comfort::AllTime,
    /// When this run started, in seconds since 1970.
    pub running_since: u64,
    /// The highest total download and upload speeds since the app started, in bytes/s.
    pub run_peak: (u64, u64),
    /// Downloads that finished while the app was running, oldest first.
    pub finished: Vec<crate::comfort::Finished>,
    /// Counts up each time every download has finished and the user asked for something
    /// to happen then (quit, sleep or shut down). The front end acts when it goes up.
    pub all_done: u64,
    /// Which pieces are done, for the torrent the front end asked about with `Watch`.
    pub pieces: Option<Arc<crate::comfort::PieceMap>>,
    /// A feed's items as last read for the window to show, if it asked for them.
    pub feed_preview: Option<FeedPreview>,
    /// The SHA-256 fingerprint of the remote-control page's certificate, while it uses HTTPS.
    pub remote_fingerprint: Option<String>,
    /// Files that can be played while they download, with their addresses.
    pub streams: Vec<crate::StreamLink>,
}

/// One feed's items, read so the user can see what its filter takes before saving it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct FeedPreview {
    pub url: String,
    /// Still being read.
    pub loading: bool,
    pub error: Option<String>,
    /// In the feed's order, newest first.
    pub items: Vec<Item>,
    /// Which of these items the feed has already handed to the downloader.
    pub seen: Vec<String>,
    /// Seasons and episodes the feed has already taken, such as "S02E05".
    pub taken: Vec<String>,
    /// The feed has been read since "only newer items" was turned on.
    pub primed: bool,
}
