//! Speed graph, piece map, statistics and log windows, the column chooser,
//! the theme, and what happens when downloads finish. `app.rs` calls in here.
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use rusttorrent_core::comfort::HISTORY_SECS;
use rusttorrent_core::{format, ComfortSettings, PieceMap, Snapshot, SpeedHistory, State, Theme, WhenAllDone};

#[cfg(target_os = "macos")]
use crate::mac_extras as sys;

#[cfg(not(target_os = "macos"))]
mod sys {
    pub fn ask_for_notifications() {}
    pub fn notify(_title: &str, _body: &str) {}
    pub fn notification_problem() -> Option<String> {
        None
    }
    #[derive(Default)]
    pub struct Awake;
    impl Awake {
        pub fn hold(&mut self, _on: bool) {}
    }
}

/// Set while the light theme is showing, so colours can be made darker to stay readable.
static LIGHT: AtomicBool = AtomicBool::new(false);

/// Makes a colour darker when the light theme is showing.
pub fn ink(c: Color32) -> Color32 {
    if LIGHT.load(Ordering::Relaxed) {
        Color32::from_rgb(
            (c.r() as f32 * 0.72) as u8,
            (c.g() as f32 * 0.72) as u8,
            (c.b() as f32 * 0.72) as u8,
        )
    } else {
        c
    }
}

/// How long the sleep or shut-down countdown lasts.
const POWER_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Window state that is not about one torrent.
#[derive(Default)]
pub struct Extras {
    /// The newest finished download already told about.
    last_finished: u64,
    awake: sys::Awake,
    theme: Option<Theme>,
    asked: bool,
    closing: bool,
    /// The last "all downloads finished" count acted on.
    all_done: u64,
    /// Sleep or shut down at this time, unless cancelled.
    countdown: Option<(std::time::Instant, WhenAllDone)>,
    power_error: Option<String>,
    pub stats: bool,
    pub log: Option<LogView>,
    /// The look chosen in the open Settings window, shown before it is saved.
    pub preview_theme: Option<Theme>,
    /// A look just saved, shown until the settings carry it (they arrive a moment later).
    pub saved_theme: Option<Theme>,
    /// A window asked for while already open, to bring to the front.
    raise: Option<&'static str>,
}

impl Extras {
    /// The look saved last: one just saved, else the one in the settings.
    pub fn theme_saved(&self, snap: &Snapshot) -> Theme {
        self.saved_theme.unwrap_or(snap.settings.comfort.theme)
    }

    /// Set once "when all downloads finish: quit" has closed the window.
    pub fn closing(&self) -> bool {
        self.closing
    }

