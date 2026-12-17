//! The Settings window: pages listed on the left under a few headings, the chosen page on
//! the right, and Save and Cancel below it. It is a window of its own, so it can be moved
//! anywhere on screen. Folders change at once; everything else waits for Save.
use eframe::egui::{self, RichText};
use rusttorrent_core::limits::ENGINE_PEERS;
use rusttorrent_core::store::WatchFolder;
use rusttorrent_core::{import, Command, Core, Schedule, Snapshot};

use super::names_in_use;
use crate::theme::{self, note, section};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Page {
    Saving,
    Categories,
    Adding,
    Speed,
    Queue,
    Network,
    Remote,
    Finished,
    Appearance,
    About,
}

/// The pages, grouped under their headings, in the order the list shows them.
const GROUPS: &[(&str, &[(Page, &str)])] = &[
    (
        "General",
        &[
            (Page::Saving, "Saving"),
            (Page::Categories, "Categories"),
            (Page::Adding, "Adding torrents"),
        ],
    ),
    (
        "Transfers",
        &[(Page::Speed, "Speed and schedule"), (Page::Queue, "Queue and seeding")],
    ),
    (
        "Connection",
        &[(Page::Network, "Network"), (Page::Remote, "Remote control")],
    ),
    (
        "RustTorrent",
        &[
            (Page::Finished, "When downloads finish"),
            (Page::Appearance, "Appearance and system"),
            (Page::About, "About"),
        ],
    ),
];

fn title(page: Page) -> &'static str {
    GROUPS
        .iter()
        .flat_map(|(_, pages)| pages.iter())
        .find(|(p, _)| *p == page)
        .map_or("", |(_, name)| name)
}

pub(super) const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Hour and minute boxes for a time kept as minutes after midnight.
pub(super) fn time_edit(ui: &mut egui::Ui, min: &mut u16) {
    let (mut h, mut m) = (*min / 60, *min % 60);
    ui.add(
        egui::DragValue::new(&mut h)
            .range(0..=23)
            .speed(0.1)
            .custom_formatter(|v, _| format!("{v:02}")),
    );
    ui.label(":");
    ui.add(
        egui::DragValue::new(&mut m)
            .range(0..=59)
            .speed(0.2)
            .custom_formatter(|v, _| format!("{v:02}")),
    );
    *min = h * 60 + m;
}

pub(super) struct SettingsDialog {
    page: Page,
    down_kib: u32,
    up_kib: u32,
    max_downloads: u32,
    /// Peers each torrent may be connected to at once. 0 uses the engine's own number.
    peers_per_torrent: u32,
    /// The number when the dialog opened: only a change made here is sent, so a number
    /// set meanwhile in the Limits window is not put back.
    peers_opened: u32,
    ratio_on: bool,
    /// The ratio itself (1.5), not the percent the core stores.
    ratio: f32,
    schedule: Schedule,
    /// Watch folders, each with its category ("" for none).
    watch_dirs: Vec<(std::path::PathBuf, String)>,
    /// The one network interface to use, or `None` for any.
    interface: Option<String>,
    remote_on: bool,
    remote_port: u16,
    remote_lan: bool,
    /// A new password for remote control. Empty keeps the one already set.
    remote_password: String,
    /// The apps macOS opens magnet links and `.torrent` files with.
    #[cfg(target_os = "macos")]
    handlers: crate::mac::Handlers,
    /// Why making RustTorrent their default failed, if it did.
    #[cfg(target_os = "macos")]
    default_app_problem: Option<String>,
    ask_before_add: bool,
    /// Pause downloads when less than this many MiB is free. 0 is off.
    keep_free_mib: u64,
    network: crate::network::Form,
    comfort: rusttorrent_core::ComfortSettings,
    remote_https: bool,
}

