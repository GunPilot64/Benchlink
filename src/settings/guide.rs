use super::{MAIN, Setting, TORQUE, WHEEL, word};
use crate::scan::Component;

// Wire codes, not measured diameters. 27.5 uses a decimal digit in the
// low nibble. See the protocol and service references in BESST-analysis.md.
const WHEELS: &[(u16, &str)] = &[
    (96, "6 in"),
    (112, "7 in"),
    (128, "8 in"),
    (160, "10 in"),
    (192, "12 in"),
    (224, "14 in"),
    (256, "16 in"),
    (272, "17 in"),
    (288, "18 in"),
    (320, "20 in"),
    (352, "22 in"),
    (368, "23 in"),
    (384, "24 in"),
    (400, "25 in"),
    (416, "26 in"),
    (432, "27 in"),
    (437, "27.5 in"),
    (448, "28 in"),
    (464, "29 in"),
    (512, "32 in"),
    (6400, "400 mm"),
    (7200, "450 mm"),
    (9600, "600 mm"),
    (10400, "650 mm"),
    (11200, "700 mm"),
];

// Guidance for the local tool version. Other versions of the service manual
// differ on several diameters, so do not clamp a received circumference.
pub(super) fn wheel_range(code: u16) -> Option<(u16, u16)> {
    Some(match code {
        96 => (400, 880),
        112 | 128 | 160 => (520, 880),
        192 | 224 => (910, 1300),
        256 | 272 | 288 | 6400 | 7200 => (1208, 1600),
        320 | 352 | 368 => (1290, 1920),
        384 => (1290, 2200),
        400 => (1800, 2200),
        416 => (1800, 2510),
        432 | 437 | 448 | 464 | 11200 => (1880, 2510),
        512 => (2200, 2652),
        9600 | 10400 => (1600, 2200),
        _ => return None,
    })
}

pub fn intro(group: &str) -> &'static str {
    match group {
        "Assist current" => {
            "Each display level sets a share of the current limit. Higher values allow more motor current. Keep levels equal or increasing."
        }
        "Assist speed" => {
            "Each level sets a share of the assist speed limit. A higher value lets assistance continue to a higher speed. Keep levels equal or increasing. Actual speed depends on riding conditions."
        }
        "Wheel" => {
            "Speed and distance depend on how far the tire travels in one turn. Match the size to the tire label and the circumference to a measured rollout."
        }
        "Electrical" => {
            "These are controller settings, not live measurements. Use specifications for the exact battery and controller. A field’s storage capacity does not establish a safe operating range."
        }
        "Motor & sensors" => {
            "These describe the installed hardware. Counts are stored numbers with no confirmed physical scale. A zero can mean the firmware does not use that field."
        }
        "Response" => {
            "These settings describe how assistance starts and fades. Throttle settings only matter if the bike has a supported throttle."
        }
        "Torque" => {
            "Each profile describes assistance in a riding range. The speed boundaries vary by firmware. Torque counts have no confirmed conversion to newton-metres. A millisecond (ms) is 1/1000 of a second."
        }
        _ => "Search covers labels, purposes and choices across every group.",
    }
}