    /// Runs before each frame, and also while the window is hidden.
    pub fn logic(&mut self, ctx: &egui::Context, snap: &Snapshot) {
        let c = &snap.settings.comfort;
        // The look saved last is in the settings now.
        if self.saved_theme == Some(c.theme) {
            self.saved_theme = None;
        }
        let theme = shot_theme().or(self.preview_theme).unwrap_or(self.theme_saved(snap));
        if self.theme != Some(theme) {
            ctx.set_theme(match theme {
                Theme::Dark => egui::ThemePreference::Dark,
                Theme::Light => egui::ThemePreference::Light,
                Theme::System => egui::ThemePreference::System,
            });
            self.theme = Some(theme);
        }
        LIGHT.store(ctx.theme() == egui::Theme::Light, Ordering::Relaxed);
        if !snap.ready {
            return;
        }

        if c.notify_finished && !self.asked {
            sys::ask_for_notifications();
            self.asked = true;
        }
        let seen = self.last_finished;
        for f in snap.finished.iter().filter(|f| f.id > seen) {
            if c.notify_finished {
                sys::notify("Download finished", &f.name);
            }
            self.last_finished = self.last_finished.max(f.id);
        }

        let busy = snap.up_bps > 0
            || snap
                .torrents
                .iter()
                .any(|t| matches!(t.state, State::Downloading | State::FetchingInfo | State::Checking));
        self.awake.hold(c.keep_awake && busy);

        if snap.all_done > self.all_done {
            self.all_done = snap.all_done;
            match c.when_all_done {
                WhenAllDone::Nothing => {}
                WhenAllDone::Quit => {
                    if !self.closing {
                        self.closing = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                when => {
                    self.countdown = Some((std::time::Instant::now() + POWER_WAIT, when));
                    self.power_error = None;
                }
            }
        }
        if let Some((at, when)) = self.countdown {
            if std::time::Instant::now() >= at {
                self.countdown = None;
                self.power_error = rusttorrent_core::comfort::power(when).err();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
        }
    }

    /// Asks whether to sleep or shut down, with the seconds left.
    fn power_window(&mut self, ctx: &egui::Context) {
        if let Some(text) = self.power_error.clone() {
            let mut open = true;
            egui::Window::new("All downloads finished")
                .id(egui::Id::unique(POWER_ID))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(text);
                });
            if !open {
                self.power_error = None;
            }
        }
        let Some((at, when)) = self.countdown else {
            return;
        };
        let left = at.saturating_duration_since(std::time::Instant::now()).as_secs() + 1;
        let what = if when == WhenAllDone::Sleep {
            "go to sleep"
        } else {
            "shut down"
        };
        let computer = if cfg!(target_os = "macos") {
            "The Mac"
        } else {
            "The computer"
        };
        egui::Window::new("All downloads finished")
            .id(egui::Id::unique(COUNTDOWN_ID))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("{computer} will {what} in {left} seconds."));
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        self.countdown = None;
                    }
                    if ui.button("Now").clicked() {
                        self.countdown = Some((std::time::Instant::now(), when));
                    }
                });
            });
    }

    /// The statistics and log windows, when open.
    pub fn windows(&mut self, ctx: &egui::Context, snap: &Snapshot) {
        // Esc closes the window on top, unless a dialog or menu is open over it.
        let open = [
            (POWER_ID, self.power_error.is_some()),
            (COUNTDOWN_ID, self.countdown.is_some()),
        ];
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && !egui::Popup::is_any_open(ctx);
        if esc {
            let top = ctx.memory(|m| {
                m.layer_ids()
                    .filter(|l| open.iter().any(|&(id, on)| on && l.id == egui::Id::unique(id)))
                    .last()
            });
            // A window not drawn yet has no layer; close the newest of those then.
            let top = top.map(|l| l.id).or_else(|| {
                open.iter()
                    .rev()
                    .find(|(_, on)| *on)
                    .map(|(id, _)| egui::Id::unique(*id))
            });
            match top {
                Some(id) if id == egui::Id::unique(POWER_ID) => self.power_error = None,
                Some(id) if id == egui::Id::unique(COUNTDOWN_ID) => self.countdown = None,
                _ => {}
            }
        }
        self.power_window(ctx);
        let mut open_log = false;
        // The statistics and the log are windows of their own (Esc or the close button
        // shuts them), so they can be moved anywhere.
        let mut close_stats = false;
        if self.stats {
            let ((), close) = crate::window::show(
                ctx,
                STATS_ID,
                "Statistics",
                [[480.0, 450.0], [480.0, 420.0]],
                true,
                |ui| {
                    ui.label(RichText::new("Speed over the last 5 minutes").weak());
                    speed_graph(ui, &snap.speeds, Vec2::new(440.0, 140.0), true);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("↓ download").color(ink(DOWN)));
                        ui.label(RichText::new("↑ upload").color(ink(UP)));
                        ui.label(RichText::new("· dashed lines: peaks in these 5 minutes").weak().small());
                    });
                    ui.add_space(8.0);
                    ui.label(RichText::new("Since RustTorrent was started this time").weak());
                    egui::Grid::new("this_run")
                        .num_columns(2)
                        .spacing([24.0, 4.0])
                        .show(ui, |ui| {
                            let (d, u) = snap.run_peak;
                            for (k, v, c) in [("Peak download", d, DOWN), ("Peak upload", u, UP)] {
                                ui.label(RichText::new(k).weak());
                                ui.label(RichText::new(format::speed(v)).color(ink(c)));
                                ui.end_row();
                            }
                        });
                    ui.add_space(8.0);
                    ui.label(RichText::new("Since RustTorrent was first started").weak());
                    let a = &snap.all_time;
                    let running = a.running_secs + now().saturating_sub(snap.running_since);
                    egui::Grid::new("all_time")
                        .num_columns(2)
                        .spacing([24.0, 4.0])
                        .show(ui, |ui| {
                            let peak = |bps: u64, at: u64| {
                                if bps == 0 {
                                    "–".to_owned()
                                } else {
                                    format!("{}  ({})", format::speed(bps), rusttorrent_core::make::date_text(at))
                                }
                            };
                            for (k, v, c) in [
                                ("Downloaded", format::bytes(a.downloaded), None),
                                ("Uploaded", format::bytes(a.uploaded), None),
                                ("Ratio", format::ratio(a.uploaded, a.downloaded), None),
                                ("Peak download", peak(a.peak_down, a.peak_down_at), Some(DOWN)),
                                ("Peak upload", peak(a.peak_up, a.peak_up_at), Some(UP)),
                                ("Time running", format::duration(running), None),
                            ] {
                                ui.label(RichText::new(k).weak());
                                ui.label(match c {
                                    Some(c) => RichText::new(v).color(ink(c)),
                                    None => RichText::new(v),
                                });
                                ui.end_row();
                            }
                        });
                    ui.add_space(6.0);
                    if ui.button("Show log…").clicked() {
                        open_log = true;
                    }
                },
            );
            close_stats = close;
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        if close_stats {
            self.stats = false;
        }
        if open_log {
            self.open_log();
        }

        if let Some(id) = self.raise.take() {
            crate::window::focus(ctx, id);
        }
        if let Some(log) = &mut self.log {
            let ((), close) = crate::window::show(ctx, LOG_ID, "Log", [[680.0, 420.0], [360.0, 220.0]], true, |ui| {
                log.ui(ui)
            });
            if close {
                self.log = None;
            }
        }
    }

    /// Opens the statistics, or brings them to the front when they are open already.
    pub fn open_stats(&mut self) {
        if self.stats {
            self.raise = Some(STATS_ID);
        }
        self.stats = true;
    }

    /// Opens the log (read again), or brings it to the front when it is open already.
    pub fn open_log(&mut self) {
        if self.log.is_some() {
            self.raise = Some(LOG_ID);
        }
        let path = crate::DATA_DIR
            .get()
            .map(|d| d.join("rusttorrent.log"))
            .unwrap_or_default();
        self.log = Some(LogView::read(path));
    }
}

