// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! The configure dialog: servers and their nodes, audio, tones and telemetry,
//! general choices and the log.

use asld_client::audio;
use eframe::egui::{self, RichText};

use crate::config::{node_key, Action, Dial, FollowMode, Input, MdcMode, Mode, Node, Server, Zone};
use crate::hardware::{pad, Status};
use crate::theme::{semibold, Condition, Palette};
use crate::{set_on_top, theme, App};
use global_hotkey::hotkey::HotKey;

/// The pages of the configure window.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Connection,
    Servers,
    Zones,
    Provisioning,
    Audio,
    Hardware,
    Tones,
    General,
    Log,
}

/// The identity of the configure window, for sending it commands.
pub fn viewport() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("configure")
}

/// The configure window, separate from the main one. Call every frame: it stays
/// open only as long as it is drawn.
pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut tab) = app.configure else { return };
    let mut builder = egui::ViewportBuilder::default()
        .with_title("ASL Dispatch · Configure")
        .with_inner_size([750.0, 680.0])
        .with_min_inner_size([380.0, 420.0]);
    if app.config.always_on_top {
        // Or it would open behind the main window.
        builder = builder.with_window_level(egui::WindowLevel::AlwaysOnTop);
    }
    let close = ctx.show_viewport_immediate(viewport(), builder, |ui, _class| {
        // Node files can be dropped here too.
        for file in ui.input(|i| i.raw.dropped_files.clone()) {
            app.import_file(file.path());
        }
        let page = egui::Frame::new().fill(app.palette().page).inner_margin(14.0);
        egui::CentralPanel::default().frame(page).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().button_padding.x = 7.0;
                ui.spacing_mut().item_spacing.x = 4.0;
                // A gateway looks after the servers, zones and node files.
                let direct = !app.gateway_mode();
                if !direct && matches!(tab, Tab::Servers | Tab::Zones | Tab::Provisioning) {
                    tab = Tab::Connection;
                }
                for (t, name) in [
                    (Tab::Connection, "Connection"),
                    (Tab::Servers, "Servers"),
                    (Tab::Zones, "Zones"),
                    (Tab::Provisioning, "Provisioning"),
                    (Tab::Audio, "Audio"),
                    (Tab::Hardware, "Hardware"),
                    (Tab::Tones, "Tones & Telemetry"),
                    (Tab::General, "General"),
                    (Tab::Log, "Log"),
                ] {
                    if direct || !matches!(t, Tab::Servers | Tab::Zones | Tab::Provisioning) {
                        ui.selectable_value(&mut tab, t, name);
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt(tab as u8).auto_shrink(false).show(ui, |ui| match tab {
                Tab::Connection => connection(app, ui),
                Tab::Servers => servers(app, ui),
                Tab::Zones => zones(app, ui),
                Tab::Provisioning => provisioning(app, ui),
                Tab::Audio => sound(app, ui),
                Tab::Hardware => hardware(app, ui),
                Tab::Tones => tones(app, ui),
                Tab::General => general(app, ui),
                Tab::Log => log(app, ui),
            });
        });
        ui.input(|i| i.viewport().close_requested())
    });
    app.configure = (!close).then_some(tab);
    // Leaving the page abandons a half-set hotkey and restores the old one.
    if (app.capturing || app.learning) && app.configure != Some(Tab::Hardware) {
        (app.capturing, app.learning) = (false, false);
        app.apply_hardware();
    }
}

/// Ask for a node file and load it.
pub fn pick_file(app: &mut App) {
    if let Some(path) = rfd::FileDialog::new().add_filter("Node file", &["json"]).pick_file() {
        app.import_file(&path);
    }
}

/// Small grey explanatory text.
fn note(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(p.muted));
}

/// A section heading.
fn heading(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).font(semibold(14.0)).color(p.text));
}

