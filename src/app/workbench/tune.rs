use super::*;
use crate::{
    history, mcp,
    tuning::{self, Proposal},
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tuning::chat::{self, Provider};
use tuning::evidence;

struct Pending {
    rx: Receiver<Result<chat::Reply, String>>,
    cancel: Arc<AtomicBool>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Panel {
    input: String,
    submitted: String,
    message: String,
    source: String,
    candidate: Option<Proposal>,
    undo: Option<Proposal>,
    bridge: Option<mcp::Bridge>,
    revision: String,
    basis: Option<(Component, Option<u8>)>,
    provider: Provider,
    turns: Vec<(String, String)>,
    last_preview: Option<Value>,
    owner: Option<Identity>,
    status: String,
    model: String,
    pending: Option<Pending>,
    log: Vec<history::Entry>,
    log_error: String,
    feedback: String,
    selected_tune: Option<String>,
    goal: Option<usize>,
    outcome: Option<&'static str>,
    library_topic: usize,
    sent_topics: Vec<usize>,
    share_log: bool,
    reload_log: bool,
}

impl Panel {
    pub(super) fn clear_draft(&mut self) {
        self.last_preview = None;
        self.candidate = None;
        self.undo = None;
        self.cancel_chat();
        self.basis = None;
        self.message.clear();
        self.submitted.clear();
    }
    fn sync(&mut self, d: &Component, count: Option<u8>) {
        if self.owner.as_ref() != Some(&d.id) {
            if self.owner.is_some() {
                self.clear_chat();
            }
            self.owner = Some(d.id.clone());
            self.feedback.clear();
            self.selected_tune = None;
            self.outcome = None;
            self.goal = None;
            self.share_log = false;
            self.reload_log = true;
        }
        if self.reload_log {
            self.reload_log = false;
            self.log.clear();
            self.log_error.clear();
            match history::folder(d).and_then(|dir| history::recent(&dir, d)) {
                Ok(entries) => self.log = entries,
                Err(e) => self.log_error = e,
            }
            if self
                .selected_tune
                .as_ref()
                .is_some_and(|id| !self.log.iter().any(|e| &e.id == id))
            {
                self.selected_tune = None;
                self.outcome = None;
                self.goal = None;
            }
        }
        if !self
            .basis
            .as_ref()
            .is_some_and(|(b, c)| b == d && *c == count)
        {
            self.candidate = None;
            self.last_preview = None;
            self.cancel_chat();
            self.basis = Some((d.clone(), count));
            self.revision = mcp::token().unwrap_or_default();
            self.message.clear();
            self.submitted.clear();
            if self
                .undo
                .as_ref()
                .is_some_and(|p| p.after != *d || p.count != count)
            {
                self.undo = None;
            }
        }
    }
    fn suggest(
        &mut self,
        d: &Component,
        count: Option<u8>,
        request: &str,
        via: &str,
    ) -> Result<Value, String> {
        let proposal = tuning::propose(d, count, request)?;
        let data = json!({"status":"Preview only. Awaiting local review in Benchlink.","group":proposal.group,"explanation":proposal.why,"changes":proposal.changes});
        self.candidate = Some(proposal);
        self.source = format!("{via}  ·  {request}");
        self.message.clear();
        Ok(data)
    }
    fn tool(
        &mut self,
        d: &Component,
        count: Option<u8>,
        name: &str,
        args: &Value,
    ) -> Result<Value, String> {
        if self.revision.is_empty() {
            return Err("Session unavailable.".into());
        }
        match name {
            "benchlink_context" => {
                let mut context = tuning::summary(d, count);
                context["revision"] = json!(self.revision);
                context["submitted_request"] = json!(self.submitted);
                if let Some(q) = args["topic"].as_str() {
                    context["evidence"] = evidence::lookup(&evidence::select(q, &[]), Some(d), q);
                }
                Ok(context)
            }
            "benchlink_propose" => {
                if args["revision"] != self.revision {
                    return Err("Draft changed. Refresh benchlink_context.".into());
                }
                if self.candidate.is_some() || self.pending.is_some() {
                    return Err("Finish the current preview in Benchlink first.".into());
                }
                let request = args["request"].as_str().ok_or("Missing request.")?;
                if tuning::level_timing_request(request) {
                    let why = tuning::scope_warning(request, count);
                    self.message = format!("MCP · {request}\n{why}");
                    self.revision = mcp::token().unwrap_or_default();
                    return Ok(
                        json!({"status":"unsupported_scope","explanation":why,"changes":[],"can_stage":false}),
                    );
                }
                let data = self.suggest(d, count, request, "MCP")?;
                self.revision = mcp::token().unwrap_or_default();
                Ok(data)
            }
            _ => Err("Unsupported tool.".into()),
        }
    }
    fn clear_chat(&mut self) {
        self.sent_topics.clear();
        self.share_log = false;
        self.last_preview = None;
        self.pending = None;
        self.turns.clear();
        self.input.clear();
        self.status.clear();
        self.reset_input();
    }
    fn context(&self, target: Option<(&Component, Option<u8>)>, request: &str) -> Value {
        let history: Vec<_> = self
            .turns
            .iter()
            .skip(self.turns.len().saturating_sub(6))
            .map(|(r, a)| json!({"rider":r,"assistant":a}))
            .collect();
        let indices = evidence::select(request, &self.turns);
        let rides = match target {
            Some((d, count)) if self.share_log => history::for_chat(&self.log, &indices, d, count),
            _ => Vec::new(),
        };
        let library = evidence::lookup(&indices, target.map(|(d, _)| d), request);
        json!({"draft":target.map(|(d,count)|tuning::summary(d,count)), "history":history, "request":request, "recent_rides":rides,"prior_unstaged_preview":self.last_preview,"evidence":library})
    }
    fn submit(&mut self, target: Option<(&Component, Option<u8>)>, ctx: &egui::Context) {
        self.reset_input();
        let request = self.input.trim().to_owned();
        if self.provider == Provider::Offline {
            self.submitted = request.clone();
            if let Some((d, count)) = target
                && let Err(e) = self.suggest(d, count, &request, "Offline")
            {
                self.message = e;
            }
            return;
        }
        let data = self.context(target, &request);
        self.sent_topics = evidence::select(&request, &self.turns);
        if let Some(&i) = self.sent_topics.first() {
            self.library_topic = i;
        }
        self.turns.push((request, String::new()));
        if self.turns.len() > 24 {
            self.turns.remove(0);
        }
        self.input.clear();
        self.status.clear();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::<AtomicBool>::default();
        self.pending = Some(Pending {
            rx,
            cancel: cancel.clone(),
        });
        let ctx = ctx.clone();
        let model = self.model.trim().to_string();
        let provider = self.provider;
        std::thread::spawn(move || {
            let _ = tx.send(chat::ask(provider, &model, data, cancel));
            ctx.request_repaint();
        });
    }
    fn receive(
        &mut self,
        target: Option<(&Component, Option<u8>)>,
        result: Result<chat::Reply, String>,
    ) {
        self.pending = None;
        let Ok(reply) = result else {
            self.status = "Unavailable".into();
            if let Some((question, _)) = self.turns.pop() {
                self.input = question;
            }
            self.message = result.err().unwrap();
            return;
        };
        self.status = "Last reply received".into();
        if let Some((_, answer)) = self.turns.last_mut() {
            *answer = reply.text;
        }
        match reply.preview {
            Err(e) => self.message = e,
            Ok(Some(cmd)) => {
                if let Some((d, count)) = target {
                    match self.suggest(d, count, &cmd, self.provider.label()) {
                        Ok(data) => self.last_preview = Some(data),
                        Err(e) => self.message = e,
                    }
                } else {
                    self.message = "Read settings or load a profile to preview this change.".into();
                }
            }
            Ok(None) => {}
        }
    }
    fn cancel_chat(&mut self) {
        if self.pending.take().is_some()
            && let Some((question, _)) = self.turns.pop()
        {
            self.input = question;
            self.status = "Cancelled".into();
        }
    }
}

impl Workbench {
    pub(in crate::app) fn after_transfer(&mut self) {
        self.tuning.clear_draft();
        self.tuning.reload_log = true;
    }
    pub(in crate::app) fn offline_mcp(path: &std::path::Path) -> Result<Self, String> {
        let mut desk = Self::default();
        let data = files::load(path)?;
        if !data.iter().any(|c| {
            c.node == Node::Controller && c.bus == "CAN" && c.blocks.contains_key(&settings::MAIN)
        }) {
            return Err("Choose a CAN controller settings profile.".into());
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        desk.replace(data, name, true);
        desk.back();
        desk.tuning.bridge = Some(mcp::Bridge::open()?);
        Ok(desk)
    }
    fn stage_suggestion(&mut self, i: usize, count: Option<u8>) {
        let Some(p) = self.tuning.candidate.take() else {
            return;
        };
        if p.before != self.draft[i] || count != p.count || self.review.is_some() {
            self.tuning.message = "Settings changed. Preview again.".into();
            return;
        }
        self.select(Some(Node::Controller));
        self.group = p.group.into();
        self.draft[i] = p.after.clone();
        self.tuning.undo = Some(p);
        self.tuning.basis = None;
        self.notice =
            "Draft only · Review the complete group below, including any prior manual edits."
                .into();
    }
    pub(super) fn tuning_history(&mut self, ui: &mut Ui, i: usize) {
        if let Some(p) = &self.tuning.undo
            && self.draft[i] == p.after
        {
            ui.horizontal_wrapped(|ui| {
                ui.strong("Tuning draft");
                if ui.small_button("Undo draft edit").clicked() {
                    self.draft[i] = p.before.clone();
                    self.notice = "Draft edit undone. Bike settings unchanged.".into();
                }
            });
            note(ui, &p.why);
            if self.draft[i] != p.after {
                self.tuning.undo = None;
            }
        }
    }
}

impl App {
    fn revert_tune(&mut self, i: usize, count: Option<u8>) -> Result<(), String> {
        if self.busy || self.desk.review.is_some() {
            return Err("Finish the current operation first.".into());
        }
        let latest = self
            .desk
            .tuning
            .log
            .iter()
            .find(|e| e.is_tune())
            .ok_or("No verified tunes yet.")?;
        let draft = &self.desk.draft[i];
        let live = self.snapshot.components.iter().find(|c| {
            c.node == draft.node
                && c.bus == draft.bus
                && c.id == draft.id
                && c.blocks.contains_key(&settings::MAIN)
        });
        let layout = if live.is_some() {
            settings::assist::count(&self.snapshot.components)
        } else {
            count
        };
        let plan = latest.restore(live.unwrap_or(draft), layout)?;
        let mut review = Review::new(plan, live.is_none() || self.requests.is_none());
        review.restore_file = Some(format!("Last verified tune · {}", latest.title));
        self.desk.tuning.reset_input();
        self.desk.select(Some(Node::Controller));
        self.desk.review = Some(review);
        Ok(())
    }
    fn tuning_target(&self) -> Option<(usize, Option<u8>)> {
        let i = self.desk.draft.iter().position(|d| {
            d.node == Node::Controller && d.bus == "CAN" && d.blocks.contains_key(&settings::MAIN)
        })?;
        let d = &self.desk.draft[i];
        let live =
            self.snapshot.components.iter().any(|v| {
                v.node == d.node && v.id == d.id && v.bus == d.bus && !v.blocks.is_empty()
            });
        let count = live
            .then(|| settings::assist::count(&self.snapshot.components))
            .flatten()
            .or_else(|| settings::assist::count(&self.desk.draft));
        Some((i, count))
    }
    pub(in crate::app) fn poll_tuning(&mut self, ctx: &egui::Context) {
        let target = self.tuning_target();
        let on_home = self.desk.target.is_none() && !self.busy && self.desk.review.is_none();
        let panel = &mut self.desk.tuning;
        if let Some((i, count)) = target {
            let d = &self.desk.draft[i];
            panel.sync(d, count);
        }
        if let Some(job) = &panel.pending {
            let result = match job.rx.try_recv() {
                Ok(reply) => Some(reply),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("Chat stopped unexpectedly.".into()))
                }
                _ => None,
            };
            if let Some(result) = result {
                panel.receive(
                    target.map(|(i, count)| (&self.desk.draft[i], count)),
                    result,
                );
            }
        }
        if let Some(bridge) = panel.bridge.take() {
            ctx.request_repaint_after(Duration::from_millis(160));
            bridge.poll(|name, args| {
                if !on_home {
                    return Err(
                        "Return to the main screen and finish any pending operation.".into(),
                    );
                }
                let (i, count) =
                    target.ok_or("Read settings or load a controller profile in Benchlink.")?;
                panel.tool(&self.desk.draft[i], count, name, args)
            });
            panel.bridge = Some(bridge);
        }
    }
    pub(in crate::app) fn tuning_card(&mut self, ui: &mut Ui) {
        let target = self.tuning_target();
        let mut read = false;
        let mut load = false;
        let mut stage = false;
        let mut restore = false;
        let panel = &mut self.desk.tuning;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Vibe tuning").strong().size(19.).color(INK));
                note(ui, "Preview only · You approve every write");
                read = ui
                    .add_enabled(
                        !self.busy && self.requests.is_some(),
                        egui::Button::new("Read settings"),
                    )
                    .clicked();
                load = ui
                    .add_enabled(!self.busy, egui::Link::new("Load profile…"))
                    .clicked();
            });
            ui.add_space(5.);
            if let Some((i, _)) = target {
                let d = &self.desk.draft[i];
                let model = d.id.hardware.as_deref().unwrap_or("Controller");
                note(ui, format!("Working copy · {}   ·   {model}", self.desk.source));
            } else {
                note(
                    ui,
                    "Ask anything. For a preview, click Read settings with the bike on or Load profile… to use a saved JSON file. Both create a working copy automatically.",
                );
            }
            ui.add_space(5.);
            let available = target.is_some() && !self.busy;
            panel.options(ui);
            if panel.share_log && target.is_some() && panel.provider != Provider::Offline {
                ui.horizontal_wrapped(|ui| {
                    note(ui, "Chat includes up to 3 relevant ride records");
                    if ui.small_button("Stop sharing").clicked() {
                        panel.share_log = false;
                    }
                });
            }
            panel.conversation(ui);
            let ready = !self.busy && (target.is_some() || panel.provider != Provider::Offline);
            if panel.prompt(ui, ready) {
                panel.submit(
                    target.map(|(i, count)| (&self.desk.draft[i], count)),
                    ui.ctx(),
                );
            }
            stage = panel.preview(ui, available);
            panel.library(ui);
            if let Some((i, count)) = target {
                let d = &self.desk.draft[i];
                let live = self.snapshot.components.iter().find(|c| {
                    c.node == d.node
                        && c.bus == d.bus
                        && c.id == d.id
                        && c.blocks.contains_key(&settings::MAIN)
                });
                restore = panel.ride_log(ui, live.unwrap_or(d), count, live.is_some(), !self.busy);
            }
            let label = if panel.bridge.is_some() {
                "External tools · MCP listening"
            } else {
                "External tools · MCP off"
            };
            egui::CollapsingHeader::new(label)
                .id_salt("external_clients")
                .show(ui, |ui| panel.external_clients(ui));
        });
        if stage && let Some((i, count)) = target {
            self.desk.stage_suggestion(i, count);
        } else if restore && let Some((i, count)) = target {
            if let Err(e) = self.revert_tune(i, count) {
                self.desk.tuning.message = e;
            }
        } else if read {
            self.request(Action::Read);
        } else if load {
            self.desk.load();
            self.desk.back();
        }
    }
}

