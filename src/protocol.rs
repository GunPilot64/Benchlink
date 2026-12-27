use std::ops::ControlFlow::{Break, Continue};
use std::time::{Duration, Instant};

use hidapi::HidDevice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Node {
    Sensor = 1,
    Controller = 2,
    Display = 3,
    Battery = 4,
}

impl Node {
    pub const ALL: [Self; 4] = [Self::Controller, Self::Display, Self::Battery, Self::Sensor];

    pub fn label(self) -> &'static str {
        match self {
            Self::Controller => "Controller",
            Self::Display => "Display (HMI)",
            Self::Battery => "Battery",
            Self::Sensor => "Sensor",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Field {
    Hardware,
    Firmware,
    Serial,
}

impl Field {
    fn adapter_code(self) -> u8 {
        match self {
            Self::Hardware => 0x30,
            Self::Firmware => 0x32,
            Self::Serial => 0x31,
        }
    }

    fn can_code(self) -> u16 {
        match self {
            Self::Hardware => 0x6000,
            Self::Firmware => 0x6001,
            Self::Serial => 0x6003,
        }
    }
}

// Power controls terminate at the adapter. Only reviewed controller changes
// use the write path. No generic packet sender is exposed to the user.
// Byte zero is the Windows HID report ID. hidapi removes it on input.
enum Request {
    PowerKey(bool),
    Adapter(Field),
    CanRead(Node, u16),
    CanAck(Node, u16),
    Wheel([u8; 6]),
    ParameterFrame(crate::settings::WriteTarget, u8, [u8; 8]),
    Uart(UartQuery),
}

const TOOL: u16 = 5;

impl Request {
    fn report(self) -> [u8; 65] {
        let mut bytes = [0; 65];
        match self {
            Self::PowerKey(asserted) => {
                bytes[1] = 0x34;
                bytes[4..6].fill(u8::from(asserted));
            }
            Self::Adapter(field) => bytes[1] = field.adapter_code(),
            Self::Wheel(data) => {
                bytes[1] = 0x15;
                bytes[4..6].copy_from_slice(&crate::settings::WHEEL.to_le_bytes());
                bytes[6] = (Node::Controller as u8) << 3;
                bytes[7] = TOOL as u8;
                bytes[8] = 6;
                bytes[9..15].copy_from_slice(&data);
            }
            Self::ParameterFrame(target, index, data) => {
                let (key, operation) = match index {
                    0 => (target.key(), 0),
                    1 => (target.key(), 4),
                    2..=7 => (u16::from(index - 2), 5),
                    8 => (6, 6),
                    _ => unreachable!(),
                };
                bytes[1] = 0x15;
                bytes[4..6].copy_from_slice(&key.to_le_bytes());
                bytes[6] = (Node::Controller as u8) << 3 | operation;
                bytes[7] = TOOL as u8;
                if index == 0 {
                    bytes[8] = 1;
                    bytes[9] = 64;
                } else {
                    bytes[8] = 8;
                    bytes[9..17].copy_from_slice(&data);
                }
            }
            Self::CanRead(node, field) | Self::CanAck(node, field) => {
                let operation = if matches!(self, Self::CanRead(..)) {
                    1
                } else {
                    2
                };
                let route = (TOOL << 8) | ((node as u16) << 3) | operation;
                bytes[1] = 0x15;
                bytes[4..6].copy_from_slice(&field.to_le_bytes());
                bytes[6..8].copy_from_slice(&route.to_le_bytes());
            }
            Self::Uart(query) => {
                bytes[1] = query.output;
                bytes[4] = 2;
                bytes[5..7].copy_from_slice(&query.command);
            }
        }
        bytes
    }
}

#[derive(Clone, Copy)]
struct UartQuery {
    output: u8,
    input: u8,
    command: [u8; 2],
}

impl UartQuery {
    fn new(node: Node, field: Field) -> Option<Self> {
        let (output, input, command) = match node {
            Node::Controller => (
                0x14,
                0x11,
                match field {
                    Field::Hardware => [0x14, 0x17],
                    Field::Firmware => [0x11, 0x50],
                    Field::Serial => [0x14, 0x14],
                },
            ),
            Node::Display => (
                0x13,
                0x10,
                match field {
                    Field::Hardware => [0x12, 0x17],
                    Field::Firmware => [0x12, 0x10],
                    Field::Serial => [0x12, 0x14],
                },
            ),
            _ => return None,
        };
        Some(Self {
            output,
            input,
            command,
        })
    }

    fn parse(self, report: &[u8]) -> Option<String> {
        let payload = body(report, self.input)?;
        let (&sum, frame) = payload.split_last()?;
        if frame.first()? != &self.command[1] || *frame.get(1)? as usize + 2 != frame.len() {
            return None;
        }
        if frame.iter().copied().fold(0u8, u8::wrapping_add) != sum {
            return None;
        }
        identity(&frame[2..])
    }
}

fn body(report: &[u8], code: u8) -> Option<&[u8]> {
    if report.first()? != &code {
        return None;
    }
    report.get(4..4 + *report.get(3)? as usize)
}

fn identity(bytes: &[u8]) -> Option<String> {
    let value = std::str::from_utf8(bytes)
        .ok()?
        .trim_end_matches('\0')
        .trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
        return None;
    }
    Some(value.to_owned())
}

struct Transfer {
    expected: usize,
    next: u16,
    bytes: Vec<u8>,
}

enum Reply {
    Ignore,
    Acknowledge,
    Complete(Option<Vec<u8>>, bool),
}

// The adapter packs up to four 13-byte CAN records after the three-byte header.
// A long response begins with the field and byte count, then numbered fragments.
fn accept_can(record: &[u8], node: Node, field: u16, transfer: &mut Option<Transfer>) -> Reply {
    if record.len() != 13 || record[4] > 8 {
        return Reply::Ignore;
    }
    let key = u16::from_le_bytes([record[0], record[1]]);
    let route = u16::from_le_bytes([record[2], record[3]]);
    if route >> 3 != ((node as u16) << 5) | TOOL {
        return Reply::Ignore;
    }
    let data = &record[5..5 + record[4] as usize];
    match route & 7 {
        2 if key == field && transfer.is_none() => Reply::Complete(Some(data.to_vec()), false),
        3 if key == field => Reply::Complete(None, false),
        4 if key == field && transfer.is_none() => {
            let Some((&length, high)) = data.split_first() else {
                return Reply::Ignore;
            };
            if length > 128 || high.iter().any(|&b| b != 0) {
                return Reply::Ignore;
            }
            if length == 0 {
                return Reply::Complete(None, true);
            }
            *transfer = Some(Transfer {
                expected: length.into(),
                next: 0,
                bytes: Vec::new(),
            });
            Reply::Acknowledge
        }
        op @ (5 | 6) => {
            let Some(active) = transfer else {
                return Reply::Ignore;
            };
            if key != active.next || active.bytes.len() + data.len() > active.expected {
                return Reply::Ignore;
            }
            if op == 5 && data.is_empty() {
                return Reply::Ignore;
            }
            active.bytes.extend_from_slice(data);
            active.next += 1;
            if op == 6 {
                let value = if active.bytes.len() == active.expected {
                    Some(std::mem::take(&mut active.bytes))
                } else {
                    None
                };
                Reply::Complete(value, true)
            } else {
                Reply::Acknowledge
            }
        }
        _ => Reply::Ignore,
    }
}

pub struct Reader(pub HidDevice);

// HMI status travels from the display to the controller every ~100 ms.
// Listen only. Never send or acknowledge an assist-level command.
#[derive(Default)]
struct DisplayStatus {
    previous: Option<u8>,
}

impl DisplayStatus {
    fn observe(&mut self, report: &[u8]) -> Option<Vec<u8>> {
        if report.first() != Some(&0x12) {
            return None;
        }
        for frame in report.get(3..)?.as_chunks::<13>().0 {
            // CAN ID 03106300, or the equivalent broadcast destination.
            if !matches!(&frame[..4], [0, 0x63, 0x10 | 0xf8, 3]) || !(3..=8).contains(&frame[4]) {
                continue;
            }
            let data = &frame[5..5 + frame[4] as usize];
            let count = data[0] & 15;
            if count == 0 {
                self.previous = None;
            } else if self.previous.replace(count) == Some(count) {
                return Some(data.to_vec());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;

impl Reader {
    pub fn display_status(&self) -> Result<Option<Vec<u8>>, String> {
        let mut status = DisplayStatus::default();
        let deadline = Instant::now() + Duration::from_millis(750);
        let mut report = [0; 64];
        loop {
            let ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis();
            if ms == 0 {
                return Ok(None);
            }
            let n = self
                .0
                .read_timeout(&mut report, ms as i32)
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(None);
            }
            if let Some(data) = status.observe(&report[..n]) {
                return Ok(Some(data));
            }
        }
    }

    // The Windows HID handle queues broadcasts even while we are idle.
    // Drop old frames before using traffic as evidence of current power.
    pub fn discard_pending(&self) -> Result<(), String> {
        let mut report = [0; 64];
        for _ in 0..128 {
            if self
                .0
                .read_timeout(&mut report, 0)
                .map_err(|e| e.to_string())?
                == 0
            {
                break;
            }
        }
        Ok(())
    }

    pub fn power_key(&self, asserted: bool) -> Result<(), String> {
        self.send(Request::PowerKey(asserted))
    }

    pub fn send_parameters(&self, change: &crate::settings::Plan) -> Result<(), String> {
        let bytes = change.payload();
        if change.target() == crate::settings::WriteTarget::Wheel {
            return self.send(Request::Wheel(
                bytes.try_into().map_err(|_| "Invalid wheel length")?,
            ));
        }
        if bytes.len() != 64 {
            return Err("Invalid parameter block length".into());
        }
        for index in 0..=8 {
            let chunk = if index == 0 {
                [0; 8]
            } else {
                bytes.as_chunks::<8>().0[index - 1]
            };
            self.send(Request::ParameterFrame(change.target(), index as u8, chunk))?;
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    fn send(&self, request: Request) -> Result<(), String> {
        let bytes = request.report();
        // The Windows native backend reports zero for synchronous success.
        match self
            .0
            .write(&bytes)
            .map_err(|e| format!("USB request failed ({e})"))?
        {
            0 | 65 => Ok(()),
            n => Err(format!("Incomplete USB request ({n} of 65 bytes)")),
        }
    }

    fn exchange<T>(
        &self,
        request: Request,
        timeout_ms: u64,
        mut receive: impl FnMut(&[u8]) -> Result<std::ops::ControlFlow<Option<T>>, String>,
    ) -> Result<Option<T>, String> {
        self.send(request)?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut buf = [0; 64];
        loop {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis();
            if remaining == 0 {
                return Ok(None);
            }
            let n = self
                .0
                .read_timeout(&mut buf, remaining as i32)
                .map_err(|err| format!("USB read failed ({err})"))?;
            if n == 0 {
                return Ok(None);
            }
            if let std::ops::ControlFlow::Break(done) = receive(&buf[..n])? {
                return Ok(done);
            }
        }
    }

    pub fn adapter(&self, field: Field) -> Result<Option<String>, String> {
        self.exchange(Request::Adapter(field), 400, |report| {
            Ok(match body(report, field.adapter_code()) {
                Some(data) => Break(identity(data)),
                None => Continue(()),
            })
        })
    }

    pub fn uart(&self, node: Node, field: Field) -> Result<Option<String>, String> {
        let Some(query) = UartQuery::new(node, field) else {
            return Ok(None);
        };
        self.exchange(Request::Uart(query), 370, |report| {
            Ok(match query.parse(report) {
                Some(value) => Break(Some(value)),
                None => Continue(()),
            })
        })
    }

    pub fn can(
        &self,
        node: Node,
        field: Field,
        observed: &mut Vec<Node>,
    ) -> Result<Option<String>, String> {
        Ok(self
            .read_can(node, field.can_code(), observed)?
            .and_then(|b| identity(&b)))
    }

    pub fn read_can(
        &self,
        node: Node,
        field: u16,
        observed: &mut Vec<Node>,
    ) -> Result<Option<Vec<u8>>, String> {
        let mut transfer = None;
        self.exchange(Request::CanRead(node, field), 320, |report| {
            if report.len() < 3 || report[0] != 0x12 {
                return Ok(Continue(()));
            }
            let (records, _) = report[3..].as_chunks::<13>();
            for record in records {
                if record[4] <= 8
                    && let Some(source) = Node::ALL.into_iter().find(|n| *n as u8 == record[3])
                    && !observed.contains(&source)
                {
                    observed.push(source);
                }
                match accept_can(record, node, field, &mut transfer) {
                    Reply::Ignore => (),
                    Reply::Acknowledge => self.send(Request::CanAck(node, field))?,
                    Reply::Complete(value, ack) => {
                        if ack {
                            self.send(Request::CanAck(node, field))?;
                        }
                        return Ok(Break(value));
                    }
                }
            }
            Ok(Continue(()))
        })
    }
}
