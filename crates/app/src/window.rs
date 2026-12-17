//! Windows of their own (native windows) for settings, dialogs, statistics and the log, so
//! they can be moved anywhere on screen, past the edges of the main window.

use eframe::egui;

/// The margin of a padded window, on each side.
const MARGIN: f32 = crate::theme::space::L;

/// How a window is sized.
struct Size {
    /// The size it opens at (width, height).
    size: [f32; 2],
    min: [f32; 2],
    resizable: bool,
    /// The usual margin around the contents; without it they get the whole window.
    padded: bool,
}

/// Draws `body` in a native window called `title`, first placed over the middle of the
/// main window. Returns what `body` returned and whether the window asked to close: its
/// close button, or Esc while no menu is open. `padded` puts the usual margin around
/// `body`; without it `body` gets the whole window, to lay panels out itself.
///
/// The window stays open for as long as this is called each frame. `body` may be run
/// more than once in a frame, as egui sometimes draws a pass again (without the input
/// events, so a click is seen once).
pub fn show<T>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    [size, min]: [[f32; 2]; 2],
    padded: bool,
    body: impl FnMut(&mut egui::Ui) -> T,
) -> (T, bool) {
    let size = Size {
        size,
        min,
        resizable: true,
        padded,
    };
    native(ctx, id, title, size, body)
}

/// A dialog: a window with room for contents `width` wide, whose height follows the
/// contents, as tall as they need. Otherwise as [`show`].
pub fn dialog<T>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    width: f32,
    mut body: impl FnMut(&mut egui::Ui) -> T,
) -> (T, bool) {
    // The height the contents took last frame (a guess before the first).
    let key = egui::Id::unique(("window-height", id));
    let height = ctx.data(|d| d.get_temp::<f32>(key)).unwrap_or(160.0);
    // The margin of a padded window on each side.
    let width = width + 2.0 * MARGIN;
    let size = Size {
        size: [width, height],
        min: [width, 60.0],
        resizable: false,
        padded: true,
    };
    native(ctx, id, title, size, |ui| {
        // Measured in a scope of its own: the panel around it always fills the window.
        let inner = ui.scope(&mut body);
        let out = inner.inner;
        let used = (inner.response.rect.height() + 2.0 * MARGIN).ceil();
        if (used - height).abs() >= 1.0 {
            // Changing the size the window is asked for resizes it.
            ui.ctx().data_mut(|d| d.insert_temp(key, used));
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        out
    })
}

fn native<T>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    size: Size,
    mut body: impl FnMut(&mut egui::Ui) -> T,
) -> (T, bool) {
    let viewport = egui::ViewportId::from_hash_of(id);
    let pos = place(ctx, id, size.size);
    let builder = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size.size)
        .with_min_inner_size(size.min)
        .with_resizable(size.resizable)
        .with_position(pos);
    ctx.show_viewport_immediate(viewport, builder, |ui, class| {
        let ctx = ui.ctx().clone();
        // The main window's input hook does not run for other windows.
        #[cfg(target_os = "macos")]
        ctx.input_mut(|i| crate::mac::clipboard_keys(&mut i.events));
        let out = if class == egui::ViewportClass::EmbeddedWindow {
            // Without native windows (test pictures) it is drawn inside the main one,
            // whose own margin makes up part of the padding.
            let pad = if size.padded { MARGIN } else { 0.0 };
            let [w, h] = [size.size[0] - 2.0 * pad, size.size[1] - 2.0 * pad];
            let own = ui.style().spacing.window_margin.left as f32;
            let frame = egui::Frame::new().inner_margin((pad - own).max(0.0) as i8);
            frame
                .show(ui, |ui| {
                    ui.set_min_width(w);
                    ui.set_max_width(w);
                    if size.resizable {
                        ui.set_min_height(h);
                        ui.set_max_height(h);
                    }
                    body(ui)
                })
                .inner
        } else if size.padded {
            let frame = egui::Frame::central_panel(ui.style()).inner_margin(MARGIN as i8);
            egui::CentralPanel::default().frame(frame).show(ui, &mut body).inner
        } else {
            egui::CentralPanel::no_frame().show(ui, &mut body).inner
        };
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !egui::Popup::is_any_open(&ctx);
        let close = esc || ctx.input(|i| i.viewport().close_requested());
        #[cfg(target_os = "macos")]
        crate::mac::copy_out(&ctx);
        (out, close)
    })
}

/// Where the window goes: over the middle of the main window when it opens, then left
/// alone, so moving the main window leaves this one where the user put it. A window not
/// shown in the last frame opens over the main window again.
fn place(ctx: &egui::Context, id: &str, size: [f32; 2]) -> egui::Pos2 {
    let key = egui::Id::unique(("window-place", id));
    let pass = ctx.cumulative_pass_nr();
    let kept = ctx.data(|d| d.get_temp::<(egui::Pos2, u64)>(key));
    let pos = match kept {
        Some((pos, last)) if last + 1 >= pass => pos,
        _ => match ctx.input(|i| i.viewport().outer_rect) {
            Some(main) => (main.center() - egui::vec2(size[0], size[1]) / 2.0).max(egui::Pos2::ZERO),
            None => egui::pos2(120.0, 120.0),
        },
    };
    ctx.data_mut(|d| d.insert_temp(key, (pos, pass)));
    pos
}

/// Brings the window to the front, if open.
pub fn focus(ctx: &egui::Context, id: &str) {
    ctx.send_viewport_cmd_to(egui::ViewportId::from_hash_of(id), egui::ViewportCommand::Focus);
}