/// Right-click to paste, as well as Ctrl+V (Cmd+V on a Mac).
pub fn paste_menu(field: &egui::Response) {
    field.context_menu(|ui| {
        if ui.button("Paste").clicked() {
            field.request_focus();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
    });
}

/// Direct calls, or everything through a gateway.
fn connection(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    heading(ui, &p, "How to connect");
    let mut mode = app.config.mode;
    ui.radio_value(&mut mode, Mode::Direct, "Directly to the repeater servers");
    ui.radio_value(&mut mode, Mode::Gateway, "Through a gateway");
    note(ui, &p, "Your direct servers are kept while a gateway is in use.");
    if mode != app.config.mode {
        let ctx = ui.ctx().clone();
        app.set_mode(&ctx, mode);
    }
    if !app.gateway_mode() {
        return;
    }
    heading(ui, &p, "Gateway");
    let g = &app.config.gateway;
    if g.signed_in {
        ui.label(format!("Signed in as {} at {}", g.user, g.address));
        if !app.gateway.status.is_empty() {
            ui.label(RichText::new(&app.gateway.status).size(13.0).color(p.tint(Condition::Waiting).text));
        }
        if ui.button("Sign out").clicked() {
            app.sign_out();
        }
        note(ui, &p, "Signing out removes your password from this computer.");
    } else {
        note(ui, &p, "Sign in on the main window.");
    }
}

/// Pick which server the fields below belong to.
fn server_box(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let names: Vec<String> = app.config.servers.iter().map(|s| s.title().to_string()).collect();
    egui::ComboBox::from_id_salt(id)
        .width(220.0)
        .truncate()
        .show_index(ui, &mut app.editing, names.len(), |i| names.get(i).cloned().unwrap_or_default());
}

/// Servers page: logins, per-server settings and each server's nodes.
fn servers(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    if !app.message.is_empty() {
        ui.label(RichText::new(&app.message).size(13.0).color(p.tint(Condition::Waiting).text));
    }
    if ui.button("Add server").clicked() {
        app.config.servers.push(Server::default());
        app.editing = app.config.servers.len() - 1;
        app.apply();
    }
    if app.config.servers.is_empty() {
        note(ui, &p, "Add a server here, or import a node file under Provisioning.");
        return;
    }
    server_box(app, ui, "server");
    let i = app.editing;
    // Who and where you are cannot change under a call in progress.
    let busy = app.cards.iter().any(|c| c.server == i && app.live[&c.id].active());
    let mut server = app.config.servers[i].clone();
    let account = server.account();
    let mut password = app.passwords.get(&account).cloned().unwrap_or_default();
    let mut changed = false;

    heading(ui, &p, "Login");
    ui.add_enabled_ui(!busy, |ui| {
        egui::Grid::new("login").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            let field = |text| egui::TextEdit::singleline(text).desired_width(230.0);
            for (label, value) in [("Name", &mut server.name), ("Server", &mut server.host)] {
                ui.label(label);
                let box_ = ui.add(field(value));
                paste_menu(&box_);
                changed |= box_.changed();
                ui.end_row();
            }
            ui.label("Port");
            changed |= number(ui, "port", &mut server.port, 1, 65535);
            ui.end_row();
            ui.label("Username");
            let box_ = ui.add(field(&mut server.user));
            paste_menu(&box_);
            changed |= box_.changed();
            ui.end_row();
            ui.label("Password");
            let box_ = ui.add(field(&mut password).password(true));
            paste_menu(&box_);
            if box_.changed() {
                app.passwords.insert(server.account(), password.clone());
            }
            ui.end_row();
        });
        changed |= ui.checkbox(&mut server.remember_password, "Remember password").changed();
    });
    if busy {
        note(ui, &p, "Disconnect this server's nodes to change the login.");
    }

    heading(ui, &p, "Server settings (all nodes)");
    ui.horizontal(|ui| {
        ui.label("Time-out timer");
        changed |= number(ui, "time-out", &mut server.timeout_s, 10, 600);
        ui.label("s");
    });
    changed |= ui.checkbox(&mut server.accurate_busy, "Accurate busy detection").changed();
    ui.indent("courtesy", |ui| {
        ui.add_enabled_ui(server.accurate_busy, |ui| {
            ui.horizontal(|ui| {
                ui.label("Courtesy tone delay");
                changed |= number(ui, "courtesy delay", &mut server.courtesy_delay_ms, 0, 10_000);
                ui.label("ms");
            });
        });
        note(
            ui,
            &p,
            "Accurate busy needs guilinkdefault = 0 on every node in the repeater's rpt.conf. The delay \
             lines the app's courtesy tone up with the repeater's.",
        );
    });
    changed |= ui.checkbox(&mut server.busy_lockout, "Busy lockout (no transmit while receiving)").changed();

    heading(ui, &p, "Nodes");
    let mut remove = None;
    ui.add_enabled_ui(!busy, |ui| {
        for (n, node) in server.nodes.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut node.number).desired_width(64.0).hint_text("Node"))
                    .changed();
                changed |=
                    ui.add(egui::TextEdit::singleline(&mut node.name).desired_width(220.0).hint_text("Name")).changed();
                if ui.button("✕").on_hover_text("Remove this node").clicked() {
                    remove = Some(n);
                }
            });
        }
        if ui.button("Add node").clicked() {
            server.nodes.push(Node::default());
            changed = true;
        }
    });
    if let Some(n) = remove {
        server.nodes.remove(n);
        changed = true;
    }
    ui.add_space(10.0);
    let delete = ui.add_enabled(!busy, egui::Button::new("Remove this server")).clicked();

    if delete {
        app.forget_password(&account);
        app.passwords.remove(&account);
        app.config.servers.remove(i);
        app.editing = 0;
        app.apply();
    } else if changed {
        let renamed = server.account() != account;
        if renamed {
            // Never carry one server's password over to another.
            app.passwords.remove(&server.account());
        }
        if !server.remember_password && app.config.servers[i].remember_password {
            app.forget_password(&account);
        }
        // Edited nodes stay in their zones.
        if remove.is_none() {
            let old = app.config.servers[i].clone();
            for (before, after) in old.nodes.iter().zip(&server.nodes) {
                app.config.renamed(&node_key(&old, before), &node_key(&server, after));
            }
        }
        app.config.servers[i] = server;
        app.apply();
        if renamed {
            app.load_passwords();
        }
    }
}

