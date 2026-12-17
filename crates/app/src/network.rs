//! The Network part of the Settings dialog, and the menu that bans a peer.
//!
//! The Network settings are a page of the Settings window and are saved with the rest
//! of the settings. Most changes are applied by the core starting a new engine session;
//! NAT-PMP, the block list and banned peers change in the running engine.
use std::path::PathBuf;

use eframe::egui::{self, RichText};
use rusttorrent_core::{Command, Core, NetworkSettings, ProxySettings, Snapshot};

use crate::theme::note;

pub struct Form {
    fixed_port: bool,
    port: u16,
    upnp: bool,
    natpmp: bool,
    dht: bool,
    local_discovery: bool,
    utp: bool,
    proxy: ProxySettings,
    blocklist: Option<PathBuf>,
    banned: Vec<String>,
}

impl Form {
    pub fn of(s: &NetworkSettings) -> Self {
        Self {
            fixed_port: s.port != 0,
            port: if s.port == 0 { 51413 } else { s.port },
            upnp: s.upnp,
            natpmp: s.natpmp,
            dht: s.dht,
            local_discovery: s.local_discovery,
            utp: s.utp,
            proxy: s.proxy.clone(),
            blocklist: s.blocklist.clone(),
            banned: s.banned.clone(),
        }
    }

    fn settings(&self) -> NetworkSettings {
        NetworkSettings {
            port: if self.fixed_port { self.port } else { 0 },
            upnp: self.upnp,
            natpmp: self.natpmp,
            dht: self.dht,
            local_discovery: self.local_discovery,
            utp: self.utp,
            proxy: self.proxy.clone(),
            blocklist: self.blocklist.clone(),
            banned: self.banned.clone(),
        }
    }

    /// What stops the settings from being saved. `interface` is the one chosen above.
    pub fn problem(&self, interface: Option<&str>) -> Option<&'static str> {
        if self.proxy.enabled && interface.is_some() {
            return Some(rusttorrent_core::network::BOTH);
        }
        self.proxy.problem()
    }
}

/// The Network page of the Settings window, below the interface chosen on it.
pub fn page(ui: &mut egui::Ui, form: &mut Form, interface: Option<&str>, remote_on: bool, snap: &Snapshot) {
    if interface.is_some() && remote_on {
        note(
            ui,
            "The remote-control page is not tied to the chosen interface, so a phone on your home \
             network can still open it while torrents use the VPN.",
        );
    }
    if let Some(problem) = form.problem(interface) {
        ui.label(RichText::new(problem).small().color(crate::theme::palette(ui).danger));
    }
    ui.add_space(crate::theme::space::S);
    body(ui, form, snap);
}

