//! Local controller history. Notes and verified transfers are distinct.
//! A restore always reconstructs a fresh, independently checked Plan.
use crate::{
    files, mcp,
    protocol::Node,
    scan::{Component, Snapshot},
    settings::{self, Plan, WriteTarget, assist::Layout},
    tuning,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub struct Entry {
    pub title: String,
    pub lines: Vec<String>,
    pub feedback: Option<Feedback>,
    pub id: String,
    before: Option<Component>,
    after: Component,
    levels: Option<u8>,
    group: String,
}

pub const OUTCOMES: [&str; 5] = ["Much worse", "Worse", "No change", "Better", "Much better"];
pub struct Feedback {
    pub goal: String,
    pub outcome: String,
    pub changes: Vec<String>,
}

// A rider explicitly selects a verified transfer. Copy its actual readback
// and differences so future notes or writes cannot move the association.
pub fn rate(dir: &Path, tune: &Entry, goal: &str, outcome: &str, note: &str) -> Result<(), String> {
    if !tune.is_tune()
        || !OUTCOMES.contains(&outcome)
        || note.chars().count() > 600
        || !tuning::evidence::topics()
            .iter()
            .any(|t| t["title"] == goal)
    {
        return Err("Choose a verified tune, riding goal and result.".into());
    }
    let notes: Vec<_> = note.trim().split_terminator('\n').collect();
    store(
        dir,
        json!({
            "after":profile(&tune.after)?,"group":"Rider feedback","levels":tune.levels,
            "lines":notes,"feedback":{"goal":goal,"outcome":outcome,
                "tune":tune.id,"changes":tune.lines}
        }),
        false,
    )
}

// Rating relevance first, recency as the tie breaker. Never return more
// than the number of records covered by the rider's opt-in.
pub fn for_chat(
    entries: &[Entry],
    topics: &[usize],
    current: &Component,
    levels: Option<u8>,
) -> Vec<Value> {
    let mut ranked: Vec<_> = entries.iter().collect();
    ranked.sort_by_key(|e| {
        let Some(f) = &e.feedback else {
            return if e.is_tune() { 4 } else { 3 };
        };
        if topics.is_empty() || topics.iter().any(|&i| tuning::evidence::title(i) == f.goal) {
            if &e.after == current && e.levels == levels {
                0
            } else {
                1
            }
        } else {
            2
        }
    });
    ranked
        .into_iter()
        .take(3)
        .map(|e| {
            let mut data = e.context();
            data["matches_working_copy"] = json!(&e.after == current && e.levels == levels);
            data
        })
        .collect()
}

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
fn profile(d: &Component) -> Result<String, String> {
    String::from_utf8(files::encode(std::slice::from_ref(d))?).map_err(|e| e.to_string())
}
fn unpack(data: &Value, d: &Component) -> Result<Component, String> {
    let list = files::parse(data.as_str().ok_or("Missing snapshot.")?.as_bytes())?;
    if list.len() != 1
        || list[0].id != d.id
        || list[0].node != Node::Controller
        || list[0].bus != "CAN"
    {
        return Err("Controller history mismatch.".into());
    }
    Ok(list.into_iter().next().unwrap())
}

pub fn folder(d: &Component) -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("Local history unavailable.")?;
    let serial =
        d.id.serial
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or("History needs a controller serial number.")?;
    let key = files::sha256(
        json!([serial, d.id.hardware, d.id.firmware])
            .to_string()
            .as_bytes(),
    )?;
    Ok(PathBuf::from(base)
        .join("Benchlink")
        .join("rides")
        .join(key))
}
fn store(dir: &Path, record: Value, write: bool) -> Result<(), String> {
    let kind = if write { "tune" } else { "ride" };
    let name = format!("{:020}-{}-{kind}.json", now(), mcp::token()?);
    let digest = files::sha256(record.to_string().as_bytes())?;
    let bytes = json!({"record":record,"sha256":digest}).to_string();
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(name);
    let mut f = fs::File::create_new(&path).map_err(|e| e.to_string())?;
    f.write_all(bytes.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| e.to_string())?;
    if files::bounded(&path, 131072)? != bytes.as_bytes() {
        return Err("History verification failed.".into());
    }
    Ok(())
}
pub fn verified(dir: &Path, plan: &Plan, snapshot: &Snapshot) -> Result<(), String> {
    plan.check_refresh(snapshot)?;
    let after = snapshot
        .components
        .iter()
        .find(|d| d.node == Node::Controller && d.id == plan.original().id)
        .ok_or("Controller missing.")?;
    let levels = settings::assist::count(&snapshot.components);
    let mut lines = plan.changes();
    if matches!(plan.target(), WriteTarget::Assist(_)) {
        lines.extend(plan.adjustments());
    }
    store(
        dir,
        json!({"before":profile(plan.original())?,"after":profile(after)?,"group":plan.target().name(),"lines":lines,"levels":levels}),
        true,
    )
}
pub fn ride(
    dir: &Path,
    d: &Component,
    levels: Option<u8>,
    live: bool,
    note: &str,
) -> Result<(), String> {
    if note.trim().is_empty() || note.chars().count() > 600 {
        return Err("Enter a short ride note.".into());
    }
    store(
        dir,
        json!({"after":profile(d)?,"group":if live{"Last bike read"}else{"Draft"},"lines":[note.trim()],"levels":levels}),
        false,
    )
}
pub fn recent(dir: &Path, d: &Component) -> Result<Vec<Entry>, String> {
    if !dir.try_exists().map_err(|e| e.to_string())? {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = item.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    paths.sort_unstable_by(|a, b| b.cmp(a));
    let mut entries = Vec::new();
    let mut seen_tune = false;
    for path in paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Invalid history file.")?;
        let write = name.ends_with("-tune.json");
        if entries.len() >= 20 && (seen_tune || !write) {
            continue;
        }
        let doc: Value =
            serde_json::from_slice(&files::bounded(&path, 131072)?).map_err(|e| e.to_string())?;
        let v = &doc["record"];
        if doc["sha256"] != files::sha256(v.to_string().as_bytes())?
            || write != v["before"].is_string()
        {
            return Err("Damaged history entry. Use a saved backup instead.".into());
        }
        let before = write.then(|| unpack(&v["before"], d)).transpose()?;
        let after = unpack(&v["after"], d)?;
        let levels = v["levels"].as_u64().and_then(|n| u8::try_from(n).ok());
        let lines =
            serde_json::from_value::<Vec<String>>(v["lines"].clone()).map_err(|e| e.to_string())?;
        let group = v["group"]
            .as_str()
            .ok_or("Missing history group.")?
            .to_string();
        let ms = name
            .split('-')
            .next()
            .and_then(|s| s.parse::<u128>().ok())
            .ok_or("Missing history time.")?;
        let mins = now().saturating_sub(ms) / 60000;
        let age = match mins {
            0 => "Just now".to_owned(),
            1..60 => format!("{mins} min ago"),
            60..1440 => format!("{} h ago", mins / 60),
            _ => format!("{} d ago", mins / 1440),
        };
        let feedback = if let Some(f) = v.get("feedback") {
            let invalid = "Invalid rider feedback.";
            let goal = f["goal"].as_str().ok_or(invalid)?.to_owned();
            let outcome = f["outcome"].as_str().ok_or(invalid)?.to_owned();
            if write || !OUTCOMES.contains(&outcome.as_str()) || !f["tune"].is_string() {
                return Err(invalid.into());
            }
            Some(Feedback {
                goal,
                outcome,
                changes: serde_json::from_value(f["changes"].clone()).map_err(|_| invalid)?,
            })
        } else {
            None
        };
        let title = match &feedback {
            Some(f) => format!("{age} · {} · {}", f.goal, f.outcome),
            None if write => format!("{age} · Verified · {group}"),
            None => format!("{age} · Ride · {group}"),
        };
        seen_tune |= write;
        entries.push(Entry {
            feedback,
            id: name.to_owned(),
            title,
            lines,
            before,
            after,
            levels,
            group,
        });
    }
    Ok(entries)
}
impl Entry {
    pub fn is_tune(&self) -> bool {
        self.before.is_some()
    }
    pub fn context(&self) -> Value {
        let summary = tuning::summary(&self.after, self.levels);
        let feedback = self
            .feedback
            .as_ref()
            .map(|f| json!({"goal":f.goal,"rider_result":f.outcome,"verified_changes":f.changes}));
        json!({"event":self.title,"notes_or_changes":self.lines,"settings_at_time":summary["settings"],"feedback":feedback})
    }
    pub fn restore(&self, current: &Component, count: Option<u8>) -> Result<Plan, String> {
        let before = self.before.as_ref().ok_or("Choose a verified tune.")?;
        if current != &self.after {
            return Err("Settings differ from the last verified tune. Read again or compare a saved backup.".into());
        }
        let target = [
            WriteTarget::Torque,
            WriteTarget::Assist(Layout(count)),
            WriteTarget::Response,
            WriteTarget::Wheel,
            WriteTarget::Motor,
            WriteTarget::Electrical,
        ]
        .into_iter()
        .find(|t| t.name() == self.group)
        .ok_or("Unknown history group.")?;
        if matches!(target, WriteTarget::Assist(_)) && (self.levels != count || count.is_none()) {
            return Err("Display layout changed. Read settings first.".into());
        }
        let plan = Plan::for_group(current, before, target)?;
        if before.blocks.get(&target.key()).map(Vec::as_slice) != Some(plan.expected()) {
            return Err("Exact restoration cannot be verified.".into());
        }
        Ok(plan)
    }
}