impl SettingsDialog {
    pub(super) fn of(s: &rusttorrent_core::Settings) -> Self {
        Self {
            page: first_page(),
            down_kib: s.down_limit_kib,
            up_kib: s.up_limit_kib,
            max_downloads: s.max_downloads,
            peers_per_torrent: s.limits.peers_per_torrent,
            peers_opened: s.limits.peers_per_torrent,
            ratio_on: s.ratio_limit_pct > 0,
            ratio: if s.ratio_limit_pct > 0 {
                s.ratio_limit_pct as f32 / 100.0
            } else {
                1.0
            },
            schedule: s.schedule,
            watch_dirs: (s.watch_dirs.iter())
                .map(|w| (w.dir.clone(), w.category.clone().unwrap_or_default()))
                .collect(),
            interface: s.bind_interface.clone(),
            remote_on: s.remote.enabled,
            remote_port: s.remote.port,
            remote_lan: s.remote.lan,
            remote_password: String::new(),
            #[cfg(target_os = "macos")]
            handlers: crate::mac::handlers(),
            #[cfg(target_os = "macos")]
            default_app_problem: None,
            ask_before_add: s.ask_before_add,
            keep_free_mib: s.keep_free_mib,
            network: crate::network::Form::of(&s.network),
            comfort: s.comfort.clone(),
            remote_https: s.remote.https,
        }
    }

    /// The look chosen in the window, shown at once though not saved yet.
    pub(super) fn theme(&self) -> rusttorrent_core::Theme {
        self.comfort.theme
    }

    pub(super) fn set_theme(&mut self, theme: rusttorrent_core::Theme) {
        self.comfort.theme = theme;
    }

    /// What in the remote-control settings stops them from being saved.
    fn remote_problem(&self, snap: &Snapshot) -> Option<&'static str> {
        let typed = self.remote_password.chars().count();
        if typed > 0 && typed < rusttorrent_core::remote::MIN_PASSWORD {
            Some("The password needs at least 8 characters.")
        } else if self.remote_on && !snap.settings.remote.has_password() && typed == 0 {
            Some("Remote control needs a password.")
        } else {
            None
        }
    }

    /// The pages with something that stops saving, and the first such problem.
    fn problems(&self, snap: &Snapshot) -> (Vec<Page>, Option<&'static str>) {
        let found = [
            (Page::Remote, self.remote_problem(snap)),
            (Page::Network, self.network.problem(self.interface.as_deref())),
        ];
        let pages = found
            .iter()
            .filter(|(_, p)| p.is_some())
            .map(|(page, _)| *page)
            .collect();
        (pages, found.into_iter().find_map(|(_, p)| p))
    }
}

/// The page shown when the window opens. Test pictures can ask for one with
/// `RUSTTORRENT_SHOT_PAGE` (the words in the list, such as "Network").
fn first_page() -> Page {
    #[cfg(feature = "shot")]
    if let Ok(wanted) = std::env::var("RUSTTORRENT_SHOT_PAGE") {
        let pages = GROUPS.iter().flat_map(|(_, pages)| pages.iter());
        if let Some((page, _)) = pages.clone().find(|(_, name)| name.eq_ignore_ascii_case(&wanted)) {
            return *page;
        }
    }
    Page::Saving
}

/// What the window asks of the rest of the app this frame.
#[derive(Default)]
pub(super) struct Outcome {
    pub close: bool,
    /// Closed by Save (`close` is set too).
    pub saved: bool,
    pub open_stats: bool,
    pub open_log: bool,
}

const ID: &str = "settings-window";

/// Brings the window to the front when it is already open.
pub(super) fn focus(ctx: &egui::Context) {
    crate::window::focus(ctx, ID);
}

pub(super) fn show(dialog: &mut SettingsDialog, ctx: &egui::Context, core: &Core, snap: &Snapshot) -> Outcome {
    let size = [[760.0, 560.0], [620.0, 400.0]];
    let (mut out, close) = crate::window::show(ctx, ID, "Settings", size, false, |ui| body(ui, dialog, core, snap));
    out.close |= close;
    out
}

