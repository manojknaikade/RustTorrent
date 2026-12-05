//! Keeps a fault in the engine from looking like a frozen app.
//!
//! The engine is one loop: a command or a tick that panics would end its thread, and one
//! that never returns would stop it. Either way the window would keep showing the last
//! numbers with every button doing nothing. So:
//! - panics are written to the log, and the loop catches them and carries on ([`catch`]);
//! - a watcher thread notices when one step has taken too long, writes that to the log
//!   with the step's name, and tells the window through [`Snapshot::stalled`].
use crate::model::Snapshot;
use crate::Shared;
use std::any::Any;
use std::future::Future;
use std::io::Write;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;
use std::time::{Duration, Instant};

/// How long one step of the engine may take before the window says it is not responding.
const STALL_AFTER: Duration = Duration::from_secs(20);
/// How often the watcher looks.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// At most this many panics are written to the log in one run.
const MAX_LOGGED_PANICS: usize = 20;

/// What the engine is doing, for the watcher to read.
pub(crate) struct Pulse {
    started: Instant,
    /// Milliseconds after `started` when the current step began, plus one. 0 while the
    /// engine waits for something to do.
    busy_since: AtomicU64,
    step: Mutex<String>,
    quitting: AtomicBool,
}

impl Pulse {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            started: Instant::now(),
            busy_since: AtomicU64::new(0),
            step: Mutex::new(String::new()),
            quitting: AtomicBool::new(false),
        })
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64 + 1
    }

    /// The engine starts a step: a command or a tick.
    pub(crate) fn begin(&self, step: &str) {
        self.name(step);
        self.busy_since.store(self.now_ms(), Ordering::Relaxed);
    }

    /// Names the part of the step the engine is in now, without restarting the clock.
    pub(crate) fn name(&self, step: &str) {
        let mut name = self.step.lock().unwrap_or_else(|e| e.into_inner());
        name.clear();
        name.push_str(step);
    }

    /// The engine is waiting for something to do.
    pub(crate) fn end(&self) {
        self.busy_since.store(0, Ordering::Relaxed);
    }

    /// The app is quitting: the watcher stops.
    pub(crate) fn quit(&self) {
        self.quitting.store(true, Ordering::Relaxed);
    }

    /// How long the current step has taken, and its name. `None` while waiting.
    fn busy(&self) -> Option<(Duration, String)> {
        let since = self.busy_since.load(Ordering::Relaxed);
        if since == 0 {
            return None;
        }
        let took = Duration::from_millis(self.now_ms().saturating_sub(since));
        let step = self.step.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Some((took, step))
    }
}

/// Watches the engine until the app quits. `on_change` asks the window to redraw.
pub(crate) fn watch(pulse: Arc<Pulse>, shared: Shared, on_change: Arc<dyn Fn() + Send + Sync>) {
    let spawned = std::thread::Builder::new()
        .name("rusttorrent-watchdog".into())
        .spawn(move || {
            let mut stalled: Option<Duration> = None;
            loop {
                std::thread::sleep(LOOK_EVERY);
                if pulse.quitting.load(Ordering::Relaxed) {
                    return;
                }
                match (pulse.busy(), stalled) {
                    (Some((took, step)), None) if took >= STALL_AFTER => {
                        stalled = Some(took);
                        log(&format!(
                            "ERROR The engine has spent {} s {step} and is not answering.",
                            took.as_secs()
                        ));
                        show(&shared, &on_change, stalled_text(&step));
                    }
                    (Some((took, _)), Some(_)) => stalled = Some(took),
                    (None, Some(took)) => {
                        stalled = None;
                        log(&format!(
                            "info The engine is answering again, after more than {} s.",
                            took.as_secs()
                        ));
                        // The engine's next snapshot no longer says it is stalled.
                    }
                    _ => {}
                }
            }
        });
    if let Err(e) = spawned {
        log(&format!("ERROR Could not start the engine watcher: {e}"));
    }
}

