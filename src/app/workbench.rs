use super::*;
use crate::settings::WriteTarget;
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};
mod tune;

pub(super) struct Review {
    plan: Box<Plan>,
    restore_file: Option<String>,
    preview: bool,
    checked_specs: bool,
}

impl Review {
    fn new(plan: Plan, preview: bool) -> Self {
        Self {
            plan: Box::new(plan),
            restore_file: None,
            preview,
            checked_specs: false,
        }
    }

    fn restore(
        target: WriteTarget,
        reference: &Component,
        path: &std::path::Path,
        preview: bool,
    ) -> Result<Self, String> {
        let devices = files::load(path)?;
        let controller = devices
            .iter()
            .find(|c| c.node == Node::Controller)
            .ok_or("Backup has no controller.")?;
        let mut review = Self::new(Plan::for_group(reference, controller, target)?, preview);
        review.restore_file = Some(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        );
        Ok(review)
    }
}

#[derive(Default)]
pub(super) struct Workbench {
    tuning: tune::Panel,
    pub target: Option<Node>,
    pub notice: String,
    pub progress: String,
    pub review: Option<Review>,
    draft: Vec<Component>,
    original: Vec<Component>,
    source: String,
    firmware_open: bool,
    filter: String,
    group: String,
    manual_levels: Option<u8>,
    pinned: bool,
    confirmed: bool,
    image: Option<files::Image>,
    image_error: String,
}

impl Workbench {
    pub(super) fn has_profile(&self, node: Node) -> bool {
        self.draft.iter().any(|c| c.node == node)
    }
    fn select(&mut self, target: Option<Node>) {
        self.target = target;
        self.group.clear();
        self.filter.clear();
        self.review = None;
        self.confirmed = false;
        self.firmware_open = false;
        self.image = None;
        self.image_error.clear();
    }
    pub(super) fn back(&mut self) {
        self.select(None);
    }
    fn selected(&self) -> Option<usize> {
        self.draft.iter().position(|c| Some(c.node) == self.target)
    }
    fn dirty(&self) -> bool {
        self.draft != self.original
    }
    fn replace(&mut self, data: Vec<Component>, source: String, pinned: bool) {
        self.tuning.clear_draft();
        self.manual_levels = None;
        self.original = data.clone();
        self.draft = data;
        self.source = source;
        self.pinned = pinned;
        // A changed scan order must never redirect a shortcut to another node.
        if pinned && self.selected().is_none() {
            self.select(self.draft.first().map(|d| d.node));
        } else {
            self.group.clear();
            self.filter.clear();
            self.review = None;
        }
    }
    pub fn receive(&mut self, data: &[Component]) {
        if self.pinned || self.dirty() {
            if self.notice.is_empty() {
                self.notice =
                    "Device values updated. Your profile is still open for comparison.".into()
            }
        } else {
            self.replace(data.to_vec(), "Last device read".into(), false);
        }
    }
    pub(super) fn may_replace(&self) -> bool {
        !self.dirty()
            || MessageDialog::new()
                .set_title("Unsaved profile")
                .set_description("Discard your unsaved changes?")
                .set_buttons(MessageButtons::YesNo)
                .show()
                == MessageDialogResult::Yes
    }
    pub(super) fn load(&mut self) {
        let Some(path) = profile_dialog().pick_file() else {
            return;
        };
        match files::load(&path) {
            Ok(devices) if self.may_replace() => {
                self.replace(
                    devices,
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    true,
                );
                self.notice = "Profile loaded locally. No device changes.".into();
            }
            Err(e) => {
                MessageDialog::new()
                    .set_title("Cannot load profile")
                    .set_description(&e)
                    .show();
            }
            _ => {}
        }
    }
    fn save(&mut self) {
        let Some(path) = profile_dialog()
            .set_file_name("Benchlink profile.json")
            .save_file()
        else {
            return;
        };
        self.notice = match files::save(&path, &self.draft, false) {
            Ok(()) => {
                self.source = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                self.pinned = true;
                self.original = self.draft.clone();
                "Profile saved and verified. No device changes.".into()
            }
            Err(e) => e,
        };
    }
}

