//! Pure draft transformations shared by the UI and MCP. No USB access.
use crate::{
    scan::Component,
    settings::{self, MAIN, Plan, TORQUE, WriteTarget, assist::Layout},
};
use serde_json::{Value, json};
pub mod chat;
pub mod evidence;
mod local;

pub const EXAMPLES: &[&str] = &[
    "Reduce overrun by 50%",
    "Set level 3 current to 55%",
    "Reduce level 1 speed by 10%",
    "Reduce start current by 10%",
    "Increase ramp up by 25%",
    "Reduce current decay by 10%",
];
pub const SCOPE: &str = "Assist levels have current and speed percentages. Stop delay and decay are stored separately for six torque profiles. Their mapping to assist levels or Boost is unverified.";

pub fn level_timing_request(text: &str) -> bool {
    let s = text.to_lowercase().replace(['-', '–'], " ");
    let has_level = s.split(|c: char| !c.is_alphanumeric()).any(|w| {
        matches!(w, "level" | "levels" | "pas")
            || w.starts_with("pas") && w[3..].starts_with(|c: char| c.is_ascii_digit())
    });
    has_level
        && [
            "overrun",
            "run on",
            "runon",
            "stop delay",
            "stop pedal",
            "decay",
            "after pedal",
            "after i stop",
            "after stopping",
        ]
        .iter()
        .any(|phrase| s.contains(phrase))
}

