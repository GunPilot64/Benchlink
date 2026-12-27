//! Read-only, build-time library. The app never downloads or executes forum content.
use crate::{
    scan::Component,
    settings::{self, MAIN, TORQUE, WHEEL},
};
use serde_json::{Value, json};
use std::sync::LazyLock;

static DATA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("evidence.json")).expect("validated tuning library")
});
pub fn topics() -> &'static [Value] {
    DATA["topics"].as_array().unwrap()
}
pub fn title(i: usize) -> &'static str {
    topics()[i]["title"].as_str().unwrap()
}
pub fn source(id: &str) -> &'static Value {
    &DATA["sources"][id]
}
pub fn date() -> &'static str {
    DATA["reviewed"].as_str().unwrap()
}

fn matches(text: &str) -> Vec<usize> {
    let words = text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let padded = format!(" {words} ");
    let mut scores = Vec::new();
    for (i, topic) in topics().iter().enumerate() {
        let score: usize = topic["terms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|term| term.as_str().unwrap())
            .filter(|term| padded.contains(&format!(" {term} ")))
            .map(|term| {
                // Prefer the reported symptom over its setting, e.g. lingering
                // assistance on hills should lead with overrun, then climbing.
                if term.contains(' ')
                    || matches!(
                        term,
                        "overrun"
                            | "runon"
                            | "linger"
                            | "lingers"
                            | "lingering"
                            | "jerky"
                            | "surge"
                            | "lurch"
                    )
                {
                    4
                } else if matches!(
                    term,
                    "power"
                        | "assist"
                        | "assistance"
                        | "level"
                        | "levels"
                        | "battery"
                        | "current"
                        | "mode"
                        | "modes"
                        | "boost"
                ) {
                    1
                } else {
                    2
                }
            })
            .sum();
        if score > 0 {
            scores.push((std::cmp::Reverse(score), i));
        }
    }
    scores.sort_unstable();
    scores.into_iter().map(|(_, i)| i).take(2).collect()
}

pub fn select(request: &str, history: &[(String, String)]) -> Vec<usize> {
    let direct = matches(request);
    if !direct.is_empty() {
        return direct;
    }
    history
        .iter()
        .rev()
        .take(3)
        .map(|(q, _)| matches(q))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

pub fn lookup(indices: &[usize], controller: Option<&Component>, request: &str) -> Value {
    let fw = controller
        .and_then(|d| d.id.firmware.as_deref())
        .unwrap_or_default();
    let hw = controller
        .and_then(|d| d.id.hardware.as_deref())
        .unwrap_or_default();
    let m820 = fw.starts_with("CRX30PC") && hw.starts_with("CR X30P.250.FC")
        || hw.to_uppercase().contains("M820")
        || (controller.is_none() && request.to_lowercase().contains("m820"));
    let mut refs = json!({});
    let mut sections = Vec::new();
    for &i in indices.iter().take(2) {
        let t = &topics()[i];
        let mut findings = Vec::new();
        for row in t["items"].as_array().unwrap() {
            let allow = match row["scope"].as_str().unwrap() {
                "General" | "CAN" | "Comparison" => true,
                "M820" => m820,
                exact => fw == exact,
            };
            if !allow {
                continue;
            }
            for id in row["sources"].as_array().unwrap() {
                let key = id.as_str().unwrap();
                refs[key] = source(key).clone();
            }
            findings.push(row);
        }
        sections.push(json!({"topic":title(i),"question":t["ask"],"findings":findings}));
    }
    let mut values = vec![];
    if let Some(d) = controller {
        for field in settings::fields(d) {
            let relevant = indices.iter().any(|&i| {
                matches!(
                    (title(i), field.key, field.position()),
                    ("Top speed", WHEEL, 0 | 4)
                        | ("Climbing", MAIN, 1)
                        | ("Climbing", TORQUE, 0..=29)
                        | ("Starts and response", TORQUE, 36..=41)
                        | ("Overrun", MAIN, 39)
                )
            });
            if relevant {
                values.push(
                    json!({"setting":field.label,"value":field.format(&d.blocks[&field.key])}),
                );
            }
        }
    }
    json!({"reviewed":date(),"topics":sections,"sources":refs,"working_copy_fields_for_discussion_only":values})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_integrity_and_topic_selection() {
        let mut ids = std::collections::HashSet::new();
        for t in topics() {
            let rows = t["items"].as_array().unwrap();
            assert!(rows.len() >= 2);
            assert!(!t["ask"].as_str().unwrap().is_empty());
            for row in rows {
                for field in ["observation", "interpretation", "strength", "scope"] {
                    assert!(!row[field].as_str().unwrap().is_empty());
                }
                let refs = row["sources"].as_array().unwrap();
                assert!(!refs.is_empty());
                for id in refs {
                    let id = id.as_str().unwrap();
                    assert!(source(id)["url"].as_str().unwrap().starts_with("https://"));
                    ids.insert(id);
                }
            }
        }
        assert_eq!(ids.len(), DATA["sources"].as_object().unwrap().len());
        for (i, q) in [
            "More torque for climbing",
            "increase top speed",
            "more range per charge",
            "battery life",
            "too much overrun in Boost",
            "best settings for the assistance levels",
            "jerky start",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(matches(q)[0], i, "{q}");
        }
        assert_eq!(
            select("halve it please", &[("run-on".into(), String::new())]),
            [4]
        );
        assert!(select("how are you?", &[]).is_empty());
    }
    #[test]
    fn firmware_specific_reports_stay_scoped() {
        let mut d = crate::settings::tests::sample();
        let data = lookup(&[0, 4], Some(&d), "M820");
        assert!(data["sources"]["m27"].is_null());
        d.id.hardware = Some("CR X30P.250.FC 2.1".into());
        d.id.firmware = Some("CRX30PC4313E102001.3".into());
        let data = lookup(&[0, 4], Some(&d), "");
        assert!(data["sources"]["m27"].is_object());
        assert!(data["sources"]["lce"].is_null());
        assert!(!data.to_string().contains("Bench"));
        let speed = lookup(&[1], Some(&d), "top speed");
        let values = &speed["working_copy_fields_for_discussion_only"];
        assert_eq!(values[0]["setting"], "Assist speed limit");
        assert_eq!(values.as_array().unwrap().len(), 2);
    }
}