/// Zones page: which nodes belong to each zone.
fn zones(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    note(
        ui,
        &p,
        "A zone is a set of nodes, as on a radio. Only the active zone's nodes are shown and connected. \
         With no zones, every node is.",
    );
    let mut changed = false;
    if ui.button("Add zone").clicked() {
        let name = format!("Zone {}", app.config.zones.len() + 1);
        app.config.zones.push(Zone { name, nodes: Vec::new() });
        app.editing_zone = app.config.zones.len() - 1;
        changed = true;
    }
    if app.config.zones.is_empty() {
        if changed {
            app.apply();
        }
        return;
    }
    app.editing_zone = app.editing_zone.min(app.config.zones.len() - 1);
    let names: Vec<String> = app.config.zones.iter().map(|z| z.name.clone()).collect();
    egui::ComboBox::from_id_salt("edit zone").width(220.0).truncate().show_index(
        ui,
        &mut app.editing_zone,
        names.len(),
        |i| names.get(i).cloned().unwrap_or_default(),
    );
    let i = app.editing_zone;

    let (mut remove, mut earlier) = (false, false);
    ui.horizontal(|ui| {
        ui.label("Name");
        let field = egui::TextEdit::singleline(&mut app.config.zones[i].name).desired_width(220.0);
        changed |= ui.add(field).changed();
    });
    ui.horizontal(|ui| {
        earlier = ui.add_enabled(i > 0, egui::Button::new("Move earlier")).clicked();
        remove = ui.button("Remove zone").clicked();
    });

    heading(ui, &p, "Nodes in this zone");
    for s in 0..app.config.servers.len() {
        let server = &app.config.servers[s];
        note(ui, &p, server.title());
        let members: Vec<(String, String)> =
            server.nodes.iter().map(|n| (node_key(server, n), format!("{}  {}", n.number, n.name))).collect();
        for (key, label) in members {
            let zone = &mut app.config.zones[i];
            let mut inside = zone.nodes.contains(&key);
            if ui.checkbox(&mut inside, label).changed() {
                if inside {
                    zone.nodes.push(key);
                } else {
                    zone.nodes.retain(|k| *k != key);
                }
                changed = true;
            }
        }
    }

    // Keep the same zone active through reordering and removal.
    if remove {
        app.config.zones.remove(i);
        if app.config.zone > i {
            app.config.zone -= 1;
        }
        app.editing_zone = i.saturating_sub(1);
    } else if earlier {
        app.config.zones.swap(i - 1, i);
        app.config.zone = match app.config.zone {
            z if z == i => i - 1,
            z if z == i - 1 => i,
            z => z,
        };
        app.editing_zone = i - 1;
    }
    if changed || remove || earlier {
        app.apply();
    }
}

