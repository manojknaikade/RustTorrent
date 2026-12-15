//! The only file that talks to librqbit.
//!
//! One worker owns the engine session and the store. It takes commands, and once a second
//! it compares what each torrent is doing with what the arbiter says it should be doing,
//! fixes any difference, and publishes a snapshot if anything changed.
//!
//! The engine session ties every socket to one network interface when it starts. So when
//! the user has chosen an interface, the session only exists while that interface is
//! connected: the worker stops it when the interface goes away and starts a new one when
//! it is back. While there is no session nothing is sent or received.
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use librqbit::api::TorrentIdOrHash;
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use chrono::{Datelike, Timelike};

use crate::arbiter::{decide, Decision, HoldReason, Intent};
use crate::feeds::{self, Feed};
use crate::import::{self, Client};
use crate::intake::{self, Source};
use crate::limits::{LimitSettings, TorrentLimits};
use crate::manage::{self, AddOptions, Inspector, Prepared};
use crate::model::{FeedView, FileMeta, Notice, PeerView, Snapshot, State, TorrentView};
use crate::net::{self, Interface};
use crate::rules::{self, Clock, Move, Schedule};
use crate::store::{Record, Store, WatchFolder};
use crate::watchdog::Pulse;
use crate::{now_secs, Shared};

mod feed_preview;
mod upload;

#[derive(Debug, Clone)]
pub enum Command {
    /// A magnet link, web address, file address or file path. See [`crate::intake`].
    Add(String),
    Pause(Vec<String>),
    Resume(Vec<String>),
    Remove {
        keys: Vec<String>,
        delete_files: bool,
    },
    /// Choose which files of a torrent to download.
    SetFiles {
        key: String,
        files: Vec<usize>,
    },
    /// Limits in KiB/s. 0 means no limit.
    SetLimits {
        down_kib: u32,
        up_kib: u32,
    },
    SetDownloadDir(PathBuf),
    /// The folder unfinished downloads are kept in. `None` downloads straight into each
    /// torrent's own folder.
    SetIncompleteDir(Option<PathBuf>),
    /// How many torrents download at once, the ratio limit in percent and the schedule.
    /// 0 means no limit.
    SetRules {
        max_downloads: u32,
        ratio_limit_pct: u32,
        schedule: Schedule,
    },
    /// A ratio limit in percent for these torrents alone. `None` uses the one in the
    /// settings; 0 means no limit.
    SetRatioLimit {
        keys: Vec<String>,
        limit: Option<u32>,
    },
    MoveInQueue {
        keys: Vec<String>,
        how: Move,
    },
    /// Put these torrents in a category, or in none.
    SetCategory {
        keys: Vec<String>,
        category: Option<String>,
    },
    /// Give these torrents a tag, or take it away.
    SetTag {
        keys: Vec<String>,
        tag: String,
        on: bool,
    },
    /// The one network interface all traffic must use, or `None` for any.
    SetInterface(Option<String>),
    /// Remote control from a browser. A password is needed before it can be turned on;
    /// `None` keeps the one already set.
    SetRemote {
        enabled: bool,
        port: u16,
        lan: bool,
        password: Option<String>,
    },
    /// The folders to watch for `.torrent` files, each with the category it gives.
    SetWatchDirs(Vec<WatchFolder>),
    /// Replaces the list of feeds.
    SetFeeds(Vec<Feed>),
    /// Read every feed now instead of waiting for its turn.
    CheckFeeds,
    /// The torrent whose peers the front end wants to see.
    Watch(Option<String>),
    /// Fetch the name and files of these torrents for the add dialog, and stop fetching
    /// any others. An empty list stops it all.
    Inspect(Vec<String>),
    /// Add with the choices made in the add dialog.
    AddWith(AddOptions),
    /// Let these torrents download even when the queue is full, or not.
    SetForceStart {
        keys: Vec<String>,
        on: bool,
    },
    /// The folder a category saves to, or `None` for the download folder.
    SetCategoryDir {
        category: String,
        dir: Option<PathBuf>,
    },
    /// Makes a category that torrents can be put in later.
    AddCategory(String),
    /// Deletes a category: torrents in it are left with none, and its folder is forgotten.
    /// Files stay where they are.
    RemoveCategory(String),
    /// Whether adding from the window shows the add dialog first.
    SetAskBeforeAdd(bool),
    /// Pause downloads when less than this many MiB is free on their disk. 0 is off.
    SetKeepFree(u64),
    /// Take over the torrents of another app, kept in this folder.
    Import(Client, PathBuf),
    Shutdown,
    /// Turn slow mode on or off by hand.
    SetSlowMode(bool),
    /// Slow mode's limits and schedule, seeding time limits, queue limits and peers per
    /// torrent. Whether slow mode is on by hand is left as it is.
    SetLimitSettings(LimitSettings),
    /// Seeding time limits in minutes for these torrents alone. `None` uses the ones in
    /// the settings; 0 means no limit.
    SetSeedingLimits {
        keys: Vec<String>,
        time_limit_min: Option<u32>,
        idle_limit_min: Option<u32>,
    },
    /// Replaces the network settings. The engine restarts to apply them.
    SetNetwork(crate::network::NetworkSettings),
    /// Blocks a peer's address (`1.2.3.4:6881`) from now on. The engine restarts to apply it.
    BanPeer(String),
    /// Make a `.torrent` file from a file or folder, in the background. See [`crate::make`].
    CreateTorrent(crate::make::MakeOptions),
    /// Stop making the `.torrent` file.
    CancelCreate,
    /// Write a torrent's `.torrent` file here. Needs the torrent's details.
    SaveTorrentFile {
        key: String,
        path: PathBuf,
    },
    /// Notifications, keeping awake, theme, what to do when downloads finish.
    SetComfort(crate::comfort::ComfortSettings),
    /// Read one feed and show its items without downloading anything. `None` stops showing.
    PreviewFeed(Option<String>),
    /// Check the data of these torrents against their hashes again.
    Recheck(Vec<String>),
    /// Tell the trackers about these torrents now instead of waiting for the next time.
    Reannounce(Vec<String>),
    /// Replace the trackers of a torrent. Lines that are not web or UDP addresses are
    /// left out.
    SetTrackers {
        key: String,
        trackers: Vec<String>,
    },
    /// Show a torrent under a name of the user's choosing. An empty name goes back to
    /// the torrent's own.
    Rename {
        key: String,
        name: String,
    },
    /// Speed limits in KiB/s for these torrents alone, on top of the global ones.
    /// 0 means no limit of its own.
    SetTorrentLimits {
        keys: Vec<String>,
        down_kib: u32,
        up_kib: u32,
    },
    /// Set the priority of some files of a torrent.
    SetFilePriority {
        key: String,
        files: Vec<usize>,
        priority: crate::priority::Priority,
    },
    /// Download these torrents in order (each file from start to end) or not (pieces at
    /// random). `None` switches each one to the other way.
    SetInOrder {
        keys: Vec<String>,
        in_order: Option<bool>,
    },
    /// Move the data of these torrents to another folder and keep seeding from there.
    MoveData {
        keys: Vec<String>,
        dir: PathBuf,
    },
    /// Download one item of a feed by hand. The feed need not be saved yet.
    AddFeedItem {
        feed_url: String,
        item: feeds::Item,
        category: Option<String>,
    },
    /// A `.torrent` file's contents, sent from the remote-control page or the
    /// qBittorrent-style API.
    AddTorrentBytes {
        bytes: Vec<u8>,
        category: Option<String>,
        paused: bool,
    },
    /// Serve the remote-control page over HTTPS instead of plain HTTP.
    SetRemoteHttps(bool),
    /// Make one file of a torrent playable while it downloads. Its address shows up in
    /// [`Snapshot::streams`](crate::Snapshot::streams).
    Play {
        key: String,
        file: usize,
    },
}

type Handle = Arc<ManagedTorrent>;
type OnChange = Arc<dyn Fn() + Send + Sync>;

const SAVE_EVERY: Duration = Duration::from_secs(30);
const KEEP_NOTICES: usize = 50;
const SCAN_EVERY: Duration = Duration::from_secs(5);
/// How often free disk space is checked.
const DISK_EVERY: Duration = Duration::from_secs(10);
/// How often each feed is read, in seconds.
const FEED_EVERY: u64 = 15 * 60;
const FEED_MAX_BYTES: usize = 8 * 1024 * 1024;
const KEEP_SEEN: usize = 2000;
/// How long to wait before trying again to start the engine.
const RETRY_EVERY: Duration = Duration::from_secs(5);
/// The longest name a torrent can be given, in characters.
const MAX_LABEL: usize = 255;

/// The name the list shows: the user's own, else the torrent's, else its hash.
fn display_name(record: &Record, key: &str) -> String {
    match (&record.label, record.name.is_empty()) {
        (Some(label), _) => label.clone(),
        (None, false) => record.name.clone(),
        (None, true) => key.to_owned(),
    }
}

struct Pending {
    id: u64,
    text: String,
    label: String,
    added_at: u64,
    /// The category the torrent gets once it is added.
    category: Option<String>,
    /// The work of adding it. `None` while there is no engine to add it to.
    task: Option<tokio::task::JoinHandle<()>>,
    /// Choices from the add dialog. See [`AddOptions`].
    folder: Option<PathBuf>,
    paused: bool,
    files: Option<Vec<usize>>,
}

struct FeedDone {
    url: String,
    /// The feed's text.
    result: Result<String, String>,
    /// Read only to be shown, not to download from.
    preview: bool,
}

struct AddDone {
    id: u64,
    text: String,
    label: String,
    /// The info-hash and name, and whether the torrent was already in the list.
    result: Result<(String, String, bool), String>,
    /// Where its data goes once it finishes, when it starts in the folder for
    /// unfinished downloads.
    final_dir: Option<PathBuf>,
}

struct Meta {
    files: Arc<Vec<FileMeta>>,
    trackers: Arc<Vec<String>>,
}