fn body(ui: &mut egui::Ui, d: &mut SettingsDialog, core: &Core, snap: &Snapshot) -> Outcome {
    let mut out = Outcome::default();
    let (bad, problem) = d.problems(snap);
    let red = crate::theme::palette(ui).danger;

    let nav = egui::Frame::side_top_panel(ui.style()).inner_margin(theme::space::M as i8);
    egui::Panel::left("settings-pages")
        .resizable(false)
        .exact_size(200.0)
        .frame(nav)
        .show(ui, |ui| {
            // Scrolls when the window is shorter than the list.
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (group, pages) in GROUPS {
                    // Normal-size text with room around it: small capitals read as cramped.
                    ui.horizontal(|ui| {
                        // Lines the group name up with the text of the page buttons below it.
                        ui.add_space(ui.spacing().button_padding.x);
                        ui.label(theme::group_label(*group));
                    });
                    ui.add_space(theme::space::XS);
                    for &(page, name) in *pages {
                        let mut button = egui::Button::selectable(d.page == page, name)
                            .min_size(egui::vec2(ui.available_width(), 28.0));
                        if bad.contains(&page) {
                            button = button.right_text(RichText::new("!").strong().color(red));
                        } else {
                            button = button.right_text("");
                        }
                        if ui.add(button).clicked() {
                            d.page = page;
                        }
                    }
                    ui.add_space(theme::space::L);
                }
            });
        });

    let buttons = egui::Frame::side_top_panel(ui.style())
        .inner_margin(egui::Margin::symmetric(theme::space::L as i8, theme::space::M as i8));
    egui::Panel::bottom("settings-buttons")
        .resizable(false)
        .frame(buttons)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let save = theme::primary_button(ui, "Save");
                if ui.add_enabled(problem.is_none(), save).clicked() {
                    save_all(d, core, snap);
                    out.close = true;
                    out.saved = true;
                }
                if ui.button("Cancel").clicked() {
                    out.close = true;
                }
                if let Some(problem) = problem {
                    ui.add(egui::Label::new(RichText::new(problem).color(red)).truncate());
                }
            });
        });

    let page = egui::Frame::central_panel(ui.style()).inner_margin(crate::theme::space::L as i8);
    egui::CentralPanel::default().frame(page).show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(d.page)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(theme::space::XXS);
                theme::title(ui, title(d.page));
                ui.add_space(theme::space::S);
                ui.separator();
                match d.page {
                    Page::Saving => saving(ui, d, core, snap),
                    Page::Categories => categories(ui, core, snap),
                    Page::Adding => adding(ui, d, core),
                    Page::Speed => speed(ui, d),
                    Page::Queue => queue(ui, d),
                    Page::Network => network(ui, d, snap),
                    Page::Remote => remote(ui, d, snap),
                    Page::Finished => crate::comfort::finished_page(ui, &mut d.comfort),
                    Page::Appearance => appearance(ui, d),
                    Page::About => about(ui, &mut out),
                }
            });
    });
    out
}