fn group_actions(
    ui: &mut Ui,
    target: WriteTarget,
    reference: &Component,
    draft: &Component,
    preview: bool,
    busy: bool,
) -> Option<Result<Review, String>> {
    let name = target.name();
    let plan = Plan::for_group(reference, draft, target);
    if let Err(reason) = &plan {
        note(ui, reason);
    }
    let action = ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                !busy && plan.is_ok(),
                button(&format!("Review {name} changes"), true),
            )
            .clicked()
        {
            return Some(plan.map(|p| Review::new(p, preview)));
        }
        if ui
            .add_enabled(!busy, button(&format!("Restore {name}…"), false))
            .clicked()
        {
            let path = profile_dialog()
                .set_title(format!("Choose a Benchlink backup for {name}"))
                .pick_file()?;
            return Some(Review::restore(target, reference, &path, preview));
        }
        None
    });
    if preview {
        note(
            ui,
            "Preview only · Read matching controller and five-level display settings with the BESST adapter to enable transfer.",
        );
    }
    ui.add_space(6.);
    action.inner
}

fn profile_folder() -> Option<std::path::PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(ToOwned::to_owned))
}

fn backup_name(folder: &std::path::Path, group: &str) -> String {
    let base = format!("Before {group} changes");
    let mut name = format!("{base}.json");
    let mut index = 2;
    while folder.join(&name).exists() {
        name = format!("{base} ({index}).json");
        index += 1;
    }
    name
}

fn profile_dialog() -> FileDialog {
    let picker = FileDialog::new().add_filter("Benchlink profile", &["json"]);
    if let Some(folder) = profile_folder() {
        picker.set_directory(folder)
    } else {
        picker
    }
}
pub(super) fn button(label: &str, primary: bool) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(label.to_owned())
            .size(15.)
            .strong()
            .color(if primary { Color32::WHITE } else { INK }),
    )
    .min_size(vec2(105., 34.))
    .fill(if primary { TEAL } else { Color32::WHITE })
    .stroke(Stroke::new(1_f32, LINE))
    .corner_radius(7)
}

fn note(ui: &mut Ui, s: impl Into<String>) {
    ui.label(RichText::new(s).color(MUTED).size(14.));
}
fn title(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).strong().size(26.).color(INK));
    ui.add_space(8.);
}

