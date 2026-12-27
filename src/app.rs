use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::{
    files,
    power::{self, Action, Session, Status},
    protocol::Node,
    scan::{self, Component, Identity, Snapshot},
    settings::{self, Plan},
    usb,
};
use eframe::egui::{self, Align, Color32, Frame, Layout, RichText, Stroke, Ui, vec2};

const INK: Color32 = Color32::from_rgb(21, 40, 54);
const MUTED: Color32 = Color32::from_rgb(82, 103, 117);
const TEAL: Color32 = Color32::from_rgb(0, 111, 106);
const MINT: Color32 = Color32::from_rgb(106, 229, 198);
const LINE: Color32 = Color32::from_rgb(214, 225, 229);
const PAPER: Color32 = Color32::from_rgb(242, 246, 248);

mod editor;
mod workbench;
use workbench::Workbench;
struct Command {
    action: Action,
    plan: Option<Box<Plan>>,
}

enum Event {
    Progress(String),
    Feedback(String),
    Started(Action),
    Identified(Identity),
    Done(Result<Snapshot, String>, Status),
    Checked(Status),
}

struct App {
    requests: Option<Sender<Command>>,
    worker: Option<std::thread::JoinHandle<()>>,
    events: Receiver<Event>,
    snapshot: Snapshot,
    power: Status,
    desk: Workbench,
    action: Action,
    busy: bool,
    finished: Option<Instant>,
}

fn read_settings(
    reader: &crate::protocol::Reader,
    notify: &impl Fn(Event),
) -> Result<Snapshot, String> {
    reader.discard_pending()?;
    let mut data = scan::scan_reader(reader, |id| notify(Event::Identified(id.clone())))?;
    let warnings = settings::read(reader, &mut data, |node, key| {
        notify(Event::Progress(format!(
            "Reading {} · {key:04X}",
            node.label()
        )))
    })?;
    if !warnings.is_empty() {
        notify(Event::Feedback(warnings.join(" · ")))
    }
    Ok(data)
}

fn apply_then_refresh(
    plan: &Plan,
    apply: impl FnOnce(&Plan) -> Result<(), String>,
    refresh: impl FnOnce() -> Result<Snapshot, String>,
) -> Result<Snapshot, String> {
    apply(plan)?;
    let result = refresh().and_then(|data| {
        if !power::supported(&data.adapter) {
            return Err("The adapter did not confirm its identity.".into());
        }
        plan.check_refresh(&data)?;
        Ok(data)
    });
    result.map_err(|e|format!("Write verified. Refresh incomplete. {e} Use Read settings before the next write. Your edits are retained."))
}