fn saving(ui: &mut egui::Ui, d: &mut SettingsDialog, core: &Core, snap: &Snapshot) {
    section(ui, "New torrents are saved to");
    ui.horizontal(|ui| {
        let start = &snap.settings.download_dir;
        if let Some(dir) = crate::folders::button(ui, "Change", &snap.settings.recent_dirs, start) {
            core.send(Command::SetDownloadDir(dir));
        }
        ui.add(egui::Label::new(snap.settings.download_dir.display().to_string()).truncate());
    });
    section(ui, "Unfinished downloads are kept in");
    ui.horizontal(|ui| {
        let incomplete = snap.settings.incomplete_dir.as_ref();
        let start = incomplete.unwrap_or(&snap.settings.download_dir);
        if let Some(dir) = crate::folders::button(ui, "Change", &snap.settings.recent_dirs, start) {
            core.send(Command::SetIncompleteDir(Some(dir)));
        }
        match incomplete {
            Some(dir) => {
                if ui.button("Clear").clicked() {
                    core.send(Command::SetIncompleteDir(None));
                }
                ui.add(egui::Label::new(dir.display().to_string()).truncate());
            }
            None => {
                ui.label(RichText::new("The same folder").weak());
            }
        }
    });
    note(ui, "Each torrent is moved to its own folder once it finishes.");
    note(ui, "Folders change as soon as they are chosen.");

    section(ui, "Disk space");
    ui.horizontal(|ui| {
        let mut on = d.keep_free_mib > 0;
        if ui
            .checkbox(&mut on, "Pause downloads when the disk has less than")
            .changed()
        {
            d.keep_free_mib = if on { 1024 } else { 0 };
        }
        let mut gib = d.keep_free_mib as f64 / 1024.0;
        let drag = egui::DragValue::new(&mut gib)
            .range(0.1..=1000.0)
            .speed(0.1)
            .suffix(" GB")
            .max_decimals(1);
        if ui.add_enabled(on, drag).changed() {
            d.keep_free_mib = ((gib * 1024.0).round() as u64).max(1);
        }
        ui.label("free");
    });
    note(ui, "Checked every 10 seconds. Resume them by hand once there is room.");
}

fn categories(ui: &mut egui::Ui, core: &Core, snap: &Snapshot) {
    note(
        ui,
        "Used when a torrent is added, and when a torrent is put in the category: its data moves \
         there. Changing a folder here does not move torrents already in the category. Folders \
         change as soon as they are chosen.",
    );
    ui.add_space(theme::space::S);
    let mut names = names_in_use(snap).0;
    for name in snap.settings.category_dirs.keys() {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    if names.is_empty() {
        ui.label(RichText::new("No categories yet.").weak());
        return;
    }
    egui::Grid::new("category-dirs-grid")
        .num_columns(3)
        .spacing(theme::FORM_GRID)
        .striped(true)
        .show(ui, |ui| {
            for name in names {
                let dir = snap.settings.category_dirs.get(&name);
                ui.label(&name);
                ui.horizontal(|ui| {
                    let start = dir.unwrap_or(&snap.settings.download_dir);
                    let recent = &snap.settings.recent_dirs;
                    if let Some(dir) = crate::folders::button(ui, "Change", recent, start) {
                        core.send(Command::SetCategoryDir {
                            category: name.clone(),
                            dir: Some(dir),
                        });
                    }
                    if dir.is_some() && ui.button("Clear").clicked() {
                        core.send(Command::SetCategoryDir {
                            category: name.clone(),
                            dir: None,
                        });
                    }
                });
                let text = match dir {
                    Some(dir) => RichText::new(dir.display().to_string()),
                    None => RichText::new("The usual folder").weak(),
                };
                ui.add(egui::Label::new(text).truncate());
                ui.end_row();
            }
        });
}

fn adding(ui: &mut egui::Ui, d: &mut SettingsDialog, core: &Core) {
    ui.add_space(theme::space::S);
    ui.checkbox(
        &mut d.ask_before_add,
        "Ask where to save and which files to download when adding",
    );
    note(
        ui,
        "Torrents from the watch folder, feeds and the remote page are added without asking.",
    );

    section(ui, "Add .torrent files put in these folders");
    let mut gone = None;
    for (i, (dir, category)) in d.watch_dirs.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let stop = ui.small_button("Remove").on_hover_text("Stop watching this folder");
            crate::comfort::name(&stop, egui::Role::Button, "Stop watching this folder");
            if stop.clicked() {
                gone = Some(i);
            }
            ui.add(
                egui::TextEdit::singleline(category)
                    .hint_text("no category")
                    .desired_width(90.0),
            )
            .on_hover_text("The category the torrents from this folder get");
            ui.add(egui::Label::new(dir.display().to_string()).truncate());
        });
    }
    if let Some(i) = gone {
        d.watch_dirs.remove(i);
    }
    if d.watch_dirs.is_empty() {
        ui.label(RichText::new("No folders watched.").weak());
    }
    if ui.button("Add folder…").clicked() {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            if !d.watch_dirs.iter().any(|(w, _)| *w == dir) {
                d.watch_dirs.push((dir, String::new()));
            }
        }
    }
    note(ui, "A file that has been added is renamed to end in “.added”.");

    section(ui, "Take over the torrents of another app");
    ui.horizontal(|ui| {
        for client in [import::Client::Transmission, import::Client::QBittorrent] {
            if ui.button(format!("Import from {}…", client.name())).clicked() {
                let mut pick = rfd::FileDialog::new().set_title(match client {
                    import::Client::Transmission => "Choose Transmission's folder",
                    import::Client::QBittorrent => "Choose qBittorrent's BT_backup folder",
                });
                if let Some(dir) = client.default_dir().filter(|d| d.is_dir()) {
                    pick = pick.set_directory(dir);
                }
                if let Some(dir) = pick.pick_folder() {
                    core.send(Command::Import(client, dir));
                }
            }
        }
    });
    note(
        ui,
        "Quit the other app first. Its data stays where it is and is checked before RustTorrent \
         goes on. Its own list is not changed. Importing starts at once.",
    );
}