impl Setting {
    pub fn position(&self) -> usize {
        self.offset
    }
    pub fn profile_number(&self) -> usize {
        1 + self.offset % 6
    }
    pub fn choices(&self) -> &'static [(u16, &'static str)] {
        match (self.key, self.offset) {
            (WHEEL, 2) => WHEELS,
            (MAIN, 13) => &[
                (0, "Torque sensor"),
                (1, "Cadence sensor"),
                (2, "Throttle only"),
            ],
            (MAIN, 14) => &[(0, "Absent"), (1, "Present")],
            (MAIN, 16) => &[(1, "1 channel"), (2, "2 channels")],
            (MAIN, 18) => &[(0, "Hub motor"), (1, "Mid-drive"), (2, "Direct drive")],
            (MAIN, 21) => &[(0, "No sensor"), (1, "K10"), (2, "PT1000")],
            (MAIN, 58 | 59) => &[(0, "Off"), (1, "On")],
            _ => &[],
        }
    }
    pub fn assist(&self) -> bool {
        self.key == MAIN && (40..58).contains(&self.offset)
    }
    pub fn uncertain_voltage(&self) -> bool {
        self.key == MAIN && (3..=5).contains(&self.offset)
    }
    pub fn purpose(&self) -> &'static str {
        match (self.key, self.offset) {
            (WHEEL, 0) => {
                "Reference speed for the assist levels. This is a motor support setting, not a measured top speed."
            }
            (WHEEL, 2) => {
                "Nominal diameter or metric tire designation. Selecting a size leaves the measured circumference unchanged."
            }
            (WHEEL, 4) => {
                "Distance covered by one full wheel revolution in millimetres. An incorrect value affects speed and distance."
            }
            (MAIN, 0) => {
                "Rated voltage class of the battery pack. Compare with the pack label, not its voltage after charging."
            }
            (MAIN, 1) => {
                "Controller current ceiling in amperes (A). The assist levels use a percentage of this value."
            }
            (MAIN, 2) => {
                "Reported voltage above which the controller may stop assistance to protect the electronics."
            }
            (MAIN, 3..=5) => {
                "Part of the low-voltage cutoff and recovery data. References disagree on byte boundaries and scaling. This byte alone has no reliable voltage."
            }
            (MAIN, 7) => {
                "Configured charge capacity. Divide milliamp-hours by 1,000 to get amp-hours (Ah)."
            }
            (MAIN, 9) => {
                "Current ceiling when the battery is low. The meaning of zero depends on firmware."
            }
            (MAIN, 12) => {
                "Distance estimate for a full charge. Actual range depends on terrain, assistance and rider effort."
            }
            (MAIN, 13) => {
                "Torque senses pedal force. Cadence senses crank rotation. Throttle only uses the hand control."
            }
            (MAIN, 14) => "Whether the bike has a rear brake operated by pedalling backwards.",
            (MAIN, 15) => {
                "Number of sensor pulses generated during one full crank revolution. Used to detect pedalling."
            }
            (MAIN, 16) => "Number of speed sensor signal channels expected by the controller.",
            (MAIN, 18) => {
                "Drive layout. A hub motor drives the wheel. A mid-drive acts through the crank. Direct drive uses no reduction gears."
            }
            (MAIN, 19) => {
                "Pairs of magnetic poles in the motor. Used to relate electrical cycles to rotor speed."
            }
            (MAIN, 20) => {
                "Magnets the wheel sensor counts per revolution. An incorrect count can distort speed readings."
            }
            (MAIN, 21) => {
                "Temperature probe calibration. K10 and PT1000 are different sensor types. Match the installed probe."
            }
            (MAIN, 22) => {
                "Motor turns per output turn through the reduction gears. This is separate from the bike’s selected gear."
            }
            (MAIN, 24) => {
                "Upper rotor speed in revolutions per minute. This is motor speed, not pedal cadence."
            }
            (MAIN, 26) => {
                "How the motor windings oppose current changes along the rotor’s magnetic field."
            }
            (MAIN, 28) => {
                "How the windings oppose current changes along the motor’s torque-producing axis."
            }
            (MAIN, 30) => {
                "Winding resistance used by the motor control model. The ohms conversion is unconfirmed."
            }
            (MAIN, 32) => {
                "Back electromotive force describes the voltage a spinning motor generates as speed increases."
            }
            (MAIN, 34) => {
                "Throttle signal voltage where assistance begins. It should be below the full-throttle voltage."
            }
            (MAIN, 35) => {
                "Signal voltage for full throttle request. It should exceed the starting voltage."
            }
            (MAIN, 37) => {
                "Initial share of available current when assistance engages. Higher values can make takeoff more abrupt."
            }
            (MAIN, 38) => {
                "Time allowed for current to rise. A longer ramp makes the increase more gradual."
            }
            (MAIN, 39) => {
                "Time allowed for current to fall. A longer ramp can extend assistance as demand drops."
            }
            (MAIN, 40..=48) => {
                "Maximum share of the configured current limit for this level. This is not a percentage of rider effort."
            }
            (MAIN, 49..=57) => {
                "Share of the configured speed limit for this level. At 100% the level uses the full reference speed."
            }
            (MAIN, 58) => {
                "Whether the controller is configured to allow operation without a display."
            }
            (MAIN, 59) => "Whether the controller requests lights whenever the system is on.",
            (MAIN, 60) => {
                "Reference speed for walking alongside the bike. Zero may mean disabled or firmware controlled."
            }
            (TORQUE, 0..=5) => {
                "Pedal force signal needed to start assistance. A larger threshold generally requires a firmer push."
            }
            (TORQUE, 6..=11) => {
                "Pedal signal at which this profile reaches its upper assistance request."
            }
            (TORQUE, 12..=17) => {
                "Lower threshold used as pedal pressure falls. Helps prevent rapid switching near the start point."
            }
            (TORQUE, 18..=23) => {
                "Upper current percentage for this profile. Keep it at or above the minimum."
            }
            (TORQUE, 24..=29) => {
                "Lower current percentage for this profile. Keep it at or below the maximum."
            }
            (TORQUE, 36) => {
                "Crank pulses before assistance begins. Some controllers derive this value from the startup angle. Check the readback."
            }
            (TORQUE, 37..=41) => {
                "Crank sensor pulses required before assistance begins. More pulses mean more pedal movement."
            }
            (TORQUE, 42..=47) => {
                "Time for current to taper as demand falls. Larger values make the taper last longer."
            }
            (TORQUE, 48..=53) => {
                "Delay after pedalling stops before assistance cuts back. Longer delays may prolong motor drive."
            }
            _ => "Meaning unconfirmed for this controller.",
        }
    }
    pub fn matches(&self, query: &str) -> bool {
        format!(
            "{} {} {} {}",
            self.group,
            self.label,
            self.unit,
            self.purpose()
        )
        .to_lowercase()
        .contains(query)
            || self
                .choices()
                .iter()
                .any(|(_, label)| label.to_lowercase().contains(query))
    }
    pub fn range(&self, b: &[u8]) -> String {
        if self.key == WHEEL && self.offset == 4 {
            return match wheel_range(word(b, 2)) {
                Some((min, max)) => format!("Size guide  {min}–{max} mm"),
                None => "Unknown wheel size · check tire".into(),
            };
        }
        if !self.choices().is_empty() {
            return format!("{} named choices", self.choices().len());
        }
        if self.unit == "%" {
            return "0–100%".into();
        }
        if self.uncertain_voltage() {
            return "Encoding unconfirmed".into();
        }
        if self.unit == "counts" || self.unit == "ms" || self.unit == "pulses" {
            return format!(
                "Stored 0–{} {} · step {}",
                self.max as f64 * self.step,
                self.unit,
                self.step
            );
        }
        let unit = if self.unit == "to 1" { "" } else { self.unit };
        format!("Step {} {} · model dependent", self.step, unit)
    }
    pub fn warning(&self, b: &[u8]) -> Option<&'static str> {
        if self.raw(b) > self.max
            || (!self.choices().is_empty()
                && !self.choices().iter().any(|(n, _)| *n == self.raw(b)))
        {
            return Some("Unrecognized value preserved");
        }
        match (self.key, self.offset) {
            (WHEEL, 4)
                if wheel_range(word(b, 2)).is_some_and(|(a, z)| !(a..=z).contains(&word(b, 4))) =>
            {
                Some("Outside the size guide")
            }
            (MAIN, 34 | 35) if b[34] >= b[35] && b[34] != 0 => Some("Check throttle voltage order"),
            (TORQUE, offset) => super::torque::warning(b, offset),
            _ => None,
        }
    }
    pub fn example(&self, d: &Component) -> Option<String> {
        let b = d.blocks.get(&self.key)?;
        let v = self.value(b);
        if self.raw(b) > self.max {
            return None;
        }
        match (self.key, self.offset) {
            (MAIN, 40..=48) if b[1] > 0 => Some(format!("{:.2} A", v * b[1] as f64 / 100.)),
            (MAIN, 49..=57) => {
                let limit = word(d.blocks.get(&WHEEL)?, 0);
                (limit > 0).then(|| format!("{:.2} km/h", v * limit as f64 / 10000.))
            }
            (MAIN, 7) => Some(format!("{:.2} Ah", v / 1000.)),
            (WHEEL, 0) => Some(format!("{:.1} mph", v / 1.609344)),
            (WHEEL, 4) => Some(format!("{:.3} m", v / 1000.)),
            _ => None,
        }
    }
}

pub fn reading(label: &str) -> &'static str {
    match label {
        "Model" => "Model designation reported by this component.",
        "Customer code" => "Identifier assigned to a customer or bike manufacturer.",
        "Manufacturer" => "Maker recorded by the component.",
        "Parameter layout" => "Format version used to interpret controller settings.",
        "Bootloader" => "Version of the startup software that loads the main firmware.",
        "Charge cycles" => "Charge cycle counter reported by the battery management system.",
        "Assist levels" => "Selectable levels reported by the display, excluding Off and Walk.",
        "Odometer" => "Total distance recorded by the display.",
        "Trip" => "Distance recorded since the last trip reset.",
        "Peak speed" => "Highest speed recorded by the display.",
        "Average speed" => "Average speed reported by the display.",
        "Service distance" => "Service counter reported by the display. Reset behavior varies.",
        "Auto shutdown" => "Idle power-off setting. The time scale is unconfirmed.",
        "Light levels" => "Lighting settings. Brightness mapping depends on the display.",
        "Pedal sensor signal" => "Sensor reading before conversion to physical torque.",
        "Cadence" => "Pedal revolutions per minute.",
        s if s.starts_with("Cell ") => "Voltage at the time of the saved reading.",
        _ => "Value reported by the device.",
    }
}
