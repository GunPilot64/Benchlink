use super::*;
use crate::settings::{MAIN, TORQUE};
const EXAMPLE: &str =
    "I have too much overrun when I stop pedaling in Boost, can you reduce that by 50%?";

fn bike() -> Component {
    let mut d = settings::tests::sample();
    d.id.hardware = Some("CR X30P.250.FC 2.1".into());
    d.id.firmware = Some("CRX30PC4313E102001.3".into());
    let b = d.blocks.get_mut(&MAIN).unwrap();
    b[40..49].copy_from_slice(&[5, 10, 22, 35, 45, 56, 68, 80, 100]);
    b[49] = 50;
    b[63] = b[..63].iter().copied().fold(0u8, u8::wrapping_add);
    d
}
fn app() -> App {
    let mut desk = Workbench::default();
    let mut hmi = Component {
        node: Node::Display,
        bus: "CAN",
        id: Identity::default(),
        blocks: Default::default(),
    };
    hmi.blocks
        .insert(settings::assist::STATUS, vec![5, 11, 0, 1]);
    desk.replace(vec![bike(), hmi], "Sample".into(), true);
    desk.back();
    desk.tuning.provider = Provider::Offline;
    App {
        requests: None,
        worker: None,
        events: mpsc::channel().1,
        snapshot: Snapshot::default(),
        power: Status::default(),
        desk,
        action: Action::Read,
        busy: false,
        finished: None,
    }
}

