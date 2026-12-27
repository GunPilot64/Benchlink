use super::*;
use crate::settings::tests::sample;
use WriteTarget::{Electrical, Motor, Response, Wheel};
use std::cell::{Cell, RefCell};

const GROUPS: [WriteTarget; 4] = [Wheel, Electrical, Motor, Response];

fn device() -> Component {
    let mut d = sample();
    d.id.hardware = Some("CR X30P.250.FC 2.1".into());
    d.id.firmware = Some("CRX30PC4313E102001.3".into());
    let m = d.blocks.get_mut(&MAIN).unwrap();
    m[40] = 12;
    m[49] = 50;
    m[63] = sum(&m[..63]);
    d
}

fn simulate(p: &Plan) -> Component {
    let d = RefCell::new(p.original.clone());
    let key = p.target().key();
    assert!(p.adjustments().is_empty());
    let mut reads = vec![];
    p.transfer(
        p.original.id.clone(),
        |k| {
            reads.push(k);
            Ok(d.borrow().blocks[&k].clone())
        },
        |plan| {
            assert!(valid(key, plan.payload()));
            d.borrow_mut().blocks.insert(key, plan.payload().to_vec());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(reads.len(), 7);
    assert_eq!(reads[0], 0x6006);
    for block in [WHEEL, MAIN, TORQUE] {
        assert!(reads[1..4].contains(&block) && reads[4..].contains(&block));
    }
    d.into_inner()
}

fn edit(d: &mut Component, key: u16, offset: usize, raw: u16) {
    let field = fields(d)
        .into_iter()
        .find(|f| f.key == key && f.position() == offset)
        .unwrap();
    field.write(d.blocks.get_mut(&key).unwrap(), f64::from(raw) * field.step);
}

#[test]
fn each_remaining_setting_round_trips_in_isolation() {
    let d = device();
    let mut totals = [0usize; 4];
    for f in fields(&d) {
        let Some(target) = WriteTarget::for_group(f.group) else {
            continue;
        };
        if target == WriteTarget::Torque {
            continue;
        }
        let old = f.raw(&d.blocks[&f.key]);
        let new = match (f.key, f.position()) {
            (WHEEL, 0) => old - 1,
            (WHEEL, 2) => 464,
            (MAIN, 0) => 48,
            (MAIN, 1 | 2 | 16 | 58) => old - 1,
            (MAIN, 18) => 0,
            _ => old + 1,
        };
        let mut changed = d.clone();
        edit(&mut changed, f.key, f.position(), new);
        let p = Plan::for_group(&d, &changed, target).unwrap_or_else(|e| panic!("{} {e}", f.label));
        assert_eq!(p.target().key(), f.key);
        assert_eq!(
            p.changes(),
            vec![format!(
                "{}   {} → {}",
                f.label,
                f.format(&d.blocks[&f.key]),
                f.format(&changed.blocks[&f.key])
            )]
        );
        assert_eq!(p.protection_change(), f.uncertain_voltage());
        assert_eq!(simulate(&p), changed);
        let reverse = Plan::for_group(&changed, &d, target).unwrap();
        assert_eq!(simulate(&reverse), d);
        totals[GROUPS.iter().position(|&g| g == target).unwrap()] += 1;
    }
    assert_eq!(totals, [3, 9, 14, 8]);
}

#[test]
fn group_restore_preserves_all_other_data_including_hidden_slots() {
    let d = device();
    let mut draft = d.clone();
    for (k, i, v) in [
        (WHEEL, 0, 2400),
        (WHEEL, 2, 464),
        (WHEEL, 4, 2300),
        (MAIN, 7, 12000),
        (MAIN, 9, 3),
        (MAIN, 14, 1),
        (MAIN, 19, 8),
        (MAIN, 34, 15),
        (MAIN, 60, 400),
        (MAIN, 41, 20),
        (MAIN, 49, 100),
        (TORQUE, 0, 21),
    ] {
        edit(&mut draft, k, i, v);
    }
    let m = draft.blocks.get_mut(&MAIN).unwrap();
    for i in [6, 10, 11, 17, 36, 62] {
        m[i] ^= 0x35;
    }
    m[63] = sum(&m[..63]);
    for (target, count, bytes) in [
        (Wheel, 3, vec![0, 1, 2, 3, 4, 5]),
        (Electrical, 2, vec![7, 8, 9]),
        (Motor, 2, vec![14, 19]),
        (Response, 2, vec![34, 60, 61]),
    ] {
        let plan = Plan::for_group(&d, &draft, target).unwrap();
        assert_eq!(plan.changes().len(), count);
        let mut expected = d.clone();
        let key = target.key();
        let b = expected.blocks.get_mut(&key).unwrap();
        for i in bytes {
            b[i] = draft.blocks[&key][i];
        }
        if key == MAIN {
            b[63] = sum(&b[..63]);
        }
        let actual = simulate(&plan);
        assert_eq!(actual, expected);
        assert_eq!(simulate(&Plan::for_group(&actual, &d, target).unwrap()), d);
    }
}

#[test]
fn invalid_values_missing_block_and_stale_data_are_refused() {
    let d = device();
    for (group, offset, v) in [
        (Wheel, 0, 0),
        (Wheel, 2, 999),
        (Wheel, 4, 333),
        (Electrical, 0, 0),
        (Electrical, 1, 14),
        (Electrical, 2, 41),
        (Electrical, 3, 0),
        (Electrical, 9, 20),
        (Motor, 19, 0),
        (Motor, 22, 0),
        (Motor, 30, u16::MAX),
        (Response, 34, 32),
        (Response, 38, 0),
        (Response, 60, 601),
    ] {
        let mut bad = d.clone();
        edit(&mut bad, group.key(), offset, v);
        assert!(
            Plan::for_group(&d, &bad, group).is_err(),
            "{group:?} {offset}"
        );
        assert!(Plan::for_group(&bad, &d, group).is_err());
    }
    for (group, idx) in GROUPS.into_iter().zip([4, 12, 15, 37]) {
        let mut draft = d.clone();
        let k = group.key();
        edit(&mut draft, k, idx, if k == WHEEL { 2300 } else { 12 });
        let plan = Plan::for_group(&d, &draft, group).unwrap();
        let mut wrong = draft.clone();
        wrong.id.serial = Some("Other".into());
        assert!(Plan::for_group(&d, &wrong, group).is_err());
        let mut corrupt = draft.clone();
        corrupt.blocks.get_mut(&k).unwrap().pop();
        assert!(Plan::for_group(&d, &corrupt, group).is_err());
        for block in [MAIN, TORQUE, WHEEL] {
            let mut incomplete = d.clone();
            incomplete.blocks.remove(&block);
            assert!(Plan::for_group(&incomplete, &draft, group).is_err());
            for after in [false, true] {
                let sent = Cell::new(false);
                let result = plan.transfer(
                    d.id.clone(),
                    |key| {
                        let mut data = if sent.get() {
                            draft.blocks[&key].clone()
                        } else {
                            d.blocks[&key].clone()
                        };
                        if block == key && after == sent.get() {
                            data[0] ^= 1;
                        }
                        Ok(data)
                    },
                    |_| {
                        assert!(!sent.replace(true));
                        Ok(())
                    },
                );
                assert!(result.is_err());
                assert_eq!(sent.get(), after);
            }
        }
        if k == MAIN {
            let mut unnormalized = d.clone();
            edit(&mut unnormalized, MAIN, 40, 20);
            assert!(Plan::for_group(&unnormalized, &draft, group).is_err());
        }
    }
}