struct Worker {
    /// `None` while all traffic is blocked.
    session: Option<Arc<Session>>,
    data_dir: PathBuf,
    /// The interface the running session is tied to, and the number the system gave it.
    bound: Option<String>,
    bound_index: Option<u32>,
    /// Why there is no session.
    blocked: Option<String>,
    last_try: Option<Instant>,
    interfaces: Vec<Interface>,
    store: Store,
    log: crate::logfile::LogFile,
    shared: Shared,
    on_change: OnChange,
    notices: Arc<Vec<Notice>>,
    /// What the last snapshot showed, kept so an unchanged one is shared, not copied.
    shown_settings: Arc<crate::store::Settings>,
    shown_feeds: Arc<Vec<FeedView>>,
    pending: Vec<Pending>,
    next_pending: u64,
    add_tx: UnboundedSender<AddDone>,
    /// Upload counter last seen per torrent, to add only the difference to the lifetime total.
    last_up: HashMap<String, u64>,
    meta: HashMap<String, Meta>,
    watched: Option<String>,
    dirty: bool,
    last_save: Instant,
    last_scan: Option<Instant>,
    last_disk_check: Option<Instant>,
    /// Files in the watch folder that could not be handled, so they are reported once.
    watch_failed: HashSet<PathBuf>,
    /// For reading feeds. Tied to the same interface as the session.
    http: Option<reqwest::Client>,
    feed_tx: UnboundedSender<FeedDone>,
    /// Feeds being read right now.
    feeds_busy: HashSet<String>,
    /// For the remote-control page, which sends commands the same way the window does.
    tx: UnboundedSender<Command>,
    remote_task: Option<tokio::task::JoinHandle<()>>,
    remote_error: Option<String>,
    remote_try: Option<Instant>,
    /// Name and file lists fetched for the add dialog.
    inspector: Inspector,
    /// Seeding time is counted in whole seconds up to here.
    seed_clock: Instant,
    /// Since when each running torrent has been slower than the slow-torrent speeds.
    slow_since: HashMap<String, Instant>,
    /// The speed limits last given to the engine, in KiB/s. `None` sets them again.
    applied_limits: Option<(u32, u32)>,
    /// The peers per torrent the running session was started with.
    session_peers: u32,
    /// The network settings the running session was started with, and what it reports.
    net_used: Option<(crate::network::NetworkSettings, crate::network::NetworkStatus)>,
    /// The `.torrent` file being made, or the last one made.
    making: Option<make::Making>,
    /// Counts the `.torrent` files made.
    jobs: u64,
    /// What each torrent's file says about itself, by key.
    details: Arc<HashMap<String, crate::make::Details>>,
    comfort: crate::comfort::Tracker,
    preview: Option<crate::model::FeedPreview>,
    remote_fingerprint: Option<String>,
    /// Data moves running in the background, by key.
    moves: HashMap<String, moving::MoveTask>,
    /// Finished torrents whose finish notice waits until their data is moved out of the
    /// folder for unfinished downloads.
    announce: HashSet<String>,
    /// Plays files while they download. Started the first time one is played.
    streams: Option<crate::stream::Streams>,
    /// Keeps the port forwarded over NAT-PMP while the engine runs.
    natpmp: Option<crate::natpmp::Mapper>,
    /// Tells the watchdog what the engine is doing.
    pulse: Arc<Pulse>,
}

mod make;
mod moving;

/// How long a torrent must stay below the slow-torrent speeds to count as slow.
const SLOW_AFTER: Duration = Duration::from_secs(60);

pub(crate) fn run(
    data_dir: PathBuf,
    rx: UnboundedReceiver<Command>,
    tx: UnboundedSender<Command>,
    shared: Shared,
    on_change: OnChange,
    pulse: Arc<Pulse>,
) {
    let fail = |text: String| {
        *shared.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(Snapshot {
            fatal: Some(text),
            ..Default::default()
        });
        on_change();
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => return fail(format!("Could not start: {e}")),
    };
    let main = main_loop(data_dir, rx, tx, shared.clone(), on_change.clone(), pulse.clone());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.block_on(main)));
    // However the loop ended, there is no engine left to watch: a startup error would
    // otherwise leave its step open and be reported as a stall.
    pulse.quit();
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => fail(format!("{e:#}")),
        Err(payload) => {
            // The loop catches panics in commands and ticks, so this is one while starting.
            let text = crate::watchdog::panic_text(&*payload);
            if shared.lock().unwrap_or_else(|e| e.into_inner()).ready {
                crate::watchdog::show(
                    &shared,
                    &on_change,
                    format!(
                        "The engine stopped because of a program error ({text}). Quit RustTorrent \
                         and open it again. The log has the details."
                    ),
                );
            } else {
                fail(format!("A program error stopped it: {text}"));
            }
        }
    }
    runtime.shutdown_timeout(Duration::from_secs(2));
}

fn limit(kib: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(kib.saturating_mul(1024))
}

async fn main_loop(
    data_dir: PathBuf,
    mut rx: UnboundedReceiver<Command>,
    tx: UnboundedSender<Command>,
    shared: Shared,
    on_change: OnChange,
    pulse: Arc<Pulse>,
) -> anyhow::Result<()> {
    // Until the first tick ends, everything here counts as one step for the watchdog.
    pulse.begin("starting");
    std::fs::create_dir_all(&data_dir).map_err(|e| anyhow::anyhow!("Could not create {}: {e}", data_dir.display()))?;
    let (store, note) = Store::load(&data_dir.join("state.json"))?;

    let (add_tx, mut add_rx) = tokio::sync::mpsc::unbounded_channel();
    let (feed_tx, mut feed_rx) = tokio::sync::mpsc::unbounded_channel();
    let comfort = crate::comfort::Tracker::new(&store.data.all_time);
    let mut w = Worker {
        session: None,
        bound: None,
        bound_index: None,
        blocked: None,
        last_try: None,
        interfaces: Vec::new(),
        store,
        log: crate::logfile::LogFile::new(data_dir.join("rusttorrent.log")),
        data_dir,
        shared,
        on_change,
        notices: Arc::default(),
        shown_settings: Arc::default(),
        shown_feeds: Arc::default(),
        pending: Vec::new(),
        next_pending: 0,
        add_tx,
        last_up: HashMap::new(),
        meta: HashMap::new(),
        watched: None,
        dirty: false,
        last_save: Instant::now(),
        last_scan: None,
        last_disk_check: None,
        watch_failed: HashSet::new(),
        http: None,
        feed_tx,
        feeds_busy: HashSet::new(),
        tx,
        remote_task: None,
        remote_error: None,
        remote_try: None,
        inspector: Inspector::default(),
        seed_clock: Instant::now(),
        slow_since: HashMap::new(),
        applied_limits: None,
        session_peers: 0,
        net_used: None,
        natpmp: None,
        making: None,
        jobs: 0,
        details: Arc::default(),
        comfort,
        preview: None,
        remote_fingerprint: None,
        moves: HashMap::new(),
        announce: HashSet::new(),
        streams: None,
        pulse: pulse.clone(),
    };
    if let Some(note) = note {
        w.notice(note, true);
    }
    // Links whose details had not arrived when the app last quit.
    for text in std::mem::take(&mut w.store.data.pending) {
        w.add(text, None);
    }
    w.guarded_tick().await;

    let mut timer = tokio::time::interval(Duration::from_secs(1));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            command = rx.recv() => match command {
                None | Some(Command::Shutdown) => break,
                Some(command) => {
                    w.guarded_handle(command).await;
                    // Take everything already waiting before doing the work of a tick.
                    let mut stop = false;
                    while let Ok(command) = rx.try_recv() {
                        if matches!(command, Command::Shutdown) {
                            stop = true;
                            break;
                        }
                        w.guarded_handle(command).await;
                    }
                    if stop {
                        break;
                    }
                    w.guarded_tick().await;
                }
            },
            Some(done) = add_rx.recv() => {
                w.guarded("taking in an added torrent", |w| w.added(done));
                w.guarded_tick().await;
            }
            Some(done) = feed_rx.recv() => {
                w.guarded("reading a feed", |w| w.feed_done(done));
                w.guarded_tick().await;
            }
            _ = timer.tick() => w.guarded_tick().await,
        }
    }
    pulse.begin("shutting down");

    if let Some(task) = w.remote_task.take() {
        task.abort();
    }
    w.stop_session().await;
    w.save();
    Ok(())
}

impl Worker {
    /// Handles one command. A panic in it is reported, and the engine carries on.
    async fn guarded_handle(&mut self, command: Command) {
        let step = format!("handling the {} command", crate::watchdog::command_name(&command));
        self.pulse.begin(&step);
        let result = crate::watchdog::catch(self.handle(command)).await;
        self.pulse.end();
        if let Err(e) = result {
            self.broke(&step, e);
        }
    }

    /// Does the work of a tick. A panic in it is reported, and the engine carries on.
    async fn guarded_tick(&mut self) {
        self.pulse.begin("updating");
        let result = crate::watchdog::catch(self.tick()).await;
        self.pulse.end();
        if let Err(e) = result {
            self.broke("updating", e);
        }
    }