impl App {
    fn new(ctx: egui::Context, offline: Option<Workbench>) -> Self {
        let mut visuals = egui::Visuals::light();
        visuals.selection.bg_fill = Color32::from_rgb(195, 237, 229);
        visuals.selection.stroke = Stroke::new(1_f32, TEAL);
        visuals.widgets.active.bg_fill = TEAL;
        visuals.widgets.inactive.bg_fill = PAPER;
        visuals.faint_bg_color = Color32::from_rgb(245, 249, 250);
        ctx.set_visuals(visuals);
        // The explicit offline preview has no path to USB or power control.
        if let Some(desk) = offline {
            return Self {
                requests: None,
                worker: None,
                events: mpsc::channel().1,
                snapshot: Snapshot::default(),
                power: Status::default(),
                desk,
                action: Action::Read,
                busy: false,
                finished: None,
            };
        }
        let (send, requests) = mpsc::channel();
        let (publish, events) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let notify = |event| {
                let _ = publish.send(event);
                ctx.request_repaint();
            };
            let mut previous = usb::presence();
            let mut session = Session::default();
            let mut pending = Some(Command {
                action: Action::Scan,
                plan: None,
            });
            let mut last_check = Instant::now();
            loop {
                if let Some(Command { action, plan }) = pending.take() {
                    notify(Event::Started(action));
                    let delay = match action {
                        Action::Read | Action::Apply => {
                            let result = session.with_reader(|reader| {
                                if action == Action::Read {
                                    return read_settings(reader, &notify);
                                }
                                let plan = plan.as_deref().ok_or("Missing review.")?;
                                let adapter = Identity::read(|f| reader.adapter(f))?;
                                if !power::supported(&adapter) {
                                    return Err("Unsupported adapter. Nothing sent.".into());
                                }
                                apply_then_refresh(
                                    plan,
                                    |p| p.apply(reader),
                                    || {
                                        notify(Event::Progress("Refreshing settings…".into()));
                                        read_settings(reader, &notify)
                                    },
                                )
                            });
                            if action == Action::Apply {
                                match &result {
                                    Ok(snapshot) => {
                                        if let Some(p) = plan.as_ref() {
                                            let mut message = format!(
                                                "Verified {} settings and refreshed device values.",
                                                p.target().name()
                                            );
                                            if let Err(e) = crate::history::folder(p.original())
                                                .and_then(|dir| {
                                                    crate::history::verified(&dir, p, snapshot)
                                                })
                                            {
                                                message.push_str(&format!(
                                                    " History unavailable ({e}). Keep your backup."
                                                ));
                                            } else {
                                                message.push_str(" Saved in Ride history.");
                                            }
                                            notify(Event::Feedback(message));
                                        }
                                    }
                                    Err(e) => notify(Event::Feedback(e.clone())),
                                }
                            }
                            if session.status.requested_since.is_some() {
                                session.status.last_check = Some(
                                    result
                                        .as_ref()
                                        .is_ok_and(|s| power::responding(s, Node::Controller)),
                                );
                            }
                            notify(Event::Done(result, session.status));
                            last_check = Instant::now();
                            continue;
                        }
                        Action::Scan => Ok(0),
                        Action::On => session
                            .start()
                            .map(|started| if started { 5500 } else { 0 }),
                        Action::Off => session.release().map(|_| 1100),
                    };
                    let delay = match delay {
                        Ok(ms) => ms,
                        Err(error) => {
                            notify(Event::Done(Err(error), session.status));
                            continue;
                        }
                    };
                    // Allow Off or window close to interrupt the boot delay.
                    if delay > 0 {
                        match requests.recv_timeout(Duration::from_millis(delay)) {
                            Ok(next) => {
                                pending = Some(next);
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => (),
                        }
                    }
                    let result = session.scan(|id| notify(Event::Identified(id.clone())));
                    if result.is_err() {
                        session.status.last_check = Some(false);
                    }
                    notify(Event::Done(result, session.status));
                    last_check = Instant::now();
                }
                pending = match requests.recv_timeout(Duration::from_millis(1000)) {
                    Ok(command) => Some(command),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                };
                let current = usb::presence();
                if current.is_some() && current != previous {
                    previous = current;
                    session = Session::default();
                    if pending.as_ref().is_some_and(|c| c.action == Action::Apply) {
                        notify(Event::Feedback(
                            "USB device changed. Write cancelled.".into(),
                        ));
                    }
                    pending = Some(Command {
                        action: Action::Scan,
                        plan: None,
                    });
                } else if pending.is_none()
                    && session.status.requested_since.is_some()
                    && last_check.elapsed() >= Duration::from_secs(3)
                {
                    if let Err(error) = session.check_controller() {
                        session.status.last_check = Some(false);
                        notify(Event::Done(Err(error), session.status));
                    } else {
                        notify(Event::Checked(session.status));
                    }
                    last_check = Instant::now();
                }
            }
        });
        Self {
            requests: Some(send),
            worker: Some(worker),
            action: Action::Scan,
            power: Status::default(),
            desk: Workbench::default(),
            events,
            snapshot: Snapshot::default(),
            busy: true,
            finished: None,
        }
    }

    fn process_events(&mut self) {
        for event in self.events.try_iter() {
            match event {
                Event::Feedback(msg) => self.desk.notice = msg,
                Event::Progress(msg) => self.desk.progress = msg,
                Event::Started(action) => {
                    self.desk.progress.clear();
                    self.desk.review = None;
                    self.action = action;
                    self.snapshot.components.clear();
                    self.snapshot.observed.clear();
                    self.snapshot.message = None;
                    self.busy = true;
                    self.finished = None;
                }
                Event::Identified(id) => self.snapshot.adapter = id,
                Event::Checked(status) => self.power = status,
                Event::Done(result, status) => {
                    if self.action == Action::Apply {
                        self.desk.after_transfer();
                    }
                    self.power = status;
                    self.busy = false;
                    self.finished = Some(Instant::now());
                    if self.action == Action::Read {
                        match &result {
                            Ok(data) if !data.components.is_empty() => {
                                self.desk.receive(&data.components);
                            }
                            Ok(data) => {
                                self.desk.notice = data.message.clone().unwrap_or_else(|| {
                                    "No components replied. Previous profile retained.".into()
                                })
                            }
                            Err(e) => self.desk.notice = e.clone(),
                        }
                    }
                    self.snapshot = result.unwrap_or_else(|message| Snapshot {
                        message: Some(message),
                        ..Default::default()
                    });
                }
            }
        }
    }

    fn request(&mut self, action: Action) {
        self.submit(action, None)
    }
    fn submit(&mut self, action: Action, plan: Option<Box<Plan>>) {
        if let Some(sender) = &self.requests
            && sender.send(Command { action, plan }).is_ok()
        {
            self.action = action;
            self.busy = true;
            self.finished = None;
        }
    }

    fn power_controls(&mut self, ui: &mut Ui) {
        let available = power::supported(&self.snapshot.adapter);
        let requested = self.power.requested_since.is_some();
        let can_start = available && !self.busy && !requested;
        let can_stop = (available || requested) && (!self.busy || self.action == Action::On);
        let status = match self.action {
            Action::Read if self.busy => "Reading settings…",
            Action::Apply if self.busy => "Verifying changes…",
            Action::On if self.busy => "Waiting for startup…",
            Action::Off if self.busy => "Releasing power…",
            _ if self.busy => "Checking power…",
            Action::Off
                if available
                    && !requested
                    && !power::responding(&self.snapshot, Node::Controller)
                    && !power::responding(&self.snapshot, Node::Display)
                    && power::responding(&self.snapshot, Node::Battery) =>
            {
                "Off · battery online"
            }
            _ if !available && !requested => "Power controls unavailable",
            _ => power::state_label(&self.snapshot, self.power),
        };
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut summary = status.to_owned();
            if let Some(start) = self.power.requested_since
                && !self.busy
            {
                let seconds = start.elapsed().as_secs();
                summary.push_str(&format!("  ·  {:02}:{:02}", seconds / 60, seconds % 60));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Bike power").size(18.).strong().color(INK));
                ui.label(RichText::new(summary).size(14.).color(MUTED));
            });
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                for (action, label, enabled) in [
                    (Action::On, "Power On", can_start),
                    (Action::Off, "Power Off", can_stop),
                ] {
                    let active = requested && action == Action::On;
                    let fill = if active { TEAL } else { PAPER };
                    let color = if active { Color32::WHITE } else { INK };
                    let button =
                        egui::Button::new(RichText::new(label).size(15.).strong().color(color))
                            .fill(fill)
                            .stroke(Stroke::new(1_f32, LINE))
                            .corner_radius(7)
                            .min_size(vec2(126., 36.));
                    if ui.add_enabled(enabled, button).clicked() {
                        self.request(action);
                    }
                }
            });
            ui.add_space(6.);
            let hint = if !available && self.snapshot.adapter.present() {
                "Power control supports BESST.UC 3.0.3 with firmware BSF33.062."
            } else {
                "Power On keeps the bike awake. Use Power Off before disconnecting the adapter."
            };
            ui.label(RichText::new(hint).size(13.).color(MUTED));
        });
    }

    fn header(&self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header")
            .frame(
                Frame::new()
                    .fill(INK)
                    .inner_margin(egui::Margin::symmetric(28, 15)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(30., 28.), egui::Sense::hover());
                    let start = rect.left_center();
                    let end = rect.right_center();
                    let points = [
                        start,
                        start + vec2(7., 0.),
                        start + vec2(12., -10.),
                        start + vec2(18., 10.),
                        end - vec2(7., 0.),
                        end,
                    ];
                    ui.painter().add(egui::Shape::line(
                        points.to_vec(),
                        Stroke::new(2.6_f32, MINT),
                    ));
                    ui.label(
                        RichText::new("Benchlink")
                            .strong()
                            .size(22.)
                            .color(Color32::WHITE),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new("Offline   /   Local profiles")
                                .size(14.)
                                .color(MINT),
                        );
                    });
                });
            });
    }

    fn adapter(&self, ui: &mut Ui) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("BESST adapter").strong().color(INK).size(19.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.snapshot.adapter.present() {
                        ui.label(
                            RichText::new("Connected  ·  USB HID")
                                .strong()
                                .color(TEAL)
                                .size(14.),
                        );
                    } else if self.busy {
                        ui.spinner();
                    }
                });
            });
            ui.add_space(12.);
            if let Some(message) = &self.snapshot.message {
                ui.label(
                    RichText::new(message)
                        .size(15.)
                        .color(Color32::from_rgb(153, 72, 15)),
                );
            } else if self.snapshot.adapter.present() {
                details(ui, &self.snapshot.adapter);
            } else {
                ui.label(
                    RichText::new("Looking for the adapter…")
                        .size(15.)
                        .color(MUTED),
                );
            }
        });
    }

    fn components(&mut self, ui: &mut Ui) {
        let ready = self.snapshot.adapter.present();
        let tally = if self.busy {
            "Scanning…".to_owned()
        } else if ready {
            format!("{} identified", self.snapshot.components.len())
        } else {
            "Waiting for adapter".to_owned()
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Bike components")
                    .strong()
                    .size(19.)
                    .color(INK),
            );
            if ui
                .add_enabled(!self.busy, egui::Link::new("Load profile…"))
                .clicked()
            {
                self.desk.load();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(tally).size(14.).color(MUTED));
            });
        });
        ui.add_space(8.);
        let mut open = None;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (index, node) in Node::ALL.into_iter().enumerate() {
                if index != 0 {
                    ui.add_space(8.);
                    ui.separator();
                    ui.add_space(8.);
                }
                let found = self.snapshot.components.iter().find(|c| c.node == node);
                let saved = self.desk.has_profile(node);
                let available = found.is_some() || saved;
                let rail = if available { 62. } else { 210. };
                ui.horizontal_top(|ui| {
                    let width = ui.available_width() - rail - ui.spacing().item_spacing.x;
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.horizontal(|ui| {
                            let (dot, _) =
                                ui.allocate_exact_size(vec2(12., 24.), egui::Sense::hover());
                            ui.painter().circle_filled(
                                dot.center(),
                                4.,
                                if found.is_some() { TEAL } else { LINE },
                            );
                            ui.label(RichText::new(node.label()).size(16.).color(INK));
                        });
                        if let Some(c) = found {
                            ui.add_space(6.);
                            details(ui, &c.id);
                        } else if saved {
                            ui.label(RichText::new("Available in profile").size(13.).color(MUTED));
                        }
                    });
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        ui.set_width(rail);
                        let status = match found {
                            Some(c) => c.bus,
                            None if !ready => "Waiting",
                            None if self.busy => "Checking…",
                            None if !saved && self.snapshot.observed.contains(&node) => {
                                "CAN activity · ID unavailable"
                            }
                            None => "No reply",
                        };
                        ui.label(RichText::new(status).size(14.).color(if found.is_some() {
                            TEAL
                        } else {
                            MUTED
                        }));
                        if available {
                            let more = egui::Button::new("")
                                .min_size(vec2(36., 28.))
                                .fill(PAPER)
                                .corner_radius(6)
                                .stroke(Stroke::new(1_f32, LINE));
                            let response = ui
                                .add_enabled(!self.busy, more)
                                .on_hover_text(format!("Open {} settings", node.label()));
                            // Center the ellipsis independently of the text baseline.
                            for dx in [-7., 0., 7.] {
                                ui.painter().circle_filled(
                                    response.rect.center() + vec2(dx, 0.),
                                    2.,
                                    if self.busy { MUTED } else { TEAL },
                                );
                            }
                            if response.clicked() {
                                open = Some(node);
                            }
                        }
                    });
                });
            }
        });
        if let Some(node) = open {
            self.open_component(node);
        }
        ui.add_space(12.);
        if ready && !self.busy && self.snapshot.components.len() < Node::ALL.len() {
            ui.label(RichText::new("Scan again after connecting or powering on a component. Sleeping devices may be silent.").size(14.).color(MUTED));
        }
    }
}