fn speed(ui: &mut egui::Ui, d: &mut SettingsDialog) {
    section(ui, "Speed limits");
    egui::Grid::new("limits")
        .num_columns(2)
        .spacing(theme::FORM_GRID)
        .show(ui, |ui| {
            ui.label("Download");
            ui.add(
                egui::DragValue::new(&mut d.down_kib)
                    .range(0..=4_000_000)
                    .speed(10)
                    .suffix(" KiB/s"),
            );
            ui.end_row();
            ui.label("Upload");
            ui.add(
                egui::DragValue::new(&mut d.up_kib)
                    .range(0..=4_000_000)
                    .speed(10)
                    .suffix(" KiB/s"),
            );
            ui.end_row();
        });
    note(ui, "0 means no limit.");

    section(ui, "Schedule");
    let sch = &mut d.schedule;
    ui.checkbox(&mut sch.enabled, "Transfer only at these times");
    ui.add_enabled_ui(sch.enabled, |ui| {
        ui.horizontal(|ui| {
            ui.label("From");
            time_edit(ui, &mut sch.start_min);
            ui.label("to");
            time_edit(ui, &mut sch.end_min);
            if sch.start_min > sch.end_min {
                ui.label(RichText::new("the next day").weak());
            } else if sch.start_min == sch.end_min {
                ui.label(RichText::new("the whole day").weak());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Starting on");
            for (i, day) in DAYS.iter().enumerate() {
                let bit = 1u8 << i;
                if ui.selectable_label(sch.days & bit != 0, *day).clicked() {
                    sch.days ^= bit;
                }
            }
        });
    });
}

fn queue(ui: &mut egui::Ui, d: &mut SettingsDialog) {
    ui.add_space(theme::space::S);
    egui::Grid::new("rules")
        .num_columns(2)
        .spacing(theme::FORM_GRID)
        .show(ui, |ui| {
            ui.label("Downloads at once");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut d.max_downloads).range(0..=100).speed(0.1));
                note(ui, "0 means no limit.");
            });
            ui.end_row();
            ui.label("Peers per torrent");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut d.peers_per_torrent).range(0..=2000).speed(1));
                note(
                    ui,
                    format!("0 means {ENGINE_PEERS}. Changing this stops and starts all transfers once."),
                );
            });
            ui.end_row();
            ui.checkbox(&mut d.ratio_on, "Stop seeding at ratio");
            ui.add_enabled(
                d.ratio_on,
                egui::DragValue::new(&mut d.ratio)
                    .range(0.1..=100.0)
                    .speed(0.05)
                    .fixed_decimals(2),
            );
            ui.end_row();
        });
}