fn widgets() -> impl Fn(&mut App, &str) {
    let ctx = egui::Context::default();
    ctx.style_mut(|s| s.animation_time = 0.);
    let frame = move |app: &mut App, events: Vec<egui::Event>| {
        app.poll_tuning(&ctx);
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(920., 1200.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if app.desk.target.is_some() {
                        app.workspace(ui, Node::Controller)
                    } else {
                        app.tuning_card(ui)
                    }
                });
            },
        )
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos)),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    move |app: &mut App, label: &str| {
        frame(app, vec![]);
        let text = frame(app, vec![]);
        let pos = text
            .iter()
            .find(|t| t.0 == label)
            .unwrap_or_else(|| panic!("Missing {label}"))
            .1
            + vec2(7., 6.);
        for pressed in [true, false] {
            frame(
                app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
    }
}

#[test]
fn rider_prompt_rounds_to_real_steps_and_stages_only_after_click() {
    let mut app = app();
    let click = widgets();
    app.desk.tuning.input = EXAMPLE.into();
    click(&mut app, "Preview");
    assert!(!app.desk.dirty());
    let proposal = app.desk.tuning.candidate.as_ref().unwrap();
    assert_eq!(proposal.changes.len(), 6);
    assert!(
        proposal
            .changes
            .iter()
            .all(|v| v.contains("250 ms → 126 ms"))
    );
    assert!(proposal.why.contains("all six"));
    assert!(proposal.why.contains("49.6% shorter"));
    click(&mut app, "Stage in tuner");
    assert_eq!(app.desk.group, "Torque");
    assert!(app.desk.dirty());
    assert!(!app.desk.confirmed && app.desk.review.is_none());
    let d = &app.desk.draft[0];
    assert_eq!(d.blocks[&MAIN], bike().blocks[&MAIN]);
    let b = &d.blocks[&TORQUE];
    assert_eq!(&b[..48], &bike().blocks[&TORQUE][..48]);
    assert_eq!(&b[48..54], &[63; 6]);
    assert_eq!(&b[54..63], &bike().blocks[&TORQUE][54..63]);
    assert!(settings::valid(TORQUE, b));
    click(&mut app, "Review torque changes");
    assert!(app.desk.review.as_ref().unwrap().preview);
    click(&mut app, "Back");
    click(&mut app, "Undo draft edit");
    assert!(!app.desk.dirty());
}

#[test]
fn scoped_commands_use_display_slots_and_reject_ambiguity() {
    let d = bike();
    for q in tuning::EXAMPLES {
        tuning::propose(&d, Some(5), q).unwrap_or_else(|e| panic!("{q} {e}"));
    }
    let proposal = tuning::propose(&d, Some(5), "Reduce level 3 current by 10%").unwrap();
    assert_eq!(
        &proposal.after.blocks[&MAIN][40..49],
        &[5, 10, 22, 35, 45, 50, 68, 80, 100]
    );
    for q in [
        "reduce overrun in Boost only by 50%",
        "do not reduce overrun by 50%",
        "change overrun",
        "reduce overrun by 100%",
        "reduce overrun by 1.5%",
        "increase overrun by 10%",
        "set level 6 current to 90%",
        "set level 2 current to 99%",
        "reduce overrun by 10% and start current by 10%",
        "set voltage to 12%",
        "power on",
        "apply",
        "halve overrun and write now",
    ] {
        assert!(tuning::propose(&d, Some(5), q).is_err(), "{q}");
    }
    assert!(tuning::propose(&d, None, "reduce level 1 speed by 10%").is_err());
}
#[test]
fn mcp_stale_request_cannot_change_the_draft_or_approve() {
    let mut app = app();
    let panel = &mut app.desk.tuning;
    let d = bike();
    panel.sync(&d, Some(5));
    let ctx = panel
        .tool(&d, Some(5), "benchlink_context", &json!({}))
        .unwrap();
    assert!(!ctx.to_string().contains("serial"));
    let args = json!({"revision":ctx["revision"],"request":EXAMPLE});
    let result = panel.tool(&d, Some(5), "benchlink_propose", &args).unwrap();
    assert_eq!(result["changes"].as_array().unwrap().len(), 6);
    panel.candidate = None;
    assert!(panel.tool(&d, Some(5), "benchlink_propose", &args).is_err());
    assert!(panel.tool(&d, Some(5), "apply", &args).is_err());
    assert!(!app.desk.dirty() && !app.desk.confirmed && app.desk.review.is_none());
}

// Build the Windows release first. A separate stdio process talks to the real
// application panel with a private test descriptor. No USB worker is created.
#[test]
#[ignore = "requires a release build"]
fn release_mcp_stdio_to_panel() {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    let mut app = app();
    let dir = std::env::temp_dir().join(format!("benchlink-{}", mcp::token().unwrap()));
    let path = dir.join("Benchlink/mcp-session.json");
    app.desk.tuning.bridge = Some(mcp::Bridge::at(path.clone()).unwrap());
    let mut child = Command::new("target/x86_64-pc-windows-msvc/release/benchlink.exe")
        .arg("--mcp")
        .env("LOCALAPPDATA", &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let client = thread::spawn(move || {
        let mut rpc = |id: i32, method: &str, params: Value| {
            let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
            if id > 0 {
                msg["id"] = json!(id);
            }
            writeln!(input, "{msg}").unwrap();
            if id == 0 {
                return Value::Null;
            }
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], id);
            reply
        };
        assert_eq!(
            rpc(
                1,
                "initialize",
                json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}})
            )["result"]["serverInfo"]["name"],
            "benchlink"
        );
        rpc(0, "notifications/initialized", json!({}));
        assert_eq!(
            rpc(2, "tools/list", json!({}))["result"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let data = rpc(
            3,
            "tools/call",
            json!({"name":"benchlink_context","arguments":{"topic":"torque climbing overrun run-on"}}),
        );
        let info = &data["result"]["structuredContent"];
        assert_eq!(info["levels"], 5, "{data}");
        assert_eq!(info["evidence"]["topics"].as_array().unwrap().len(), 2);
        assert!(info["evidence"]["sources"]["cef"].is_object());
        assert!(info.get("recent_rides").is_none());
        let blocked = rpc(
            7,
            "tools/call",
            json!({"name":"benchlink_propose","arguments":{"revision":info["revision"],"request":"Reduce overrun by 50% across the top 3 assist levels"}}),
        );
        let reason = &blocked["result"]["structuredContent"];
        assert_eq!(reason["status"], "unsupported_scope");
        assert_eq!(reason["can_stage"], false);
        assert_eq!(reason["changes"], json!([]));
        assert!(
            reason["explanation"]
                .as_str()
                .unwrap()
                .contains("3, 4 and 5")
        );
        let data = rpc(
            8,
            "tools/call",
            json!({"name":"benchlink_context","arguments":{}}),
        );
        let args = json!({"name":"benchlink_propose","arguments":{"revision":data["result"]["structuredContent"]["revision"],"request":"Reduce overrun by 50% across torque profiles 4-6"}});
        let edit = rpc(4, "tools/call", args.clone());
        assert_eq!(
            edit["result"]["structuredContent"]["changes"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(rpc(5, "tools/call", args)["result"]["isError"], true);
        assert_eq!(
            rpc(6, "tools/call", json!({"name":"apply","arguments":{}}))["error"]["code"],
            -32602
        );
    });
    let ctx = egui::Context::default();
    let start = Instant::now();
    while !client.is_finished() && start.elapsed() < Duration::from_secs(12) {
        app.poll_tuning(&ctx);
        thread::sleep(Duration::from_millis(15));
    }
    if !client.is_finished() {
        let _ = child.kill();
    }
    let status = child.wait().unwrap();
    client.join().unwrap();
    assert!(status.success());
    assert!(app.desk.tuning.candidate.is_some() && !app.desk.dirty() && !app.desk.confirmed);
    drop(app);
    assert!(!path.exists());
    std::fs::remove_dir(dir.join("Benchlink")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn scoped_overrun_does_not_touch_other_profiles_or_current_decay() {
    let original = bike();
    let mut expected = original.clone();
    let b = expected.blocks.get_mut(&TORQUE).unwrap();
    b[51..54].fill(63);
    b[63] = b[..63].iter().copied().fold(0u8, u8::wrapping_add);
    for request in [
        "Reduce overrun by 50% across the top 3 torque profiles",
        "Reduce overrun by 50% across torque profiles 4-6",
        "Halve stop delay on the top three profiles",
    ] {
        let p = tuning::propose(&original, Some(5), request).unwrap();
        assert_eq!(p.after, expected);
        assert_eq!(p.changes.len(), 3);
        assert!(p.why.contains("Profiles 4–6 only") && p.why.contains("126 ms"));
    }
    for scope in [
        "top 0 profiles",
        "profiles 6-4",
        "profile 7",
        "profiles 4-7",
        "top three",
        "top 3 profiles and all other profiles",
        "profiles 4, 5",
        "profiles 4-6 in Boost",
    ] {
        assert!(
            tuning::propose(
                &original,
                Some(5),
                &format!("Reduce overrun by 50% across {scope}")
            )
            .is_err(),
            "{scope}"
        );
    }
}

fn refreshed(edited: Component) -> Snapshot {
    let mut snapshot = Snapshot::default();
    snapshot.adapter.hardware = Some("BESST.UC 3.0.3".into());
    snapshot.adapter.firmware = Some("BSF33.062".into());
    snapshot.components = app().desk.draft.clone();
    snapshot.components[0] = edited;
    snapshot
}

#[test]
fn two_torque_reviews_keep_unsaved_edits_and_compare_to_the_verified_write() {
    let mut app = app();
    let click = widgets();
    let (tx, rx) = mpsc::channel();
    app.events = rx;
    let (requests, _no_worker) = mpsc::channel();
    app.requests = Some(requests);
    app.desk.pinned = false;
    app.snapshot = refreshed(bike());
    app.desk.select(Some(Node::Controller));
    app.desk.group = "Torque".into();
    let first = tuning::propose(&bike(), Some(5), "Reduce overrun by 20%")
        .unwrap()
        .after;
    app.desk.draft[0] = first.clone();
    click(&mut app, "Review torque changes");
    let review = app.desk.review.take().unwrap();
    assert!(!review.preview);
    tx.send(Event::Started(Action::Apply)).unwrap();
    app.process_events();
    assert!(app.busy && app.snapshot.components.is_empty());
    let second = tuning::propose(&first, Some(5), "Reduce current decay by 10%")
        .unwrap()
        .after;
    app.desk.draft[0] = second.clone();
    let response =
        crate::app::apply_then_refresh(&review.plan, |_| Ok(()), || Ok(refreshed(first.clone())));
    tx.send(Event::Done(response, Status::default())).unwrap();
    app.process_events();
    assert!(!app.busy);
    assert_eq!(app.desk.draft[0], second);
    assert_eq!(app.desk.original[0], bike());
    assert_eq!(app.snapshot.components[0], first);
    app.desk.confirmed = true;
    click(&mut app, "Review torque changes");
    let next = app.desk.review.as_ref().unwrap();
    assert!(!app.desk.confirmed && !next.preview);
    assert!(next.plan.matches_backup(&app.snapshot.components));
    assert_eq!(next.plan.changes().len(), 6);
    assert!(
        next.plan
            .changes()
            .iter()
            .all(|s| s.contains("Current decay") && s.contains("200 ms → 180 ms"))
    );
    click(
        &mut app,
        "I checked the target and settings and want to write these changes.",
    );
    assert!(app.desk.confirmed);
    click(&mut app, "Back");
    assert!(!app.desk.confirmed);
    assert!(_no_worker.try_recv().is_err());
}

#[test]
fn chat_replies_require_staging_and_fresh_review_and_do_not_leak_to_mcp() {
    let mut app = app();
    let d = bike();
    let panel = &mut app.desk.tuning;
    panel.sync(&d, Some(5));
    panel.provider = Provider::Codex;
    let target = Some((&d, Some(5)));
    panel.turns.push(("Lingers on hills".into(), String::new()));
    panel.receive(
        target,
        Ok(chat::Reply {
            text: "How much shorter?".into(),
            preview: Ok(None),
        }),
    );
    let followup = panel.context(target, "50% please");
    assert_eq!(followup["evidence"]["topics"][0]["topic"], "Overrun");
    assert_eq!(followup["evidence"]["topics"][1]["topic"], "Climbing");
    assert_eq!(followup["history"][0]["assistant"], "How much shorter?");
    assert!(!followup.to_string().contains("Bench"));
    assert!(panel.candidate.is_none());
    panel.turns.push(("50% please".into(), String::new()));
    let (tx, rx) = mpsc::channel();
    panel.pending = Some(Pending {
        rx,
        cancel: Arc::default(),
    });
    tx.send(Ok(chat::Reply {
        text: "A shorter delay can feel abrupt.".into(),
        preview: Ok(Some("Reduce overrun by 50%".into())),
    }))
    .unwrap();
    app.poll_tuning(&egui::Context::default());
    assert!(!app.desk.dirty() && app.desk.review.is_none() && !app.desk.confirmed);
    let panel = &mut app.desk.tuning;
    assert_eq!(panel.candidate.as_ref().unwrap().changes.len(), 6);
    let ctx = panel
        .tool(&d, Some(5), "benchlink_context", &json!({}))
        .unwrap();
    assert_eq!(ctx["submitted_request"], "");
    assert!(!ctx.to_string().contains("hills"));
    let click = widgets();
    click(&mut app, "Stage in tuner");
    assert!(app.desk.dirty() && app.desk.review.is_none() && !app.desk.confirmed);
    click(&mut app, "Review torque changes");
    assert!(app.desk.review.as_ref().unwrap().preview && !app.desk.confirmed);
    let next = &mut app.desk.tuning;
    let mut other = d.clone();
    other.id.serial = Some("Another".into());
    next.sync(&other, Some(5));
    assert!(next.turns.is_empty() && next.candidate.is_none());
}

#[test]
fn ride_ratings_link_to_the_chosen_tune_and_stay_private_until_opt_in() {
    let dir = std::env::temp_dir().join(format!("benchlink-ratings-{}", mcp::token().unwrap()));
    let d = bike();
    let changed = tuning::propose(&d, Some(5), "Reduce overrun by 20%")
        .unwrap()
        .after;
    let plan = Plan::for_torque(&d, &changed).unwrap();
    history::verified(&dir, &plan, &refreshed(changed.clone())).unwrap();
    let mut app = app();
    app.desk.tuning.sync(&d, Some(5));
    app.desk.tuning.log = history::recent(&dir, &d).unwrap();
    let click = widgets();
    click(&mut app, "Tuning library");
    click(&mut app, "Tuning library");
    click(&mut app, "Ride history");
    click(&mut app, "Rate last tune");
    click(&mut app, "Better");
    let panel = &mut app.desk.tuning;
    let tune = &panel.log[0];
    assert_eq!(panel.selected_tune.as_ref(), Some(&tune.id));
    assert_eq!(panel.outcome, Some("Better"));
    history::rate(
        &dir,
        tune,
        "Overrun",
        "Better",
        "Predictable on switchbacks",
    )
    .unwrap();
    for _ in 0..4 {
        history::rate(&dir, tune, "Climbing", "Worse", "On loose rock").unwrap();
    }
    panel.log = history::recent(&dir, &d).unwrap();
    assert_eq!(panel.log.iter().filter(|e| e.is_tune()).count(), 1);
    let rated = panel.log.iter().find(|e| !e.is_tune()).unwrap();
    assert!(history::rate(&dir, rated, "Climbing", "Better", "").is_err());
    let target = Some((&d, Some(5)));
    assert_eq!(panel.context(target, "overrun")["recent_rides"], json!([]));
    panel.share_log = true;
    let ctx = panel.context(target, "overrun");
    let records = &ctx["recent_rides"];
    assert_eq!(records.as_array().unwrap().len(), 3);
    assert_eq!(
        records[0]["feedback"]["verified_changes"],
        json!(plan.changes())
    );
    assert_eq!(records[0]["feedback"]["rider_result"], "Better");
    assert_eq!(records[0]["matches_working_copy"], false);
    assert_eq!(
        records[0]["notes_or_changes"][0],
        "Predictable on switchbacks"
    );
    assert!(!ctx.to_string().contains("-tune.json") && !ctx.to_string().contains("Bench"));
    let ctx = panel.context(Some((&changed, Some(5))), "climbing");
    assert_eq!(ctx["recent_rides"][0]["feedback"]["rider_result"], "Worse");
    assert_eq!(ctx["recent_rides"][0]["matches_working_copy"], true);
    let external = panel
        .tool(
            &d,
            Some(5),
            "benchlink_context",
            &json!({"topic":"overrun"}),
        )
        .unwrap();
    assert!(
        !external.to_string().contains("switchbacks") && external.get("recent_rides").is_none()
    );
    assert!(!app.desk.dirty() && app.desk.review.is_none() && !app.desk.confirmed);
    for item in std::fs::read_dir(&dir).unwrap() {
        std::fs::remove_file(item.unwrap().path()).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn history_roundtrip_rejects_drift_and_revert_uses_normal_review() {
    let dir = std::env::temp_dir().join(format!("benchlink-log-{}", mcp::token().unwrap()));
    let mut app = app();
    let d = bike();
    let changed = tuning::propose(&d, Some(5), "Reduce overrun by 20%")
        .unwrap()
        .after;
    let plan = Plan::for_torque(&d, &changed).unwrap();
    assert!(history::verified(&dir, &plan, &refreshed(d.clone())).is_err());
    assert!(!dir.exists());
    app.snapshot = refreshed(changed.clone());
    history::verified(&dir, &plan, &app.snapshot).unwrap();
    history::ride(&dir, &changed, Some(5), true, "More predictable").unwrap();
    let mut other = d.clone();
    other.id.serial = Some("Another".into());
    assert!(history::recent(&dir, &other).is_err());
    let panel = &mut app.desk.tuning;
    panel.sync(&d, Some(5));
    panel.log = history::recent(&dir, &d).unwrap();
    assert_eq!(panel.log.len(), 2);
    let target = Some((&d, Some(5)));
    assert!(
        !panel
            .context(target, "compare")
            .to_string()
            .contains("predictable")
    );
    panel.share_log = true;
    let data = panel.context(target, "compare").to_string();
    assert!(
        data.contains("More predictable") && !data.contains("serial") && !data.contains("Bench")
    );
    let last = panel.log.iter().find(|e| e.is_tune()).unwrap();
    assert!(last.restore(&d, Some(5)).is_err());
    let (requests, no_worker) = mpsc::channel();
    app.requests = Some(requests);
    app.desk.draft[0] = tuning::propose(&changed, Some(5), "Reduce current decay by 10%")
        .unwrap()
        .after;
    let draft = app.desk.draft.clone();
    app.desk.confirmed = true;
    let click = widgets();
    click(&mut app, "Ride history");
    click(&mut app, "Review revert of last tune");
    let review = app.desk.review.as_ref().unwrap();
    assert!(!review.preview && !review.checked_specs && !app.desk.confirmed);
    assert!(review.restore_file.is_some() && review.plan.matches_backup(&app.snapshot.components));
    assert_eq!(review.plan.expected(), d.blocks[&TORQUE]);
    assert_eq!(app.desk.draft, draft);
    click(&mut app, "Back");
    assert!(app.desk.review.is_none() && no_worker.try_recv().is_err());
    for item in std::fs::read_dir(&dir).unwrap() {
        std::fs::remove_file(item.unwrap().path()).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn failed_refresh_never_enables_writes_or_retries_a_transfer() {
    let d = bike();
    let changed = tuning::propose(&d, Some(5), "Reduce overrun by 20%")
        .unwrap()
        .after;
    let plan = Plan::for_torque(&d, &changed).unwrap();
    let mut calls = 0;
    let failed = crate::app::apply_then_refresh(
        &plan,
        |_| {
            calls += 1;
            Err("Unconfirmed".into())
        },
        || panic!("Unconfirmed writes must stop"),
    );
    assert_eq!(failed.unwrap_err(), "Unconfirmed");
    assert_eq!(calls, 1);
    for condition in 0..5 {
        let mut snapshot = refreshed(changed.clone());
        match condition {
            0 => snapshot.components[0] = d.clone(),
            1 => snapshot.components.truncate(1),
            2 => snapshot.adapter = Identity::default(),
            3 => snapshot.components[0].id.serial = None,
            _ => {
                snapshot.components[0].blocks.remove(&MAIN);
            }
        }
        let result = crate::app::apply_then_refresh(&plan, |_| Ok(()), || Ok(snapshot));
        assert!(result.unwrap_err().contains("Refresh incomplete"));
    }
}