fn details(ui: &mut Ui, id: &Identity) {
    ui.columns(3, |cols| {
        for (column, (title, value)) in cols.iter_mut().zip([
            ("Hardware", &id.hardware),
            ("Firmware", &id.firmware),
            ("Serial number", &id.serial),
        ]) {
            column.label(RichText::new(title).size(13.).color(MUTED));
            column.label(
                RichText::new(value.as_deref().unwrap_or("Unavailable"))
                    .monospace()
                    .size(14.)
                    .color(INK),
            );
        }
    });
}

fn card() -> Frame {
    Frame::new()
        .fill(Color32::WHITE)
        .corner_radius(12)
        .stroke(Stroke::new(1_f32, LINE))
        .inner_margin(18)
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.process_events();
        self.poll_tuning(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && !self.desk.may_replace() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        self.header(ctx);
        egui::CentralPanel::default()
            .frame(Frame::new().fill(PAPER).inner_margin(28))
            .show(ctx, |ui| {
                if self.desk.target.is_some() {
                    ui.horizontal(|ui| {
                        if ui
                            .link(
                                RichText::new("Back to bike components")
                                    .size(16.)
                                    .color(TEAL),
                            )
                            .clicked()
                        {
                            self.desk.back();
                        }
                        if self.power.requested_since.is_some() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add_enabled(!self.busy, workbench::button("Power Off", false))
                                    .clicked()
                                {
                                    self.desk.review = None;
                                    self.request(Action::Off);
                                }
                            });
                        }
                    });
                    ui.add_space(14.);
                }
                egui::ScrollArea::vertical()
                    .id_salt(self.desk.target.map(|node| node as u8))
                    .show(ui, |ui| {
                        if let Some(node) = self.desk.target {
                            self.workspace(ui, node);
                            return;
                        }
                        if self.requests.is_none() {
                            ui.heading("Offline profile");
                            ui.label("USB disconnected in this window · Draft changes only");
                            ui.add_space(12.);
                            self.tuning_card(ui);
                            ui.add_space(18.);
                            self.components(ui);
                            return;
                        }
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Device scan").size(28.).strong().color(INK),
                                );
                                let status = match self.finished {
                                    Some(time) => {
                                        let seconds = time.elapsed().as_secs();
                                        ctx.request_repaint_after(Duration::from_secs(1));
                                        if seconds < 60 {
                                            format!("Last scan {seconds}s ago")
                                        } else {
                                            format!("Last scan {} min ago", seconds / 60)
                                        }
                                    }
                                    None if self.action == Action::Off => {
                                        "Checking shutdown…".into()
                                    }
                                    None if self.snapshot.adapter.present() => {
                                        "Reading component identities…".into()
                                    }
                                    None => "Checking USB connection…".into(),
                                };
                                ui.label(RichText::new(status).size(14.).color(MUTED));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let label = if self.busy {
                                    "Scanning…"
                                } else {
                                    "Scan again"
                                };
                                let button = egui::Button::new(
                                    RichText::new(label)
                                        .size(15.)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .min_size(vec2(132., 40.))
                                .fill(TEAL)
                                .corner_radius(8);
                                if ui.add_enabled(!self.busy, button).clicked() {
                                    self.request(Action::Scan);
                                }
                            });
                        });
                        ui.add_space(12.);
                        self.adapter(ui);
                        ui.add_space(12.);
                        self.power_controls(ui);
                        ui.add_space(12.);
                        self.tuning_card(ui);
                        ui.add_space(18.);
                        self.components(ui);
                    });
            });
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // Let the USB worker release the original handle before Windows exits.
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn run(path: Option<&std::path::Path>) -> Result<(), String> {
    let offline = path.map(Workbench::offline_mcp).transpose()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960., 920.])
            .with_min_inner_size([580., 460.]),
        ..Default::default()
    };
    eframe::run_native(
        if offline.is_some() {
            "Benchlink - Offline tuning"
        } else {
            "Benchlink - BESST diagnostics"
        },
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc.egui_ctx.clone(), offline)))),
    )
    .map_err(|e| e.to_string())
}