/// Provisioning page: import and export of node files.
fn provisioning(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    if !app.message.is_empty() {
        ui.label(RichText::new(&app.message).size(13.0).color(p.tint(Condition::Waiting).text));
    }
    heading(ui, &p, "JSON import");
    note(ui, &p, "A node file lists servers, their settings and their nodes. It can also be dropped on the window.");
    if ui.button("Import node file…").clicked() {
        pick_file(app);
    }
    note(ui, &p, "Importing updates servers you already have and keeps your username, unit ID and scan choices.");

    heading(ui, &p, "JSON export");
    note(ui, &p, "Saves your servers and nodes to share. Usernames, passwords and unit IDs are left out.");
    if ui.add_enabled(!app.config.servers.is_empty(), egui::Button::new("Export node file…")).clicked() {
        save_file(app);
    }
}

/// Ask where to save the node file.
fn save_file(app: &mut App) {
    let dialog = rfd::FileDialog::new().add_filter("Node file", &["json"]).set_file_name("nodes.json");
    let Some(path) = dialog.save_file() else { return };
    app.message = match std::fs::write(&path, app.config.export()) {
        Ok(()) => format!("Saved {}", path.display()),
        Err(e) => format!("Cannot save the file: {e}"),
    };
    app.record(app.message.clone());
}

/// A labelled sound device picker. Returns whether the choice changed.
fn device_box(ui: &mut egui::Ui, label: &str, chosen: &mut Option<String>, devices: &[String]) -> bool {
    let before = chosen.clone();
    ui.label(label);
    egui::ComboBox::from_id_salt(label)
        .width(ui.available_width().min(340.0))
        .truncate()
        .selected_text(chosen.as_deref().unwrap_or("System default"))
        .show_ui(ui, |ui| {
            ui.selectable_value(chosen, None, "System default");
            for name in devices {
                ui.selectable_value(chosen, Some(name.clone()), name);
            }
        });
    *chosen != before
}