fn stalled_text(step: &str) -> String {
    format!(
        "The engine is not responding: it has been {step} for {} seconds. If this does not \
         clear, quit RustTorrent and open it again.",
        STALL_AFTER.as_secs()
    )
}

/// Puts a message in the snapshot the window shows, keeping everything else as it is.
pub(crate) fn show(shared: &Shared, on_change: &Arc<dyn Fn() + Send + Sync>, text: String) {
    {
        let mut current = shared.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = Snapshot {
            stalled: Some(text),
            ..(**current).clone()
        };
        *current = Arc::new(snapshot);
    }
    on_change();
}

/// The log of the core started last. A process normally runs one core.
static LOG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Writes panics to the log in `data_dir` from now on, as well as where they went before.
pub(crate) fn log_panics(data_dir: &std::path::Path) {
    *LOG_PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(data_dir.join("rusttorrent.log"));
    static HOOKED: OnceLock<()> = OnceLock::new();
    if HOOKED.set(()).is_err() {
        return;
    }
    static LOGGED: AtomicUsize = AtomicUsize::new(0);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if LOGGED.fetch_add(1, Ordering::Relaxed) < MAX_LOGGED_PANICS {
            let thread = std::thread::current();
            let place = info
                .location()
                .map(|l| format!(" at {}:{}", l.file(), l.line()))
                .unwrap_or_default();
            log(&format!(
                "ERROR Program error in thread {}{place}: {}",
                thread.name().unwrap_or("unnamed"),
                panic_text(info.payload())
            ));
        }
        before(info);
    }));
}

/// Adds a line to the log, with the time first like the engine's own lines.
fn log(text: &str) {
    let Some(path) = LOG_PATH.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{} {text}", crate::now_secs());
    }
}

/// What a panic said.
pub(crate) fn panic_text(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "no message".to_owned()
    }
}

/// Runs `fut`, turning a panic inside it into an error with the panic's message.
pub(crate) async fn catch<F: Future>(fut: F) -> Result<F::Output, String> {
    let mut fut = std::pin::pin!(fut);
    std::future::poll_fn(
        move |cx| match std::panic::catch_unwind(AssertUnwindSafe(|| fut.as_mut().poll(cx))) {
            Ok(Poll::Ready(out)) => Poll::Ready(Ok(out)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(panic_text(&*payload))),
        },
    )
    .await
}

/// A command's name, such as "Pause", without its contents (which may hold a password).
pub(crate) fn command_name(command: &crate::Command) -> String {
    let text = format!("{command:?}");
    text.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_becomes_an_error() {
        let out = catch(async { 7 }).await;
        assert_eq!(out, Ok(7));
        let out = catch(async {
            tokio::task::yield_now().await;
            panic!("broke after waiting");
        })
        .await;
        assert_eq!(out, Err::<(), _>("broke after waiting".to_owned()));
    }

    #[test]
    fn a_step_is_timed_from_its_start() {
        let pulse = Pulse::new();
        assert!(pulse.busy().is_none());
        pulse.begin("ticking");
        pulse.name("moving files");
        let (took, step) = pulse.busy().unwrap();
        assert!(took < STALL_AFTER);
        assert_eq!(step, "moving files");
        pulse.end();
        assert!(pulse.busy().is_none());
    }

    #[test]
    fn command_names_leave_out_the_contents() {
        let name = command_name(&crate::Command::Pause(vec!["secret".into()]));
        assert_eq!(name, "Pause");
        let name = command_name(&crate::Command::Shutdown);
        assert_eq!(name, "Shutdown");
    }

    #[test]
    fn the_stall_shows_in_the_snapshot_and_keeps_the_rest() {
        let shared: Shared = Arc::new(Mutex::new(Arc::new(Snapshot {
            ready: true,
            down_bps: 5,
            ..Default::default()
        })));
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        });
        show(&shared, &on_change, stalled_text("moving files"));
        let snap = shared.lock().unwrap().clone();
        assert!(snap.ready);
        assert_eq!(snap.down_bps, 5);
        assert!(snap.stalled.as_deref().unwrap().contains("moving files"));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}