const POWER_ID: &str = "power-error-window";
const COUNTDOWN_ID: &str = "countdown-window";
const STATS_ID: &str = "stats-window";
const LOG_ID: &str = "log-window";

/// The end of the app's log file.
pub struct LogView {
    path: PathBuf,
    text: String,
}

/// How much of the end of the log is shown.
const LOG_TAIL: u64 = 64 * 1024;

impl LogView {
    fn read(path: PathBuf) -> Self {
        let text = tail(&path).unwrap_or_else(|e| format!("The log could not be read: {e}"));
        Self { path, text }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Reload").clicked() {
                *self = Self::read(std::mem::take(&mut self.path));
            }
            if ui.button(crate::app::REVEAL).clicked() {
                reveal_file(&self.path);
            }
            ui.add(egui::Label::new(RichText::new(self.path.display().to_string()).small().weak()).truncate());
        });
        ui.separator();
        egui::ScrollArea::both()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.text.is_empty() {
                    ui.label(RichText::new("Nothing has been logged yet.").weak());
                } else {
                    ui.add(egui::Label::new(RichText::new(&self.text).monospace().size(11.0)).extend());
                }
            });
    }
}

/// The last part of a file, starting at a whole line.
fn tail(path: &Path) -> std::io::Result<String> {
    let mut file = match std::fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        other => other?,
    };
    let len = file.metadata()?.len();
    let start = len.saturating_sub(LOG_TAIL);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = match (start > 0, text.find('\n')) {
        (true, Some(i)) => &text[i + 1..],
        _ => &text,
    };
    Ok(text.to_owned())
}

/// Shows a file in the file manager, selected if the system can do that.
fn reveal_file(path: &Path) {
    let mut command = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(path);
        c
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("explorer");
        c.arg(format!("/select,{}", path.display()));
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path.parent().unwrap_or(path));
        c
    };
    let _ = command.spawn();
}

const DOWN: Color32 = Color32::from_rgb(64, 156, 255);
const UP: Color32 = Color32::from_rgb(52, 199, 123);

/// Gives a widget drawn with glyphs or shapes a name VoiceOver can read.
pub fn name(response: &egui::Response, kind: egui::Role, text: impl Into<String>) {
    let text = text.into();
    response.widget_info(|| egui::WidgetInfo::labeled(kind, true, &text));
}