/// Audio page: devices, volume, ducking and what is muted while talking.
fn sound(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    // A gateway link takes new devices at once.
    let idle = !app.engine_running() || app.gateway_mode();
    let mut changed = false;
    ui.add_enabled_ui(idle, |ui| {
        changed |= device_box(ui, "Microphone", &mut app.config.mic, &app.mics);
        changed |= device_box(ui, "Speaker", &mut app.config.speaker, &app.speakers);
        if ui.button("Look for devices again").clicked() {
            (app.mics, app.speakers) = audio::devices();
        }
    });
    if !idle {
        note(ui, &p, "Disconnect all to change devices.");
    }
    ui.label("Receive volume");
    ui.horizontal(|ui| {
        let slider = egui::Slider::new(&mut app.config.volume, 0.0..=2.0).show_value(false);
        changed |= ui.add(slider).changed();
        let mut percent = (app.config.volume * 100.0).round() as u32;
        if number(ui, "volume", &mut percent, 0, 200) {
            app.config.volume = percent as f32 / 100.0;
            changed = true;
        }
        ui.label("%");
    });
    heading(ui, &p, "Other nodes (not the TX node)");
    ui.horizontal(|ui| {
        ui.label("Duck by");
        let mut less = (-app.config.duck_db).round() as u32;
        if number(ui, "duck", &mut less, 0, 30) {
            app.config.duck_db = -(less as f32);
            changed = true;
        }
        ui.label("dB");
    });
    note(ui, &p, "0 leaves them at full level. Not used while scanning.");
    heading(ui, &p, "While transmitting");
    let c = &mut app.config;
    let mut mode = (c.mute_all_on_transmit, c.full_duplex);
    for (value, name) in [
        ((true, false), "Mute all nodes (simplex)"),
        ((false, false), "Mute only the node I am talking on (simplex)"),
        ((false, true), "Full duplex, mute nothing"),
    ] {
        changed |= ui.radio_value(&mut mode, value, name).changed();
    }
    (c.mute_all_on_transmit, c.full_duplex) = mode;
    note(ui, &p, "Full duplex needs a headset, or the microphone sends what the speaker plays.");
    if changed {
        app.apply();
    }
}

