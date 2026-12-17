//! The look of the app in one place: text sizes, colours, spacing and the few widgets
//! every window shares. `docs/visual-design.md` says when to use each; nothing else in
//! the app picks a colour, a text size or a spacing number of its own.

// Helpers are adopted screen by screen (docs/visual-design-plan.md); the last phase
// removes this.
#![allow(dead_code)]

use eframe::egui::{self, Color32, FontId, Rect, RichText, Sense, TextStyle, Vec2};
use rusttorrent_core::State;

/// Spacing steps. Use only these.
pub mod space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

/// The width of the label column when several grids in one window must line up.
pub const LABEL_W: f32 = 180.0;
/// The corner radius of painted strips, graph backgrounds and legend swatches.
pub const RADIUS_PAINT: f32 = 3.0;
/// The corner radius of a progress bar (the same as egui's widgets).
const RADIUS_BAR: f32 = 4.0;

/// Dialog widths: confirmations, forms, lists.
pub const DIALOG_S: f32 = 380.0;
pub const DIALOG_M: f32 = 480.0;
pub const DIALOG_L: f32 = 560.0;

/// Grid spacing for a form (labels and controls) and for read-only facts.
pub const FORM_GRID: [f32; 2] = [12.0, 8.0];
pub const FACTS_GRID: [f32; 2] = [24.0, 6.0];

/// Text sizes.
pub mod size {
    pub const TITLE: f32 = 18.0;
    pub const SECTION: f32 = 15.0;
    pub const BODY: f32 = 13.0;
    pub const CAPTION: f32 = 11.0;
    pub const MONO: f32 = 12.0;
}

/// The text style of a heading for a part of a page.
pub fn section_style() -> TextStyle {
    TextStyle::Name("Section".into())
}

/// Fonts for text drawn with a painter (graphs, the piece map).
pub mod font {
    use super::*;
    pub fn caption() -> FontId {
        FontId::proportional(size::CAPTION)
    }
}

/// What colours mean. One set per theme.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// The app's blue: selection, links, the primary button. Also "in progress".
    pub accent: Color32,
    /// Something failed or is blocked.
    pub danger: Color32,
    /// Works, but the user should know.
    pub warning: Color32,
    /// Done or healthy.
    pub success: Color32,
    /// Working on its own; wait.
    pub busy: Color32,
    /// Stopped by the user.
    pub neutral: Color32,
    /// Waiting its turn.
    pub queued: Color32,
    /// Finished, not seeding.
    pub complete: Color32,
    /// Happening right now. Fills only, never text.
    pub highlight: Color32,
}

impl Palette {
    /// In progress; the download direction.
    pub fn info(&self) -> Color32 {
        self.accent
    }
    pub fn down(&self) -> Color32 {
        self.accent
    }
    pub fn up(&self) -> Color32 {
        self.success
    }
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const DARK: Palette = Palette {
    accent: hex(0x409CFF),
    danger: hex(0xF05A5A),
    warning: hex(0xF08C32),
    success: hex(0x34C77B),
    busy: hex(0xE6AA3C),
    neutral: hex(0x96969E),
    queued: hex(0xAA8CEB),
    complete: hex(0x78C8BE),
    highlight: hex(0xFFCC00),
};

pub const LIGHT: Palette = Palette {
    accent: hex(0x1F6FD1),
    danger: hex(0xC9372C),
    warning: hex(0xAD5600),
    success: hex(0x1B7F48),
    busy: hex(0x9A6400),
    neutral: hex(0x6B6B73),
    queued: hex(0x7A55C9),
    complete: hex(0x257A72),
    highlight: hex(0xB07F00),
};

/// Selection fill and text, per theme.
const SELECTION_DARK: (Color32, Color32) = (hex(0x1F4F85), hex(0xFFFFFF));
const SELECTION_LIGHT: (Color32, Color32) = (hex(0xCFE3FF), hex(0x0B3D7A));

/// The palette for these visuals.
pub fn palette_of(visuals: &egui::Visuals) -> &'static Palette {
    if visuals.dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

/// The palette for the theme `ui` is drawn in.
pub fn palette(ui: &egui::Ui) -> &'static Palette {
    palette_of(ui.visuals())
}

/// The colour of a torrent state.
pub fn state_color_of(p: &Palette, state: State) -> Color32 {
    match state {
        State::Downloading => p.info(),
        State::Seeding => p.success,
        State::Paused => p.neutral,
        State::Queued | State::Scheduled => p.queued,
        State::FetchingInfo | State::Checking | State::Moving => p.busy,
        State::Completed => p.complete,
        State::Blocked | State::Error => p.danger,
    }
}

pub fn state_color(ui: &egui::Ui, state: State) -> Color32 {
    state_color_of(palette(ui), state)
}

