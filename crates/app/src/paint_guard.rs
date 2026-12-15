//! Keeps the window painting once it is back on screen.
//!
//! eframe paints only a window it believes is shown. While it believes the window is
//! minimized or covered, it runs `App::logic` alone, and the window keeps showing its last
//! frame: the app looks frozen though the engine goes on.
//!
//! Its belief can go stale. The close button minimizes the window with
//! `ViewportCommand::Minimized(true)`, and egui-winit notes the window as minimized. On
//! macOS it never asks the window again (egui-winit 0.37, `update_viewport_info`), so after
//! the window is brought back from the Dock eframe still takes it for minimized, for good.
//! Covered works the same way if macOS skips telling winit that the window is visible again.
//!
//! This compares eframe's belief with the window itself. When they have disagreed for
//! longer than the Dock's animation takes, it sets eframe right.
use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{msg_send, sel};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

/// How long eframe and the window may disagree before this steps in. Longer than the
/// minimize and restore animations, during which they disagree for a moment.
const GRACE: Duration = Duration::from_secs(2);

/// `NSWindowOcclusionStateVisible`: some part of the window can be seen.
const OCCLUSION_VISIBLE: usize = 1 << 1;

thread_local! {
    /// The app's window (an `NSWindow`), kept from startup. Only touched on the main thread.
    static WINDOW: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    /// Since when eframe has believed the shown window to be hidden.
    static STALE_SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Keeps the window to check later. Call once, while the app is created.
pub fn remember(cc: &eframe::CreationContext<'_>) {
    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let view = handle.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the handle is winit's live content view, and this runs on the main thread.
    let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, window] };
    WINDOW.with(|w| *w.borrow_mut() = window);
}

/// What the window itself says: whether it is shown (not hidden, not in the Dock), and
/// whether any of it can be seen.
fn window_state() -> Option<(bool, bool)> {
    WINDOW.with(|w| {
        let w = w.borrow();
        let window = w.as_deref()?;
        // SAFETY: plain NSWindow getters, on the main thread.
        unsafe {
            let visible: Bool = msg_send![window, isVisible];
            let miniaturized: Bool = msg_send![window, isMiniaturized];
            let occlusion: usize = msg_send![window, occlusionState];
            Some((
                visible.as_bool() && !miniaturized.as_bool(),
                occlusion & OCCLUSION_VISIBLE != 0,
            ))
        }
    })
}

/// Asks winit to read the window's occlusion again, as if macOS had said it changed.
/// winit's window delegate handles that by queueing an `Occluded` event with the window's
/// real state.
fn recheck_occlusion() {
    WINDOW.with(|w| {
        let w = w.borrow();
        let Some(window) = w.as_deref() else {
            return;
        };
        // SAFETY: on the main thread; the selector is checked before it is sent, and winit's
        // handler queues its event while another one is being handled.
        unsafe {
            let delegate: *mut AnyObject = msg_send![window, delegate];
            let Some(delegate) = delegate.as_ref() else {
                return;
            };
            let sel = sel!(windowDidChangeOcclusionState:);
            let handles: Bool = msg_send![delegate, respondsToSelector: sel];
            if handles.as_bool() {
                let none: *const AnyObject = std::ptr::null();
                let _: () = msg_send![delegate, windowDidChangeOcclusionState: none];
            }
        }
    });
}

/// Runs with every logic pass, on the main thread.
pub fn check(ctx: &egui::Context) {
    #[cfg(feature = "shot")]
    if std::env::var_os("RUSTTORRENT_SHOT_NO_GUARD").is_some() {
        return;
    }
    let Some((shown, can_be_seen)) = window_state() else {
        return;
    };
    let (minimized, occluded) = ctx.input(|i| {
        let v = i.viewport();
        (v.minimized == Some(true), v.occluded == Some(true))
    });
    let stale_minimized = shown && minimized;
    let stale_occluded = shown && can_be_seen && occluded;
    if !stale_minimized && !stale_occluded {
        STALE_SINCE.set(None);
        return;
    }
    let now = Instant::now();
    let since = STALE_SINCE.get().unwrap_or(now);
    if now.duration_since(since) < GRACE {
        STALE_SINCE.set(Some(since));
        // Come back when the grace is over, even if nothing else asks for a pass.
        ctx.request_repaint_after(GRACE - now.duration_since(since));
        return;
    }
    eprintln!(
        "The window is on screen but was taken for {}; painting it again.",
        if stale_minimized { "minimized" } else { "covered" }
    );
    if stale_minimized {
        // The window is not in the Dock, so this changes nothing on screen: it only puts
        // right egui-winit's note that it is.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    }
    if stale_occluded {
        recheck_occlusion();
    }
    ctx.request_repaint();
    // Should that not help, try again after another grace, not on every pass.
    STALE_SINCE.set(Some(now));
}

/// Testing only: `RUSTTORRENT_SHOT_MINIMIZE=1` makes the stale state this module is for. Two
/// seconds after start the window is minimized the way the close button does it, and two
/// seconds later brought back the way the Dock does it. Four seconds after that it reports
/// how many ui passes ran since: none means the window stayed frozen.
/// `RUSTTORRENT_SHOT_NO_GUARD=1` turns the guard off, to see the freeze.
#[cfg(feature = "shot")]
pub fn test_minimize(ctx: &egui::Context) {
    thread_local! {
        static START: Cell<Option<Instant>> = const { Cell::new(None) };
        static STEP: Cell<u8> = const { Cell::new(0) };
        static PASSES: Cell<u64> = const { Cell::new(0) };
    }
    if std::env::var_os("RUSTTORRENT_SHOT_MINIMIZE").is_none() || STEP.get() == 3 {
        return;
    }
    let start = START.get().unwrap_or_else(Instant::now);
    START.set(Some(start));
    let elapsed = start.elapsed();
    let passes = ctx.cumulative_pass_nr();
    if STEP.get() == 0 && elapsed >= Duration::from_secs(2) {
        eprintln!("test: minimizing");
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        STEP.set(1);
    } else if STEP.get() == 1 && elapsed >= Duration::from_secs(4) {
        eprintln!("test: bringing the window back as the Dock does");
        WINDOW.with(|w| {
            if let Some(window) = w.borrow().as_deref() {
                let none: *const AnyObject = std::ptr::null();
                // SAFETY: on the main thread, with the app's own window.
                unsafe {
                    let _: () = msg_send![window, deminiaturize: none];
                }
            }
        });
        PASSES.set(passes);
        STEP.set(2);
    } else if STEP.get() == 2 && elapsed >= Duration::from_secs(8) {
        let (minimized, occluded) = ctx.input(|i| (i.viewport().minimized, i.viewport().occluded));
        eprintln!(
            "test: {} ui passes since the window came back; eframe takes it for minimized {minimized:?}, covered {occluded:?}",
            passes - PASSES.get()
        );
        STEP.set(3);
        return;
    }
    ctx.request_repaint_after(Duration::from_millis(100));
}