fn network(ui: &mut egui::Ui, d: &mut SettingsDialog, snap: &Snapshot) {
    section(ui, "Network interface");
    let label = |name: &str| match snap.interfaces.iter().find(|i| i.name == name) {
        Some(i) => format!("{name}  ({})", i.addrs.join(", ")),
        None => format!("{name}  (not connected)"),
    };
    let shown = match &d.interface {
        Some(name) => label(name),
        None => "Any".to_owned(),
    };
    egui::ComboBox::from_id_salt("interface")
        .selected_text(shown)
        .width(300.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut d.interface, None, "Any");
            let mut names: Vec<String> = snap.interfaces.iter().map(|i| i.name.clone()).collect();
            if let Some(chosen) = &snap.settings.bind_interface {
                if !names.contains(chosen) {
                    names.push(chosen.clone());
                }
            }
            for name in names {
                let text = label(&name);
                ui.selectable_value(&mut d.interface, Some(name), text);
            }
        });
    note(
        ui,
        "For a VPN: choose its interface and nothing is sent or received any other way. While \
         that interface is not connected, all traffic is blocked.",
    );
    section(ui, "Connections");
    crate::network::page(ui, &mut d.network, d.interface.as_deref(), d.remote_on, snap);
}

fn remote(ui: &mut egui::Ui, d: &mut SettingsDialog, snap: &Snapshot) {
    section(ui, "Access");
    ui.checkbox(&mut d.remote_on, "Remote control from a browser");
    let has_password = snap.settings.remote.has_password();
    ui.add_enabled_ui(d.remote_on, |ui| {
        egui::Grid::new("remote")
            .num_columns(2)
            .spacing(theme::FORM_GRID)
            .show(ui, |ui| {
                ui.label("Port");
                ui.add(egui::DragValue::new(&mut d.remote_port).range(1024..=65535));
                ui.end_row();
                ui.label(if has_password { "New password" } else { "Password" });
                ui.add(
                    egui::TextEdit::singleline(&mut d.remote_password)
                        .password(true)
                        .desired_width(220.0)
                        .hint_text(if has_password {
                            "unchanged"
                        } else {
                            "at least 8 characters"
                        }),
                );
                ui.end_row();
            });
        ui.checkbox(&mut d.remote_lan, "Allow other devices on my network");
        ui.checkbox(&mut d.remote_https, "Use HTTPS");
    });
    ui.add_space(theme::space::XS);
    if let Some(problem) = d.remote_problem(snap) {
        crate::theme::error_note(ui, problem);
    } else if let Some(error) = &snap.remote_error {
        crate::theme::error_note(ui, error);
    } else if snap.remote_on {
        section(ui, "Addresses");
        let port = snap.settings.remote.port;
        let scheme = if snap.settings.remote.https { "https" } else { "http" };
        ui.horizontal_wrapped(|ui| {
            ui.label("On now. On this computer:");
            ui.label(RichText::new(format!("{scheme}://localhost:{port}")).monospace());
        });
        if snap.settings.remote.lan {
            let other = (snap.interfaces.iter())
                .flat_map(|i| &i.addrs)
                .find(|a| a.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| !ip.is_loopback()));
            if let Some(addr) = other {
                ui.horizontal_wrapped(|ui| {
                    ui.label("From a phone:");
                    ui.label(RichText::new(format!("{scheme}://{addr}:{port}")).monospace());
                });
            }
        }
        if let Some(fingerprint) = &snap.remote_fingerprint {
            ui.label(RichText::new("Certificate fingerprint (SHA-256)").weak());
            ui.label(RichText::new(fingerprint).monospace());
        }
    }
    ui.add_space(theme::space::XS);
    note(
        ui,
        if d.remote_https {
            "The page can add torrents (also from a .torrent file), pause, resume and remove them, \
             choose their files and category, and set speed limits. With HTTPS it is encrypted, \
             but the certificate is made by this app, so the browser warns the first time. Go on \
             only if the fingerprint it shows matches the one here."
        } else {
            "The page can add torrents (also from a .torrent file), pause, resume and remove them, \
             choose their files and category, and set speed limits. Without HTTPS it is not \
             encrypted: allow other devices only on a network you trust."
        },
    );
}

