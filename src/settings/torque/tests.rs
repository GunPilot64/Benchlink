use super::*;
use crate::{
    files,
    settings::{assist::Layout, fields, tests::sample, valid},
};
use std::cell::{Cell, RefCell};

fn controller() -> Component {
    let mut live = sample();
    live.id.hardware = Some("CR X30P.250.FC 2.1".into());
    live.id.firmware = Some("CRX30PC4313E102001.3".into());
    live
}

fn change(d: &mut Component, key: u16, index: usize, value: u8) {
    let b = d.blocks.get_mut(&key).unwrap();
    b[index] = value;
    b[63] = sum(&b[..63]);
}

fn simulate(plan: &Plan, device: &RefCell<Component>) {
    let id = device.borrow().id.clone();
    let mut reads = vec![];
    let mut sent = false;
    plan.transfer(
        id,
        |key| {
            reads.push(key);
            Ok(device.borrow().blocks[&key].clone())
        },
        |p| {
            assert_eq!(p.target(), WriteTarget::Torque);
            assert!(valid(TORQUE, p.payload()));
            device
                .borrow_mut()
                .blocks
                .insert(p.target().key(), p.payload().to_vec());
            sent = true;
            Ok(())
        },
    )
    .unwrap();
    assert!(sent);
    assert_eq!(reads, [0x6006, MAIN, TORQUE, TORQUE, MAIN]);
}

#[test]
fn each_torque_field_round_trips_at_its_own_offset() {
    let live = controller();
    let mut seen = vec![];
    for f in fields(&live).into_iter().filter(|f| f.key == TORQUE) {
        let mut draft = live.clone();
        let value = f.value(&live.blocks[&TORQUE]);
        let next = if (18..24).contains(&f.position()) {
            value - f.step
        } else {
            value + f.step
        };
        f.write(draft.blocks.get_mut(&TORQUE).unwrap(), next);
        let plan = Plan::for_torque(&live, &draft).unwrap();
        assert_eq!(
            plan.changes(),
            vec![format!(
                "{}   {} → {}",
                f.label,
                f.format(&live.blocks[&TORQUE]),
                f.format(&draft.blocks[&TORQUE])
            )]
        );
        let delta: Vec<_> = (0..63)
            .filter(|&i| live.blocks[&TORQUE][i] != plan.payload()[i])
            .collect();
        assert_eq!(delta, [f.position()]);
        seen.extend(delta);
        let device = RefCell::new(live.clone());
        simulate(&plan, &device);
        assert_eq!(*device.borrow(), draft);
        let restore = Plan::for_torque(&device.borrow(), &live).unwrap();
        simulate(&restore, &device);
        assert_eq!(device.into_inner(), live);
    }
    seen.sort_unstable();
    assert_eq!(seen, (0..30).chain(36..54).collect::<Vec<_>>());
}

#[test]
fn all_six_profiles_restore_from_backup_without_copying_other_bytes() {
    let live = controller();
    let mut edit = live.clone();
    for i in 0..6 {
        for (offset, value) in [
            (0, 16),
            (6, 45),
            (12, 2),
            (18, 72),
            (24, 8),
            (36, 3),
            (42, 34),
            (48, 90),
        ] {
            change(&mut edit, TORQUE, offset + i, value);
        }
    }
    let mut loaded = edit.clone();
    for i in (30..36).chain(54..63) {
        change(&mut loaded, TORQUE, i, 0);
    }
    change(&mut loaded, MAIN, 41, 24);
    loaded.blocks.get_mut(&super::super::WHEEL).unwrap()[0] = 0;
    let plan = Plan::for_torque(&live, &loaded).unwrap();
    assert_eq!(plan.changes().len(), 48);
    assert!(plan.adjustments().is_empty());
    assert_eq!(plan.payload(), edit.blocks[&TORQUE]);
    let path = std::env::temp_dir().join(format!("benchlink-torque-{}.json", std::process::id()));
    files::save(&path, std::slice::from_ref(&live), true).unwrap();
    let device = RefCell::new(live.clone());
    simulate(&plan, &device);
    assert_eq!(*device.borrow(), edit);
    let backup = files::load(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let back = Plan::for_torque(&device.borrow(), &backup[0]).unwrap();
    simulate(&back, &device);
    assert_eq!(device.into_inner(), live);
    let generic = sample();
    let mut other = generic.clone();
    change(&mut other, TORQUE, 5, 6);
    change(&mut other, MAIN, 41, 24);
    let assist = Plan::for_display(&generic, &other, Layout(Some(5))).unwrap();
    assert_eq!(assist.target().key(), MAIN);
    assert_eq!(assist.payload(), other.blocks[&MAIN]);
}

#[test]
fn refuses_invalid_torque_states_and_unrelated_edits() {
    let live = controller();
    assert!(Plan::for_torque(&live, &live).is_err());
    for (offset, value) in [
        (0, 0),
        (6, 20),
        (12, 21),
        (18, 101),
        (24, 101),
        (18, 9),
        (36, 0),
        (42, 0),
        (48, 0),
        (30, 0),
        (54, 1),
    ] {
        let mut bad = live.clone();
        change(&mut bad, TORQUE, offset, value);
        assert!(Plan::for_torque(&live, &bad).is_err(), "byte {offset}");
        assert!(
            Plan::for_torque(&bad, &live).is_err(),
            "backup byte {offset}"
        );
    }
    let mut draft = live.clone();
    change(&mut draft, TORQUE, 0, 21);
    for key in [TORQUE, MAIN, 0x6006] {
        let mut missing = live.clone();
        missing.blocks.remove(&key);
        assert!(Plan::for_torque(&missing, &draft).is_err());
    }
    let mut wrong = draft.clone();
    wrong.id.serial = Some("Different".into());
    assert!(Plan::for_torque(&live, &wrong).is_err());
    assert!(Plan::for_torque(&sample(), &sample()).is_err());
    draft.blocks.get_mut(&TORQUE).unwrap()[63] ^= 1;
    assert!(Plan::for_torque(&live, &draft).is_err());
}

#[test]
fn stale_or_unexpected_torque_and_assist_values_stop_transfer() {
    let live = controller();
    let mut draft = live.clone();
    change(&mut draft, TORQUE, 53, 124);
    let plan = Plan::for_torque(&live, &draft).unwrap();
    for key in [MAIN, TORQUE] {
        for stale in [true, false] {
            let sent = Cell::new(false);
            let result = plan.transfer(
                live.id.clone(),
                |k| {
                    let mut read = if sent.get() {
                        draft.clone()
                    } else {
                        live.clone()
                    };
                    if k == key && stale != sent.get() {
                        change(&mut read, k, 30, 77);
                    }
                    Ok(read.blocks[&k].clone())
                },
                |_| {
                    assert!(!sent.replace(true));
                    Ok(())
                },
            );
            assert!(result.is_err());
            assert_ne!(sent.get(), stale);
        }
    }
}
