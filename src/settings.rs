use crate::{
    protocol::{Node, Reader},
    scan::{Component, Identity, Snapshot},
};
use std::{thread, time::Duration};
pub mod assist;
mod configuration;
pub mod guide;
mod torque;

pub const WHEEL: u16 = 0x3203;
pub const MAIN: u16 = 0x6011;
pub const TORQUE: u16 = 0x6012;

pub fn keys(node: Node) -> &'static [u16] {
    match node {
        Node::Controller => &[
            WHEEL, MAIN, TORQUE, 0x6006, 0x6002, 0x6005, 0x6010, 0x6013, 0x6014, 0x6015, 0x6016,
            0x6017, 0x6018,
        ],
        Node::Display => &[
            assist::STATUS,
            0x6002,
            0x6008,
            0x6303,
            0x6304,
            0x6301,
            0x6302,
            0x6004,
            0x6005,
        ],
        Node::Battery => &[
            0x6002, 0x6400, 0x6401, 0x6402, 0x6403, 0x6404, 0x6405, 0x6406, 0x6407, 0x6408, 0x6409,
            0x6415,
        ],
        Node::Sensor => &[0x6002, 0x6004, 0x3100],
    }
}

fn sum(b: &[u8]) -> u8 {
    b.iter().copied().fold(0, u8::wrapping_add)
}

pub fn valid(key: u16, b: &[u8]) -> bool {
    match key {
        MAIN | TORQUE => b.len() == 64 && sum(&b[..63]) == b[63],
        WHEEL => b.len() == 6,
        assist::STATUS => (3..=8).contains(&b.len()) && b[0] & 15 != 0,
        0x6402..=0x6409 => (2..=8).contains(&b.len()) && b.len().is_multiple_of(2),
        0x6301 => b.len() == 8,
        0x6302 => b.len() == 5,
        0x3100 => b.len() == 3,
        _ => !b.is_empty() && b.len() <= 128,
    }
}

