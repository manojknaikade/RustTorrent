//! The desktop window. All rules live in `rusttorrent-core`; this crate only draws the
//! latest snapshot and sends commands.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod add_dialog;
mod app;
mod comfort;
mod feed_ui;
mod folders;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_extras;
mod make;
#[cfg(target_os = "macos")]
mod menu_bar;
mod network;
#[cfg(target_os = "macos")]
mod paint_guard;
#[cfg(target_os = "macos")]
mod scripting;
mod theme;
mod update;
mod window;

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use eframe::egui;

/// Links and files handed to the app from outside (the system, the command line), waiting
/// for the window to pass them on.
static INBOX: Mutex<Vec<String>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();
/// Where the app keeps its state and log.
pub(crate) static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn deliver(text: String) {
    INBOX.lock().unwrap_or_else(|e| e.into_inner()).push(text);
    #[cfg(target_os = "macos")]
    menu_bar::show_if_hidden();
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Asks the window to draw again soon.
#[cfg(target_os = "macos")]
pub(crate) fn wake() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

pub(crate) fn take_inbox() -> Vec<String> {
    std::mem::take(&mut *INBOX.lock().unwrap_or_else(|e| e.into_inner()))
}

fn main() -> eframe::Result {
    #[cfg(target_os = "macos")]
    mac::install();

    for arg in std::env::args().skip(1) {
        if !arg.starts_with('-') {
            deliver(arg);
        }
    }

    let data_dir = std::env::var_os("RUSTTORRENT_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(rusttorrent_core::default_data_dir);
    let _ = DATA_DIR.set(data_dir.clone());
    // One copy per data folder: a second one would fail to start its engine.
    let _instance = match rusttorrent_core::instance::claim(&data_dir, std::time::Duration::from_secs(5)) {
        Ok(rusttorrent_core::instance::Instance::First(lock)) => {
            // Links that later copies leave for this one.
            let dir = data_dir.clone();
            std::thread::spawn(move || loop {
                for link in rusttorrent_core::instance::receive_links(&dir) {
                    deliver(link);
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            });
            Some(lock)
        }
        Ok(rusttorrent_core::instance::Instance::Running { pid }) => {
            let links = take_inbox();
            let sent = rusttorrent_core::instance::send_links(&data_dir, &links);
            #[cfg(target_os = "macos")]
            if let Some(pid) = pid {
                mac::bring_forward(pid);
            }
            let which = pid.map(|p| format!(" (process {p})")).unwrap_or_default();
            match sent {
                Ok(()) if links.is_empty() => eprintln!("RustTorrent is already running{which} with this data folder."),
                Ok(()) => eprintln!("RustTorrent is already running{which}; its links were passed to it."),
                Err(e) => {
                    eprintln!("RustTorrent is already running{which}, and its links could not be passed to it: {e}");
                    for link in links {
                        eprintln!("Not added: {link}");
                    }
                }
            }
            return Ok(());
        }
        // The lock file cannot be made, so the data folder cannot be written either and the
        // app will say so when it saves: start rather than refuse with no window at all.
        Err(e) => {
            eprintln!("Could not check for another copy of RustTorrent: {e}");
            None
        }
    };
    // The proxy password lives in the Keychain, not in state.json.
    rusttorrent_core::secrets::use_keychain();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustTorrent")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([860.0, 520.0]),
        // One frame in flight instead of two: one window-sized buffer less, and a list
        // of torrents has no GPU work to overlap.
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            surface: eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY,
            ..Default::default()
        },
        // On macOS Cmd+C/X/V reach the app as keys and mac.rs turns them into
        // copy, cut and paste with the system pasteboard.
        clipboard_shortcuts: !cfg!(target_os = "macos"),
        ..Default::default()
    };
    eframe::run_native(
        "RustTorrent",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let _ = CTX.set(ctx.clone());
            theme::install(&ctx);
            #[cfg(target_os = "macos")]
            paint_guard::remember(cc);
            let core = rusttorrent_core::Core::start(data_dir, move || ctx.request_repaint());
            #[cfg(target_os = "macos")]
            scripting::connect(core.remote());
            Ok(Box::new(app::App::new(core)))
        }),
    )
}