fn appearance(ui: &mut egui::Ui, d: &mut SettingsDialog) {
    ui.add_space(theme::space::S);
    crate::comfort::system_page(ui, &mut d.comfort);
    #[cfg(target_os = "macos")]
    {
        section(ui, "Magnet links and .torrent files");
        let ours = d.handlers.ours();
        ui.horizontal_wrapped(|ui| {
            ui.label(d.handlers.describe());
            if !ours && ui.button("Open them in RustTorrent").clicked() {
                d.default_app_problem = crate::mac::make_default().err();
                d.handlers = crate::mac::handlers();
            }
        });
        if let Some(problem) = &d.default_app_problem {
            ui.colored_label(crate::theme::palette(ui).danger, problem);
        }
        ui.checkbox(
            &mut d.comfort.keep_default_app,
            "Keep it that way: take them back when another app, such as qBittorrent, makes itself the default",
        );
    }
}

fn about(ui: &mut egui::Ui, out: &mut Outcome) {
    ui.add_space(theme::space::S);
    ui.label(format!("RustTorrent {}", rusttorrent_core::VERSION));
    ui.add_space(theme::space::S);
    ui.horizontal(|ui| {
        out.open_stats = ui.button("Statistics…").clicked();
        out.open_log = ui.button("Show log…").clicked();
    });
}

/// Sends every setting that changed to the core.
fn save_all(d: &mut SettingsDialog, core: &Core, snap: &Snapshot) {
    core.send(Command::SetLimits {
        down_kib: d.down_kib,
        up_kib: d.up_kib,
    });
    core.send(Command::SetRules {
        max_downloads: d.max_downloads,
        ratio_limit_pct: if d.ratio_on {
            (d.ratio * 100.0).round() as u32
        } else {
            0
        },
        schedule: d.schedule,
    });
    if d.peers_per_torrent != d.peers_opened {
        core.send(Command::SetLimitSettings(rusttorrent_core::LimitSettings {
            peers_per_torrent: d.peers_per_torrent,
            ..snap.settings.limits
        }));
    }
    let watch: Vec<WatchFolder> = (d.watch_dirs.iter())
        .map(|(dir, category)| WatchFolder {
            dir: dir.clone(),
            category: Some(category.trim().to_owned()).filter(|c| !c.is_empty()),
        })
        .collect();
    if watch != snap.settings.watch_dirs {
        core.send(Command::SetWatchDirs(watch));
    }
    if d.interface != snap.settings.bind_interface {
        core.send(Command::SetInterface(d.interface.clone()));
    }
    let remote = &snap.settings.remote;
    let password = Some(std::mem::take(&mut d.remote_password)).filter(|p| !p.is_empty());
    if password.is_some() || (d.remote_on, d.remote_port, d.remote_lan) != (remote.enabled, remote.port, remote.lan) {
        core.send(Command::SetRemote {
            enabled: d.remote_on,
            port: d.remote_port,
            lan: d.remote_lan,
            password,
        });
    }
    if d.ask_before_add != snap.settings.ask_before_add {
        core.send(Command::SetAskBeforeAdd(d.ask_before_add));
    }
    if d.keep_free_mib != snap.settings.keep_free_mib {
        core.send(Command::SetKeepFree(d.keep_free_mib));
    }
    crate::network::save(core, &d.network, snap);
    if d.comfort != snap.settings.comfort {
        core.send(Command::SetComfort(d.comfort.clone()));
    }
    if d.remote_https != remote.https {
        core.send(Command::SetRemoteHttps(d.remote_https));
    }
}
