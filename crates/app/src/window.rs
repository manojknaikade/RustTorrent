//! Windows of their own (native windows) for the settings, statistics and log, so they can
//! be moved anywhere on screen, past the edges of the main window.

use eframe::egui;

/// Draws `body` in a native window called `title`, first placed over the middle of the
/// main window. Returns what `body` returned and whether the window asked to close: its
/// close button, or Esc while no menu is open. `padded` puts the usual margin around
/// `body`; without it `body` gets the whole window, to lay panels out itself.
///
/// The window stays open for as long as this is called each frame. `body` may be run
/// more than once in a frame, as egui sometimes draws a pass again.
pub fn show<T>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    [size, min_size]: [[f32; 2]; 2],
    padded: bool,
    mut body: impl FnMut(&mut egui::Ui) -> T,
) -> (T, bool) {
    let viewport = egui::ViewportId::from_hash_of(id);
    // Where it first goes: over the middle of the main window, worked out once so moving
    // the main window afterwards leaves this one where the user put it.
    let place = egui::Id::unique(("window-place", id));
    let pos = ctx.data_mut(|d| d.get_temp::<egui::Pos2>(place)).unwrap_or_else(|| {
        let main = ctx.input(|i| i.viewport().outer_rect);
        let pos = match main {
            Some(r) => (r.center() - egui::vec2(size[0], size[1]) / 2.0).max(egui::Pos2::ZERO),
            None => egui::pos2(120.0, 120.0),
        };
        ctx.data_mut(|d| d.insert_temp(place, pos));
        pos
    });
    let builder = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_min_inner_size(min_size)
        .with_position(pos);
    let (out, close) = ctx.show_viewport_immediate(viewport, builder, |ui, class| {
        let ctx = ui.ctx().clone();
        // The main window's input hook does not run for other windows.
        #[cfg(target_os = "macos")]
        ctx.input_mut(|i| crate::mac::clipboard_keys(&mut i.events));
        let out = if class == egui::ViewportClass::EmbeddedWindow {
            // Without native windows (test pictures) it is drawn inside the main one.
            ui.set_min_size(size.into());
            ui.set_max_size(size.into());
            body(ui)
        } else if padded {
            egui::CentralPanel::default().show(ui, &mut body).inner
        } else {
            egui::CentralPanel::no_frame().show(ui, &mut body).inner
        };
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !egui::Popup::is_any_open(&ctx);
        let close = esc || ctx.input(|i| i.viewport().close_requested());
        #[cfg(target_os = "macos")]
        crate::mac::copy_out(&ctx);
        (out, close)
    });
    (out, close)
}

/// Forgets where the window was, so it opens over the main window again next time.
pub fn forget(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| d.remove::<egui::Pos2>(egui::Id::unique(("window-place", id))));
}

/// Brings the window to the front, if open.
pub fn focus(ctx: &egui::Context, id: &str) {
    ctx.send_viewport_cmd_to(egui::ViewportId::from_hash_of(id), egui::ViewportCommand::Focus);
}