pub fn read(
    reader: &Reader,
    snapshot: &mut Snapshot,
    mut progress: impl FnMut(Node, u16),
) -> Result<Vec<String>, String> {
    let mut warnings = vec![];
    for device in &mut snapshot.components {
        if device.bus != "CAN" {
            continue;
        }
        for &key in keys(device.node) {
            progress(device.node, key);
            reader.discard_pending()?;
            if key == assist::STATUS {
                device.blocks.remove(&key);
                if let Some(data) = reader.display_status()? {
                    device.blocks.insert(key, data);
                }
                continue;
            }
            let reply = reader.read_can(device.node, key, &mut vec![])?;
            match reply {
                Some(b) if valid(key, &b) => {
                    device.blocks.insert(key, b);
                }
                Some(b) if !b.is_empty() => warnings.push(format!(
                    "{} {key:04X} failed length or checksum validation",
                    device.node.label()
                )),
                _ if (0x6402..=0x6409).contains(&key) => {
                    // Cell registers are consecutive. Skip remaining cell reads
                    // once this battery stops answering, but keep design data.
                    if let Some(b) = reader.read_can(device.node, 0x6415, &mut vec![])?
                        && valid(0x6415, &b)
                    {
                        device.blocks.insert(0x6415, b);
                    }
                    break;
                }
                _ => {}
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(warnings)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
pub fn word(b: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([b[offset], b[offset + 1]])
}

pub struct Setting {
    pub group: &'static str,
    pub label: String,
    pub key: u16,
    offset: usize,
    wide: bool,
    pub unit: &'static str,
    pub step: f64,
    pub max: u16,
}

impl Setting {
    pub fn raw(&self, bytes: &[u8]) -> u16 {
        if self.wide {
            word(bytes, self.offset)
        } else {
            bytes[self.offset] as u16
        }
    }
    pub fn value(&self, b: &[u8]) -> f64 {
        self.raw(b) as f64 * self.step
    }
    pub fn write(&self, bytes: &mut [u8], value: f64) {
        let raw = (value / self.step).round().clamp(0., self.max as f64) as u16;
        bytes[self.offset] = raw as u8;
        if self.wide {
            bytes[self.offset + 1] = (raw >> 8) as u8;
        }
        if matches!(self.key, MAIN | TORQUE) {
            bytes[63] = sum(&bytes[..63])
        }
    }
    pub fn format(&self, b: &[u8]) -> String {
        let raw = self.raw(b);
        if !self.choices().is_empty() {
            return self
                .choices()
                .iter()
                .find(|(v, _)| *v == raw)
                .map(|(_, label)| label.to_string())
                .unwrap_or_else(|| format!("Unknown ({raw})"));
        }
        if raw > self.max {
            return format!("Unknown ({raw})");
        }
        let places = if self.step < 0.1 {
            2
        } else if self.step < 1. {
            1
        } else {
            0
        };
        format!("{:.*} {}", places, self.value(b), self.unit)
            .trim_end()
            .to_string()
    }
}

// Keep unrecognized bytes verbatim. Offsets apply only to a validated block.
pub fn fields(device: &Component) -> Vec<Setting> {
    let mut out = Vec::new();
    let mut add = |key, group, label: String, offset, wide, unit, step| {
        if device.blocks.contains_key(&key) {
            let max = match unit {
                "%" => 100,
                "flag" => 1,
                _ if wide => u16::MAX,
                _ => 255,
            };
            out.push(Setting {
                key,
                group,
                label,
                offset,
                wide,
                unit,
                step,
                max,
            });
        }
    };
    for (name, start) in [("Assist current", 40), ("Assist speed", 49)] {
        for i in 0..9 {
            add(
                MAIN,
                name,
                format!("Level {}", i + 1),
                start + i,
                false,
                "%",
                1.,
            )
        }
    }
    add(
        WHEEL,
        "Wheel",
        "Assist speed limit".into(),
        0,
        true,
        "km/h",
        0.01,
    );
    add(WHEEL, "Wheel", "Wheel size".into(), 2, true, "code", 1.);
    add(WHEEL, "Wheel", "Circumference".into(), 4, true, "mm", 1.);
    for (offset, label, unit, step, wide) in [
        (0, "Nominal battery voltage", "V", 1., false),
        (1, "Current limit", "A", 1., false),
        (2, "High-voltage cutoff", "V", 1., false),
        (3, "Low-voltage data · byte 3", "", 1., false),
        (4, "Low-voltage data · byte 4", "", 1., false),
        (5, "Low-voltage data · byte 5", "", 1., false),
        (7, "Battery capacity", "mAh", 1., true),
        (9, "Low charge current", "A", 1., false),
        (12, "Range estimate", "km", 1., false),
        (13, "Pedal sensor", "code", 1., false),
        (14, "Coaster brake", "flag", 1., false),
        (15, "Pulses per crank turn", "pulses", 1., false),
        (16, "Speed sensor channels", "code", 1., false),
        (18, "Motor type", "code", 1., false),
        (19, "Pole pairs", "", 1., false),
        (20, "Speed magnets", "", 1., false),
        (21, "Temperature sensor", "code", 1., false),
        (22, "Reduction ratio", "to 1", 0.01, true),
        (24, "Maximum rotor speed", "rpm", 1., true),
        (26, "D-axis inductance", "counts", 1., true),
        (28, "Q-axis inductance", "counts", 1., true),
        (30, "Phase resistance", "counts", 1., true),
        (32, "Back EMF", "counts", 1., true),
        (34, "Throttle start", "V", 0.1, false),
        (35, "Throttle maximum", "V", 0.1, false),
        (37, "Start current", "%", 1., false),
        (38, "Ramp up", "s", 0.1, false),
        (39, "Ramp down", "s", 0.1, false),
        (58, "Displayless mode", "flag", 1., false),
        (59, "Always-on lights", "flag", 1., false),
        (60, "Walk assist", "km/h", 0.01, true),
    ] {
        let group = match offset {
            0..=12 => "Electrical",
            13..=33 => "Motor & sensors",
            _ => "Response",
        };
        add(MAIN, group, label.into(), offset, wide, unit, step);
    }
    for i in 0..6 {
        for (offset, label, unit, step) in [
            (0, "Start torque", "counts", 1.),
            (6, "Peak torque", "counts", 1.),
            (12, "Return torque", "counts", 1.),
            (18, "Max current", "%", 1.),
            (24, "Min current", "%", 1.),
            (36, "Start pulses", "pulses", 1.),
            (42, "Current decay", "ms", 5.),
            (48, "Stop delay", "ms", 2.),
        ] {
            add(
                TORQUE,
                "Torque",
                format!("Profile {} · {label}", i + 1),
                offset + i,
                false,
                unit,
                step,
            )
        }
    }
    out
}

pub fn details(device: &Component) -> Vec<(String, String)> {
    let mut out = vec![];
    for (&key, b) in &device.blocks {
        let mut push = |name: &str, value: String| out.push((name.into(), value));
        match key {
            0x6002 | 0x6004 | 0x6005 | 0x6006 | 0x6008 => {
                let label = match key {
                    0x6002 => "Model",
                    0x6004 => "Customer code",
                    0x6005 => "Manufacturer",
                    0x6006 => "Parameter layout",
                    _ => "Bootloader",
                };
                if b.iter().all(|&c| c.is_ascii_graphic() || c == 32 || c == 0) {
                    push(
                        label,
                        String::from_utf8_lossy(b)
                            .trim_end_matches('\0')
                            .to_string(),
                    )
                }
            }
            0x6401 if b.len() >= 2 && word(b, 0) != u16::MAX => {
                push("Charge cycles", word(b, 0).to_string())
            }
            0x6402..=0x6409 => {
                for i in 0..b.len() / 2 {
                    let mv = word(b, i * 2);
                    if mv > 0 && mv != 65535 {
                        push(
                            &format!("Cell {}", (key - 0x6402) as usize * 4 + i + 1),
                            format!("{:.3} V", mv as f64 / 1000.),
                        )
                    }
                }
            }
            assist::STATUS => push("Assist levels", (b[0] & 15).to_string()),
            0x6301 => {
                push(
                    "Odometer",
                    format!("{} km", word(b, 0) as u32 + ((b[2] as u32) << 16)),
                );
                push(
                    "Trip",
                    format!(
                        "{:.1} km",
                        (word(b, 3) as u32 + ((b[5] as u32) << 16)) as f64 / 10.
                    ),
                );
                push("Peak speed", format!("{:.1} km/h", word(b, 6) as f64 / 10.));
            }
            0x6302 => {
                push(
                    "Average speed",
                    format!("{:.1} km/h", word(b, 0) as f64 / 10.),
                );
                push(
                    "Service distance",
                    format!(
                        "{:.1} km",
                        (word(b, 2) as u32 + ((b[4] as u32) << 16)) as f64 / 10.
                    ),
                );
            }
            0x6303 => push("Auto shutdown", format!("Unconfirmed ({})", hex(b))),
            0x6304 => push("Light levels", format!("Unconfirmed ({})", hex(b))),
            0x3100 => {
                push("Pedal sensor signal", format!("{} counts", word(b, 0)));
                push("Cadence", format!("{} rpm", b[2]))
            }
            _ => {}
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteTarget {
    Assist(assist::Layout),
    Torque,
    Wheel,
    Electrical,
    Motor,
    Response,
}

impl WriteTarget {
    pub fn key(self) -> u16 {
        match self {
            Self::Assist(_) | Self::Electrical | Self::Motor | Self::Response => MAIN,
            Self::Torque => TORQUE,
            Self::Wheel => WHEEL,
        }
    }
}

pub struct Plan {
    original: Component,
    wanted: Vec<u8>,
    expected: Vec<u8>,
    target: WriteTarget,
}

pub fn restricted_m820(device: &Component) -> bool {
    device.id.firmware.as_deref() == Some("CRX30PC4313E102001.3")
}

// Five-level M820 only. Predict readback separately from the transmitted block.
// Never mask an arbitrary difference or send an estimated intermediate value.
fn five_level_readback(mut bytes: [u8; 64]) -> Result<[u8; 64], String> {
    let layout = assist::Layout(Some(5));
    for (base, name) in [(40, "current"), (49, "speed")] {
        // Compare only selectable levels. Stored intermediate values still
        // describe the last device read and can temporarily lie outside edits.
        if let Some(i) = layout
            .slots()
            .windows(2)
            .position(|pair| bytes[base + pair[0] - 1] > bytes[base + pair[1] - 1])
        {
            return Err(format!(
                "Level {} {name} must be at least level {} {name}.",
                i + 2,
                i + 1
            ));
        }
        for slot in [1, 3, 5, 7] {
            bytes[base + slot - 1] = layout
                .estimate(&bytes[base..base + 9], slot)
                .ok_or("Cannot predict intermediate settings.")?;
        }
    }
    bytes[63] = sum(&bytes[..63]);
    Ok(bytes)
}

impl Plan {
    fn validate_controller(live: &Component, draft: &Component) -> Result<(), String> {
        if live.node != Node::Controller
            || draft.node != live.node
            || live.bus != "CAN"
            || draft.bus != live.bus
            || live.id != draft.id
            || live.id.serial.is_none()
            || live.id.hardware.is_none()
            || live.id.firmware.is_none()
        {
            return Err("Read settings from the same CAN controller and firmware first.".into());
        }
        if live.blocks.get(&0x6006).map(Vec::as_slice) != Some(b"Para V1.0") {
            return Err("This controller layout is available for offline editing only.".into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn new(live: &Component, draft: &Component) -> Result<Self, String> {
        Self::for_display(live, draft, assist::Layout(Some(9)))
    }
    pub fn for_display(
        live: &Component,
        draft: &Component,
        layout: assist::Layout,
    ) -> Result<Self, String> {
        let restricted = restricted_m820(live);
        if restricted
            && (layout.0 != Some(5) || live.id.hardware.as_deref() != Some("CR X30P.250.FC 2.1"))
        {
            return Err("Profile only. Restore verification requires a five-level display and matching M820 hardware.".into());
        }
        if layout.slots().is_empty() {
            return Err("Read a supported display level count before applying.".into());
        }
        Self::validate_controller(live, draft)?;
        let before = live
            .blocks
            .get(&MAIN)
            .ok_or("No live assist settings. Read settings first.")?;
        let after = draft
            .blocks
            .get(&MAIN)
            .ok_or("The profile has no assist settings.")?;
        if !valid(MAIN, before) || !valid(MAIN, after) {
            return Err("Invalid controller checksum.".into());
        }
        if before[40..58] == after[40..58] {
            return Err("Edit an assist level to review changes.".into());
        }
        if !restricted
            && (40..58).any(|i| before[i] != after[i] && layout.level(1 + (i - 40) % 9).is_none())
        {
            return Err("Profile differs in read-only slots. Start from device values.".into());
        }
        if before[40..58]
            .iter()
            .chain(&after[40..58])
            .any(|&x| x > 100)
        {
            return Err("Assist values must be between 0 and 100%.".into());
        }
        if !restricted && after[40..49].windows(2).any(|p| p[0] > p[1]) {
            return Err("Assist current must stay level or increase at each level.".into());
        }
        // Build from the live block even when a file has other changes.
        let prior: [u8; 64] = before
            .as_slice()
            .try_into()
            .map_err(|_| "Bad block length.")?;
        let mut wanted = prior;
        for i in 40..58 {
            if layout.level(1 + (i - 40) % 9).is_some() {
                wanted[i] = after[i];
            }
        }
        wanted[63] = sum(&wanted[..63]);
        let expected = if restricted {
            if wanted[..63] == before[..63] {
                return Err("Display levels already match. Intermediate differences cannot be restored directly.".into());
            }
            // Require a reversible starting state. A backup whose live
            // intermediate slots already disagree cannot be restored exactly.
            let restored = five_level_readback(prior).map_err(|reason| {
                format!("Cannot verify restoration of the live settings. {reason}")
            })?;
            if restored != prior {
                return Err(
                    "Intermediate values differ from the expected starting state. Profile only."
                        .into(),
                );
            }
            // A saved profile can predate interpolation (including the factory
            // baseline). Only its selectable settings participate in restoration.
            five_level_readback(wanted)?
        } else {
            wanted
        };
        Ok(Self {
            original: live.clone(),
            wanted: wanted.to_vec(),
            expected: expected.to_vec(),
            target: WriteTarget::Assist(layout),
        })
    }
    pub fn target(&self) -> WriteTarget {
        self.target
    }
    pub fn original(&self) -> &Component {
        &self.original
    }
    pub fn matches_backup(&self, devices: &[Component]) -> bool {
        devices.contains(&self.original)
    }
    // Use the post-transfer read as the next backup source only if it
    // describes the same controller, including its actual interpolated slots.
    pub fn check_refresh(&self, snapshot: &Snapshot) -> Result<(), String> {
        let controller = snapshot
            .components
            .iter()
            .find(|c| {
                c.node == self.original.node
                    && c.bus == self.original.bus
                    && c.id == self.original.id
            })
            .ok_or("The matching controller did not reply.")?;
        for (&key, previous) in &self.original.blocks {
            let expected = if key == self.target.key() {
                self.expected()
            } else {
                previous.as_slice()
            };
            let actual = controller
                .blocks
                .get(&key)
                .ok_or_else(|| format!("Block {key:04X} did not reply."))?;
            if actual.as_slice() != expected {
                return Err(format!(
                    "Block {key:04X} differs from the verified result. Check the bike before riding."
                ));
            }
        }
        if restricted_m820(&self.original) && assist::count(&snapshot.components) != Some(5) {
            return Err("The five-level display did not confirm its status.".into());
        }
        Ok(())
    }
    pub fn payload(&self) -> &[u8] {
        &self.wanted
    }
    pub fn expected(&self) -> &[u8] {
        &self.expected
    }
    pub fn adjustments(&self) -> Vec<String> {
        if !matches!(self.target, WriteTarget::Assist(_)) {
            return vec![];
        }
        (40..58)
            .filter(|&i| self.wanted[i] != self.expected[i])
            .map(|i| {
                format!(
                    "Slot {} · {}   {}% → {}%",
                    1 + (i - 40) % 9,
                    if i < 49 { "current" } else { "speed" },
                    self.wanted[i],
                    self.expected[i]
                )
            })
            .collect()
    }
    pub fn changes(&self) -> Vec<String> {
        let WriteTarget::Assist(layout) = self.target else {
            return self.field_changes();
        };
        let before = &self.original.blocks[&MAIN];
        (40..58)
            .filter(|&i| before[i] != self.wanted[i])
            .map(|i| {
                format!(
                    "Level {} · slot {} · {}   {}% → {}%",
                    layout
                        .level(1 + (i - 40) % 9)
                        .expect("reviewed display slot"),
                    1 + (i - 40) % 9,
                    if i < 49 { "current" } else { "speed" },
                    before[i],
                    self.wanted[i]
                )
            })
            .collect()
    }

    fn transfer(
        &self,
        id: Identity,
        mut read: impl FnMut(u16) -> Result<Vec<u8>, String>,
        send: impl FnOnce(&Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let key = self.target.key();
        let adjacent: &[u16] = match self.target {
            WriteTarget::Assist(_) => &[],
            WriteTarget::Torque => &[MAIN],
            WriteTarget::Wheel => &[MAIN, TORQUE],
            _ => &[WHEEL, TORQUE],
        };
        if id != self.original.id || read(0x6006)? != b"Para V1.0" {
            return Err("Controller or settings changed. Nothing sent. Read again.".into());
        }
        for &block in adjacent.iter().chain([&key]) {
            if read(block)? != self.original.blocks[&block] {
                return Err(format!(
                    "Block {block:04X} changed. Nothing sent. Read settings again."
                ));
            }
        }
        send(self).map_err(|e| format!("Transfer interrupted. State unknown. Read again. {e}"))?;
        let verify = read(key).map_err(|e| format!("Write unconfirmed. Read again. {e}"))?;
        if verify != self.expected() {
            return Err(
                "Readback differs. Check the controller before riding. No automatic retry.".into(),
            );
        }
        for &block in adjacent {
            if read(block).map_err(|e| {
                format!("Target matched. Unable to verify block {block:04X}. Read again. {e}")
            })? != self.original.blocks[&block]
            {
                return Err(format!(
                    "Block {block:04X} changed unexpectedly. Check the controller before riding."
                ));
            }
        }
        Ok(())
    }
    pub fn apply(&self, reader: &Reader) -> Result<(), String> {
        reader.discard_pending()?;
        if restricted_m820(&self.original) {
            let display = reader
                .display_status()?
                .ok_or("No fresh display status. Nothing sent.")?;
            if display[0] & 15 != 5 || !matches!(display[1], 0 | 11) || display[0] & 32 != 0 {
                return Err(
                    "Use Off or level 1 on the five-level display with boost inactive. Nothing sent."
                        .into(),
                );
            }
        }
        let id = Identity::read(|f| reader.can(Node::Controller, f, &mut vec![]))?;
        self.transfer(
            id,
            |key| {
                thread::sleep(Duration::from_millis(120));
                reader.discard_pending()?;
                reader
                    .read_can(Node::Controller, key, &mut vec![])?
                    .ok_or_else(|| format!("No controller response for {key:04X}."))
            },
            |change| {
                reader.send_parameters(change)?;
                thread::sleep(Duration::from_millis(600));
                Ok(())
            },
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::files;
    // Parameter payloads from a stationary M820 read. Device identifiers omitted.
    pub(crate) fn sample() -> Component {
        let mut d = Component {
            node: Node::Controller,
            bus: "CAN",
            id: Identity {
                hardware: Some("Test hardware".into()),
                firmware: Some("Test firmware".into()),
                serial: Some("Bench".into()),
            },
            blocks: Default::default(),
        };
        for (key, data) in [
            (WHEEL, "88 13 B5 01 FB 08"),
            (
                MAIN,
                "2B 0D 38 D8 0E 68 10 10 27 00 19 0F 2F 00 00 30 02 1C 01 07 01 01 FC 0D 00 00 00 00 00 00 00 00 00 00 0E 20 01 0A 04 02 14 19 1E 23 2A 32 3C 46 64 64 64 64 64 64 64 64 64 64 01 00 00 00 FF 30",
            ),
            (
                TORQUE,
                "14 0A 07 06 05 05 28 28 28 23 1E 19 0C 09 06 05 04 04 64 64 64 5E 58 53 0A 0C 0F 0F 0C 0A 03 06 06 06 05 05 01 01 01 01 01 01 28 28 28 28 28 28 7D 7D 7D 7D 7D 7D 06 82 96 FF FF FF FF FF FF C9",
            ),
        ] {
            let b: Vec<_> = data
                .split_whitespace()
                .map(|v| u8::from_str_radix(v, 16).unwrap())
                .collect();
            assert!(valid(key, &b));
            d.blocks.insert(key, b);
        }
        d.blocks.insert(0x6006, b"Para V1.0".to_vec());
        d
    }
    #[test]
    fn legends_cover_all_fields_and_interpret_the_captured_profile() {
        let d = sample();
        let fields = fields(&d);
        let find = |key, offset| {
            fields
                .iter()
                .find(|s| s.key == key && s.offset == offset)
                .unwrap()
        };
        for field in &fields {
            let b = &d.blocks[&field.key];
            assert!(
                !field.purpose().starts_with("Meaning unconfirmed"),
                "{}",
                field.label
            );
            assert!(!field.range(b).is_empty());
            let formatted = field.format(b);
            assert!(
                !formatted.contains("flag")
                    && !formatted.contains("code")
                    && !formatted.contains("raw")
            );
            if !field.choices().is_empty() {
                assert!(!formatted.contains("Unknown"), "{}", field.label);
            }
        }
        let main = &d.blocks[&MAIN];
        assert_eq!(find(MAIN, 0).format(main), "43 V");
        assert_eq!(find(MAIN, 13).format(main), "Torque sensor");
        assert_eq!(find(MAIN, 18).format(main), "Mid-drive");
        assert_eq!(find(MAIN, 21).format(main), "K10");
        assert_eq!(find(MAIN, 59).format(main), "Off");
        assert_eq!(find(MAIN, 40).example(&d).as_deref(), Some("2.60 A"));
        assert_eq!(find(MAIN, 49).example(&d).as_deref(), Some("50.00 km/h"));
        assert!(find(MAIN, 13).matches("cadence"));
        assert_eq!(find(TORQUE, 42).format(&d.blocks[&TORQUE]), "200 ms");
        assert_eq!(find(TORQUE, 48).format(&d.blocks[&TORQUE]), "250 ms");
        let mut wheel = d.blocks[&WHEEL].clone();
        assert_eq!(find(WHEEL, 2).format(&wheel), "27.5 in");
        assert!(find(WHEEL, 4).range(&wheel).contains("1880–2510"));
        assert!(find(WHEEL, 4).warning(&wheel).is_none());
        find(WHEEL, 2).write(&mut wheel, 256.);
        assert_eq!(find(WHEEL, 2).format(&wheel), "16 in");
        assert!(find(WHEEL, 4).warning(&wheel).is_some());
        assert_eq!(word(&wheel, 4), 2299);
        find(WHEEL, 2).write(&mut wheel, 65535.);
        assert_eq!(find(WHEEL, 2).format(&wheel), "Unknown (65535)");
        assert!(find(WHEEL, 4).range(&wheel).contains("Unknown"));
    }
    #[test]
    fn missing_blocks_and_unknown_codes_do_not_produce_false_units() {
        let mut d = sample();
        d.blocks.remove(&WHEEL);
        let b = d.blocks.get_mut(&MAIN).unwrap();
        b[14] = 2;
        b[34] = 40;
        b[63] = sum(&b[..63]);
        let list = fields(&d);
        let find = |offset| {
            list.iter()
                .find(|f| f.key == MAIN && f.offset == offset)
                .unwrap()
        };
        let main = &d.blocks[&MAIN];
        assert_eq!(find(14).format(main), "Unknown (2)");
        assert!(find(34).warning(main).is_some());
        assert!(find(49).example(&d).is_none());
        assert!(!find(3).format(main).contains('V'));
        assert_eq!(find(4).range(main), "Encoding unconfirmed");
    }
    #[test]
    fn m820_edit_and_save_preserve_unknown_bytes() {
        let source = sample();
        let mut edit = source.clone();
        let fields = fields(&edit);
        assert_eq!(fields.len(), 18 + 3 + 31 + 6 * 8);
        assert_eq!(fields[0].value(&source.blocks[&MAIN]), 20.);
        assert_eq!(word(&source.blocks[&WHEEL], 4), 2299);
        for item in &fields {
            let bytes = edit.blocks.get_mut(&item.key).unwrap();
            let current = item.value(bytes);
            item.write(bytes, current);
        }
        assert_eq!(source, edit);
        fields[0].write(edit.blocks.get_mut(&MAIN).unwrap(), 18.);
        fields[21].write(edit.blocks.get_mut(&MAIN).unwrap(), 12.);
        let plan = Plan::new(&source, &edit).unwrap();
        assert_eq!(plan.changes().len(), 1);
        assert_eq!(plan.payload()[40], 18);
        assert!(valid(MAIN, plan.payload()));
        for (i, &original) in source.blocks[&MAIN].iter().take(63).enumerate() {
            if i != 40 {
                assert_eq!(plan.payload()[i], original)
            }
        }
        let path = std::env::temp_dir().join(format!("benchlink-test-{}.json", std::process::id()));
        files::save(&path, std::slice::from_ref(&edit), true).unwrap();
        assert!(files::save(&path, std::slice::from_ref(&source), true).is_err());
        assert_eq!(files::load(&path).unwrap(), vec![edit]);
        let data = std::fs::read_to_string(&path)
            .unwrap()
            .replace("Test hardware", "Other hardware");
        std::fs::write(&path, data).unwrap();
        assert!(files::load(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn display_slots_filter_both_groups_and_protect_intermediate_values() {
        let source = sample();
        for (count, slots) in [
            (None, vec![]),
            (Some(6), vec![]),
            (Some(3), vec![3, 5, 9]),
            (Some(4), vec![1, 3, 6, 9]),
            (Some(5), vec![2, 4, 6, 8, 9]),
            (Some(9), (1..=9).collect()),
        ] {
            let mut visible = fields(&source);
            let layout = assist::Layout(count);
            layout.filter(&mut visible);
            for group in ["Assist current", "Assist speed"] {
                let rows: Vec<_> = visible.iter().filter(|s| s.group == group).collect();
                assert_eq!(rows.iter().map(|s| s.slot()).collect::<Vec<_>>(), slots);
                for (index, f) in rows.iter().enumerate() {
                    assert_eq!(f.label, format!("Level {}", index + 1));
                    assert!(f.matches(&format!("level {}", index + 1)));
                }
            }
            assert!(visible.iter().any(|s| s.group == "Wheel"));
        }
        let five = assist::Layout(Some(5));
        let data = &source.blocks[&MAIN];
        for (slot, current, speed) in [(1, 12, 50), (3, 30, 100), (5, 42, 100), (7, 60, 100)] {
            assert_eq!(five.estimate(&data[40..49], slot), Some(current));
            assert_eq!(five.estimate(&data[49..58], slot), Some(speed));
        }
        assert_eq!(five.estimate(&data[40..49], 2), None);
        assert_eq!(assist::Layout(Some(3)).estimate(&data[40..49], 1), Some(10));
        assert_eq!(assist::Layout(Some(4)).estimate(&data[40..49], 4), Some(36));
        let mut edit = source.clone();
        let mut visible = fields(&edit);
        five.filter(&mut visible);
        visible[0].write(edit.blocks.get_mut(&MAIN).unwrap(), 24.);
        let plan = Plan::for_display(&source, &edit, five).unwrap();
        assert!(plan.changes()[0].starts_with("Level 1 · slot 2"));
        assert_eq!(&plan.payload()[40..42], &[20, 24]);
        assert_eq!(plan.payload()[49], 100);
        fields(&edit)[0].write(edit.blocks.get_mut(&MAIN).unwrap(), 12.);
        assert!(Plan::for_display(&source, &edit, five).is_err());
        assert!(Plan::for_display(&source, &edit, assist::Layout(None)).is_err());
    }

    #[test]
    fn display_reading_survives_profile_round_trip() {
        let mut hmi = Component {
            node: Node::Display,
            bus: "CAN",
            id: sample().id,
            blocks: Default::default(),
        };
        assert!(assist::count(std::slice::from_ref(&hmi)).is_none());
        hmi.blocks.insert(assist::STATUS, vec![0x55, 3, 0, 1]);
        let path =
            std::env::temp_dir().join(format!("benchlink-levels-{}.json", std::process::id()));
        files::save(&path, &[sample(), hmi], true).unwrap();
        let devices = files::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(assist::count(&devices), Some(5));
        assert!(!valid(assist::STATUS, &[5, 1]));
        assert!(!valid(assist::STATUS, &[0, 0, 0]));
    }

    #[test]
    fn m820_five_level_restore_checks_all_bytes() {
        use std::cell::RefCell;
        let mut live = sample();
        live.id.firmware = Some("CRX30PC4313E102001.3".into());
        live.id.hardware = Some("CR X30P.250.FC 2.1".into());
        let five = assist::Layout(Some(5));
        let set = |c: &mut Component, i: usize, value: u8| {
            let b = c.blocks.get_mut(&MAIN).unwrap();
            b[i] = value;
            b[63] = sum(&b[..63]);
        };
        let mut altered = live.clone();
        let baseline = live.clone();
        set(&mut altered, 41, 24);
        assert!(Plan::for_display(&live, &altered, five).is_err());
        set(&mut live, 40, 12);
        set(&mut live, 49, 50);
        let mut change = live.clone();
        set(&mut change, 41, 24);
        let forward = Plan::for_display(&live, &change, five).unwrap();
        assert_eq!(&forward.payload()[40..43], &[12, 24, 30]);
        assert_eq!(&forward.expected()[40..43], &[12, 24, 29]);
        set(&mut change, 42, 29);
        let back = Plan::for_display(&change, &live, five).unwrap();
        assert_eq!(&back.payload()[40..43], &[12, 25, 29]);
        assert_eq!(back.expected(), live.blocks[&MAIN]);
        let old_profile = Plan::for_display(&change, &baseline, five).unwrap();
        assert_eq!(old_profile.payload(), back.payload());
        assert_eq!(old_profile.expected(), back.expected());
        assert!(
            Plan::for_display(&live, &baseline, five).is_err_and(|m| m.contains("already match"))
        );
        assert!(Plan::for_display(&change, &live, assist::Layout(Some(9))).is_err());
        let device = RefCell::new(live.clone());
        for (plan, slot3) in [(&forward, 29), (&back, 30)] {
            plan.transfer(
                live.id.clone(),
                |k| Ok(device.borrow().blocks[&k].clone()),
                |p| {
                    let mut d = device.borrow_mut();
                    d.blocks.insert(MAIN, p.payload().to_vec());
                    set(&mut d, 42, slot3);
                    Ok(())
                },
            )
            .unwrap();
        }
        assert_eq!(device.into_inner(), live);
        for wrong in [42, 43, 49, 50, 58] {
            let mut b = change.clone();
            set(&mut b, wrong, 2);
            let sent = std::cell::Cell::new(false);
            assert!(
                forward
                    .transfer(
                        live.id.clone(),
                        |k| Ok(if sent.get() { &b } else { &live }.blocks[&k].clone()),
                        |_| {
                            sent.set(true);
                            Ok(())
                        }
                    )
                    .is_err()
            );
        }
        set(&mut change, 43, 36);
        let combined = Plan::for_display(&live, &change, five).unwrap();
        assert_eq!(&combined.expected()[40..45], &[12, 24, 30, 36, 43]);
        set(&mut change, 43, 23);
        assert!(Plan::for_display(&live, &change, five).is_err());
    }

    #[test]
    fn five_level_individual_and_combined_restores() {
        use std::cell::RefCell;
        let mut live = sample();
        live.id.firmware = Some("CRX30PC4313E102001.3".into());
        live.id.hardware = Some("CR X30P.250.FC 2.1".into());
        let five = assist::Layout(Some(5));
        // Independent fixture with room to change each speed limit individually.
        let b = live.blocks.get_mut(&MAIN).unwrap();
        b[40..49].copy_from_slice(&[12, 25, 30, 35, 42, 50, 60, 70, 100]);
        b[49..58].copy_from_slice(&[20, 40, 45, 50, 55, 60, 70, 80, 100]);
        b[63] = sum(&b[..63]);
        let mut rows = fields(&live);
        five.filter(&mut rows);
        let round_trip = |edited: &Component, num_changes: usize| {
            let device = RefCell::new(live.clone());
            for target in [edited, &live] {
                let plan = Plan::for_display(&device.borrow(), target, five).unwrap();
                assert_eq!(plan.changes().len(), num_changes);
                let before = device.borrow().blocks[&MAIN].clone();
                for i in 0..63 {
                    let expected = if matches!(i, 41 | 43 | 45 | 47 | 48 | 50 | 52 | 54 | 56 | 57) {
                        target.blocks[&MAIN][i]
                    } else {
                        before[i]
                    };
                    assert_eq!(plan.payload()[i], expected, "transmitted byte {i}");
                }
                plan.transfer(
                    live.id.clone(),
                    |k| Ok(device.borrow().blocks[&k].clone()),
                    |p| {
                        let mut b = p.payload().to_vec();
                        assert!(valid(MAIN, &b));
                        // Simulate the controller without using the planner's estimator.
                        for table in b[40..58].as_chunks_mut::<9>().0 {
                            table[0] = table[1] / 2;
                            table[2] = (table[1] + table[3]) / 2;
                            table[4] = (table[3] + table[5]) / 2;
                            table[6] = (table[5] + table[7]) / 2;
                        }
                        b[63] = sum(&b[..63]);
                        device.borrow_mut().blocks.insert(MAIN, b);
                        Ok(())
                    },
                )
                .unwrap();
            }
            assert_eq!(device.into_inner(), live);
        };
        for (i, f) in rows.iter().take(10).enumerate() {
            let mut draft = live.clone();
            let b = draft.blocks.get_mut(&MAIN).unwrap();
            let value = f.value(b) - 3.;
            f.write(b, value);
            let plan = Plan::for_display(&live, &draft, five).unwrap();
            assert!(plan.changes()[0].starts_with(&format!("Level {} ·", 1 + i % 5)));
            assert_eq!(plan.adjustments().len(), [2, 2, 2, 1, 0][i % 5]);
            round_trip(&draft, 1);
        }
        // Several values cross old intermediate slots. Level 5 is adjacent to
        // level 4 and has no intermediate slot of its own.
        let mut draft = live.clone();
        for (f, v) in rows.iter().zip([5, 15, 27, 39, 65, 10, 28, 39, 51, 83]) {
            f.write(draft.blocks.get_mut(&MAIN).unwrap(), v as f64);
        }
        let plan = Plan::for_display(&live, &draft, five).unwrap();
        assert_eq!(plan.adjustments().len(), 8);
        assert_eq!(
            &plan.expected()[40..49],
            &[2, 5, 10, 15, 21, 27, 33, 39, 65]
        );
        assert_eq!(
            &plan.expected()[49..58],
            &[5, 10, 19, 28, 33, 39, 45, 51, 83]
        );
        round_trip(&draft, 10);
        for (idx, invalid) in [(1, 4.), (5, 29.), (9, 50.)] {
            let mut bad = draft.clone();
            rows[idx].write(bad.blocks.get_mut(&MAIN).unwrap(), invalid);
            assert!(Plan::for_display(&live, &bad, five).is_err());
        }
    }
    #[test]
    fn prevent_repeat_of_failed_m820_restore() {
        let mut live = sample();
        live.id.firmware = Some("CRX30PC4313E102001.3".into());
        let mut draft = live.clone();
        fields(&draft)[0].write(draft.blocks.get_mut(&MAIN).unwrap(), 19.);
        assert!(Plan::new(&live, &draft).is_err_and(|s| s.contains("Restore verification")));
    }
    #[test]
    fn offline_m820_assist_change_and_restore() {
        use std::cell::RefCell;

        let original = sample();
        let mut reduced = original.clone();
        let level = fields(&original)
            .into_iter()
            .find(|f| f.key == MAIN && f.offset == 40)
            .unwrap();
        assert_eq!(level.raw(&original.blocks[&MAIN]), 20);
        level.write(reduced.blocks.get_mut(&MAIN).unwrap(), 19.);
        // Simulated storage only. Read back what the transfer actually sent.
        let device = RefCell::new(original.clone());
        for target in [&reduced, &original] {
            let plan = Plan::new(&device.borrow(), target).unwrap();
            assert_eq!(plan.changes().len(), 1);
            plan.transfer(
                original.id.clone(),
                |key| Ok(device.borrow().blocks[&key].clone()),
                |change| {
                    let bytes = change.payload();
                    assert!(valid(MAIN, bytes));
                    assert_eq!(bytes[..40], original.blocks[&MAIN][..40]);
                    assert_eq!(bytes[41..63], original.blocks[&MAIN][41..63]);
                    device.borrow_mut().blocks.insert(MAIN, bytes.to_vec());
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(&*device.borrow(), target);
        }
        assert_eq!(device.into_inner(), original);
    }
    #[test]
    fn fresh_read_required_and_failed_verification_never_retries() {
        let source = sample();
        let mut edit = source.clone();
        fields(&edit)[0].write(edit.blocks.get_mut(&MAIN).unwrap(), 19.);
        let plan = Plan::new(&source, &edit).unwrap();
        let changed_id = Identity {
            serial: Some("Another controller".into()),
            ..source.id.clone()
        };
        assert!(
            plan.transfer(
                changed_id,
                |_| panic!("read after mismatch"),
                |_| panic!("wrong device")
            )
            .is_err()
        );
        assert!(
            plan.transfer(
                source.id.clone(),
                |key| Ok(edit.blocks[&key].clone()),
                |_| panic!("stale settings")
            )
            .is_err()
        );
        for success in [true, false] {
            let mut sent = false;
            let mut reads = 0;
            let result = plan.transfer(
                source.id.clone(),
                |key| {
                    reads += 1;
                    if reads == 3 && success {
                        Ok(edit.blocks[&key].clone())
                    } else {
                        Ok(source.blocks[&key].clone())
                    }
                },
                |change| {
                    assert_eq!(change.payload(), edit.blocks[&MAIN]);
                    sent = true;
                    Ok(())
                },
            );
            assert!(sent);
            assert_eq!(reads, 3);
            assert_eq!(result.is_ok(), success);
        }
    }
    #[test]
    fn reject_wrong_targets_unvalidated_or_invalid_assist() {
        let source = sample();
        let mut edit = source.clone();
        assert!(Plan::new(&source, &edit).is_err());
        let field = fields(&edit).remove(0);
        field.write(edit.blocks.get_mut(&MAIN).unwrap(), 95.);
        assert!(Plan::new(&source, &edit).is_err());
        field.write(edit.blocks.get_mut(&MAIN).unwrap(), 19.);
        edit.id.serial = None;
        assert!(Plan::new(&source, &edit).is_err());
        edit.id = source.id.clone();
        edit.blocks.get_mut(&MAIN).unwrap()[61] ^= 1;
        assert!(Plan::new(&source, &edit).is_err());
        assert!(!valid(MAIN, &[0; 63]));
        assert!(!valid(WHEEL, &[0; 5]));
    }
}