/// The highest download and the highest upload speed in a series, apart.
fn peaks(series: &[(u64, u64)]) -> (u64, u64) {
    series.iter().fold((0, 0), |(d, u), &(sd, su)| (d.max(sd), u.max(su)))
}

/// Download and upload speed over the last few minutes, newest on the right.
pub fn speed_graph(ui: &mut egui::Ui, speeds: &SpeedHistory, size: Vec2, labels: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if labels {
        // The toolbar's small graph is named by `sparkline`.
        response.widget_info(|| {
            let (down, up) = peaks(&speeds.series(now(), HISTORY_SECS));
            let text = if down.max(up) > 0 {
                format!(
                    "Speed graph, last 5 minutes. Peak download {}, peak upload {}.",
                    format::speed(down),
                    format::speed(up)
                )
            } else {
                "Speed graph, last 5 minutes. Idle.".to_owned()
            };
            egui::WidgetInfo::labeled(egui::Role::Image, true, text)
        });
    }
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.visuals();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, visuals.extreme_bg_color);
    let series = speeds.series(now(), HISTORY_SECS);
    let (peak_down, peak_up) = peaks(&series);
    let peak = peak_down.max(peak_up);
    // Leave a little room above the highest point.
    let top = peak.max(1024) as f32 * 1.15;
    let inner = rect.shrink(1.5);
    let last = series.len().saturating_sub(1).max(1) as f32;
    let at = |i: usize, v: u64| {
        Pos2::new(
            inner.left() + inner.width() * i as f32 / last,
            inner.bottom() - inner.height() * (v as f32 / top),
        )
    };
    let (down, up) = (ink(DOWN), ink(UP));

    // The area under the download line, then both lines.
    let mut mesh = egui::Mesh::default();
    let shade = down.gamma_multiply(0.25);
    for (i, &(d, _)) in series.iter().enumerate() {
        let p = at(i, d);
        mesh.colored_vertex(p, shade);
        mesh.colored_vertex(Pos2::new(p.x, inner.bottom()), shade);
        if i > 0 {
            let k = (i as u32) * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    let width = if labels { 1.5 } else { 1.0 };
    let line = |pick: fn(&(u64, u64)) -> u64| series.iter().enumerate().map(|(i, s)| at(i, pick(s))).collect();
    painter.add(Shape::line(line(|s| s.1), Stroke::new(width, up)));
    painter.add(Shape::line(line(|s| s.0), Stroke::new(width, down)));

    if labels {
        let font = egui::FontId::proportional(10.0);
        let weak = visuals.weak_text_color();
        let pad = Vec2::new(4.0, 2.0);
        // A dashed line at each direction's peak, in its colour.
        for (value, c) in [(peak_down, down), (peak_up, up)] {
            if value > 0 {
                let y = at(0, value).y;
                let dashes = Shape::dashed_line(
                    &[Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
                    Stroke::new(1.0, c.gamma_multiply(0.7)),
                    4.0,
                    3.0,
                );
                painter.extend(dashes);
            }
        }
        if peak > 0 {
            let down_text = format!("↓ peak {}", format::speed(peak_down));
            let galley = painter.layout_no_wrap(down_text, font.clone(), down);
            let width = galley.size().x;
            painter.galley(rect.left_top() + pad, galley, down);
            painter.text(
                rect.left_top() + pad + Vec2::new(width + 10.0, 0.0),
                egui::Align2::LEFT_TOP,
                format!("↑ peak {}", format::speed(peak_up)),
                font.clone(),
                up,
            );
        } else {
            painter.text(
                rect.left_top() + pad,
                egui::Align2::LEFT_TOP,
                "idle",
                font.clone(),
                weak,
            );
        }
        painter.text(
            rect.left_bottom() + Vec2::new(pad.x, -pad.y),
            egui::Align2::LEFT_BOTTOM,
            "5 min ago",
            font.clone(),
            weak,
        );
        painter.text(rect.right_bottom() - pad, egui::Align2::RIGHT_BOTTOM, "now", font, weak);
        let mid = inner.top() + inner.height() / 2.0;
        painter.hline(inner.x_range(), mid, Stroke::new(0.5, weak.gamma_multiply(0.4)));
    }
    response
}

/// The small graph in the toolbar. A click opens the statistics.
pub fn sparkline(ui: &mut egui::Ui, extras: &mut Extras, snap: &Snapshot) {
    let response = speed_graph(ui, &snap.speeds, Vec2::new(90.0, 20.0), false);
    name(
        &response,
        egui::Role::Button,
        format!(
            "Statistics. Down {}, up {}.",
            format::speed(snap.down_bps),
            format::speed(snap.up_bps)
        ),
    );
    if response
        .on_hover_text("Speed over the last 5 minutes. Click for statistics.")
        .clicked()
    {
        extras.stats = !extras.stats;
    }
    if snap.down_bps > 0 || snap.up_bps > 0 {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
}

/// The colour for pieces being downloaded right now.
fn active_color() -> Color32 {
    ink(Color32::from_rgb(255, 204, 0))
}

/// The colour for a part of the torrent that `count` connected peers have, out of the
/// most that have any one piece: red for none, orange for one, then green, stronger the
/// more peers have it.
fn availability_color(count: u8, most: u16, empty: Color32) -> Color32 {
    match count {
        0 => ink(Color32::from_rgb(240, 90, 90)),
        1 => ink(Color32::from_rgb(240, 140, 50)),
        n => {
            let most = most.max(2) as f32;
            // Log scale, so a few more peers still show when the most is large.
            let t = ((n as f32).ln() / most.ln()).clamp(0.0, 1.0);
            empty.lerp_to_gamma(ink(Color32::from_rgb(52, 199, 123)), 0.45 + 0.55 * t)
        }
    }
}

/// Paints cells left to right in `rect`, joining neighbours of the same colour.
fn paint_cells(painter: &egui::Painter, rect: Rect, colors: impl ExactSizeIterator<Item = Option<Color32>>) {
    let n = colors.len();
    if n == 0 {
        return;
    }
    let w = rect.width() / n as f32;
    let mut run: Option<(usize, Color32)> = None;
    let flush = |from: usize, to: usize, c: Color32| {
        let x = rect.left() + from as f32 * w..=rect.left() + to as f32 * w;
        painter.rect_filled(Rect::from_x_y_ranges(x, rect.y_range()), 0.0, c);
    };
    for (i, c) in colors.enumerate() {
        match (run, c) {
            (Some((_, rc)), Some(c)) if rc == c => {}
            _ => {
                if let Some((from, rc)) = run.take() {
                    flush(from, i, rc);
                }
                run = c.map(|c| (i, c));
            }
        }
    }
    if let Some((from, rc)) = run {
        flush(from, n, rc);
    }
}

/// The cell under the pointer, if it is over `rect` split into `cells` cells.
fn hovered_cell(response: &egui::Response, rect: Rect, cells: usize) -> Option<usize> {
    let pos = response.hover_pos()?;
    (cells > 0).then(|| (((pos.x - rect.left()) / rect.width() * cells as f32) as usize).min(cells - 1))
}

/// A small coloured square and its name, for a legend.
fn swatch(ui: &mut egui::Ui, c: Color32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, c);
    ui.label(RichText::new(text).small().weak());
}

/// What one cell of the map holds, for its tooltip.
fn cell_text(map: &PieceMap, c: usize) -> String {
    let r = rusttorrent_core::comfort::cell_range(c, map.pieces as usize, map.cells.len());
    let mut text = if r.len() == 1 {
        format!("Piece {} of {}", r.start + 1, map.pieces)
    } else {
        format!("Pieces {}–{} of {}", r.start + 1, r.end, map.pieces)
    };
    let done = map.cells.get(c).copied().unwrap_or(0) as u32 * 100 / 255;
    text.push_str(&format!("\n{done}% downloaded"));
    if map.active.get(c).copied().unwrap_or(false) {
        text.push_str(", downloading now");
    }
    if let Some(&a) = map.available.get(c) {
        text.push_str(&match a {
            0 => "\nSome pieces here are on no connected peer".to_owned(),
            1 => "\nEach piece here is on at least 1 connected peer".to_owned(),
            n => format!("\nEach piece here is on at least {n} connected peers"),
        });
    }
    text
}

/// The piece map: which parts are downloaded (and which are downloading now), and below
/// it how many connected peers have each part, with a legend and the swarm's copies.
pub fn piece_strip(ui: &mut egui::Ui, map: &PieceMap, fill: Color32) {
    const LABEL_W: f32 = 64.0;
    const H: f32 = 12.0;
    let empty = ui.visuals().extreme_bg_color;
    let n = map.cells.len();
    let done = if n == 0 {
        0
    } else {
        map.cells.iter().map(|&c| c as u64).sum::<u64>() * 100 / (n as u64 * 255)
    };
    let strip = |ui: &mut egui::Ui, label: &str| {
        ui.horizontal(|ui| {
            ui.add_sized([LABEL_W, H], egui::Label::new(RichText::new(label).small().weak()));
            let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), H), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, empty);
            (rect, response)
        })
        .inner
    };

    // Downloaded, with the pieces being fetched marked along the top edge.
    let (rect, response) = strip(ui, "Downloaded");
    name(
        &response,
        egui::Role::ProgressIndicator,
        format!("Pieces: {done}% of {} downloaded", map.pieces),
    );
    let painter = ui.painter_at(rect);
    paint_cells(
        &painter,
        rect,
        map.cells
            .iter()
            .map(|&v| (v > 0).then(|| empty.lerp_to_gamma(fill, v as f32 / 255.0))),
    );
    if map.active.len() == n {
        let top = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + 3.0));
        paint_cells(&painter, top, map.active.iter().map(|&a| a.then(active_color)));
    }
    if let Some(c) = hovered_cell(&response, rect, n) {
        response.on_hover_text(cell_text(map, c));
    }

    // How many connected peers have each part.
    if map.available.len() == n && n > 0 {
        let (rect, response) = strip(ui, "Peers have");
        // Cells hold different numbers of pieces, so weigh each by its pieces.
        let pieces = map.pieces as usize;
        let rare = map
            .available
            .iter()
            .enumerate()
            .filter(|&(_, &a)| a == 0)
            .map(|(c, _)| rusttorrent_core::comfort::cell_range(c, pieces, n).len())
            .sum::<usize>()
            * 100
            / pieces.max(1);
        name(
            &response,
            egui::Role::Image,
            format!("Availability: {rare}% of the torrent is on no connected peer"),
        );
        let painter = ui.painter_at(rect);
        paint_cells(
            &painter,
            rect,
            map.available
                .iter()
                .map(|&a| Some(availability_color(a, map.most, empty))),
        );
        if let Some(c) = hovered_cell(&response, rect, n) {
            response.on_hover_text(cell_text(map, c));
        }
    }

    // Legend and the swarm summary.
    ui.horizontal_wrapped(|ui| {
        ui.add_space(LABEL_W + ui.spacing().item_spacing.x);
        ui.spacing_mut().item_spacing.x = 4.0;
        swatch(ui, fill, "Done");
        ui.add_space(6.0);
        swatch(ui, active_color(), "Downloading now");
        ui.add_space(14.0);
        if map.available.is_empty() {
            ui.label(
                RichText::new("Peer availability shows while the torrent runs.")
                    .small()
                    .weak(),
            );
            return;
        }
        swatch(ui, availability_color(0, map.most, empty), "No peer");
        ui.add_space(6.0);
        swatch(ui, availability_color(1, map.most, empty), "1 peer");
        ui.add_space(6.0);
        swatch(ui, availability_color(255, map.most, empty), "Many");
        ui.add_space(14.0);
        if let Some(copies) = map.copies {
            let mut text = format!("{copies:.2} copies among connected peers");
            if map.missing > 0 {
                text.push_str(&format!(
                    " · {} needed {} on no peer",
                    map.missing,
                    if map.missing == 1 { "piece is" } else { "pieces are" }
                ));
            }
            let warn = map.missing > 0 || copies < 1.0;
            let rt = RichText::new(text).small();
            ui.label(if warn {
                rt.color(ink(Color32::from_rgb(240, 140, 50)))
            } else {
                rt.weak()
            })
            .on_hover_text(
                "Distributed copies: how many full copies of the torrent the connected peers \
                     hold together. Below 1, some pieces are on no connected peer and the download \
                     cannot finish until a peer that has them connects.",
            );
        }
    });
}