/// A fill for a background that carries a role's colour: the role at 15 % over the panel.
pub fn tint(ui: &egui::Ui, c: Color32) -> Color32 {
    ui.visuals().panel_fill.lerp_to_gamma(c, 0.15)
}

/// Sets text sizes and selection colours for both themes. Call once at start.
pub fn install(ctx: &egui::Context) {
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            use egui::FontFamily::{Monospace, Proportional};
            style.text_styles = [
                (TextStyle::Small, FontId::new(size::CAPTION, Proportional)),
                (TextStyle::Body, FontId::new(size::BODY, Proportional)),
                (TextStyle::Button, FontId::new(size::BODY, Proportional)),
                (TextStyle::Heading, FontId::new(size::TITLE, Proportional)),
                (TextStyle::Monospace, FontId::new(size::MONO, Monospace)),
                (section_style(), FontId::new(size::SECTION, Proportional)),
            ]
            .into();
            let (p, (fill, text)) = match theme {
                egui::Theme::Dark => (&DARK, SELECTION_DARK),
                egui::Theme::Light => (&LIGHT, SELECTION_LIGHT),
            };
            style.visuals.selection.bg_fill = fill;
            style.visuals.selection.stroke = egui::Stroke::new(1.0, text);
            style.visuals.hyperlink_color = p.accent;
            style.visuals.error_fg_color = p.danger;
            style.visuals.warn_fg_color = p.warning;
        });
    }
}

// Text.

/// A page title (Settings pages, the start-failure screen).
pub fn title(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.label(RichText::new(text).text_style(TextStyle::Heading).strong())
}

/// A heading for a part of a page or dialog, with room above it.
pub fn section(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add_space(space::L);
    ui.label(section_heading(text));
    ui.add_space(space::XS);
}

/// The text of a section heading, for places that lay it out themselves.
pub fn section_heading(text: impl Into<String>) -> RichText {
    RichText::new(text).text_style(section_style()).strong()
}

/// A small heading over a list (sidebar groups, the Settings page list).
pub fn group_label(text: impl Into<String>) -> RichText {
    RichText::new(text).weak()
}

/// Help text under a control.
pub fn note(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.label(RichText::new(text).small().weak())
}

/// An error about the control above it.
pub fn error_note(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    let c = palette(ui).danger;
    ui.label(RichText::new(text).small().color(c))
}

/// A warning about the control above it.
pub fn warning_note(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    let c = palette(ui).warning;
    ui.label(RichText::new(text).small().color(c))
}

/// What an empty list or panel shows: weak, centred across, 24 below the top. Takes only
/// the height of its text, so it also fits in a dialog that sizes itself to its contents.
pub fn empty(ui: &mut egui::Ui, text: impl Into<String>) {
    let text = text.into();
    ui.add_space(space::XL);
    ui.vertical_centered(|ui| {
        ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
    });
    ui.add_space(space::XL);
}

// Buttons.

/// The one main action of a window: accent fill, white text.
///
/// Filled buttons take the light theme's deeper blue and red in both themes: white text
/// on the dark theme's brighter ones is too faint.
pub fn primary_button(_ui: &egui::Ui, text: impl Into<String>) -> egui::Button<'static> {
    filled_button(LIGHT.accent, text)
}

/// A main action that deletes: danger fill, white text.
pub fn danger_button(_ui: &egui::Ui, text: impl Into<String>) -> egui::Button<'static> {
    filled_button(LIGHT.danger, text)
}

fn filled_button(fill: Color32, text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(Color32::WHITE)).fill(fill)
}

/// The buttons at the bottom of a dialog: right aligned, so add the primary button first
/// (it ends up rightmost), then Cancel, then any message about why the primary is off.
pub fn button_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(space::M);
    // Top-aligned, so the row is only as tall as its buttons: centred, it would take
    // all the height left, and a dialog (which sizes itself to its contents) could
    // never shrink.
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), add).inner
}

/// A dialog's button row with extra actions ("+ Add feed") at its left end: `left` adds
/// those left to right, then `right` adds the buttons as in [`button_row`].
pub fn button_row_with<L, R>(
    ui: &mut egui::Ui,
    left: impl FnOnce(&mut egui::Ui) -> L,
    right: impl FnOnce(&mut egui::Ui) -> R,
) -> (L, R) {
    ui.add_space(space::M);
    // A horizontal row is as tall as one control, so the right part, top aligned, stays
    // that tall too.
    ui.horizontal(|ui| {
        let l = left(ui);
        let r = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Min), right)
            .inner;
        (l, r)
    })
    .inner
}

// Banners.

/// A full-width notice for a problem that affects the whole window, in a role's colour,
/// with an optional button at the right. Returns whether the button was clicked.
pub fn banner(ui: &mut egui::Ui, role: Color32, text: impl Into<String>, action: Option<&str>) -> bool {
    let text = text.into();
    let mut clicked = false;
    egui::Frame::new()
        .fill(tint(ui, role))
        .inner_margin(egui::Margin::symmetric(space::L as i8, space::S as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(action) = action {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        clicked = ui.button(action).clicked();
                        ui.add(egui::Label::new(text).wrap());
                    });
                } else {
                    ui.add(egui::Label::new(text).wrap());
                }
            });
        });
    clicked
}

