use super::{
    Component, MAIN, Plan, TORQUE, WHEEL, WriteTarget, fields, five_level_readback, guide,
    restricted_m820, sum, valid, word,
};

#[cfg(test)]
mod tests;

impl WriteTarget {
    pub fn for_group(group: &str) -> Option<Self> {
        Some(match group {
            "Wheel" => Self::Wheel,
            "Electrical" => Self::Electrical,
            "Motor & sensors" => Self::Motor,
            "Response" => Self::Response,
            "Torque" => Self::Torque,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Wheel => "wheel",
            Self::Electrical => "electrical",
            Self::Motor => "motor & sensors",
            Self::Response => "response",
            Self::Torque => "torque",
            Self::Assist(_) => "assist",
        }
    }

    // Explicit byte ranges independent of the editor. In particular, bytes
    // 6,10,11,17,36,62 and all assist slots must come from the live block.
    fn ranges(self) -> &'static [(usize, usize)] {
        match self {
            Self::Electrical => &[(0, 6), (7, 10), (12, 13)],
            Self::Motor => &[(13, 17), (18, 34)],
            Self::Response => &[(34, 36), (37, 40), (58, 62)],
            Self::Wheel => &[(0, 6)],
            _ => &[],
        }
    }

    pub fn caution(self) -> &'static str {
        match self {
            Self::Electrical => {
                "Check the battery and controller ratings. An incorrect protection threshold can damage the battery or controller."
            }
            Self::Motor => {
                "Match the installed motor, brake and sensors. Incorrect motor constants can cause unexpected drive or overheating. Zero may select a firmware default."
            }
            Self::Response => {
                "Confirm throttle calibration and response times. Changes can affect motor engagement, stopping and display operation."
            }
            Self::Wheel => {
                "Check the measured tire rollout and applicable speed limit. Incorrect calibration changes indicated speed, distance and assistance cutoff."
            }
            Self::Torque => "These values affect motor engagement and stopping.",
            Self::Assist(_) => "Check the selected assist levels.",
        }
    }
}

// These are Benchlink screening rules for the captured M820 layout, not
// manufacturer specifications. Validate both directions of a planned change.
fn validate(target: WriteTarget, b: &[u8]) -> Result<(), String> {
    use WriteTarget::*;
    let issue = match target {
        Wheel if !(1..=5000).contains(&word(b, 0)) => {
            "Choose a speed limit above zero and at most 50 km/h."
        }
        Wheel
            if !guide::wheel_range(word(b, 2))
                .is_some_and(|(min, max)| (min..=max).contains(&word(b, 4))) =>
        {
            "Choose a known wheel size and a circumference within its size guide."
        }
        Electrical if !matches!(b[0], 43 | 48) => "Expected a 43 or 48 V battery class.",
        Electrical if !(1..=13).contains(&b[1]) || b[9] > b[1] => {
            "Use a current limit of 1–13 A. Low charge current cannot exceed that limit."
        }
        Electrical if b[2] <= b[0] || b[2] > 56 => {
            "High-voltage cutoff must exceed nominal voltage and be at most 56 V."
        }
        // Test the two-word interpretation for consistency without claiming
        // field units. Do not relax either observed low-voltage floor.
        Electrical
            if word(b, 3) < 3800
                || word(b, 5) < 4200
                || word(b, 3) >= word(b, 5)
                || word(b, 5) >= u16::from(b[0]) * 100 =>
        {
            "Low-voltage data conflicts with the M820 reference. Check the complete protection values."
        }
        Electrical if matches!(word(b, 7), 0 | u16::MAX) || b[12] == 0 => {
            "Enter battery capacity and estimated range."
        }
        Motor if [15, 19, 20].iter().any(|&i| b[i] == 0) || word(b, 22) == 0 => {
            "Crank pulses, pole pairs, speed magnets and reduction ratio must be positive."
        }
        Motor if (22..=32).step_by(2).any(|i| word(b, i) == u16::MAX) => {
            "Motor parameters cannot use the unassigned 0xFFFF value."
        }
        Response if b[34] == 0 || b[34] >= b[35] || b[35] > 50 => {
            "Throttle start must be positive and below the maximum, up to 5 V."
        }
        Response if b[38] == 0 || b[39] == 0 => "Use positive ramp times.",
        Response if word(b, 60) > 600 => "Walk assist must be at most 6 km/h.",
        _ => return Ok(()),
    };
    Err(issue.into())
}