fn body(ui: &mut egui::Ui, form: &mut Form, snap: &Snapshot) {
    note(
        ui,
        "Most changes here restart the torrent engine, so transfers pause for a few seconds. NAT-PMP, the block list and banned peers change without a restart.",
    );
    ui.add_space(crate::theme::space::XS);
    ui.horizontal(|ui| {
        ui.checkbox(&mut form.fixed_port, "Listen on port");
        ui.add_enabled(
            form.fixed_port,
            egui::DragValue::new(&mut form.port).range(1024..=65535),
        );
        let now = match snap.network.port {
            Some(port) => format!("In use now: {port}"),
            None => "The engine is not running.".to_owned(),
        };
        ui.label(RichText::new(now).small());
    });
    if !form.fixed_port {
        note(ui, "Off: any free port, a new one each time the app starts.");
    }

    ui.add_space(crate::theme::space::S);
    ui.checkbox(&mut form.upnp, "Ask the router to forward the port (UPnP)");
    ui.add_enabled(
        !form.proxy.enabled,
        egui::Checkbox::new(&mut form.natpmp, "Also ask over NAT-PMP"),
    );
    if form.proxy.enabled {
        note(
            ui,
            "Not used while the proxy is on: peers reach the proxy, not this computer.",
        );
    } else if let Some(text) = snap.network.natpmp.as_deref().filter(|_| form.natpmp) {
        note(ui, text);
    } else if form.natpmp {
        note(ui, "For Apple and other routers, and VPNs, that do not speak UPnP.");
    }
    if !form.upnp && !form.natpmp {
        note(
            ui,
            "Off: peers on the internet cannot connect to you unless you forward the port on the \
             router yourself, so you find fewer peers.",
        );
    }
    ui.checkbox(&mut form.dht, "Find peers through DHT");
    if !form.dht {
        note(
            ui,
            "Off: magnet links with no trackers cannot start, and you find fewer peers.",
        );
    }
    ui.checkbox(&mut form.local_discovery, "Find peers on my local network");
    if !form.local_discovery {
        note(
            ui,
            "Off: computers on your network sharing the same torrent are not found.",
        );
    }
    ui.add_enabled(
        !form.proxy.enabled,
        egui::Checkbox::new(&mut form.utp, "Also connect over uTP (UDP)"),
    );
    if form.proxy.enabled {
        note(ui, "Not used while the proxy is on: the proxy carries TCP only.");
    } else if form.utp {
        note(
            ui,
            "uTP can reach peers that TCP cannot, and yields to other traffic on a busy line. \
             The torrent engine marks it as new, so turn it off if transfers get worse.",
        );
    }
    note(
        ui,
        "Peer exchange is always on for public torrents: the torrent engine has no switch for it.",
    );

    ui.add_space(crate::theme::space::S);
    let proxy = &mut form.proxy;
    ui.checkbox(&mut proxy.enabled, "Use a SOCKS5 proxy");
    ui.add_enabled_ui(proxy.enabled, |ui| {
        egui::Grid::new("proxy")
            .num_columns(2)
            .spacing(crate::theme::FORM_GRID)
            .show(ui, |ui| {
                ui.label("Address");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut proxy.host)
                            .desired_width(180.0)
                            .hint_text("127.0.0.1"),
                    );
                    ui.label("Port");
                    ui.add(egui::DragValue::new(&mut proxy.port).range(0..=65535));
                });
                ui.end_row();
                ui.label("User name");
                ui.add(
                    egui::TextEdit::singleline(&mut proxy.user)
                        .desired_width(180.0)
                        .hint_text("optional"),
                );
                ui.end_row();
                ui.label("Password");
                ui.add(
                    egui::TextEdit::singleline(&mut proxy.password)
                        .password(true)
                        .desired_width(180.0)
                        .hint_text("optional"),
                );
                ui.end_row();
            });
    });
    note(
        ui,
        "Through the proxy: connections to peers, web (HTTP) trackers and feeds. \
         Not through it: UDP trackers, DHT, local peer discovery, port forwarding, and peers \
         that connect to you. To hide all traffic, choose a VPN interface instead.",
    );
    note(
        ui,
        if rusttorrent_core::secrets::in_use() {
            "The proxy password is kept in the Keychain, never in the settings file or the log."
        } else {
            "The proxy password is kept in the settings file on this computer, never in the log."
        },
    );

    ui.add_space(crate::theme::space::S);
    ui.label("IP block list");
    ui.horizontal(|ui| {
        if ui.button("Choose…").clicked() {
            if let Some(file) = rfd::FileDialog::new().pick_file() {
                form.blocklist = Some(file);
            }
        }
        if form.blocklist.is_some() && ui.button("Remove").clicked() {
            form.blocklist = None;
        }
        let text = match &form.blocklist {
            Some(file) => RichText::new(file.display().to_string()),
            None => RichText::new("No list chosen").weak(),
        };
        ui.add(egui::Label::new(text).truncate());
    });
    note(
        ui,
        "Lines like name:1.2.3.4-1.2.3.255, 1.2.3.0/24 or eMule .dat ranges. Unpack .gz and .zip \
         files first. The file is read again each time the engine starts.",
    );
    let status = &snap.network;
    if snap.network.port.is_some() && status.blocked_ranges > 0 {
        let mut text = format!("Blocking {} address ranges now.", status.blocked_ranges);
        if status.blocklist_bad_lines > 0 {
            text.push_str(&format!(
                " {} lines of the list could not be read.",
                status.blocklist_bad_lines
            ));
        }
        ui.label(RichText::new(text).small());
    }

    ui.add_space(crate::theme::space::S);
    ui.label("Banned peers");
    if form.banned.is_empty() {
        note(ui, "None. Right-click a peer in the Peers tab to ban it.");
    }
    let mut unban = None;
    for (i, ip) in form.banned.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(ip);
            if ui.small_button("Unban").clicked() {
                unban = Some(i);
            }
        });
    }
    if let Some(i) = unban {
        form.banned.remove(i);
    }
}

/// Sends the network settings if they changed.
pub fn save(core: &Core, form: &Form, snap: &Snapshot) {
    let settings = form.settings();
    if settings != snap.settings.network {
        core.send(Command::SetNetwork(settings));
    }
}

/// The right-click menu of a peer in the Peers tab.
pub fn peer_menu(ui: &mut egui::Ui, core: &Core, addr: &str) {
    if ui.button("Ban this peer").clicked() {
        core.send(Command::BanPeer(addr.to_owned()));
        ui.close();
    }
}