// Progress.

/// A progress bar `height` high filling the width, in `fill`, with `text` in the middle.
/// The fill is cut to the track, so a small fraction shows as a sliver. The text is drawn
/// in the strong text colour over the track and in white or near-black, whichever reads
/// better, over the fill, so it is readable wherever the edge of the fill falls.
pub fn progress(ui: &mut egui::Ui, fraction: f32, fill: Color32, height: f32, text: Option<String>) -> egui::Response {
    let fraction = if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let spoken = text.clone().unwrap_or_else(|| format!("{:.0}%", fraction * 100.0));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, &spoken));
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let painter = ui.painter();
        let clip = painter.clip_rect();
        let edge = rect.left() + rect.width() * fraction;
        let done = Rect::from_min_max(rect.min, egui::pos2(edge, rect.bottom()));
        let rest = Rect::from_min_max(egui::pos2(edge, rect.top()), rect.max);
        // The inset colour is white in the light theme: a thin border keeps the track
        // visible on a white row.
        let border = visuals.widgets.noninteractive.bg_stroke;
        painter.rect(
            rect,
            RADIUS_BAR,
            visuals.extreme_bg_color,
            border,
            egui::StrokeKind::Inside,
        );
        if fraction > 0.0 {
            painter
                .with_clip_rect(done.intersect(clip))
                .rect_filled(rect, RADIUS_BAR, fill);
        }
        if let Some(text) = text {
            let galley = painter.layout_no_wrap(text, font::caption(), Color32::PLACEHOLDER);
            let pos = rect.center() - galley.size() / 2.0;
            let on_track = visuals.strong_text_color();
            painter
                .with_clip_rect(rest.intersect(clip))
                .galley(pos, galley.clone(), on_track);
            if fraction > 0.0 {
                painter
                    .with_clip_rect(done.intersect(clip))
                    .galley(pos, galley, text_on(fill));
            }
        }
    }
    response
}

/// Text over a coloured fill: white or near-black, whichever contrasts more with it.
pub fn text_on(fill: Color32) -> Color32 {
    const DARK_TEXT: Color32 = hex(0x141414);
    if contrast(Color32::WHITE, fill) >= contrast(DARK_TEXT, fill) {
        Color32::WHITE
    } else {
        DARK_TEXT
    }
}

/// Relative luminance (WCAG).
fn luminance(c: Color32) -> f64 {
    let lin = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// Contrast ratio between two colours (WCAG), 1 to 21.
fn contrast(a: Color32, b: Color32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(p: &Palette, backgrounds: [Color32; 2]) {
        let text = [
            ("accent", p.accent),
            ("danger", p.danger),
            ("warning", p.warning),
            ("success", p.success),
            ("busy", p.busy),
            ("neutral", p.neutral),
            ("queued", p.queued),
            ("complete", p.complete),
        ];
        for bg in backgrounds {
            for (name, c) in text {
                let r = contrast(c, bg);
                assert!(r >= 4.5, "{name} {c:?} on {bg:?}: {r:.2}");
            }
            let r = contrast(p.highlight, bg);
            assert!(r >= 3.0, "highlight on {bg:?}: {r:.2}");
        }
    }

    #[test]
    fn dark_colours_are_readable() {
        let v = egui::Visuals::dark();
        check(&DARK, [v.panel_fill, v.extreme_bg_color]);
        assert!(contrast(SELECTION_DARK.1, SELECTION_DARK.0) >= 4.5);
    }

    #[test]
    fn light_colours_are_readable() {
        let v = egui::Visuals::light();
        check(&LIGHT, [v.panel_fill, v.extreme_bg_color]);
        assert!(contrast(SELECTION_LIGHT.1, SELECTION_LIGHT.0) >= 4.5);
        // Normal text stays readable on a selected row.
        assert!(contrast(v.text_color(), SELECTION_LIGHT.0) >= 4.5);
    }

    #[test]
    fn progress_text_is_readable_on_every_fill() {
        for p in [&DARK, &LIGHT] {
            for c in [
                p.accent, p.danger, p.warning, p.success, p.busy, p.neutral, p.queued, p.complete,
            ] {
                let r = contrast(text_on(c), c);
                assert!(r >= 3.0, "text on {c:?}: {r:.2}");
            }
        }
    }

    #[test]
    fn filled_buttons_are_readable() {
        for fill in [LIGHT.accent, LIGHT.danger] {
            assert!(contrast(Color32::WHITE, fill) >= 4.5, "white on {fill:?}");
        }
    }
}