impl Plan {
    pub(super) fn field_changes(&self) -> Vec<String> {
        let key = self.target.key();
        let before = &self.original.blocks[&key];
        fields(&self.original)
            .into_iter()
            .filter(|f| f.key == key && f.raw(before) != f.raw(&self.wanted))
            .map(|f| {
                format!(
                    "{}   {} → {}",
                    f.label,
                    f.format(before),
                    f.format(&self.wanted)
                )
            })
            .collect()
    }

    pub fn for_group(
        live: &Component,
        draft: &Component,
        target: WriteTarget,
    ) -> Result<Self, String> {
        match target {
            WriteTarget::Torque => return Self::for_torque(live, draft),
            WriteTarget::Assist(layout) => return Self::for_display(live, draft, layout),
            _ => {}
        }
        Self::validate_controller(live, draft)?;
        if !restricted_m820(live)
            || live.id.hardware.as_deref() != Some("CR X30P.250.FC 2.1")
            || live.blocks.get(&0x6006) != draft.blocks.get(&0x6006)
        {
            return Err(
                "Requires the matching M820 hardware, firmware and Para V1.0 layout.".into(),
            );
        }
        for k in [MAIN, TORQUE, WHEEL] {
            if !live.blocks.get(&k).is_some_and(|b| valid(k, b)) {
                return Err(format!(
                    "Missing or invalid reference block {k:04X}. Read settings again."
                ));
            }
        }
        let key = target.key();
        let before = &live.blocks[&key];
        let after = draft
            .blocks
            .get(&key)
            .filter(|b| valid(key, b))
            .ok_or_else(|| format!("Missing or invalid profile block {key:04X}."))?;
        let mut wanted = before.clone();
        for &(start, end) in target.ranges() {
            wanted[start..end].copy_from_slice(&after[start..end]);
        }
        if wanted == *before {
            return Err(format!("No {} changes to review.", target.name()));
        }
        if key == MAIN {
            wanted[63] = sum(&wanted[..63]);
            let block: [u8; 64] = before
                .as_slice()
                .try_into()
                .map_err(|_| "Invalid controller block.")?;
            if five_level_readback(block)? != block || before[40..58].iter().any(|&v| v > 100) {
                return Err("Assist interpolation would change the reference. Read matching five-level settings again.".into());
            }
        }
        if target == WriteTarget::Electrical
            && before[3..6] != wanted[3..6]
            && before[6] != after[6]
        {
            return Err(
                "Low-voltage data has a different companion byte. Cannot transfer it safely."
                    .into(),
            );
        }
        let descriptors = fields(live);
        for (source, b) in [("Reference", before), ("Proposed", &wanted)] {
            validate(target, b).map_err(|msg| format!("{source} · {msg}"))?;
            for f in descriptors
                .iter()
                .filter(|f| f.key == key && WriteTarget::for_group(f.group) == Some(target))
            {
                if let Some(reason) = f.warning(b) {
                    return Err(format!("{source} · {} · {reason}", f.label));
                }
            }
        }
        Ok(Self {
            original: live.clone(),
            expected: wanted.clone(),
            wanted,
            target,
        })
    }
    pub fn protection_change(&self) -> bool {
        self.target == WriteTarget::Electrical
            && self.original.blocks[&MAIN][3..6] != self.wanted[3..6]
    }
}