/// The columns of the torrent list that can be hidden.
pub const HIDEABLE: [&str; 8] = ["#", "Progress", "Size", "Down", "Up", "Time left", "Peers", "Ratio"];

pub fn is_hidden(hidden: &[String], name: &str) -> bool {
    HIDEABLE.contains(&name) && hidden.iter().any(|h| h == name)
}

/// The menu shown on a right-click on the list's header. Returns the new hidden columns.
pub fn columns_menu(ui: &mut egui::Ui, hidden: &[String]) -> Option<Vec<String>> {
    ui.label(RichText::new("Show columns").weak());
    let mut out = None;
    for name in HIDEABLE {
        let mut on = !is_hidden(hidden, name);
        if ui.checkbox(&mut on, name).clicked() {
            let mut list: Vec<String> = hidden.iter().filter(|h| *h != name).cloned().collect();
            if !on {
                list.push(name.to_owned());
            }
            out = Some(list);
        }
    }
    out
}

/// The "When downloads finish" page of the Settings window.
pub fn finished_page(ui: &mut egui::Ui, c: &mut ComfortSettings) {
    ui.label(RichText::new("When a download finishes").weak());
    if cfg!(target_os = "macos") {
        ui.checkbox(&mut c.notify_finished, "Show a notification");
        if let Some(problem) = sys::notification_problem().filter(|_| c.notify_finished) {
            ui.label(
                RichText::new(problem)
                    .small()
                    .color(ink(Color32::from_rgb(230, 170, 60))),
            );
        }
    }
    ui.horizontal(|ui| {
        ui.label("Run a program");
        ui.add(
            egui::TextEdit::singleline(&mut c.on_finish_program)
                .hint_text("/path/to/program")
                .desired_width(f32::INFINITY),
        );
    });
    ui.label(
        RichText::new("The torrent's name and folder are added at the end. Or put %N and %F where they should go.")
            .small()
            .weak(),
    );
    ui.add_space(10.0);
    ui.label(RichText::new("When all downloads finish").weak());
    ui.vertical(|ui| {
        ui.radio_value(&mut c.when_all_done, WhenAllDone::Nothing, "Do nothing");
        ui.radio_value(&mut c.when_all_done, WhenAllDone::Quit, "Quit RustTorrent");
        let computer = if cfg!(target_os = "macos") {
            "the Mac"
        } else {
            "the computer"
        };
        ui.radio_value(
            &mut c.when_all_done,
            WhenAllDone::Sleep,
            format!("Put {computer} to sleep"),
        );
        ui.radio_value(
            &mut c.when_all_done,
            WhenAllDone::ShutDown,
            format!("Shut {computer} down"),
        );
    });
    if matches!(c.when_all_done, WhenAllDone::Sleep | WhenAllDone::ShutDown) {
        ui.label(
            RichText::new("A 30-second countdown with a Cancel button comes first. Only downloads that finish after this is chosen count.")
                .small()
                .weak(),
        );
    }
}