pub fn scope_warning(text: &str, count: Option<u8>) -> String {
    let s = text.to_lowercase();
    let target = if count == Some(5)
        && (s.contains("top 3 assist levels") || s.contains("top three assist levels"))
    {
        "Display levels 3, 4 and 5"
    } else {
        "Selected assist levels"
    };
    format!(
        "{target} · Cannot isolate overrun. {SCOPE} A timing change could affect other levels. No edits proposed."
    )
}
pub struct Proposal {
    pub before: Component,
    pub after: Component,
    pub count: Option<u8>,
    pub group: &'static str,
    pub why: String,
    pub changes: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Intent {
    Stop,
    Decay,
    Start,
    Ramp,
    Level(u8, bool),
}

#[derive(PartialEq)]
struct Edit {
    kind: Intent,
    percent: u16,
    direction: i32,
    profiles: Option<(usize, usize)>,
}

// Strip exactly one recognized scope before parsing the percentage. Any
// unconsumed scope words or numbers must fail rather than expand to all six.
fn split_scope(s: &str) -> Result<(String, Option<(usize, usize)>), String> {
    let mut words: Vec<_> = s.split_whitespace().collect();
    let invalid =
        "Specify a single range, e.g. “Reduce overrun by 50% across torque profiles 4-6”.";
    let Some(i) = words
        .iter()
        .position(|w| matches!(*w, "profiles" | "profile"))
    else {
        return Ok((s.to_owned(), None));
    };
    let begin = if i > 0 && words[i - 1] == "torque" {
        i - 1
    } else {
        i
    };
    let (a, b) = if begin >= 2 && words[begin - 2] == "top" && words[i] == "profiles" {
        let n = match words[begin - 1] {
            "three" => 3,
            v => v.parse::<usize>().map_err(|_| invalid)?,
        };
        if !(1..=6).contains(&n) {
            return Err(invalid.into());
        }
        words.drain(begin - 2..=i);
        (7 - n, 6)
    } else {
        let spec = words.get(i + 1).ok_or(invalid)?;
        let (a, b) = if words[i] == "profiles" {
            spec.split_once('-').ok_or(invalid)?
        } else {
            (*spec, *spec)
        };
        let a = a.parse::<usize>().map_err(|_| invalid)?;
        let b = b.parse::<usize>().map_err(|_| invalid)?;
        words.drain(begin..=i + 1);
        (a, b)
    };
    if !(1..=6).contains(&a) || !(a..=6).contains(&b) {
        return Err(invalid.into());
    }
    Ok((words.join(" "), Some((a, b))))
}
fn parse(text: &str) -> Result<Edit, String> {
    let s = text
        .trim()
        .to_lowercase()
        .replace(['?', '!', ',', ';'], " ")
        .replace("run-on", "overrun")
        .replace("ramp-up", "ramp up")
        .replace("percent", "%")
        .replace("per cent", "%");
    let (base, profiles) = split_scope(s.trim().trim_end_matches('.').trim())?;
    let s = base.as_str();
    let words: Vec<_> = s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|x| !x.is_empty())
        .collect();
    let has = |items: &[&str]| items.iter().any(|w| words.contains(w));
    let number = |v: &str| {
        v.parse::<u16>()
            .map_err(|_| "Use a whole percentage.".to_string())
    };
    if text.chars().any(char::is_control)
        || s.is_empty()
        || s.len() > 600
        || s.contains(['.', '-', '+', '/', '\n'])
        || has(&[
            "not", "dont", "don", "never", "except", "without", "only", "just", "instead", "and",
            "or", "then", "points", "disable", "enable", "profile", "profiles", "voltage", "brake",
            "throttle", "firmware", "wheel", "battery", "limit", "limits", "write", "apply",
            "undo", "restore", "top", "bottom", "highest", "lowest", "first", "last", "ranges",
        ])
    {
        return Err(format!("Use one specific change at a time. {SCOPE}"));
    }
    let stop = s.contains("stop delay")
        || has(&["overrun", "runon"])
        || s.contains("stop pedaling")
        || s.contains("stop pedalling");
    let decay = s.contains("current decay");
    let start = s.contains("start current") || s.contains("starting current");
    let ramp = s.contains("ramp up") || s.contains("rampup");
    let level = words.iter().position(|&w| w == "level");
    if profiles.is_some() && (!(stop || decay) || has(&["boost", "eco", "levels"])) {
        return Err(SCOPE.into());
    }
    if [stop, decay, start, ramp, level.is_some()]
        .into_iter()
        .filter(|v| *v)
        .count()
        != 1
        || (has(&["speed"]) && level.is_none())
        || (has(&["boost", "eco"]) && !(stop || decay))
    {
        return Err(format!(
            "Choose stop delay, current decay, start current, ramp up or a display level. {SCOPE}"
        ));
    }
    let kind = if let Some(i) = level {
        let l = number(words.get(i + 1).ok_or("Specify a display level.")?)?;
        if !(1..=9).contains(&l) || (has(&["speed"]) && has(&["current"])) {
            return Err("Choose one display level and one percentage.".into());
        }
        if !has(&[
            "current",
            "speed",
            "assist",
            "assistance",
            "stronger",
            "weaker",
            "softer",
        ]) {
            return Err("Specify level current or speed.".into());
        }
        Intent::Level(l as u8, has(&["speed"]))
    } else if stop {
        Intent::Stop
    } else if decay {
        Intent::Decay
    } else if ramp {
        Intent::Ramp
    } else {
        Intent::Start
    };
    let down = has(&[
        "decrease", "reduce", "lower", "less", "cut", "shorten", "softer", "weaker", "halve",
        "half",
    ]);
    let up =
        has(&["increase", "raise", "longer", "stronger"]) || (!stop && has(&["more", "higher"]));
    let set = has(&["set", "to"]) && !has(&["by"]);
    let direction = match (down, up, set) {
        (false, false, true) if matches!(kind, Intent::Level(..)) => 0,
        (true, false, false) => -1,
        (false, true, false) => 1,
        _ => return Err("Use “reduce by”, “increase by” or “set level 3 current to 55%”.".into()),
    };
    let nums = words
        .iter()
        .filter(|s| s.chars().any(|c| c.is_ascii_digit()))
        .count();
    let half = has(&["half", "halve"]);
    if nums != usize::from(level.is_some()) + usize::from(!half)
        || s.matches('%').count() != usize::from(!half)
    {
        return Err("Include one whole percentage, for example “Reduce overrun by 25%”.".into());
    }
    let percent = if half {
        50
    } else {
        let (prefix, _) = s.split_once('%').ok_or("Missing percentage.")?;
        number(prefix.split_whitespace().next_back().unwrap_or_default())?
    };
    if !(1..=100).contains(&percent) {
        return Err("Use 1–100%.".into());
    }
    match kind {
        Intent::Stop | Intent::Decay | Intent::Start if direction != -1 => return Err(
            "Use a reduction for timing or start current. Other changes require manual editing."
                .into(),
        ),
        Intent::Ramp if direction != 1 => {
            return Err("Use a longer ramp for gentler engagement.".into());
        }
        _ => {}
    }
    Ok(Edit {
        kind,
        percent,
        direction,
        profiles,
    })
}