    /// Runs work that does not wait on anything. A panic in it is reported, and the engine
    /// carries on.
    fn guarded(&mut self, step: &str, work: impl FnOnce(&mut Self)) {
        self.pulse.begin(step);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(self)));
        self.pulse.end();
        if let Err(payload) = result {
            self.broke(step, crate::watchdog::panic_text(&*payload));
        }
    }

    fn broke(&mut self, step: &str, error: String) {
        let text = format!("Program error while {step}: {error}. RustTorrent carried on.");
        // A fault that repeats every second is shown once.
        if self.notices.last().is_none_or(|n| n.text != text) {
            self.notice(text, true);
        }
        // A tick that panics never gets to publish its snapshot, so the notice is shown here.
        let mut current = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !Arc::ptr_eq(&current.notices, &self.notices) {
            *current = Arc::new(Snapshot {
                notices: self.notices.clone(),
                ..(**current).clone()
            });
            drop(current);
            (self.on_change)();
        }
    }

    fn notice(&mut self, text: impl Into<String>, error: bool) {
        let notice = Notice {
            at: now_secs(),
            text: text.into(),
            error,
        };
        self.log.line(&format!(
            "{} {} {}",
            notice.at,
            if error { "ERROR" } else { "info" },
            notice.text
        ));
        let notices = Arc::make_mut(&mut self.notices);
        notices.push(notice);
        if notices.len() > KEEP_NOTICES {
            let extra = notices.len() - KEEP_NOTICES;
            notices.drain(..extra);
        }
    }

    /// Gives one file of a torrent an address a player can open while it downloads.
    async fn play(&mut self, key: &str, file: usize) {
        let Some(handle) = self.find(key) else {
            return self.notice("That torrent cannot be played: it is not running.", true);
        };
        let name = handle.name().unwrap_or_else(|| key.to_owned());
        let Some(meta) = self.meta.get(key).and_then(|m| m.files.get(file).cloned()) else {
            return self.notice(format!("The file list of {name} has not arrived yet."), true);
        };
        let finished = handle
            .stats()
            .file_progress
            .get(file)
            .is_some_and(|&done| done >= meta.len);
        if handle.is_paused() && !finished {
            // A paused torrent has no peers, so the player would wait for ever.
            return self.notice(
                format!("Resume {name} to play {} before it has finished.", meta.name),
                true,
            );
        }
        if self.streams.is_none() {
            match crate::stream::Streams::start().await {
                Ok(streams) => self.streams = Some(streams),
                Err(e) => return self.notice(format!("Could not start playing: {e}"), true),
            }
        }
        let open: crate::stream::Open = Arc::new(move || {
            let handle = handle.clone();
            Box::pin(async move {
                let stream = handle.stream(file).await?;
                let len = stream.len();
                Ok((Box::new(stream) as Box<dyn crate::stream::Reader>, len))
            })
        });
        let streams = self.streams.as_ref().expect("started above");
        streams.add(key, file, &meta.name, open);
    }

    fn save(&mut self) {
        self.store.data.all_time.running_secs = self.comfort.running_secs();
        match self.store.save() {
            Ok(()) => {
                self.dirty = false;
                self.last_save = Instant::now();
            }
            Err(e) => self.notice(format!("Could not save settings: {e:#}"), true),
        }
        if let Some(note) = crate::secrets::take_note() {
            self.notice(note, true);
        }
    }

    fn handles(&self) -> Vec<Handle> {
        match &self.session {
            Some(session) => session.with_torrents(|it| it.map(|(_, h)| h.clone()).collect()),
            None => Vec::new(),
        }
    }

    fn find(&self, key: &str) -> Option<Handle> {
        // A key is always the 40-character hash; anything shorter would be read as an id.
        if key.len() != 40 {
            return None;
        }
        let hash = TorrentIdOrHash::parse(key).ok()?;
        self.session.as_ref()?.get(hash)
    }

    fn add(&mut self, text: String, category: Option<String>) {
        self.add_with(AddOptions {
            text,
            category,
            ..Default::default()
        });
    }

    fn add_with(&mut self, options: AddOptions) {
        let AddOptions {
            text,
            folder,
            category,
            paused,
            files,
        } = options;
        let source = match intake::parse(&text) {
            Ok(s) => s,
            Err(e) => return self.notice(e, true),
        };
        let text = text.trim().to_owned();
        let prepared = self.inspector.take(&text);
        if self.pending.iter().any(|p| p.text == text) {
            return;
        }
        if let Some(dir) = &folder {
            self.store.data.settings.remember_dir(dir);
        }
        let label = intake::label(&source);
        let id = self.next_pending;
        self.next_pending += 1;
        let mut pending = Pending {
            id,
            text: text.clone(),
            label,
            added_at: now_secs(),
            category,
            task: None,
            folder,
            paused,
            files,
        };
        pending.task = self.start_add(&pending, prepared);
        self.pending.push(pending);
        self.store.data.pending.push(text);
        self.save();
    }

    /// Starts the work of adding a link or file to the engine, if there is an engine.
    fn start_add(&self, p: &Pending, prepared: Option<Prepared>) -> Option<tokio::task::JoinHandle<()>> {
        let session = self.session.clone()?;
        let source = intake::parse(&p.text).ok()?;
        let tx = self.add_tx.clone();
        let settings = &self.store.data.settings;
        let folder = manage::folder_for(settings, p.folder.as_ref(), p.category.as_deref());
        let incomplete = settings.incomplete_dir.clone();
        let (paused, files) = (p.paused, p.files.clone());
        let (id, text, label) = (p.id, p.text.clone(), p.label.clone());
        Some(tokio::spawn(async move {
            let result = async {
                // The torrent's details are got first, so its files can go in a folder
                // of its own name and be looked for below. The engine fetches a magnet
                // link's details before adding it anyway.
                let prepared = match (prepared, &source) {
                    (Some(prepared), _) => prepared,
                    (None, Source::File(path)) => Prepared {
                        bytes: read_file(path.clone()).await?,
                        trackers: Vec::new(),
                        peers: Vec::new(),
                    },
                    (None, Source::Link(_)) => manage::inspect(&session, &text).await?.2,
                };
                let bytes = prepared.bytes.clone();
                let (start, final_dir) = tokio::task::spawn_blocking(move || {
                    let names = manage::torrent_files(&bytes);
                    let own = |d: &Path| manage::data_folder(&bytes, d);
                    manage::start_folder(incomplete.as_deref(), &folder, names.as_deref(), own)
                })
                .await
                .map_err(|e| e.to_string())?;
                let options = manage::engine_options(&start, paused, files);
                let added = add_to_engine(&session, source, options, Some(prepared)).await?;
                Ok::<_, String>((added, final_dir))
            }
            .await;
            let (result, final_dir) = match result {
                Ok((added, final_dir)) => (Ok(added), final_dir),
                Err(e) => (Err(e), None),
            };
            let _ = tx.send(AddDone {
                id,
                text,
                label,
                result,
                final_dir,
            });
        }))
    }

    /// Stops the engine, so that nothing is sent or received until a new one starts.
    async fn stop_session(&mut self) {
        self.collect_uploads();
        for p in &mut self.pending {
            if let Some(task) = p.task.take() {
                task.abort();
            }
        }
        self.inspector.stop();
        if let Some(mapper) = self.natpmp.take() {
            mapper.stop().await;
        }
        if let Some(session) = self.session.take() {
            session.stop().await;
        }
        self.http = None;
        self.bound = None;
        self.bound_index = None;
        self.last_up.clear();
        self.slow_since.clear();
        self.applied_limits = None;
        self.net_used = None;
        self.comfort.forget_counters();
    }

    async fn start_session(&mut self, bind: Option<String>) -> anyhow::Result<()> {
        let settings = &self.store.data.settings;
        let network = settings.network.clone();
        let prepared = crate::network::prepare(&network, bind.as_deref(), &self.data_dir).await?;
        let options = SessionOptions {
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json {
                folder: Some(self.data_dir.join("session")),
            }),
            listen: Some(prepared.listen),
            ratelimits: LimitsConfig {
                download_bps: limit(settings.down_limit_kib),
                upload_bps: limit(settings.up_limit_kib),
            },
            client_name_and_version: Some(format!("RustTorrent {}", crate::VERSION)),
            bind_device_name: bind.clone(),
            peer_limit: match settings.limits.peers_per_torrent {
                0 => None,
                n => Some(n as usize),
            },
            dht: prepared.dht,
            disable_local_service_discovery: prepared.disable_local_service_discovery,
            connect: prepared.connect,
            blocklist_url: prepared.blocklist_url,
            ..Default::default()
        };
        let peers = settings.limits.peers_per_torrent;
        // Read before the session starts: if the interface is replaced while it starts,
        // the next look sees a different number and starts again.
        let index = bind.as_deref().and_then(net::index);
        crate::use_ring();
        let session = Session::new_with_opts(settings.download_dir.clone(), options).await?;
        self.http = http_client(bind.as_deref(), network.proxy.url().as_deref());
        let status = crate::network::NetworkStatus {
            port: session.listen_addr().map(|a| a.port()),
            ..prepared.status
        };
        self.start_natpmp(&network, status.port, bind.as_deref());
        self.net_used = Some((network, status));
        self.session = Some(session);
        self.bound = bind;
        self.bound_index = index;
        self.session_peers = peers;
        for i in 0..self.pending.len() {
            if self.pending[i].task.is_none() {
                let task = self.start_add(&self.pending[i], None);
                self.pending[i].task = task;
            }
        }
        Ok(())
    }

    /// Gives the running engine the new block list and banned peers. Peers now blocked
    /// are disconnected. When the list cannot be read the engine keeps the old one.
    /// Starts mapping the port with NAT-PMP when the settings ask for it.
    fn start_natpmp(&mut self, network: &crate::network::NetworkSettings, port: Option<u16>, bind: Option<&str>) {
        // Not through the proxy: peers reach the proxy, not this computer.
        if !network.natpmp || network.proxy.enabled {
            return;
        }
        let Some(port) = port else { return };
        let bind_v4 = bind.and_then(|name| {
            self.interfaces
                .iter()
                .find(|i| i.name == name)
                .and_then(|i| i.addrs.iter().find_map(|a| a.parse::<std::net::Ipv4Addr>().ok()))
                .map(|ip| (name.to_owned(), ip))
        });
        // With a chosen interface that has no IPv4 address, NAT-PMP cannot be used.
        if bind.is_none() || bind_v4.is_some() {
            self.natpmp = Some(crate::natpmp::Mapper::start(port, network.utp, bind_v4));
        }
    }

    /// Turns NAT-PMP on or off in the running engine, without a restart.
    async fn apply_natpmp(&mut self) {
        let network = self.store.data.settings.network.clone();
        if let Some(mapper) = self.natpmp.take() {
            mapper.stop().await;
        }
        let port = self.net_used.as_ref().and_then(|(_, s)| s.port);
        let bind = self.bound.clone();
        self.start_natpmp(&network, port, bind.as_deref());
        if let Some((used, _)) = &mut self.net_used {
            used.natpmp = network.natpmp;
        }
    }

    async fn reload_blocklist(&mut self) {
        let Some(session) = self.session.clone() else { return };
        let network = self.store.data.settings.network.clone();
        match crate::network::reload_blocklist(&network, &self.data_dir).await {
            Ok((ranges, count, bad)) => {
                session.set_ip_filter(ranges, None);
                if let Some((used, status)) = &mut self.net_used {
                    *used = network;
                    status.blocked_ranges = count;
                    status.blocklist_bad_lines = bad;
                }
            }
            Err(e) => {
                let text = format!("The block list was not changed: {e:#}");
                self.notice(text, true);
                // Not again every second: take the settings as seen so the same error is
                // not repeated until they change again.
                if let Some((used, _)) = &mut self.net_used {
                    *used = network;
                }
            }
        }
    }

    /// Gives a torrent a new list of trackers. The engine restarts it when it is running so
    /// it announces to the new list at once.
    async fn set_trackers(&mut self, key: &str, lines: &[String]) {
        let (Some(session), Some(handle)) = (self.session.clone(), self.find(key)) else {
            return;
        };
        let name = handle.name().unwrap_or_else(|| key.to_owned());
        let (urls, bad) = parse_trackers(lines);
        if handle.with_metadata(|m| m.info.info().private).unwrap_or(false) && urls.is_empty() {
            self.notice(format!("{name} is private: it needs at least one tracker."), true);
            return;
        }
        match session.set_trackers(&handle, urls).await {
            Ok(()) => {
                // The details show the list from the engine; read it again.
                self.meta.remove(key);
                let text = match bad.len() {
                    0 => format!("The trackers of {name} were changed."),
                    _ => format!(
                        "The trackers of {name} were changed. Left out, not tracker addresses: {}",
                        bad.join(", ")
                    ),
                };
                self.notice(text, !bad.is_empty());
            }
            Err(e) => self.notice(format!("Could not change the trackers of {name}: {e:#}"), true),
        }
    }

    /// Makes the engine match the chosen interface: stopped while that interface is not
    /// connected or after the choice changed, running otherwise.
    async fn ensure_session(&mut self) {
        self.interfaces = net::interfaces();
        let wanted = self.store.data.settings.bind_interface.clone();
        let up = wanted
            .as_ref()
            .is_none_or(|name| self.interfaces.iter().any(|i| i.name == *name));
        if self.session.is_some() {
            let replaced = wanted.is_some() && wanted.as_deref().and_then(net::index) != self.bound_index;
            // The engine takes the number of peers per torrent only when it starts.
            let peers = self.session_peers == self.store.data.settings.limits.peers_per_torrent;
            let wanted_net = &self.store.data.settings.network;
            let live = (self.net_used.as_ref())
                .filter(|(used, _)| crate::network::only_live_differs(used, wanted_net))
                .map(|(used, _)| {
                    (
                        used.natpmp != wanted_net.natpmp,
                        crate::network::blocking_differs(used, wanted_net),
                    )
                });
            if let Some((natpmp, blocking)) = live {
                if natpmp {
                    self.apply_natpmp().await;
                }
                if blocking {
                    self.reload_blocklist().await;
                }
            }
            let changed = self.net_used.as_ref().map(|(n, _)| n) != Some(&self.store.data.settings.network);
            if self.bound == wanted && up && !replaced && peers && !changed {
                return;
            }
            self.stop_session().await;
            self.blocked = None;
            self.last_try = None;
        }
        if !up {
            let name = wanted.unwrap_or_default();
            let text = format!("All traffic is blocked: the network interface {name} is not connected.");
            if self.blocked.as_deref() != Some(text.as_str()) {
                self.notice(text.clone(), true);
            }
            self.blocked = Some(text);
            self.last_try = None;
            return;
        }
        if self.last_try.is_some_and(|t| t.elapsed() < RETRY_EVERY) {
            return;
        }
        self.last_try = Some(Instant::now());
        match self.start_session(wanted.clone()).await {
            Ok(()) => {
                self.last_try = None;
                give_back_memory_soon();
                match (&wanted, self.blocked.take()) {
                    (Some(name), _) => self.notice(format!("All traffic goes through {name}."), false),
                    (None, Some(_)) => self.notice("The torrent engine is running again.", false),
                    (None, None) => {}
                }
            }
            Err(e) => {
                let text = format!("All traffic is blocked: the torrent engine could not start: {e:#}");
                let text = crate::network::redact(&text, &self.store.data.settings.network);
                if self.blocked.as_deref() != Some(text.as_str()) {
                    self.notice(text.clone(), true);
                }
                self.blocked = Some(text);
            }
        }
    }

    /// The list as it was last seen, for when there is no engine to ask.
    fn blocked_views(&self) -> Vec<TorrentView> {
        (self.store.data.torrents.iter())
            .map(|(key, record)| {
                let state = match record.intent {
                    _ if record.moving.is_some() => State::Moving,
                    Intent::Run => State::Blocked,
                    Intent::Pause if record.finished => State::Completed,
                    Intent::Pause => State::Paused,
                };
                self.record_view(key, record, state)
            })
            .collect()
    }

    /// A torrent as its record last saw it, for when the engine does not have it.
    fn record_view(&self, key: &str, record: &Record, state: State) -> TorrentView {
        let settings = &self.store.data.settings;
        let save_path = match &record.moving {
            Some(note) => note.to.clone(),
            None => manage::folder_for(settings, None, record.category.as_deref()),
        };
        TorrentView {
            key: key.to_owned(),
            name: display_name(record, key),
            own_name: record.name.clone(),
            state,
            error: None,
            total: record.total,
            done: record.done,
            uploaded: record.uploaded,
            down_bps: 0,
            up_bps: 0,
            peers_live: 0,
            peers_seen: 0,
            category: record.category.clone(),
            tags: record.tags.clone(),
            save_path: save_path.to_string_lossy().into_owned(),
            added_at: record.added_at,
            held: None,
            queue_pos: None,
            ratio_limit_pct: record.ratio_limit_pct,
            files: self.meta.get(key).map(|m| m.files.clone()).unwrap_or_default(),
            file_done: Vec::new(),
            selected: None,
            trackers: self.meta.get(key).map(|m| m.trackers.clone()).unwrap_or_default(),
            peers: Vec::new(),
            force_start: record.force_start,
            limits: TorrentLimits {
                seeding: record.seeding,
                ..Default::default()
            },
            down_limit_kib: record.down_limit_kib,
            up_limit_kib: record.up_limit_kib,
            priorities: record.priorities.clone(),
            in_order: !record.random_order,
        }
    }

    fn added(&mut self, done: AddDone) {
        let (category, paused) = match self.pending.iter().position(|p| p.id == done.id) {
            Some(i) => {
                let p = self.pending.remove(i);
                (p.category, p.paused)
            }
            None => (None, false),
        };
        self.store.data.pending.retain(|t| *t != done.text);
        self.forget_upload(&done.text);
        match done.result {
            Ok((key, name, false)) => {
                if let Some(c) = &category {
                    self.store.data.settings.categories.insert(c.clone());
                }
                let queue_pos = self.next_queue_pos();
                self.store.data.torrents.insert(
                    key,
                    Record {
                        intent: if paused { Intent::Pause } else { Intent::Run },
                        added_at: now_secs(),
                        queue_pos,
                        category,
                        final_dir: done.final_dir,
                        ..Default::default()
                    },
                );
                self.notice(format!("Added {name}"), false);
            }
            Ok((_, name, true)) => self.notice(format!("{name} is already in the list."), false),
            Err(e) => self.notice(format!("Could not add {}: {e}", done.label), true),
        }
        self.save();
    }

    /// The place after the last one in the queue.
    fn next_queue_pos(&self) -> u64 {
        self.store
            .data
            .torrents
            .values()
            .map(|r| r.queue_pos)
            .max()
            .unwrap_or(0)
            + 1
    }

    fn item(&self, key: &str, stats: &librqbit::TorrentStats) -> rules::Item {
        let record = self.store.data.torrents.get(key).cloned().unwrap_or_default();
        rules::Item {
            key: key.to_owned(),
            intent: record.intent,
            finished: stats.finished,
            settled: matches!(stats.state, TorrentStatsState::Live | TorrentStatsState::Paused),
            done: stats.progress_bytes,
            uploaded: record.uploaded,
            queue_pos: record.queue_pos,
            added_at: record.added_at,
            ratio_limit_pct: record.ratio_limit_pct,
            force_start: record.force_start,
            seeding: record.seeding,
            slow: self.slow_since.get(key).is_some_and(|t| t.elapsed() >= SLOW_AFTER),
        }
    }

    fn set_intent(&mut self, keys: &[String], intent: Intent) {
        for key in keys {
            if let Some(record) = self.store.data.torrents.get_mut(key) {
                record.intent = intent;
                // Resuming starts the time without uploads again.
                if intent == Intent::Run {
                    record.seeding.idle_secs = 0;
                }
            }
        }
        self.save();
    }

    /// Stops the remote-control server and, if it is switched on, starts it again with
    /// the settings as they are now. Everybody signed in has to sign in again.
    async fn start_remote(&mut self) {
        if let Some(task) = self.remote_task.take() {
            task.abort();
            // Let go of the port before asking for it again.
            let _ = task.await;
        }
        let before = self.remote_error.take();
        self.remote_try = Some(Instant::now());
        let remote = self.store.data.settings.remote.clone();
        self.remote_fingerprint = None;
        if !remote.enabled {
            return;
        }
        let tls = match remote.https.then(|| crate::remote::tls::acceptor(&self.data_dir)) {
            None => None,
            Some(Ok((acceptor, fingerprint))) => {
                self.remote_fingerprint = Some(fingerprint);
                Some(acceptor)
            }
            Some(Err(e)) => {
                self.remote_error = Some(format!("Remote control could not set up HTTPS: {e}"));
                return;
            }
        };
        let (Some(salt), Some(hash)) = (crate::remote::unhex(&remote.salt), crate::remote::unhex(&remote.hash)) else {
            self.remote_error = Some("The saved password cannot be read. Set a new one.".into());
            return;
        };
        match crate::remote::listen(remote.lan, remote.port).await {
            Ok(listener) => {
                let who = if remote.lan {
                    "this network"
                } else {
                    "this computer only"
                };
                self.notice(format!("Remote control is on at port {} ({who}).", remote.port), false);
                self.remote_task = Some(tokio::spawn(crate::remote::serve(
                    listener,
                    salt,
                    hash,
                    self.shared.clone(),
                    self.tx.clone(),
                    tls,
                )));
            }
            Err(e) => {
                let text = format!("Remote control could not use port {}: {e}", remote.port);
                // Tried again every few seconds; said once.
                if before.as_deref() != Some(&text) {
                    self.notice(text.clone(), true);
                }
                self.remote_error = Some(text);
            }
        }
    }

    async fn handle(&mut self, command: Command) {
        match command {
            Command::Add(text) => self.add(text, None),
            Command::Pause(keys) => self.set_intent(&keys, Intent::Pause),
            Command::Resume(keys) => self.set_intent(&keys, Intent::Run),
            Command::Remove { keys, delete_files } => {
                for key in keys {
                    if let Some(id) = key.strip_prefix("pending:").and_then(|n| n.parse::<u64>().ok()) {
                        if let Some(i) = self.pending.iter().position(|p| p.id == id) {
                            let p = self.pending.remove(i);
                            if let Some(task) = p.task {
                                task.abort();
                            }
                            self.store.data.pending.retain(|t| *t != p.text);
                            self.forget_upload(&p.text);
                        }
                        continue;
                    }
                    let Some(session) = self.session.clone() else {
                        self.notice("Torrents cannot be removed while all traffic is blocked.", true);
                        break;
                    };
                    if self.store.data.torrents.get(&key).is_some_and(|r| r.moving.is_some()) {
                        let name = self.store.data.torrents[&key].name.clone();
                        self.notice(format!("{name} cannot be removed while its data is being moved."), true);
                        continue;
                    }
                    let Some(handle) = self.find(&key) else { continue };
                    let name = handle.name().unwrap_or_else(|| key.clone());
                    match session.delete(TorrentIdOrHash::Id(handle.id()), delete_files).await {
                        Ok(()) => {
                            self.store.data.torrents.remove(&key);
                            self.last_up.remove(&key);
                            self.slow_since.remove(&key);
                            self.meta.remove(&key);
                            if let Some(streams) = &self.streams {
                                streams.forget(&key);
                            }
                            let what = if delete_files {
                                "Removed and deleted files of"
                            } else {
                                "Removed"
                            };
                            self.notice(format!("{what} {name}"), false);
                        }
                        Err(e) => self.notice(format!("Could not remove {name}: {e:#}"), true),
                    }
                }
                self.save();
                give_back_memory_soon();
            }
            Command::SetFiles { key, files } => {
                let Some(session) = self.session.clone() else {
                    return self.notice("Files cannot be chosen while all traffic is blocked.", true);
                };
                let Some(handle) = self.find(&key) else { return };
                let set: HashSet<usize> = files.into_iter().collect();
                if let Err(e) = session.update_only_files(&handle, &set).await {
                    let name = handle.name().unwrap_or(key);
                    self.notice(format!("Could not change the chosen files of {name}: {e:#}"), true);
                }
            }
            Command::SetLimits { down_kib, up_kib } => {
                self.store.data.settings.down_limit_kib = down_kib;
                self.store.data.settings.up_limit_kib = up_kib;
                if let Some(session) = &self.session {
                    session.ratelimits.set_download_bps(limit(down_kib));
                    session.ratelimits.set_upload_bps(limit(up_kib));
                }
                // Slow mode may be on; the next look sets the limits that apply.
                self.applied_limits = None;
                self.save();
            }
            Command::SetDownloadDir(dir) => {
                self.store.data.settings.remember_dir(&dir);
                self.store.data.settings.download_dir = dir;
                self.save();
            }
            Command::SetIncompleteDir(dir) => {
                if let Some(dir) = &dir {
                    self.store.data.settings.remember_dir(dir);
                }
                self.store.data.settings.incomplete_dir = dir;
                self.save();
            }
            Command::SetRules {
                max_downloads,
                ratio_limit_pct,
                schedule,
            } => {
                let settings = &mut self.store.data.settings;
                settings.max_downloads = max_downloads;
                settings.ratio_limit_pct = ratio_limit_pct;
                settings.schedule = schedule;
                self.save();
            }
            Command::SetRatioLimit { keys, limit } => {
                for key in keys {
                    if let Some(record) = self.store.data.torrents.get_mut(&key) {
                        record.ratio_limit_pct = limit;
                    }
                }
                self.save();
            }
            Command::MoveInQueue { keys, how } => {
                let items: Vec<rules::Item> = self
                    .handles()
                    .iter()
                    .map(|h| self.item(&h.info_hash().as_string(), &h.stats()))
                    .collect();
                for (i, key) in rules::reorder(&items, &keys, how).into_iter().enumerate() {
                    if let Some(record) = self.store.data.torrents.get_mut(&key) {
                        record.queue_pos = i as u64 + 1;
                    }
                }
                self.save();
            }
            Command::SetCategory { keys, category } => {
                let category = category.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
                if let Some(name) = &category {
                    self.store.data.settings.categories.insert(name.clone());
                }
                for key in &keys {
                    if let Some(record) = self.store.data.torrents.get_mut(key) {
                        record.category = category.clone();
                    }
                }
                self.save();
                // A category with its own folder keeps its torrents there, so their data
                // moves when they join it. Torrents already in that folder stay put.
                let dir = category.and_then(|c| self.store.data.settings.category_dirs.get(&c).cloned());
                if let Some(dir) = dir {
                    // A torrent still in the folder for unfinished downloads goes to the
                    // category's folder when it finishes, not now.
                    let mut now = Vec::new();
                    for key in keys {
                        match self.store.data.torrents.get_mut(&key) {
                            Some(r) if r.final_dir.is_some() && !r.finished => r.final_dir = Some(dir.clone()),
                            _ => now.push(key),
                        }
                    }
                    self.save();
                    self.move_data(now, dir).await;
                }
            }
            Command::SetTag { keys, tag, on } => {
                let tag = tag.trim().to_owned();
                if tag.is_empty() {
                    return;
                }
                for key in keys {
                    if let Some(record) = self.store.data.torrents.get_mut(&key) {
                        record.tags.retain(|t| *t != tag);
                        if on {
                            record.tags.push(tag.clone());
                            record.tags.sort();
                        }
                    }
                }
                self.save();
            }
            Command::SetInterface(name) => {
                self.store.data.settings.bind_interface = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
                self.save();
            }
            Command::SetRemote {
                enabled,
                port,
                lan,
                password,
            } => {
                if let Some(password) = password {
                    if password.chars().count() < crate::remote::MIN_PASSWORD {
                        self.notice(
                            format!(
                                "The remote-control password needs at least {} characters. It was not changed.",
                                crate::remote::MIN_PASSWORD
                            ),
                            true,
                        );
                    } else if let Ok((salt, hash)) =
                        tokio::task::spawn_blocking(move || crate::remote::hash_password(&password)).await
                    {
                        let remote = &mut self.store.data.settings.remote;
                        (remote.salt, remote.hash) = (salt, hash);
                    }
                }
                let has_password = self.store.data.settings.remote.has_password();
                if enabled && !has_password {
                    self.notice("Remote control stays off until it has a password.", true);
                }
                let remote = &mut self.store.data.settings.remote;
                remote.enabled = enabled && has_password;
                remote.port = if port == 0 { 8787 } else { port };
                remote.lan = lan;
                self.save();
                self.start_remote().await;
            }
            Command::SetWatchDirs(folders) => {
                self.store.data.settings.watch_dirs = folders;
                self.watch_failed.clear();
                self.last_scan = None;
                self.save();
            }
            Command::SetFeeds(feeds) => {
                let mut kept: Vec<Feed> = Vec::new();
                for mut feed in feeds {
                    feed.url = feed.url.trim().to_owned();
                    feed.name = feed.name.trim().to_owned();
                    feed.category = feed.category.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
                    if !feed.url.is_empty() && !kept.iter().any(|f| f.url == feed.url) {
                        kept.push(feed);
                    }
                }
                let data = &mut self.store.data;
                data.feed_state.retain(|url, _| kept.iter().any(|f| f.url == *url));
                // A changed filter should be tried at once, not in a quarter of an hour.
                for feed in &kept {
                    if !data.feeds.contains(feed) {
                        if let Some(state) = data.feed_state.get_mut(&feed.url) {
                            state.checked_at = 0;
                            // Turned on just now: what the feed lists now counts as old.
                            if feed.newer_only && !data.feeds.iter().any(|f| f.url == feed.url && f.newer_only) {
                                state.primed = false;
                            }
                        }
                    }
                }
                data.feeds = kept;
                self.save();
            }
            Command::CheckFeeds => {
                for state in self.store.data.feed_state.values_mut() {
                    state.checked_at = 0;
                }
            }
            Command::Watch(key) => self.watched = key,
            Command::Inspect(texts) => self.inspector.want(texts, self.session.as_ref()),
            Command::AddWith(options) => self.add_with(options),
            Command::Recheck(keys) => {
                let Some(session) = self.session.clone() else {
                    return self.notice("Torrents cannot be checked while all traffic is blocked.", true);
                };
                for key in keys {
                    let Some(handle) = self.find(&key) else { continue };
                    let name = handle.name().unwrap_or_else(|| key.clone());
                    match session.recheck(&handle).await {
                        Ok(()) => self.notice(format!("Checking {name}"), false),
                        Err(e) => self.notice(format!("Could not check {name}: {e:#}"), true),
                    }
                }
            }
            Command::Play { key, file } => self.play(&key, file).await,
            Command::Reannounce(keys) => {
                for key in keys {
                    let Some(handle) = self.find(&key) else { continue };
                    if let Err(e) = handle.reannounce() {
                        let name = handle.name().unwrap_or_else(|| key.clone());
                        let why = if handle.is_paused() {
                            "it is paused".to_owned()
                        } else {
                            format!("{e:#}")
                        };
                        self.notice(format!("Could not reannounce {name}: {why}"), true);
                    }
                }
            }
            Command::SetTrackers { key, trackers } => self.set_trackers(&key, &trackers).await,
            Command::Rename { key, name } => {
                let name: String = name
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_LABEL)
                    .collect();
                if let Some(record) = self.store.data.torrents.get_mut(&key) {
                    record.label = (!name.is_empty()).then_some(name);
                    self.save();
                }
            }
            Command::SetTorrentLimits { keys, down_kib, up_kib } => {
                for key in &keys {
                    if let Some(record) = self.store.data.torrents.get_mut(key) {
                        (record.down_limit_kib, record.up_limit_kib) = (down_kib, up_kib);
                    }
                    if let Some(handle) = self.find(key) {
                        self.sync_extras(key, &handle);
                    }
                }
                self.save();
            }
            Command::SetFilePriority { key, files, priority } => {
                if let Some(record) = self.store.data.torrents.get_mut(&key) {
                    record.priorities.set(&files, priority);
                }
                if let Some(handle) = self.find(&key) {
                    self.sync_extras(&key, &handle);
                }
                self.save();
            }
            Command::SetInOrder { keys, in_order } => {
                for key in &keys {
                    if let Some(record) = self.store.data.torrents.get_mut(key) {
                        record.random_order = match in_order {
                            Some(on) => !on,
                            None => !record.random_order,
                        };
                    }
                    if let Some(handle) = self.find(key) {
                        self.sync_extras(key, &handle);
                    }
                }
                self.save();
            }
            Command::MoveData { keys, dir } => {
                self.store.data.settings.remember_dir(&dir);
                self.save();
                self.move_data(keys, dir).await
            }
            Command::SetForceStart { keys, on } => {
                for key in &keys {
                    if let Some(record) = self.store.data.torrents.get_mut(key) {
                        record.force_start = on;
                    }
                }
                self.save();
            }
            Command::SetCategoryDir { category, dir } => {
                if let Some(dir) = &dir {
                    self.store.data.settings.remember_dir(dir);
                }
                let dirs = &mut self.store.data.settings.category_dirs;
                match dir {
                    Some(dir) => dirs.insert(category, dir),
                    None => dirs.remove(&category),
                };
                self.save();
            }
            Command::AddCategory(name) => {
                let name = name.trim();
                if !name.is_empty() {
                    self.store.data.settings.categories.insert(name.to_owned());
                    self.save();
                }
            }
            Command::RemoveCategory(name) => {
                let data = &mut self.store.data;
                data.settings.categories.remove(&name);
                data.settings.category_dirs.remove(&name);
                for record in data.torrents.values_mut() {
                    if record.category.as_ref() == Some(&name) {
                        record.category = None;
                    }
                }
                self.save();
            }
            Command::SetAskBeforeAdd(on) => {
                self.store.data.settings.ask_before_add = on;
                self.save();
            }
            Command::SetKeepFree(mib) => {
                self.store.data.settings.keep_free_mib = mib;
                self.save();
            }
            Command::Import(client, dir) => self.import(client, &dir),
            Command::CreateTorrent(opts) => self.start_make(opts),
            Command::CancelCreate => self.cancel_make(),
            Command::SaveTorrentFile { key, path } => self.save_torrent_file(&key, path),
            Command::Shutdown => {}
            Command::SetSlowMode(on) => {
                rules::set_slow_mode(&mut self.store.data.settings.limits.slow, on, local_clock());
                self.save();
            }
            Command::SetLimitSettings(mut limits) => {
                let settings = &mut self.store.data.settings;
                // The switch is changed with its own command only.
                limits.slow.on = settings.limits.slow.on;
                limits.slow.skipped =
                    settings.limits.slow.skipped && limits.slow.schedule == settings.limits.slow.schedule;
                settings.limits = limits;
                self.save();
            }
            Command::SetSeedingLimits {
                keys,
                time_limit_min,
                idle_limit_min,
            } => {
                for key in keys {
                    if let Some(record) = self.store.data.torrents.get_mut(&key) {
                        record.seeding.time_limit_min = time_limit_min;
                        record.seeding.idle_limit_min = idle_limit_min;
                    }
                }
                self.save();
            }
            Command::SetNetwork(network) => {
                self.store.data.settings.network = crate::network::clean(network);
                // Try at once with the new settings, even if the last start failed moments ago.
                self.last_try = None;
                self.save();
            }
            Command::BanPeer(addr) => match crate::network::ban(&mut self.store.data.settings.network, &addr) {
                Ok(ip) => {
                    self.notice(
                        format!("Banned {ip}. Connections from it are refused from now on."),
                        false,
                    );
                    self.last_try = None;
                    self.save();
                }
                Err(text) => self.notice(text, true),
            },
            Command::SetComfort(comfort) => {
                let settings = &mut self.store.data.settings;
                if comfort.when_all_done != settings.comfort.when_all_done {
                    self.comfort.disarm();
                }
                settings.comfort = comfort;
                self.save();
            }
            Command::PreviewFeed(url) => self.preview_feed(url),
            Command::AddFeedItem {
                feed_url,
                item,
                category,
            } => self.add_feed_item(feed_url, item, category),
            Command::AddTorrentBytes {
                bytes,
                category,
                paused,
            } => self.add_upload(bytes, category, paused),
            Command::SetRemoteHttps(on) => {
                self.store.data.settings.remote.https = on;
                self.save();
                self.start_remote().await;
            }
        }
    }

    /// A download finished just now: say so and run the user's program, if any.
    fn finished(&mut self, key: &str, handle: &Handle) {
        let name = handle.name().unwrap_or_else(|| key.to_owned());
        let folder = handle.output_folder().to_path_buf();
        self.notice(format!("Finished downloading {name}"), false);
        let program = self.store.data.settings.comfort.on_finish_program.clone();
        if !program.trim().is_empty() {
            if let Err(e) = crate::comfort::run_finish_program(&program, &name, &folder) {
                self.notice(e, true);
            }
        }
        (self.comfort).add_finished(key.to_owned(), name, folder.to_string_lossy().into_owned());
    }

    /// Adds the `.torrent` files found in the watch folders, each with its folder's
    /// category. Each one is renamed first, so it is picked up once only and the folder
    /// shows what has been taken.
    fn scan_watch_dirs(&mut self) {
        for folder in self.store.data.settings.watch_dirs.clone() {
            self.scan_watch_dir(&folder.dir, folder.category);
        }
    }

    fn scan_watch_dir(&mut self, dir: &Path, category: Option<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension().is_some_and(|x| x.eq_ignore_ascii_case("torrent"))
                    && !self.watch_failed.contains(p)
                    // Leave a file alone while it may still be being written.
                    && std::fs::metadata(p).is_ok_and(|m| {
                        m.is_file() && m.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age >= Duration::from_secs(2))
                    })
            })
            .collect();
        found.sort();
        for path in found {
            let mut taken = path.clone().into_os_string();
            taken.push(".added");
            let taken = PathBuf::from(taken);
            match std::fs::rename(&path, &taken) {
                Ok(()) => self.add(taken.to_string_lossy().into_owned(), category.clone()),
                Err(e) => {
                    self.notice(
                        format!("Could not take {} from the watch folder: {e}", path.display()),
                        true,
                    );
                    self.watch_failed.insert(path);
                }
            }
        }
    }

    /// Adds every torrent another app has, at the folder where that app keeps its data,
    /// with its category and paused or not. The engine checks the data before going on.
    fn import(&mut self, client: Client, dir: &Path) {
        let scan = match import::scan(client, dir) {
            Ok(scan) => scan,
            Err(e) => return self.notice(format!("Could not import from {}: {e}", client.name()), true),
        };
        let mut added = 0;
        for found in scan.found {
            // The files go in a folder of the torrent's own name there, or straight in
            // it if the other app saved them so; see `manage::data_folder`.
            self.add_with(AddOptions {
                text: found.torrent.to_string_lossy().into_owned(),
                folder: found.save_path,
                category: found.category,
                paused: found.paused,
                files: None,
            });
            added += 1;
        }
        let mut text = match added {
            0 => format!("{} has no torrents to import.", client.name()),
            n => format!(
                "Importing from {}: {n} found. Each one's data is checked first.",
                client.name()
            ),
        };
        if scan.skipped > 0 {
            text.push_str(&format!(
                " Left out, known only by a magnet link: {}. Add their links by hand.",
                scan.skipped
            ));
        }
        self.notice(text, false);
    }

    /// Starts reading every feed whose turn has come.
    fn poll_feeds(&mut self) {
        let Some(http) = self.http.clone() else { return };
        let now = now_secs();
        for feed in &self.store.data.feeds {
            let checked_at = self.store.data.feed_state.get(&feed.url).map_or(0, |s| s.checked_at);
            if !feed.enabled || now < checked_at.saturating_add(FEED_EVERY) || self.feeds_busy.contains(&feed.url) {
                continue;
            }
            self.feeds_busy.insert(feed.url.clone());
            let (http, tx, url) = (http.clone(), self.feed_tx.clone(), feed.url.clone());
            tokio::spawn(async move {
                let result = fetch_feed(&http, &url).await;
                let _ = tx.send(FeedDone {
                    url,
                    result,
                    preview: false,
                });
            });
        }
    }

    fn feed_done(&mut self, done: FeedDone) {
        if done.preview {
            return self.preview_done(done);
        }
        self.feeds_busy.remove(&done.url);
        let Some(feed) = self.store.data.feeds.iter().find(|f| f.url == done.url).cloned() else {
            return;
        };
        let shown = if feed.name.is_empty() {
            feed.url.clone()
        } else {
            feed.name.clone()
        };
        let mut state = self.store.data.feed_state.remove(&feed.url).unwrap_or_default();
        state.checked_at = now_secs();
        let result = done.result.and_then(|text| {
            let items = feeds::parse(&text);
            if items.is_empty() {
                Err("no items with a link were found in it".to_owned())
            } else {
                Ok(items)
            }
        });
        // A filter saved by hand in the settings file may not be valid.
        let result = result.and_then(|items| feed.rule().map(|rule| (rule, items)));
        match result {
            Ok((rule, items)) => {
                state.error = None;
                if rule.first_read(state.primed) {
                    self.notice(
                        format!(
                            "Feed {shown}: the {} items it lists now are skipped. Newer ones will be added.",
                            items.len()
                        ),
                        false,
                    );
                }
                // Oldest first, so torrents join the queue in the order they were published.
                let picked = rule.pick(items, state.primed, &mut state.seen, &mut state.episodes);
                state.primed = true;
                for item in picked {
                    if !feed_preview::is_link(&item.link) {
                        self.notice(format!("Feed {shown}: {} has no web or magnet link.", item.title), true);
                        continue;
                    }
                    self.notice(format!("Feed {shown}: adding {}", item.title), false);
                    self.add(item.link, feed.category.clone());
                }
                for list in [&mut state.seen, &mut state.episodes] {
                    if list.len() > KEEP_SEEN {
                        let extra = list.len() - KEEP_SEEN;
                        list.drain(..extra);
                    }
                }
            }
            Err(e) => {
                // Say it once, not every quarter of an hour.
                if state.error.as_deref() != Some(e.as_str()) {
                    self.notice(format!("Could not read feed {shown}: {e}"), true);
                }
                state.error = Some(e);
            }
        }
        self.store.data.feed_state.insert(feed.url, state);
        self.save();
    }

    /// Adds what each running torrent uploaded since the last look to its lifetime total.
    /// The engine's counter starts again from zero whenever a torrent restarts.
    fn collect_uploads(&mut self) {
        for handle in self.handles() {
            let key = handle.info_hash().as_string();
            let stats = handle.stats();
            self.count_upload(
                &key,
                matches!(stats.state, TorrentStatsState::Live),
                stats.uploaded_bytes,
            );
        }
    }

    fn count_upload(&mut self, key: &str, live: bool, current: u64) {
        if !live {
            self.last_up.remove(key);
            return;
        }
        let last = self.last_up.insert(key.to_owned(), current).unwrap_or(0);
        let delta = if current >= last { current - last } else { current };
        if delta > 0 {
            if let Some(record) = self.store.data.torrents.get_mut(key) {
                record.uploaded += delta;
                self.dirty = true;
            }
            self.store.data.all_time.uploaded += delta;
        }
    }

    /// Gives the engine this torrent's own speed limits, file order and piece order. The engine keeps
    /// neither across a restart, so this runs every second and changes only what differs.
    fn sync_extras(&mut self, key: &str, handle: &Handle) {
        let Some(record) = self.store.data.torrents.get(key) else {
            return;
        };
        let wanted = LimitsConfig {
            download_bps: limit(record.down_limit_kib),
            upload_bps: limit(record.up_limit_kib),
        };
        if handle.ratelimits() != wanted {
            handle.set_ratelimits(wanted);
        }
        let Some(meta) = self.meta.get(key) else { return };
        let random = record.random_order.then(|| record.priorities.ranks(meta.files.len()));
        if handle.random_order() != random {
            handle.update_random_order(random);
        }
        let order = record.priorities.file_order(&meta.files);
        if handle.file_order() != order {
            if let Err(e) = handle.update_file_order(order) {
                // Only fails for a bad index, which file_order never gives; say it once.
                let name = handle.name().unwrap_or_else(|| key.to_owned());
                if let Some(record) = self.store.data.torrents.get_mut(key) {
                    record.priorities = Default::default();
                }
                self.notice(format!("Could not set file priorities of {name}: {e:#}"), true);
            }
        }
    }

    fn meta_for(&mut self, key: &str, handle: &Handle) -> (Arc<Vec<FileMeta>>, Arc<Vec<String>>) {
        if !self.meta.contains_key(key) {
            let files = handle
                .with_metadata(|m| {
                    m.file_infos
                        .iter()
                        .map(|f| FileMeta {
                            name: f.relative_filename.to_string_lossy().into_owned(),
                            len: f.len,
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let mut trackers: Vec<String> = handle.shared().trackers().iter().map(|u| u.to_string()).collect();
            trackers.sort();
            // Details may not be there yet; only remember them once they are.
            if files.is_empty() {
                return (Arc::new(files), Arc::new(trackers));
            }
            self.meta.insert(
                key.to_owned(),
                Meta {
                    files: Arc::new(files),
                    trackers: Arc::new(trackers),
                },
            );
        }
        let m = &self.meta[key];
        (m.files.clone(), m.trackers.clone())
    }

    /// Pauses each download whose disk has less free space than the user keeps free, so
    /// the disk does not fill up. They are not resumed by themselves.
    fn guard_disk(&mut self, rows: &[(Handle, String, librqbit::TorrentStats)]) {
        let keep = self.store.data.settings.keep_free_mib;
        if keep == 0 || self.last_disk_check.is_some_and(|t| t.elapsed() < DISK_EVERY) {
            return;
        }
        self.last_disk_check = Some(Instant::now());
        let mut free_at: HashMap<PathBuf, Option<u64>> = HashMap::new();
        for (handle, key, stats) in rows {
            let downloading = matches!(stats.state, TorrentStatsState::Live) && !stats.finished;
            if !downloading
                || self
                    .store
                    .data
                    .torrents
                    .get(key)
                    .is_none_or(|r| r.intent != Intent::Run)
            {
                continue;
            }
            let folder = handle.output_folder().to_path_buf();
            let free = *free_at
                .entry(folder.clone())
                .or_insert_with(|| crate::disk::free_bytes(&folder));
            let Some(free) = free.filter(|&f| crate::disk::too_full(f, keep)) else {
                continue;
            };
            if let Some(record) = self.store.data.torrents.get_mut(key) {
                record.intent = Intent::Pause;
            }
            self.dirty = true;
            let name = handle.name().unwrap_or_else(|| key.clone());
            self.notice(
                format!(
                    "Paused {name}: only {} is free on its disk. Make room, then resume it.",
                    crate::format::bytes(free)
                ),
                true,
            );
        }
    }

    async fn tick(&mut self) {
        if self.last_scan.is_none_or(|t| t.elapsed() >= SCAN_EVERY) {
            self.last_scan = Some(Instant::now());
            self.pulse.name("reading the watch folders");
            self.scan_watch_dirs();
        }
        self.pulse.name("starting the engine session");
        self.ensure_session().await;
        self.pulse.name("updating");
        self.poll_feeds();

        let mut torrents = Vec::new();
        let (mut down_total, mut up_total) = (0, 0);
        let clock = local_clock();
        let mut pieces = None;
        let schedule_off = !self.store.data.settings.schedule.allows(clock);
        if rules::slow_mode_tick(&mut self.store.data.settings.limits.slow, clock) {
            self.dirty = true;
        }
        let (down_kib, up_kib, slow) = rules::speed_limits(&self.store.data.settings, clock);
        if let Some(session) = &self.session {
            if self.applied_limits != Some((down_kib, up_kib)) {
                session.ratelimits.set_download_bps(limit(down_kib));
                session.ratelimits.set_upload_bps(limit(up_kib));
                self.applied_limits = Some((down_kib, up_kib));
            }
        }
        let seed_secs = self.seed_clock.elapsed().as_secs();
        self.seed_clock += Duration::from_secs(seed_secs);

        self.pulse.name("moving finished downloads");
        self.start_final_moves().await;
        self.move_tick().await;
        self.pulse.name("updating the torrents");
        if let Some(session) = self.session.clone() {
            // First look at every torrent, then let the rules see them all together.
            let mut rows = Vec::new();
            for handle in self.handles() {
                let key = handle.info_hash().as_string();
                let stats = handle.stats();
                if !self.store.data.torrents.contains_key(&key) {
                    let queue_pos = self.next_queue_pos();
                    // The engine knows a torrent the store does not (for example the state file
                    // was lost). Keep it as it is rather than starting or stopping it.
                    let intent = if handle.is_paused() { Intent::Pause } else { Intent::Run };
                    self.store.data.torrents.insert(
                        key.clone(),
                        Record {
                            intent,
                            added_at: now_secs(),
                            queue_pos,
                            ..Default::default()
                        },
                    );
                    self.dirty = true;
                }
                let live = matches!(stats.state, TorrentStatsState::Live);
                let before = self.store.data.torrents.get(&key).map_or(0, |r| r.uploaded);
                self.count_upload(&key, live, stats.uploaded_bytes);
                self.watch_limits(&key, &stats, live, seed_secs, before);
                // Remember what the list shows, for when the engine is not running.
                if let Some(record) = self.store.data.torrents.get_mut(&key) {
                    let name = handle.name().unwrap_or_default();
                    let seen = (stats.total_bytes, stats.progress_bytes, stats.finished);
                    if (!name.is_empty() && record.name != name) || (record.total, record.done, record.finished) != seen
                    {
                        if !name.is_empty() {
                            record.name = name;
                        }
                        (record.total, record.done, record.finished) = seen;
                        self.dirty = true;
                    }
                }
                let downloaded = (stats.live.as_ref()).map(|l| l.snapshot.downloaded_and_checked_bytes);
                let delta = self.comfort.count_download(&key, downloaded);
                if delta > 0 {
                    self.store.data.all_time.downloaded += delta;
                    self.dirty = true;
                }
                if self.comfort.check_finish(&key, live, stats.finished) {
                    if self
                        .store
                        .data
                        .torrents
                        .get(&key)
                        .is_some_and(|r| r.final_dir.is_some())
                    {
                        // Given once the data is in its own folder.
                        self.announce.insert(key.clone());
                    } else {
                        self.finished(&key, &handle);
                    }
                }
                rows.push((handle, key, stats));
            }
            self.guard_disk(&rows);
            let items: Vec<rules::Item> = rows.iter().map(|(_, key, stats)| self.item(key, stats)).collect();
            let outcomes = rules::apply(&items, &self.store.data.settings, clock);

            for ((handle, key, stats), outcome) in rows.into_iter().zip(outcomes) {
                // Make the engine match what the arbiter decides.
                let intent = self.store.data.torrents[&key].intent;
                let decision = decide(intent, outcome.holds);
                let should_run = decision == Decision::Run;
                let held = match decision {
                    Decision::Held(reason) => Some(reason),
                    _ => None,
                };
                let fix = match stats.state {
                    TorrentStatsState::Live if !should_run => Some((session.pause(&handle).await, Intent::Run)),
                    TorrentStatsState::Paused if should_run => Some((session.unpause(&handle).await, Intent::Pause)),
                    _ => None,
                };
                if let Some((Err(e), actual)) = fix {
                    let name = handle.name().unwrap_or_else(|| key.clone());
                    let verb = if should_run { "resume" } else { "pause" };
                    self.notice(format!("Could not {verb} {name}: {e:#}"), true);
                    // Record what is true, so this is not retried and reported every second.
                    if let Some(record) = self.store.data.torrents.get_mut(&key) {
                        record.intent = actual;
                    }
                    self.dirty = true;
                }

                let moving_next = stats.finished && self.store.data.torrents[&key].final_dir.is_some();
                let state = match stats.state {
                    _ if moving_next => State::Moving,
                    TorrentStatsState::Initializing { .. } => State::Checking,
                    TorrentStatsState::Live if stats.finished => State::Seeding,
                    TorrentStatsState::Live => State::Downloading,
                    TorrentStatsState::Paused if held == Some(HoldReason::Schedule) => State::Scheduled,
                    TorrentStatsState::Paused if held == Some(HoldReason::Queue) => State::Queued,
                    TorrentStatsState::Paused if stats.finished => State::Completed,
                    TorrentStatsState::Paused => State::Paused,
                    TorrentStatsState::Error => State::Error,
                };
                let (down_bps, up_bps, peers_live, peers_seen) = match &stats.live {
                    Some(l) => (
                        l.download_speed.as_bytes(),
                        l.upload_speed.as_bytes(),
                        l.snapshot.peer_stats.live,
                        l.snapshot.peer_stats.seen,
                    ),
                    None => (0, 0, 0, 0),
                };
                down_total += down_bps;
                up_total += up_bps;

                let peers = if self.watched.as_deref() == Some(key.as_str()) {
                    pieces = crate::comfort::piece_map(&session, &handle).map(Arc::new);
                    peers_of(&handle)
                } else {
                    Vec::new()
                };
                let (files, trackers) = self.meta_for(&key, &handle);
                self.sync_extras(&key, &handle);
                let record = &self.store.data.torrents[&key];
                torrents.push(TorrentView {
                    // The first pass above copied the name into the record once it was known.
                    name: display_name(record, &key),
                    own_name: record.name.clone(),
                    state,
                    error: stats.error.clone(),
                    total: stats.total_bytes,
                    done: stats.progress_bytes,
                    uploaded: record.uploaded,
                    down_bps,
                    up_bps,
                    peers_live,
                    peers_seen,
                    category: record.category.clone(),
                    tags: record.tags.clone(),
                    save_path: handle.output_folder().to_string_lossy().into_owned(),
                    added_at: record.added_at,
                    held,
                    queue_pos: outcome.queue_pos,
                    ratio_limit_pct: record.ratio_limit_pct,
                    files,
                    file_done: stats.file_progress.clone(),
                    selected: handle.only_files(),
                    trackers,
                    peers,
                    force_start: record.force_start,
                    limits: TorrentLimits {
                        seeding: record.seeding,
                        stop: outcome.seed_stop,
                        slow: self.slow_since.get(&key).is_some_and(|t| t.elapsed() >= SLOW_AFTER),
                    },
                    down_limit_kib: record.down_limit_kib,
                    up_limit_kib: record.up_limit_kib,
                    priorities: record.priorities.clone(),
                    in_order: !record.random_order,
                    key,
                });
            }
            for (key, record) in &self.store.data.torrents {
                if record.moving.is_some() {
                    torrents.push(self.record_view(key, record, State::Moving));
                }
            }
        } else {
            torrents = self.blocked_views();
        }

        let blocked = self.session.is_none();
        for p in &self.pending {
            torrents.push(TorrentView {
                key: format!("pending:{}", p.id),
                name: p.label.clone(),
                own_name: p.label.clone(),
                state: match (blocked, p.paused) {
                    (true, true) => State::Paused,
                    (true, false) => State::Blocked,
                    (false, _) => State::FetchingInfo,
                },
                error: None,
                total: 0,
                done: 0,
                uploaded: 0,
                down_bps: 0,
                up_bps: 0,
                peers_live: 0,
                peers_seen: 0,
                category: p.category.clone(),
                tags: Vec::new(),
                save_path: manage::folder_for(&self.store.data.settings, p.folder.as_ref(), p.category.as_deref())
                    .to_string_lossy()
                    .into_owned(),
                added_at: p.added_at,
                held: None,
                queue_pos: None,
                ratio_limit_pct: None,
                files: Arc::default(),
                file_done: Vec::new(),
                selected: p.files.clone(),
                trackers: Arc::default(),
                peers: Vec::new(),
                force_start: false,
                limits: TorrentLimits::default(),
                down_limit_kib: 0,
                up_limit_kib: 0,
                priorities: Default::default(),
                in_order: true,
            });
        }

        self.pulse.name("saving");
        if self.dirty && self.last_save.elapsed() >= SAVE_EVERY {
            self.save();
        }

        self.pulse.name("starting the remote control");
        // A port that was taken may be free by now.
        if self.store.data.settings.remote.enabled
            && self.remote_task.is_none()
            && self.remote_try.is_none_or(|at| at.elapsed() >= Duration::from_secs(15))
        {
            self.start_remote().await;
        }

        self.pulse.name("making a torrent");
        let (making, details) = self.make_tick().await;
        self.pulse.name("updating");
        if self.comfort.speeds.changes(down_total, up_total) {
            Arc::make_mut(&mut self.comfort.speeds).push(now_secs(), down_total, up_total);
        }
        let run_peak = &mut self.comfort.run_peak;
        *run_peak = (run_peak.0.max(down_total), run_peak.1.max(up_total));
        if self.store.data.all_time.note_speeds(now_secs(), down_total, up_total) {
            self.dirty = true;
        }
        self.share_settings_and_feeds();
        (self.comfort).check_all_done(self.store.data.settings.comfort.when_all_done, &torrents);
        let snapshot = Snapshot {
            ready: true,
            fatal: None,
            stalled: None,
            torrents,
            down_bps: down_total,
            up_bps: up_total,
            settings: self.shown_settings.clone(),
            schedule_off,
            feeds: self.shown_feeds.clone(),
            notices: self.notices.clone(),
            blocked: blocked.then(|| self.blocked.clone().unwrap_or_default()),
            interfaces: self.interfaces.clone(),
            remote_on: self.remote_task.is_some(),
            remote_error: self.remote_error.clone(),
            inspected: self.inspector.views(),
            slow,
            network: self
                .net_used
                .as_ref()
                .map(|(_, s)| crate::network::NetworkStatus {
                    natpmp: self
                        .natpmp
                        .as_ref()
                        .and_then(|m| m.state.lock().unwrap_or_else(|e| e.into_inner()).clone()),
                    ..s.clone()
                })
                .unwrap_or_default(),
            making,
            details,
            speeds: self.comfort.speeds.clone(),
            all_time: crate::comfort::AllTime {
                running_secs: self.comfort.running().0,
                ..self.store.data.all_time
            },
            running_since: self.comfort.running().1,
            run_peak: self.comfort.run_peak,
            finished: self.comfort.finished.clone(),
            all_done: self.comfort.all_done,
            pieces,
            feed_preview: self.preview.clone(),
            remote_fingerprint: self.remote_fingerprint.clone(),
            streams: self.streams.as_ref().map(|s| s.views()).unwrap_or_default(),
        };
        let mut current = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if **current != snapshot {
            *current = Arc::new(snapshot);
            drop(current);
            (self.on_change)();
        }
    }
}

impl Worker {
    /// Replaces the settings and feeds the snapshot shows only when they changed, so an
    /// unchanged snapshot shares them instead of copying them every second.
    fn share_settings_and_feeds(&mut self) {
        let data = &self.store.data;
        if *self.shown_settings != data.settings {
            self.shown_settings = Arc::new(data.settings.clone());
        }
        let view = |feed: &crate::feeds::Feed| {
            let state = data.feed_state.get(&feed.url);
            (state.map_or(0, |s| s.checked_at), state.and_then(|s| s.error.as_ref()))
        };
        let same = self.shown_feeds.len() == data.feeds.len()
            && self.shown_feeds.iter().zip(&data.feeds).all(|(shown, feed)| {
                let (checked_at, error) = view(feed);
                shown.feed == *feed && shown.checked_at == checked_at && shown.error.as_ref() == error
            });
        if !same {
            let feeds = data.feeds.iter().map(|feed| {
                let (checked_at, error) = view(feed);
                FeedView {
                    feed: feed.clone(),
                    checked_at,
                    error: error.cloned(),
                }
            });
            self.shown_feeds = Arc::new(feeds.collect());
        }
    }

    /// Counts seeding time and notes which torrents are slow.
    fn watch_limits(&mut self, key: &str, stats: &librqbit::TorrentStats, live: bool, secs: u64, before: u64) {
        let limits = self.store.data.settings.limits;
        let slow = stats.live.as_ref().is_some_and(|l| {
            l.download_speed.as_bytes() < limits.slow_down_kib as u64 * 1024
                && l.upload_speed.as_bytes() < limits.slow_up_kib as u64 * 1024
        });
        if live && slow {
            self.slow_since.entry(key.to_owned()).or_insert_with(Instant::now);
        } else {
            self.slow_since.remove(key);
        }
        if !live || !stats.finished {
            return;
        }
        if let Some(record) = self.store.data.torrents.get_mut(key) {
            let uploaded = record.uploaded > before;
            rules::seed_tick(&mut record.seeding, secs, uploaded);
            if secs > 0 {
                self.dirty = true;
            }
        }
    }
}

/// Local time, as the schedules need it.
fn local_clock() -> Clock {
    let now = chrono::Local::now();
    Clock {
        weekday: now.weekday().num_days_from_monday() as u8,
        minute: (now.hour() * 60 + now.minute()) as u16,
    }
}

fn peers_of(handle: &Handle) -> Vec<PeerView> {
    let Some(live) = handle.live() else { return Vec::new() };
    let mut peers: Vec<PeerView> = live
        .per_peer_stats_snapshot(Default::default())
        .peers
        .into_iter()
        .map(|(addr, p)| PeerView {
            addr,
            client: p.client_name.unwrap_or_default(),
            connection: match p.conn_kind.map(|k| format!("{k:?}")).as_deref() {
                Some("Tcp") => "TCP",
                Some("Utp") => "uTP",
                Some("Socks") => "SOCKS",
                _ => "",
            },
            downloaded: p.counters.fetched_bytes,
            uploaded: p.counters.uploaded_bytes,
        })
        .collect();
    peers.sort_by(|a, b| b.downloaded.cmp(&a.downloaded).then_with(|| a.addr.cmp(&b.addr)));
    peers
}

/// The client that reads feeds, tied to the interface if one is chosen. `None` if it
/// cannot be tied to it: then feeds are not read at all rather than read some other way.
/// Feeds go through the proxy when one is set.
fn http_client(bind: Option<&str>, proxy: Option<&str>) -> Option<reqwest::Client> {
    crate::use_ring();
    let builder = reqwest::Client::builder()
        .user_agent(format!("RustTorrent/{}", crate::VERSION))
        .timeout(Duration::from_secs(30));
    let builder = match proxy {
        Some(url) => builder.proxy(reqwest::Proxy::all(url).ok()?),
        None => builder,
    };
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    let builder = match bind {
        Some(name) => builder.interface(name),
        None => builder,
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
    if bind.is_some() {
        return None;
    }
    builder.build().ok()
}

/// A few seconds after a torrent goes or the engine restarts, when its memory is freed.
fn give_back_memory_soon() {
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let _ = tokio::task::spawn_blocking(crate::give_back_memory).await;
    });
}

async fn fetch_feed(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let plain = |e: reqwest::Error| format!("{:#}", anyhow::Error::from(e.without_url()));
    let response = http.get(url).send().await.map_err(plain)?;
    if !response.status().is_success() {
        return Err(format!("the server answered {}", response.status()));
    }
    // Stop at the cap while reading, so a huge answer is never held whole.
    let too_large = || Err("it is too large to be a feed".to_string());
    if response.content_length().is_some_and(|n| n > FEED_MAX_BYTES as u64) {
        return too_large();
    }
    let mut response = response;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(plain)? {
        if bytes.len() + chunk.len() > FEED_MAX_BYTES {
            return too_large();
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn read_file(path: PathBuf) -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(move || {
        std::fs::read(&path).map_err(|e| format!("could not read {}: {e}", path.display()))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn add_to_engine(
    session: &Arc<Session>,
    source: Source,
    mut options: AddTorrentOptions,
    prepared: Option<Prepared>,
) -> Result<(String, String, bool), String> {
    let add = match (prepared, source) {
        (Some(prepared), _) => prepared.into_add(&mut options),
        (None, Source::Link(url)) => AddTorrent::from_url(url),
        (None, Source::File(path)) => AddTorrent::from_bytes(read_file(path).await?),
    };
    // One add at a time. librqbit picks a new torrent's id as the highest
    // saved id + 1, and saves it only near the end of the add. Two adds at
    // once get the same id, and the engine then calls the second one "already
    // in the list" and hands back the first. Every caller here adds from
    // bytes (magnets are looked up before this), so the wait is short.
    static ONE_ADD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let added = {
        let _one = ONE_ADD.lock().await;
        session.add_torrent(add, Some(options)).await
    };
    let (handle, already) = match added.map_err(|e| format!("{e:#}"))? {
        AddTorrentResponse::Added(_, h) => (h, false),
        AddTorrentResponse::AlreadyManaged(_, h) => (h, true),
        AddTorrentResponse::ListOnly(_) => return Err("the engine only listed the torrent".into()),
    };
    let key = handle.info_hash().as_string();
    let name = handle.name().unwrap_or_else(|| key.clone());
    Ok((key, name, already))
}

/// Reads tracker addresses, one per line or separated by spaces. Gives the addresses in
/// the order given, without repeats, and the words that are not tracker addresses.
fn parse_trackers(lines: &[String]) -> (Vec<reqwest::Url>, Vec<String>) {
    let (mut urls, mut bad) = (Vec::<reqwest::Url>::new(), Vec::new());
    for word in lines.iter().flat_map(|l| l.split_whitespace()) {
        match reqwest::Url::parse(word) {
            Ok(u) if matches!(u.scheme(), "http" | "https" | "udp") && u.host().is_some() => {
                if !urls.contains(&u) {
                    urls.push(u);
                }
            }
            _ => bad.push(word.to_owned()),
        }
    }
    (urls, bad)
}

#[cfg(test)]
mod tests {
    use super::parse_trackers;

    #[test]
    fn reads_tracker_lists() {
        let lines = vec![
            "udp://tracker.example:1337/announce".to_owned(),
            "  https://t.example/announce   udp://tracker.example:1337/announce".to_owned(),
            String::new(),
            "not-a-tracker ftp://x.example/".to_owned(),
        ];
        let (urls, bad) = parse_trackers(&lines);
        let urls: Vec<String> = urls.iter().map(|u| u.to_string()).collect();
        assert_eq!(
            urls,
            ["udp://tracker.example:1337/announce", "https://t.example/announce"]
        );
        assert_eq!(bad, ["not-a-tracker", "ftp://x.example/"]);
    }
}