impl Panel {
    fn topic_picker(ui: &mut Ui, topic: &mut Option<usize>, id: &str) {
        egui::ComboBox::from_id_salt(id)
            .selected_text(topic.map(evidence::title).unwrap_or("Choose goal…"))
            .show_ui(ui, |ui| {
                for i in 0..evidence::topics().len() {
                    ui.selectable_value(topic, Some(i), evidence::title(i));
                }
            });
    }
    fn library(&mut self, ui: &mut Ui) {
        let label = if self.sent_topics.is_empty() {
            "Tuning library".into()
        } else {
            let names = self
                .sent_topics
                .iter()
                .map(|&i| evidence::title(i))
                .collect::<Vec<_>>()
                .join(" · ");
            format!("Tuning library · Sent with last question · {names}")
        };
        egui::CollapsingHeader::new(label).id_salt("library").show(ui,|ui|{
            let mut selected=Some(self.library_topic);
            Self::topic_picker(ui,&mut selected,"library_topic");
            self.library_topic=selected.unwrap_or_default();
            let date=evidence::date();
            note(ui,format!("All sources · Reviewed {date} · Rider reports are subjective. Links open in your browser."));
            let topic=&evidence::topics()[self.library_topic];
            ui.strong(topic["ask"].as_str().unwrap());
            for item in topic["items"].as_array().unwrap(){
                ui.separator();
                ui.colored_label(TEAL,format!("{} · {}",item["strength"].as_str().unwrap(),item["scope"].as_str().unwrap()));
                ui.label(item["observation"].as_str().unwrap());
                note(ui,item["interpretation"].as_str().unwrap());
                ui.horizontal_wrapped(|ui|{
                    for key in item["sources"].as_array().unwrap(){
                        let source=evidence::source(key.as_str().unwrap());
                        ui.hyperlink_to(source["title"].as_str().unwrap(), source["url"].as_str().unwrap());
                    }
                });
            }
        });
    }
    fn ride_log(
        &mut self,
        ui: &mut Ui,
        device: &Component,
        count: Option<u8>,
        live: bool,
        available: bool,
    ) -> bool {
        let mut revert = false;
        ui.collapsing("Ride history", |ui| {
            note(ui, "Saved on this PC by controller. Verified writes include before and after settings.");
            if !self.log_error.is_empty() {
                ui.colored_label(Color32::DARK_RED, &self.log_error);
            }
            if self.provider != Provider::Offline && !self.log.is_empty() {
                ui.checkbox(&mut self.share_log, "Include up to 3 relevant records, ratings and tuning values in chat");
            }
            if self.log.iter().any(history::Entry::is_tune) {
                revert = ui.add_enabled(
                    available && self.pending.is_none(),
                    button("Review revert of last tune", false),
                ).clicked();
                note(ui, "Opens the usual restoration review. Your draft stays open.");
            }
            ui.separator();
            let latest=self.log.iter().find(|e|e.is_tune());
            if let Some(latest)=latest {
                ui.horizontal_wrapped(|ui|{
                    ui.strong("After your ride");
                    if ui.small_button("Rate last tune").clicked(){
                        self.selected_tune=Some(latest.id.clone());
                        self.outcome=None;
                        self.goal=None;
                    }
                });
                note(ui,"Choose a verified tune you rode. Expand an older entry to rate it instead.");
            }else{
                note(ui,"After a verified write, you can rate the change here. For now, save a ride note.");
            }
            let chosen=self.log.iter().find(|e|e.is_tune()&&self.selected_tune.as_ref()==Some(&e.id));
            if let Some(entry)=chosen{
                ui.strong(format!("Rating · {}",entry.title));
                for line in &entry.lines{ui.label(line);}
                ui.horizontal_wrapped(|ui|{
                    ui.label("Riding goal");
                    Self::topic_picker(ui,&mut self.goal,"feedback_topic");
                    if ui.small_button("Cancel rating").clicked(){
                        self.selected_tune=None;
                        self.outcome=None;
                    }
                });
                ui.horizontal_wrapped(|ui|{
                    for result in history::OUTCOMES{
                        ui.selectable_value(&mut self.outcome,Some(result),result);
                    }
                });
                if let Some(goal)=self.goal{
                    note(ui,evidence::topics()[goal]["ask"].as_str().unwrap());
                }
            }else{
                note(ui,if live{"Note on the last bike read"}else{"Note on the working copy · Unverified"});
            }
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 125.).max(100.);
                ui.add(egui::TextEdit::singleline(&mut self.feedback)
                    .desired_width(width).hint_text("How did the ride feel? Include terrain, mode and conditions.").char_limit(600));
                let ready = available && if chosen.is_some(){
                    self.outcome.is_some() && self.goal.is_some()
                } else {
                    !self.feedback.trim().is_empty() && self.selected_tune.is_none()
                };
                let label=if chosen.is_some(){"Save rating"}else{"Log ride"};
                if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
                    let saved=history::folder(device).and_then(|dir|match chosen {
                        Some(tune)=> history::rate(&dir,tune,self.goal.map(evidence::title).unwrap_or_default(),self.outcome.unwrap_or_default(),&self.feedback),
                        None=>history::ride(&dir,device,count,live,&self.feedback),
                    });
                    match saved {
                        Ok(()) => {
                            self.feedback.clear();
                            self.selected_tune=None;
                            self.outcome=None;
                            self.reload_log = true;
                        }
                        Err(e) => self.log_error = e,
                    }
                }
            });
            for (idx, entry) in self.log.iter().enumerate() {
                ui.push_id(idx, |ui| {
                    ui.collapsing(&entry.title, |ui| {
                        if entry.is_tune()&&ui.small_button("Rate this tune").clicked(){
                            self.selected_tune=Some(entry.id.clone());
                            self.outcome=None;
                            self.goal=None;
                        }
                        for line in &entry.lines { ui.label(line); }
                        if let Some(f)=&entry.feedback{
                            ui.strong("Changes rated");
                            for line in &f.changes{ui.label(line);}
                        }
                        ui.collapsing("Tuning values", |ui| {
                            if let Some(values) = entry.context()["settings_at_time"].as_array() {
                                for f in values {
                                    let label = f["setting"].as_str().unwrap_or("");
                                    let value = f["value"].as_str().unwrap_or("");
                                    ui.label(format!("{label} · {value}"));
                                }
                            }
                        });
                    });
                });
            }
        });
        revert
    }
    fn reset_input(&mut self) {
        self.candidate = None;
        self.message.clear();
        self.submitted.clear();
        self.revision = mcp::token().unwrap_or_default();
    }

    fn prompt(&mut self, ui: &mut Ui, available: bool) -> bool {
        ui.horizontal(|ui| {
            let waiting = self.pending.is_some();
            let width = (ui.available_width() - 128.).max(120.);
            let input = ui.add_enabled(
                !waiting,
                egui::TextEdit::singleline(&mut self.input)
                    .font(egui::TextStyle::Button)
                    .margin(egui::Margin::symmetric(9, 8))
                    .char_limit(600)
                    .desired_width(width)
                    .hint_text(if self.provider == Provider::Offline {
                        "Try “Reduce overrun by 50%”"
                    } else {
                        "Describe how the bike feels or ask a follow-up…"
                    }),
            );
            if input.changed() {
                self.reset_input();
            }
            let ready = available
                && !waiting
                && !self.input.trim().is_empty()
                && (self.provider != Provider::Local || !self.model.trim().is_empty());
            let label = if self.provider == Provider::Offline {
                "Preview"
            } else {
                "Send"
            };
            let click = ui.add_enabled(ready, button(label, true)).clicked();
            ready
                && (click || (input.lost_focus() && ui.input(|v| v.key_pressed(egui::Key::Enter))))
        })
        .inner
    }

    fn conversation(&self, ui: &mut Ui) {
        if self.turns.is_empty() {
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("chat")
            .max_height(230.)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (q, a) in &self.turns {
                    ui.add_space(6.);
                    ui.colored_label(TEAL, RichText::new(format!("You   ·   {q}")).strong());
                    if !a.is_empty() {
                        ui.label(a);
                    }
                }
                ui.add_space(5.);
            });
    }
    fn options(&mut self, ui: &mut Ui) {
        let waiting = self.pending.is_some();
        let previous = self.provider;
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!waiting, |ui| {
                egui::ComboBox::from_id_salt("provider")
                    .selected_text(self.provider.label())
                    .show_ui(ui, |ui| {
                        for p in [Provider::Codex, Provider::Local, Provider::Offline] {
                            ui.selectable_value(&mut self.provider, p, p.label());
                        }
                    });
                if previous != self.provider {
                    self.clear_chat();
                }
                let status = if waiting {
                    "Waiting for reply…"
                } else if !self.status.is_empty() {
                    &self.status
                } else {
                    match self.provider {
                        Provider::Codex if chat::installed().is_some() => {
                            "Codex installed · Sign-in checked on send"
                        }
                        Provider::Codex => "Codex desktop not found",
                        Provider::Local => "127.0.0.1:1234 · Connects on send",
                        Provider::Offline => "Offline · One command at a time",
                    }
                };
                note(ui, status);
                ui.menu_button("Examples", |ui| {
                    if self.provider != Provider::Offline {
                        for example in [
                            "Power lingers after I stop pedaling. What should I check?",
                            "How do my assist levels differ?",
                            "What’s the trade-off with a longer ramp?",
                        ] {
                            if ui.button(example).clicked() {
                                self.input = example.into();
                                self.reset_input();
                                ui.close();
                            }
                        }
                        ui.separator();
                    }
                    for &example in tuning::EXAMPLES {
                        if ui.button(example).clicked() {
                            self.input = example.into();
                            self.reset_input();
                            ui.close();
                        }
                    }
                });
                if !self.turns.is_empty() && ui.small_button("Clear chat").clicked() {
                    self.clear_chat();
                }
            });
        });
        match self.provider {
            Provider::Codex => note(
                ui,
                "Separate Codex chat · Send shares recent conversation and draft tuning values with OpenAI. Switching providers clears chat.",
            ),
            Provider::Local => {
                ui.add_enabled(
                    !waiting,
                    egui::TextEdit::singleline(&mut self.model)
                        .hint_text("LM Studio model ID")
                        .char_limit(160),
                );
                note(
                    ui,
                    "Send shares recent conversation and draft tuning values with your local model. Switching providers clears chat.",
                );
            }
            Provider::Offline => {}
        }
    }

    fn external_clients(&mut self, ui: &mut Ui) {
        let active = self.bridge.is_some();
        let label = if active {
            "Disconnect MCP"
        } else {
            "Enable MCP"
        };
        ui.horizontal_wrapped(|ui| {
            if ui.small_button(label).clicked() {
                self.bridge = None;
                self.submitted.clear();
                self.revision = mcp::token().unwrap_or_default();
                if !active {
                    match mcp::Bridge::open() {
                        Ok(bridge) => self.bridge = Some(bridge),
                        Err(e) => self.message = e,
                    }
                }
            }
            note(ui, "Share draft tuning values and offline commands with local MCP clients. Chat stays private.");
        });
        if self.bridge.is_some()
            && let Ok(path) = std::env::current_exe()
        {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Copy MCP JSON").clicked() {
                    let config =
                        json!({"mcpServers":{"benchlink":{"command":path,"args":["--mcp"]}}});
                    ui.ctx().copy_text(config.to_string());
                }
                if ui.small_button("Copy Codex TOML").clicked() {
                    let command = json!(path);
                    ui.ctx().copy_text(format!(
                        "[mcp_servers.benchlink]\ncommand = {command}\nargs = ['--mcp']"
                    ));
                }
            });
        }
    }

    fn preview(&mut self, ui: &mut Ui, available: bool) -> bool {
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                note(ui, "Waiting for a reply…");
                if ui.small_button("Cancel").clicked() {
                    self.cancel_chat();
                }
            });
        }
        if !self.message.is_empty() {
            ui.colored_label(Color32::from_rgb(145, 64, 12), &self.message);
        }
        let Some(p) = &self.candidate else {
            return false;
        };
        ui.separator();
        ui.strong(&self.source);
        note(ui, &p.why);
        for line in &p.changes {
            ui.monospace(line);
        }
        ui.horizontal_wrapped(|ui| {
            let stage = ui
                .add_enabled(available, button("Stage in tuner", true))
                .clicked();
            if ui.button("Dismiss").clicked() {
                self.candidate = None;
                self.last_preview = None;
            }
            note(ui, "Updates your working copy only. Review before writing.");
            stage
        })
        .inner
    }
}