/// The look and the system part of the "Appearance and system" page of the Settings window.
pub fn system_page(ui: &mut egui::Ui, c: &mut ComfortSettings) {
    if cfg!(target_os = "macos") {
        ui.checkbox(&mut c.keep_awake, "Keep the Mac awake while downloading or uploading");
        ui.checkbox(&mut c.menu_bar, "Show in the menu bar")
            .on_hover_text("Closing the window then keeps RustTorrent running in the menu bar, without a Dock icon.");
    }
    ui.add_space(10.0);
    ui.label(RichText::new("Look").weak());
    ui.horizontal(|ui| {
        ui.radio_value(&mut c.theme, Theme::System, "Same as the system");
        ui.radio_value(&mut c.theme, Theme::Dark, "Dark");
        ui.radio_value(&mut c.theme, Theme::Light, "Light");
    });
}

/// `RUSTTORRENT_SHOT_THEME=light|dark` picks the theme for a test picture.
#[cfg(feature = "shot")]
pub(crate) fn shot_theme() -> Option<Theme> {
    match std::env::var("RUSTTORRENT_SHOT_THEME").ok()?.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    }
}

#[cfg(not(feature = "shot"))]
pub(crate) fn shot_theme() -> Option<Theme> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns() {
        let hidden = vec!["Name".to_owned(), "Ratio".to_owned()];
        assert!(!is_hidden(&hidden, "Name"));
        assert!(is_hidden(&hidden, "Ratio"));
        assert!(!is_hidden(&hidden, "Peers"));
    }
}