pub fn propose(d: &Component, count: Option<u8>, text: &str) -> Result<Proposal, String> {
    if level_timing_request(text) {
        return Err(scope_warning(text, count));
    }
    let Edit {
        kind,
        percent,
        direction,
        profiles,
    } = parse(text)?;
    let (group, key, start, len, meaning) = match kind {
        Intent::Stop => (
            "Torque",
            TORQUE,
            48,
            6,
            "Shorter stop delay asks assistance to cut back sooner after pedaling stops. Current decay stays unchanged. Actual run-on may vary.",
        ),
        Intent::Decay => (
            "Torque",
            TORQUE,
            42,
            6,
            "Shorter current decay makes assistance taper faster. Stop delay stays unchanged.",
        ),
        Intent::Start => (
            "Response",
            MAIN,
            37,
            1,
            "Less starting current softens initial assistance across levels.",
        ),
        Intent::Ramp => (
            "Response",
            MAIN,
            38,
            1,
            "A longer ramp gives current more time to build across levels.",
        ),
        Intent::Level(level, speed) => {
            let slot = *Layout(count)
                .slots()
                .get(level as usize - 1)
                .ok_or("Read or load a display profile with that selectable level.")?;
            if speed {
                (
                    "Assist speed",
                    MAIN,
                    48 + slot,
                    1,
                    "This changes the selected level’s share of the speed cutoff. The overall speed setting stays unchanged.",
                )
            } else {
                (
                    "Assist current",
                    MAIN,
                    39 + slot,
                    1,
                    "This changes the selected level’s current ceiling. Actual assistance depends on pedal input and load.",
                )
            }
        }
    };
    let (start, len) = match profiles {
        Some((a, b)) if key == TORQUE => (start + a - 1, b - a + 1),
        Some(_) => return Err(SCOPE.into()),
        None => (start, len),
    };
    let original = d
        .blocks
        .get(&key)
        .filter(|b| settings::valid(key, b))
        .ok_or("Read settings or load a profile with valid controller data.")?;
    let mut after = d.clone();
    let bytes = after.blocks.get_mut(&key).unwrap();
    let mut rounded = false;
    for f in settings::fields(d)
        .into_iter()
        .filter(|f| f.key == key && (start..start + len).contains(&f.position()))
    {
        let old = i32::from(f.raw(original));
        let scaled = if direction == 0 {
            i32::from(percent) * 100
        } else {
            old * (100 + direction * i32::from(percent))
        };
        let next = (scaled + 50) / 100;
        if next == old || next < 1 || next > i32::from(f.max) {
            return Err(format!(
                "{} would be unchanged or out of range. Choose a different percentage.",
                f.label
            ));
        }
        rounded |= scaled % 100 != 0;
        f.write(bytes, next as f64 * f.step);
    }
    let target = WriteTarget::for_group(group).unwrap_or(WriteTarget::Assist(Layout(count)));
    let plan = Plan::for_group(d, &after, target)?;
    let changes = plan.changes();
    if changes.len() != len {
        return Err("The controller layout does not match this request.".into());
    }
    let mut why = meaning.to_string();
    if matches!(kind, Intent::Stop)
        && original[start..start + len]
            .iter()
            .all(|&v| v == original[start])
    {
        let old = f64::from(original[start]) * 2.;
        let requested = old * f64::from(100 - percent) / 100.;
        let next = f64::from(after.blocks[&key][start]) * 2.;
        let reduction = (old - next) * 100. / old;
        why.push_str(&format!(
            " Target {requested} ms · proposed {next} ms ({reduction:.1}% shorter)."
        ));
    }
    if key == TORQUE {
        if let Some((a, b)) = profiles {
            let label = if a == b {
                format!("Profile {a}")
            } else {
                format!("Profiles {a}–{b}")
            };
            why.push_str(&format!(" {label} only, by profile number. Their relationship to display levels and Boost is unverified."));
        } else {
            why.push_str(
                " Applies to all six torque profiles. No Boost-specific mapping is verified.",
            );
        }
    }
    if rounded {
        let step = match kind {
            Intent::Stop => "2 ms",
            Intent::Decay => "5 ms",
            Intent::Ramp => "0.1 s",
            _ => "1%",
        };
        why.push_str(&format!(
            " Rounded to the nearest {step} step, with ties rounded up."
        ));
    }
    Ok(Proposal {
        before: d.clone(),
        after,
        count,
        group,
        why,
        changes,
    })
}

pub fn summary(d: &Component, count: Option<u8>) -> Value {
    let levels = Layout(count).slots();
    let mut items = vec![];
    for f in settings::fields(d) {
        let label = if f.assist() {
            let Some(index) = levels.iter().position(|&s| s == f.slot()) else {
                continue;
            };
            format!("{} · Level {}", f.group, index + 1)
        } else if (f.key == TORQUE && (42..54).contains(&f.position()))
            || (f.key == MAIN && matches!(f.position(), 37 | 38))
        {
            f.label.clone()
        } else {
            continue;
        };
        items.push(json!({"setting":label,"value":f.format(&d.blocks[&f.key])}));
    }
    json!({"source":"Working copy in the tuner, may differ from the bike","levels":count,"settings":items,"scope":SCOPE,"examples":EXAMPLES})
}
