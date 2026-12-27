use super::*;

#[test]
fn passive_display_count_requires_consistent_hmi_status() {
    let mut status = DisplayStatus::default();
    let mut report = [0u8; 64];
    report[0] = 0x12;
    // A packed record following unrelated CAN traffic. Mode flags can vary.
    report[16..25].copy_from_slice(&[0, 0x63, 0x10, 3, 4, 0x55, 3, 0, 1]);
    for (offset, value) in [
        (0, 0x10),
        (16, 1),
        (17, 0x60),
        (18, 0x11),
        (19, 2),
        (20, 2),
        (20, 9),
        (21, 0),
    ] {
        let mut invalid = report;
        invalid[offset] = value;
        assert!(status.observe(&invalid).is_none());
        assert_eq!(status.previous, None);
    }
    assert!(status.observe(&report[..28]).is_none());
    assert!(status.observe(&report).is_none());
    report[21] = 9;
    assert!(status.observe(&report).is_none());
    report[21] = 0x15;
    assert!(status.observe(&report).is_none());
    report[21] = 0x55;
    let data = status.observe(&report).unwrap();
    assert_eq!(data, [0x55, 3, 0, 1]);
    assert_eq!(data[0] & 15, 5);
}

#[test]
fn power_reports_only_change_the_two_adapter_key_lines() {
    for (asserted, level) in [(true, 1), (false, 0)] {
        let report = Request::PowerKey(asserted).report();
        assert_eq!(&report[..6], &[0, 0x34, 0, 0, level, level]);
        assert!(report[6..].iter().all(|&byte| byte == 0));
    }
}

#[test]
fn identity_queries_and_read_acknowledgements() {
    for (field, code, subcode) in [
        (Field::Hardware, 0x30, 0),
        (Field::Firmware, 0x32, 1),
        (Field::Serial, 0x31, 3),
    ] {
        let report = Request::Adapter(field).report();
        assert_eq!(report[0..2], [0, code]);
        assert!(report[2..].iter().all(|&b| b == 0));
        for node in Node::ALL {
            for (request, operation) in [
                (Request::CanRead(node, field.can_code()), 1),
                (Request::CanAck(node, field.can_code()), 2),
            ] {
                let report = request.report();
                assert_eq!(
                    &report[..8],
                    &[0, 0x15, 0, 0, subcode, 0x60, node as u8 * 8 + operation, 5]
                );
                assert!(report[8..].iter().all(|&b| b == 0));
            }
        }
    }
    assert!(UartQuery::new(Node::Battery, Field::Firmware).is_none());
    assert!(UartQuery::new(Node::Sensor, Field::Firmware).is_none());
}

#[test]
fn rejects_wrong_device_wrong_field_and_unfinished_transfers() {
    let mut transfer = None;
    let mut parse = |data: &[u8]| {
        accept_can(
            data,
            Node::Controller,
            Field::Firmware.can_code(),
            &mut transfer,
        )
    };
    assert!(matches!(
        parse(&[1, 0x60, 0x2a, 3, 1, b'Y', 0, 0, 0, 0, 0, 0, 0]),
        Reply::Ignore
    ));
    assert!(matches!(
        parse(&[3, 0x60, 0x2a, 2, 1, b'Y', 0, 0, 0, 0, 0, 0, 0]),
        Reply::Ignore
    ));
    assert!(matches!(
        parse(&[1, 0x60, 0x2a, 2, 9, 0, 0, 0, 0, 0, 0, 0, 0]),
        Reply::Ignore
    ));
    assert!(
        matches!(parse(&[1, 0x60, 0x2a, 2, 2, b'F', b'1',0,0,0,0,0,0]), Reply::Complete(Some(v),false) if v == b"F1")
    );
    assert!(matches!(
        parse(&[1, 0x60, 0x2c, 2, 2, 10, 0, 0, 0, 0, 0, 0, 0]),
        Reply::Acknowledge
    ));
    let last = [1, 0, 0x2e, 2, 2, b'0', b'2', 0, 0, 0, 0, 0, 0];
    assert!(matches!(parse(&last), Reply::Ignore));
    assert!(matches!(
        parse(&[
            0, 0, 0x2d, 2, 8, b'F', b'I', b'X', b'T', b'U', b'R', b'E', b'-'
        ]),
        Reply::Acknowledge
    ));
    assert!(matches!(parse(&last), Reply::Complete(Some(v),true) if v == b"FIXTURE-02"));
}

#[test]
fn uart_requires_matching_channel_length_and_checksum() {
    let query = UartQuery::new(Node::Display, Field::Firmware).unwrap();
    assert_eq!(
        &Request::Uart(query).report()[..7],
        &[0, 0x13, 0, 0, 2, 0x12, 0x10]
    );
    let mut report = [0x10, 0, 0, 5, 0x10, 2, b'V', b'3', 0x9b];
    assert_eq!(query.parse(&report).as_deref(), Some("V3"));
    for end in 0..report.len() {
        assert!(query.parse(&report[..end]).is_none());
    }
    report[0] = 0x11;
    assert!(query.parse(&report).is_none());
    report[0] = 0x10;
    report[8] = 0;
    assert!(query.parse(&report).is_none());
}

#[test]
fn empty_or_corrupt_adapter_replies_are_unavailable() {
    assert!(identity(b" \0\0").is_none());
    assert!(identity(b"V2\0junk").is_none());
    assert!(body(&[0x30, 0, 0, 7, b'B'], 0x30).is_none());
    assert!(body(&[0x32, 0, 0, 1, b'B'], 0x30).is_none());
}

#[test]
fn wheel_is_one_six_byte_controller_write() {
    let bytes = Request::Wheel([0x88, 0x13, 0xb5, 1, 0xfb, 8]).report();
    assert_eq!(
        &bytes[..15],
        &[
            0, 0x15, 0, 0, 3, 0x32, 0x10, 5, 6, 0x88, 0x13, 0xb5, 1, 0xfb, 8
        ]
    );
    assert!(bytes[15..].iter().all(|&v| v == 0));
}

#[test]
fn parameter_frames_address_only_the_controller_and_exactly_64_bytes() {
    use crate::settings::{WriteTarget, assist::Layout};
    for (target, sub) in [
        (WriteTarget::Assist(Layout(Some(5))), 0x11),
        (WriteTarget::Electrical, 0x11),
        (WriteTarget::Motor, 0x11),
        (WriteTarget::Response, 0x11),
        (WriteTarget::Torque, 0x12),
    ] {
        let header = Request::ParameterFrame(target, 0, [0; 8]).report();
        assert_eq!(&header[..10], &[0, 0x15, 0, 0, sub, 0x60, 0x10, 5, 1, 64]);
        for i in 1..=8 {
            let b = Request::ParameterFrame(target, i, [i; 8]).report();
            assert_eq!(b[6] >> 3, 2);
            assert_eq!(b[7], 5);
            assert_eq!(b[8], 8);
            assert_eq!(&b[9..17], &[i; 8]);
            assert!(b[17..].iter().all(|&v| v == 0));
            let expected = match i {
                1 => [sub, 0x60, 0x14],
                8 => [6, 0, 0x16],
                _ => [i - 2, 0, 0x15],
            };
            assert_eq!(b[4..7], expected);
        }
    }
}