impl App {
    pub(super) fn open_component(&mut self, node: Node) {
        self.desk.select(Some(node));
        let live = self.snapshot.components.iter().find(|c| c.node == node);
        if live.is_some_and(|c| c.blocks.is_empty()) && !self.busy {
            self.desk.notice.clear();
            self.request(Action::Read);
        }
    }
    pub(super) fn workspace(&mut self, ui: &mut Ui, node: Node) {
        title(ui, &format!("{} settings", node.label()));
        if self.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                note(
                    ui,
                    match self.action {
                        Action::Read | Action::Apply if !self.desk.progress.is_empty() => {
                            self.desk.progress.as_str()
                        }
                        Action::Read => "Identifying devices…",
                        Action::Apply => {
                            "Checking controller and verifying changes. Keep the adapter connected."
                        }
                        _ => "Scanning devices…",
                    },
                );
            });
        }
        if self.desk.review.is_some() && !self.busy {
            self.review_changes(ui);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.busy && self.requests.is_some(),
                    button("Read settings", true),
                )
                .clicked()
            {
                self.desk.notice.clear();
                self.request(Action::Read);
            }
            if ui
                .add_enabled(!self.busy, button("Load profile", false))
                .clicked()
            {
                self.desk.load()
            }
            if ui
                .add_enabled(!self.desk.draft.is_empty(), button("Save profile", false))
                .clicked()
            {
                self.desk.save()
            }
            if ui
                .add(button(
                    if self.desk.firmware_open {
                        "Hide firmware"
                    } else {
                        "Firmware"
                    },
                    self.desk.firmware_open,
                ))
                .clicked()
            {
                self.desk.firmware_open = !self.desk.firmware_open;
            }
            if (self.desk.pinned || self.desk.dirty())
                && ui
                    .add_enabled(
                        !self.busy
                            && self
                                .snapshot
                                .components
                                .iter()
                                .any(|c| !c.blocks.is_empty()),
                        button("Use device values", false),
                    )
                    .clicked()
                && self.desk.may_replace()
            {
                self.desk.replace(
                    self.snapshot.components.clone(),
                    "Last device read".into(),
                    false,
                );
                self.desk.notice.clear();
            }
        });
        ui.add_space(8.);
        if !self.desk.notice.is_empty() {
            ui.label(
                RichText::new(&self.desk.notice)
                    .strong()
                    .color(INK)
                    .size(15.),
            );
        }
        if self.desk.firmware_open {
            self.firmware(ui, node);
            ui.add_space(12.);
        }
        let Some(selected) = self.desk.selected() else {
            card().show(ui,|ui|{
                ui.set_width(ui.available_width());
                if self.busy {note(ui,format!("Waiting for {}…",node.label()));}
                else if self.snapshot.components.iter().any(|c|c.node==node && !c.blocks.is_empty()){
                    note(ui,"This component is missing from the open profile. Choose Use device values to view the current read.");
                }else{note(ui,"No settings available for this component. Read settings again or load a saved profile.");}
            });
            return;
        };
        let desk = &mut self.desk;
        if node == Node::Controller {
            desk.tuning_history(ui, selected);
        }
        ui.horizontal_wrapped(|ui| {
            note(
                ui,
                format!(
                    "{}{}",
                    desk.source,
                    if desk.dirty() {
                        "   ·   Unsaved changes"
                    } else {
                        ""
                    }
                ),
            );
            if desk.dirty() && ui.small_button("Undo all edits").clicked() && desk.may_replace() {
                desk.draft = desk.original.clone();
            }
        });
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            for d in &desk.draft {
                if ui
                    .selectable_label(
                        node == d.node,
                        RichText::new(d.node.label()).size(16.).strong(),
                    )
                    .clicked()
                {
                    desk.select(Some(d.node));
                    break;
                }
            }
        });
        ui.add_space(8.);
        if desk.target != Some(node) {
            return;
        }
        let saved_count = settings::assist::count(&desk.draft);
        let d = &mut desk.draft[selected];
        let live =
            self.snapshot.components.iter().find(|c| {
                c.node == d.node && c.bus == d.bus && c.id == d.id && !c.blocks.is_empty()
            });
        let baseline = &desk.original[selected];
        let live_count = live.and_then(|_| settings::assist::count(&self.snapshot.components));
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(d.id.hardware.as_deref().unwrap_or(d.node.label()))
                        .strong()
                        .size(18.)
                        .color(INK),
                );
                note(
                    ui,
                    format!(
                        "{}   ·   {}   ·   {} blocks",
                        d.bus,
                        d.id.firmware.as_deref().unwrap_or("No firmware ID"),
                        d.blocks.len()
                    ),
                );
            });
            note(
                ui,
                format!(
                    "{}   ·   {}",
                    d.id.serial.as_deref().unwrap_or("No serial"),
                    if live.is_some() {
                        "Matched to last settings read"
                    } else {
                        "Offline profile · no matching settings read"
                    }
                ),
            );
            ui.add_space(8.);
            if d.node == Node::Controller
                && d.blocks.contains_key(&settings::MAIN)
                && (desk.group.starts_with("Assist ") || desk.group.is_empty())
                && desk.filter.trim().is_empty()
            {
                let plan = live
                    .ok_or_else(|| "Read matching controller settings before applying.".to_string())
                    .and_then(|c| Plan::for_display(c, d, settings::assist::Layout(live_count)));
                ui.horizontal_wrapped(|ui| {
                    let clicked = ui
                        .add_enabled(
                            !self.busy && power::supported(&self.snapshot.adapter) && plan.is_ok(),
                            button("Review assist changes", true),
                        )
                        .clicked();
                    note(
                        ui,
                        if !power::supported(&self.snapshot.adapter) {
                            "Supported BESST adapter required for writes."
                        } else {
                            match &plan {
                                Ok(_) if settings::restricted_m820(d) => {
                                    "Levels 1–5 · current and speed. Review includes predicted adjustments."
                                }
                                Ok(_) => "Only level current and speed percentages can be applied.",
                                Err(s) => s,
                            }
                        },
                    );
                    if clicked {
                        desk.review = plan.ok().map(|p| Review::new(p, false));
                        desk.confirmed = false;
                        desk.notice.clear();
                    }
                });
            }
            let mut fields = settings::fields(d);
            if !fields.is_empty() {
                ui.add_space(10.);
                let mut groups = vec![];
                for f in &fields {
                    if !groups.contains(&f.group) {
                        groups.push(f.group)
                    }
                }
                if desk.group.is_empty() {
                    desk.group = groups[0].into()
                }
                ui.horizontal_wrapped(|ui| {
                    for g in groups {
                        if ui
                            .selectable_label(desk.group == g && desk.filter.is_empty(), g)
                            .clicked()
                        {
                            desk.group = g.into();
                            desk.filter.clear();
                        }
                    }
                });
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut desk.filter)
                            .desired_width(210.)
                            .hint_text("Search all settings"),
                    );
                    if !desk.filter.is_empty() && ui.small_button("Clear").clicked() {
                        desk.filter.clear()
                    }
                    note(
                        ui,
                        "Drag or click to edit. Changes stay in your profile until applied.",
                    );
                });
                ui.add_space(8.);
                if d.node == Node::Controller && desk.filter.trim().is_empty()
                    && let Some(group) = WriteTarget::for_group(&desk.group) {
                    let preview = live.is_none() || live_count != Some(5)
                        || !power::supported(&self.snapshot.adapter);
                    if let Some(result) = group_actions(ui, group, live.unwrap_or(baseline), d, preview, self.busy) {
                        desk.confirmed = false;
                        match result {
                            Ok(review) => {
                                desk.review = Some(review);
                                desk.notice.clear();
                            }
                            Err(e) => desk.notice = e,
                        }
                    }
                }
                let mut layout = settings::assist::Layout(live_count.or(saved_count));
                if d.blocks.contains_key(&settings::MAIN) {
                    if desk.group.starts_with("Assist ") || !desk.filter.trim().is_empty() {
                        editor::display_levels(
                            ui,
                            live_count,
                            saved_count,
                            &mut desk.manual_levels,
                        );
                    }
                    layout.0 = layout.0.or(desk.manual_levels);
                    layout.filter(&mut fields);
                }
                editor::rows(
                    ui,
                    d,
                    live.unwrap_or(baseline),
                    live.is_some(),
                    fields,
                    (&desk.group, &desk.filter),
                    layout,
                );
            } else if d.bus == "UART" {
                note(
                    ui,
                    "UART identity only. No settings decoder for this connection.",
                );
            } else {
                note(
                    ui,
                    "Read-only data. No verified tuning fields for this device.",
                );
            }
            ui.add_space(10.);
            let info = settings::details(d);
            if !info.is_empty() {
                egui::CollapsingHeader::new("Device details")
                    .id_salt(d.node as u8)
                    .default_open(d.node != Node::Controller)
                    .show(ui, |ui| {
                        editor::details(ui, d, info);
                    });
            }
            ui.collapsing("Technical details · saved data", |ui| {
                for (&key, b) in &d.blocks {
                    ui.label(RichText::new(format!("{key:04X}    {} bytes", b.len())).strong());
                    for line in b.chunks(16) {
                        ui.monospace(settings::hex(line));
                    }
                }
                let absent = settings::keys(d.node)
                    .iter()
                    .filter(|k| !d.blocks.contains_key(k))
                    .map(|k| format!("{k:04X}"))
                    .collect::<Vec<_>>();
                if d.bus == "CAN" && !absent.is_empty() {
                    note(ui, format!("Unavailable   {}", absent.join("  ")))
                }
            });
        });
    }

    fn review_changes(&mut self, ui: &mut Ui) {
        let Some(selected) = self.desk.selected() else {
            return;
        };
        let Some(review) = &mut self.desk.review else {
            return;
        };
        let plan = &review.plan;
        let group = plan.target();
        let name = group.name();
        let assist = matches!(group, WriteTarget::Assist(_));
        let experimental = !assist && group != WriteTarget::Torque;
        let restoring = review.restore_file.is_some();
        let preview = review.preview
            || !plan.matches_backup(&self.snapshot.components)
            || !power::supported(&self.snapshot.adapter);
        let target = &self.desk.draft[selected].id;
        let mut cancel = false;
        let mut refresh = false;
        let mut apply = false;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let action = if restoring { "restoration" } else { "changes" };
            ui.heading(format!("Review {name} {action}"));
            let model = target.hardware.as_deref().unwrap_or("");
            let serial = target.serial.as_deref().unwrap_or("");
            note(ui, format!("{model}   ·   {serial}"));
            if let Some(file) = &review.restore_file {
                note(ui, format!("Backup · {file}"));
                note(ui, "This review uses the backup. Your open profile stays unchanged.");
            }
            if preview {
                note(ui, if self.requests.is_some() {
                    "Preview only · Read settings again to refresh the comparison. Your draft stays open."
                } else {
                    "Offline window · Save the draft as a profile and load it in BESST diagnostics to review against the bike."
                });
            }
            ui.add_space(10.);
            ui.strong("Selected changes");
            for line in plan.changes() {
                ui.monospace(line);
            }
            let five_level = assist && settings::restricted_m820(&self.desk.draft[selected]);
            if five_level {
                ui.add_space(10.);
                ui.strong("Predicted controller adjustments");
                let adjustments = plan.adjustments();
                if adjustments.is_empty() {
                    note(ui,"No intermediate values are expected to change.");
                }
                for line in adjustments {
                    ui.monospace(line);
                }
                note(ui,"The controller calculates intermediate slots. Benchlink checks the complete result, including these predictions.");
                note(ui,"To restore, load the saved backup and review its selectable levels against the refreshed settings.");
            }
            ui.add_space(10.);
            let caution = if experimental {
                note(ui, "Experimental · Tested offline only. Benchlink applies the listed edits and checks the wheel, controller and torque blocks.");
                if plan.protection_change() {
                    ui.colored_label(Color32::DARK_RED, "Low-voltage encoding is unconfirmed. The displayed bytes are parts of protection settings. Never tune them by trial and error.");
                }
                note(ui, "Use assistance Off or level 1 with boost inactive.");
                group.caution()
            } else if !assist {
                note(ui,"Only the listed torque fields will change. Other controller data is preserved. Benchlink checks the complete torque and assist blocks after transfer.");
                note(ui, "Use assistance Off or level 1 with boost inactive.");
                group.caution()
            } else {
                note(ui,"Only selectable assist percentages are applied. Other profile edits stay on this PC.");
                if five_level {
                    "Leave assistance Off or at level 1 with boost inactive."
                } else {
                    "Experimental device write. Confirm compatibility before applying."
                }
            };
            ui.label(RichText::new(caution).strong().color(Color32::from_rgb(154, 71, 12)));
            if preview {
                ui.horizontal_wrapped(|ui| {
                    cancel = ui.add(button("Back", false)).clicked();
                    if self.requests.is_some() {
                        refresh=ui.add(button("Read settings",true)).clicked();
                    }
                });
                return;
            }
            note(ui,"Keep the bike stationary, pedals clear and power stable. Disconnecting during a write may require service. A verified settings backup is required before the transfer.");
            if experimental {
                ui.checkbox(&mut review.checked_specs, "I verified the values against the installed hardware and its specifications.");
            }
            ui.checkbox(&mut self.desk.confirmed,"I checked the target and settings and want to write these changes.");
            ui.horizontal_wrapped(|ui| {
                cancel = ui.add(button("Back", false)).clicked();
                let label = if restoring { "Save backup and restore…" } else { "Save backup and apply…" };
                apply = ui.add_enabled(self.desk.confirmed && (!experimental || review.checked_specs), button(label, true)).clicked();
            });
            if !self.desk.notice.is_empty() {
                note(ui, &self.desk.notice)
            }
        });
        let ready = !preview && self.desk.confirmed && (!experimental || review.checked_specs);
        if cancel || refresh {
            self.desk.review = None;
            self.desk.confirmed = false;
            if refresh {
                self.desk.notice.clear();
                self.request(Action::Read);
            }
            return;
        }
        if apply
            && ready
            && let Some(path) = profile_dialog()
                .set_file_name(backup_name(&profile_folder().unwrap_or_default(), name))
                .save_file()
        {
            match files::save(&path, &self.snapshot.components, true) {
                Err(e) => self.desk.notice = e,
                Ok(()) => {
                    let plan = self.desk.review.take().map(|review| review.plan);
                    self.desk.confirmed = false;
                    self.desk.notice.clear();
                    self.submit(Action::Apply, plan);
                }
            }
        }
    }

    fn firmware(&mut self, ui: &mut Ui, node: Node) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading(format!("{} firmware", node.label()));
            ui.add_space(10.);
            egui::Grid::new("versions")
                .striped(true)
                .spacing([20., 10.])
                .show(ui, |ui| {
                    ui.strong("Device");
                    ui.strong("Hardware");
                    ui.strong("Firmware");
                    ui.end_row();
                    let mut row = |name: &str, id: &Identity| {
                        ui.label(name);
                        ui.monospace(id.hardware.as_deref().unwrap_or("—"));
                        ui.monospace(id.firmware.as_deref().unwrap_or("—"));
                        ui.end_row();
                    };
                    let live = self.snapshot.components.iter().find(|c| c.node == node);
                    if let Some(c) = live {
                        row(c.node.label(), &c.id);
                    }
                    if let Some(i) = self.desk.selected()
                        && live.is_none_or(|c| c.id != self.desk.draft[i].id)
                    {
                        row("Profile", &self.desk.draft[i].id);
                    }
                    row("BESST adapter", &self.snapshot.adapter);
                });
        });
        ui.add_space(14.);
        card().show(ui,|ui|{
            ui.set_width(ui.available_width());
            ui.heading("Inspect a local file");
            note(ui,"Check an Intel HEX file or identify a BIN file by its SHA-256 fingerprint.");
            ui.add_space(10.);
            if ui.add(button("Choose firmware…",true)).clicked()
                && let Some(path)=FileDialog::new().add_filter("Firmware",&["bin","hex"]).pick_file(){
                self.desk.image_error.clear();
                self.desk.image=match files::inspect(&path){Ok(img)=>Some(img),Err(e)=>{self.desk.image_error=e;None}};
            }
            if let Some(img)=&self.desk.image{
                ui.strong(&img.name);
                note(ui,&img.info);
                ui.monospace(&img.digest);
                if ui.small_button("Copy SHA-256").clicked(){ui.ctx().copy_text(img.digest.clone())}
            }
            if !self.desk.image_error.is_empty(){ui.label(&self.desk.image_error);}
            ui.add_space(10.);
            note(ui,"Inspection only. Device compatibility and authenticity have not been verified. Flashing is unavailable.");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(node: Node) -> Component {
        Component {
            node,
            bus: "CAN",
            id: Identity::default(),
            blocks: Default::default(),
        }
    }

    #[test]
    fn repeated_backup_suggests_unused_filename() {
        let folder =
            std::env::temp_dir().join(format!("benchlink-backup-{}", crate::mcp::token().unwrap()));
        std::fs::create_dir(&folder).unwrap();
        for name in [
            "Before torque changes.json",
            "Before torque changes (2).json",
        ] {
            assert_eq!(backup_name(&folder, "torque"), name);
            std::fs::File::create_new(folder.join(name)).unwrap();
        }
        assert_eq!(
            backup_name(&folder, "torque"),
            "Before torque changes (3).json"
        );
        for name in [
            "Before torque changes.json",
            "Before torque changes (2).json",
        ] {
            std::fs::remove_file(folder.join(name)).unwrap();
        }
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn five_level_editor_and_advanced_view_do_not_change_the_profile() {
        let mut controller = component(Node::Controller);
        let mut main = vec![0; 64];
        main[1] = 13;
        main[40..49].copy_from_slice(&[20, 25, 30, 35, 42, 50, 60, 70, 100]);
        main[49..58].fill(100);
        main[63] = main[..63].iter().copied().fold(0u8, u8::wrapping_add);
        controller.blocks.insert(settings::MAIN, main);
        let mut hmi = component(Node::Display);
        hmi.blocks
            .insert(settings::assist::STATUS, vec![0x55, 3, 0, 1]);
        let mut desk = Workbench::default();
        desk.replace(vec![controller, hmi], "Test".into(), true);
        // Render actual editor widgets without starting a hardware worker.
        let mut app = App {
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
        let ctx = egui::Context::default();
        ctx.style_mut(|style| style.animation_time = 0.);
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(960., 1400.),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.workspace(ui, Node::Controller));
            })
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos)),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        frame(vec![]);
        let closed = frame(vec![]);
        assert!(closed.iter().any(|(s, _)| s.contains("5 assist levels")));
        assert!(closed.iter().any(|(s, _)| s == "Level 5"));
        assert!(!closed.iter().any(|(s, _)| s == "Level 6"));
        assert!(closed.iter().any(|(s, _)| s == "3.25 A"));
        let pos = closed
            .iter()
            .find(|(s, _)| s.starts_with("Advanced"))
            .unwrap()
            .1
            + vec2(10., 5.);
        for pressed in [true, false] {
            frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
        frame(vec![]);
        let open = frame(vec![]);
        assert_eq!(open.iter().filter(|(s, _)| s == "Intermediate").count(), 4);
        for expected in ["12% *", "50% *", "42%"] {
            assert!(open.iter().any(|(s, _)| s == expected));
        }
        assert!(!app.desk.dirty());
    }

    #[test]
    fn component_shortcuts_follow_device_across_scans() {
        let mut desk = Workbench::default();
        desk.select(Some(Node::Battery));
        desk.receive(&[component(Node::Controller), component(Node::Battery)]);
        assert_eq!(desk.selected(), Some(1));
        desk.receive(&[component(Node::Battery), component(Node::Display)]);
        assert_eq!(desk.selected(), Some(0));
        desk.receive(&[component(Node::Display)]);
        assert_eq!(desk.selected(), None);
        assert_eq!(desk.target, Some(Node::Battery));
    }

    #[test]
    fn returning_from_firmware_keeps_offline_edits_and_clears_device_state() {
        let mut desk = Workbench::default();
        desk.replace(
            vec![component(Node::Controller), component(Node::Display)],
            "Profile".into(),
            true,
        );
        assert_eq!(desk.selected(), Some(0));
        desk.draft[0].blocks.insert(settings::WHEEL, vec![1; 6]);
        desk.firmware_open = true;
        desk.filter = "wheel".into();
        desk.back();
        assert!(desk.target.is_none());
        desk.select(Some(Node::Display));
        assert!(desk.dirty());
        assert_eq!(desk.selected(), Some(1));
        assert!(!desk.firmware_open);
        assert!(desk.filter.is_empty());
    }
}