/// Tones and telemetry page: the tones heard locally, and MDC1200.
fn tones(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    heading(ui, &p, "Tones you hear (all servers)");
    let c = &mut app.config;
    let mut changed = ui.checkbox(&mut c.talk_permit, "Talk permit tone").changed();
    changed |= ui.checkbox(&mut c.talk_deny, "Talk deny tone").changed();
    changed |= ui.checkbox(&mut c.courtesy_tone, "Courtesy tone").changed();
    ui.indent("courtesy tone", |ui| {
        let only = egui::Checkbox::new(&mut c.courtesy_active_only, "Only on the active channel");
        changed |= ui.add_enabled(c.courtesy_tone, only).changed();
    });
    note(ui, &p, "The courtesy tone plays on servers with accurate busy detection. The active channel is the transmit node, or the one scan has stopped on. None of these are transmitted.");

    heading(ui, &p, "MDC1200 (sent over the air)");
    if app.gateway_mode() {
        note(ui, &p, "Not available through a gateway yet.");
    } else if app.config.servers.is_empty() {
        note(ui, &p, "Add a server first.");
    } else {
        server_box(app, ui, "mdc server");
        let mdc = &mut app.config.servers[app.editing].mdc;
        ui.horizontal(|ui| {
            ui.label("Send");
            for (mode, name) in
                [(MdcMode::Off, "Off"), (MdcMode::Bot, "Start"), (MdcMode::Eot, "End"), (MdcMode::Both, "Both")]
            {
                changed |= ui.selectable_value(&mut mdc.mode, mode, name).changed();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Unit ID");
            let field = egui::TextEdit::singleline(&mut mdc.unit).char_limit(4).desired_width(60.0).hint_text("1A2B");
            changed |= ui.add(field).changed();
        });
        if mdc.mode != MdcMode::Off && mdc.unit_id().is_none() {
            let text = "Enter four hex digits (0-9, A-F). Nothing is sent until then.";
            ui.label(RichText::new(text).size(12.0).color(p.tint(Condition::Waiting).text));
        }
        ui.horizontal(|ui| {
            ui.label("Delay before the start ID");
            changed |= number(ui, "pre-delay", &mut mdc.pre_delay_ms, 0, 2000);
            ui.label("ms");
        });
    }
    if changed {
        app.apply();
    }
}

/// Hardware page: pick one input and set it up.
fn hardware(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let status = app.devices.status();
    let mut changed = false;
    note(ui, &p, "Hardware is used only while HARDWARE CONTROL is lit. Off, other programs may use it.");

    let mut input = app.config.hardware.input();
    ui.horizontal(|ui| {
        ui.label("Input");
        egui::ComboBox::from_id_salt("input").width(180.0).selected_text(input.name()).show_ui(ui, |ui| {
            for choice in Input::ALL {
                ui.selectable_value(&mut input, choice, choice.name());
            }
        });
    });
    if input != app.config.hardware.input() {
        app.config.hardware.input = Some(input);
        (app.capturing, app.learning) = (false, false);
        changed = true;
    }
    match input {
        Input::Off => {}
        Input::Rc28 => changed |= rc28(app, ui, status),
        Input::Controller => changed |= controller(app, ui, status),
        Input::Keyboard => changed |= keyboard(app, ui),
    }
    if changed {
        app.dirty = true;
        app.message.clear();
        app.apply_hardware();
    }
}

/// RC-28 settings: sole use, the dial and the F buttons.
fn rc28(app: &mut App, ui: &mut egui::Ui, status: Status) -> bool {
    let p = app.palette();
    let mut changed = false;
    heading(ui, &p, "Icom RC-28");
    let h = &mut app.config.hardware;
    changed |= ui.checkbox(&mut h.sole_use, "Keep other programs off it").changed();
    let state = match status {
        Status::Off => "Not in use.".to_string(),
        Status::Released => "Released. Press HARDWARE CONTROL to take it.".to_string(),
        Status::Missing => "Not plugged in.".to_string(),
        Status::Connected { sole: true } => "Connected. Only this app can use it.".to_string(),
        Status::Connected { sole: false } if h.sole_use => {
            "Connected, but shared: another program had it open, or this system cannot lock it.".to_string()
        }
        Status::Connected { sole: false } => "Connected, shared.".to_string(),
        Status::Failed(why) => format!("Cannot open it: {why}"),
    };
    note(ui, &p, &state);
    note(ui, &p, "TRANSMIT is always push to talk, on the transmit node.");

    ui.horizontal(|ui| {
        ui.label("Dial");
        for (value, name) in [(Dial::Channel, "Channel"), (Dial::Volume, "Volume"), (Dial::Off, "Off")] {
            changed |= ui.radio_value(&mut h.dial, value, name).changed();
        }
    });
    ui.add_enabled_ui(h.dial == Dial::Channel, |ui| {
        ui.horizontal(|ui| {
            ui.label("Turn per channel");
            changed |= number(ui, "dial travel", &mut h.dial_travel, 5, 200);
        });
    });
    note(ui, &p, "Higher is less sensitive.");

    egui::Grid::new("f buttons").num_columns(3).show(ui, |ui| {
        ui.label("");
        ui.label("Press");
        ui.label("Hold 1 s");
        ui.end_row();
        for (name, press, hold) in [("F1", &mut h.f1_press, &mut h.f1_hold), ("F2", &mut h.f2_press, &mut h.f2_hold)] {
            ui.label(name);
            changed |= action(ui, (name, "press"), press);
            changed |= action(ui, (name, "hold"), hold);
            ui.end_row();
        }
    });

    changed
}

/// Game controller settings: the list of buttons and their functions.
fn controller(app: &mut App, ui: &mut egui::Ui, status: Status) -> bool {
    let p = app.palette();
    let mut changed = false;
    heading(ui, &p, "Game controller");
    let names = app.devices.controllers();
    let state = match status {
        _ if !names.is_empty() => format!("Connected: {}", names.join(", ")),
        Status::Released => "Released. Press HARDWARE CONTROL to take it.".to_string(),
        _ => "No controller found.".to_string(),
    };
    note(ui, &p, &state);

    let list = &mut app.config.hardware.controller;
    let mut remove = None;
    egui::Grid::new("buttons").num_columns(3).spacing([16.0, 8.0]).show(ui, |ui| {
        for (i, binding) in list.iter_mut().enumerate() {
            ui.label(format!("{}  ({})", pad::label(binding.button), binding.device));
            let before = binding.action;
            let shown = if before == Action::None { "Choose a function" } else { before.name() };
            egui::ComboBox::from_id_salt(("button", i)).width(170.0).height(360.0).selected_text(shown).show_ui(
                ui,
                |ui| {
                    for choice in Action::CONTROLLER {
                        ui.selectable_value(&mut binding.action, choice, choice.name());
                    }
                },
            );
            changed |= binding.action != before;
            if ui.button("Remove").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        list.remove(i);
        changed = true;
    }
    if ui.button(if app.learning { "Cancel" } else { "Add button" }).clicked() {
        app.learning = !app.learning;
        changed = true;
    }
    if app.learning {
        note(ui, &p, "Press the button on the controller.");
    } else if list.is_empty() {
        note(ui, &p, "Add a button, press it on the controller, then choose what it does.");
    }
    changed
}

/// Keyboard PTT settings: record or clear the hotkey.
fn keyboard(app: &mut App, ui: &mut egui::Ui) -> bool {
    let p = app.palette();
    let mut changed = false;
    let h = &mut app.config.hardware;
    heading(ui, &p, "Keyboard PTT");
    let set = h.hotkey.clone();
    ui.label(set.as_deref().map_or_else(|| "No key set.".to_string(), pretty));
    ui.horizontal(|ui| {
        let label = if app.capturing { "Cancel" } else { "Set key" };
        if ui.button(label).clicked() {
            app.capturing = !app.capturing;
            changed = true;
        }
        if ui.add_enabled(set.is_some(), egui::Button::new("Clear")).clicked() {
            app.config.hardware.hotkey = None;
            changed = true;
        }
    });
    if app.capturing {
        note(ui, &p, "Press two of Ctrl, Alt, Shift and then a key, such as Ctrl+Alt+F12.");
        if let Some(text) = typed_hotkey(ui) {
            app.config.hardware.hotkey = Some(text);
            app.capturing = false;
            changed = true;
        }
    } else {
        note(ui, &p, "Hold to talk, from any window.");
        if cfg!(target_os = "linux") {
            note(ui, &p, "Linux keeps Ctrl+Alt+F1 to F12 for itself, so choose another combination.");
        }
    }
    changed
}

/// A drop-down of button functions. Returns whether the choice changed.
fn action(ui: &mut egui::Ui, id: (&str, &str), value: &mut Action) -> bool {
    let before = *value;
    egui::ComboBox::from_id_salt(id).width(140.0).height(360.0).selected_text(value.name()).show_ui(ui, |ui| {
        for choice in Action::ALL {
            ui.selectable_value(value, choice, choice.name());
        }
    });
    *value != before
}

/// A key pressed with at least two modifiers, in the form hotkeys are parsed.
fn typed_hotkey(ui: &egui::Ui) -> Option<String> {
    ui.input(|i| {
        i.events.iter().find_map(|event| {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = event else { return None };
            let held: Vec<&str> = [(modifiers.ctrl, "control"), (modifiers.alt, "alt"), (modifiers.shift, "shift")]
                .iter()
                .filter_map(|&(on, name)| on.then_some(name))
                .collect();
            let text = format!("{}+{}", held.join("+"), key.name());
            (held.len() >= 2 && text.parse::<HotKey>().is_ok()).then_some(text)
        })
    })
}

/// A stored hotkey as a person would write it.
fn pretty(text: &str) -> String {
    text.replace("control", "Ctrl").replace("alt", "Alt").replace("shift", "Shift")
}

/// A number typed into a plain field. Takes effect while what is typed is in
/// range; leaving the field shows what was kept.
fn number<T>(ui: &mut egui::Ui, salt: &str, value: &mut T, min: u32, max: u32) -> bool
where
    T: Copy + PartialEq + std::fmt::Display + TryFrom<u32> + Into<u64>,
{
    let id = ui.make_persistent_id(salt);
    let typing = ui.memory(|m| m.has_focus(id));
    let kept = ui.data(|d| d.get_temp::<String>(id)).filter(|_| typing);
    let mut text = kept.unwrap_or_else(|| value.to_string());
    let response = ui.add(egui::TextEdit::singleline(&mut text).id(id).desired_width(64.0));
    let typed = text.trim().parse::<u32>().ok();
    let mut new = typed.filter(|n| (min..=max).contains(n));
    if response.lost_focus() {
        new = typed.map(|n| n.clamp(min, max));
        ui.data_mut(|d| d.remove::<String>(id));
    } else if response.changed() {
        ui.data_mut(|d| d.insert_temp(id, text));
    }
    let before = *value;
    if let Some(new) = new.and_then(|n| T::try_from(n).ok()) {
        if response.changed() || response.lost_focus() {
            *value = new;
        }
    }
    *value != before
}

/// General page: start-up, appearance, scanning and the About text.
fn general(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let mut changed = ui.checkbox(&mut app.config.connect_on_start, "Connect on startup").changed();
    note(ui, &p, "Connects every node in the zone last used.");
    if ui.checkbox(&mut app.config.keep_keypad_open, "Leave DTMF keypad open").changed() {
        app.keypad = app.config.keep_keypad_open;
        changed = true;
    }
    if ui.checkbox(&mut app.config.high_contrast, "High contrast (light)").changed() {
        theme::apply(ui.ctx(), app.config.high_contrast);
        changed = true;
    }
    if ui.checkbox(&mut app.config.always_on_top, "Always on top").changed() {
        set_on_top(ui.ctx(), app.config.always_on_top);
        changed = true;
    }
    heading(ui, &p, "Scan");
    let c = &mut app.config;
    let mut mode = (c.scan_stop, c.scan_timed);
    changed |= ui.radio_value(&mut mode, (false, false), "Carrier operated: move on once quiet").changed();
    ui.indent("dwell", |ui| {
        ui.add_enabled_ui(mode == (false, false), |ui| {
            ui.horizontal(|ui| {
                ui.label("Quiet for");
                changed |= number(ui, "dwell", &mut c.scan_dwell_s, 1, 60);
                ui.label("s");
            });
        });
    });
    changed |= ui.radio_value(&mut mode, (false, true), "Time operated: move on after a set time").changed();
    ui.indent("time", |ui| {
        ui.add_enabled_ui(mode == (false, true), |ui| {
            ui.horizontal(|ui| {
                ui.label("Stay for");
                changed |= number(ui, "stay", &mut c.scan_time_s, 1, 300);
                ui.label("s");
            });
        });
    });
    changed |= ui.radio_value(&mut mode, (true, false), "Seek: stop on the active node").changed();
    (c.scan_stop, c.scan_timed) = mode;
    note(ui, &p, "After a stop, press SCAN off and on to scan again.");
    heading(ui, &p, "When another node has traffic");
    for (mode, name) in [
        (FollowMode::Manual, "Keep transmit where I put it"),
        (FollowMode::Ask, "Ask before moving transmit"),
        (FollowMode::Last, "Move transmit to the last node heard"),
    ] {
        changed |= ui.radio_value(&mut app.config.follow, mode, name).changed();
    }
    note(ui, &p, "Transmit never moves while the talk button is held.");
    about(ui, &p);
    if changed {
        app.apply();
    }
}

/// Version, author and licence, as the GPL asks an interactive program to show.
fn about(ui: &mut egui::Ui, p: &Palette) {
    ui.add_space(10.0);
    heading(ui, p, "About");
    note(ui, p, &format!("ASL Dispatch {}", asld_core::build()));
    note(ui, p, &format!("{}. {}.", asld_core::COPYRIGHT, asld_core::VIBE));
    note(ui, p, asld_core::LICENSE_NOTE);
    ui.hyperlink_to("Source and licence", asld_core::SOURCE);
}

/// Log page: recent events and the diagnostic log switch.
fn log(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let idle = !app.engine_running();
    let saved =
        ui.add_enabled(idle, egui::Checkbox::new(&mut app.config.diagnostic_log, "Write a diagnostic log file"));
    if saved.changed() {
        app.dirty = true;
    }
    if !idle {
        note(ui, &p, "Disconnect all to change this.");
    }
    egui::ScrollArea::vertical().id_salt("events").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
        for line in app.events() {
            ui.label(RichText::new(line).monospace().size(12.0));
        }
    });
}
