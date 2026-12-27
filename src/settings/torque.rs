use super::{Component, MAIN, Plan, TORQUE, WriteTarget, restricted_m820, sum, valid};

#[cfg(test)]
mod tests;

// 0x6012 is column-major. The six columns are independent of the display's
// level count. Keep the write allowlist separate from the editor field list.
const PROFILES: usize = 6;
const OFFSETS: [usize; 8] = [0, 6, 12, 18, 24, 36, 42, 48];

pub(super) fn warning(bytes: &[u8], offset: usize) -> Option<&'static str> {
    let i = offset % PROFILES;
    match offset {
        0..=11 if bytes[i] == 0 => Some("Start torque must be positive"),
        0..=11 if bytes[i] >= bytes[6 + i] => Some("Peak torque must exceed start torque"),
        0..=5 | 12..=17 if bytes[12 + i] > bytes[i] => Some("Return torque exceeds start torque"),
        18..=29 if bytes[18 + i] > 100 || bytes[24 + i] > 100 => {
            Some("Current must be between 0 and 100%")
        }
        18..=29 if bytes[18 + i] < bytes[24 + i] => Some("Minimum current exceeds maximum"),
        36..=41 if bytes[offset] == 0 => Some("At least one start pulse is required"),
        42..=53 if bytes[offset] == 0 => Some("Timing must be at least one step"),
        _ => None,
    }
}

fn checked_block(device: &Component, source: &str) -> Result<[u8; 64], String> {
    let bytes = device
        .blocks
        .get(&TORQUE)
        .filter(|b| valid(TORQUE, b))
        .ok_or_else(|| {
            format!("{source} torque data is missing or failed length or checksum validation.")
        })?;
    for i in 0..PROFILES {
        for base in OFFSETS {
            if let Some(reason) = warning(bytes, base + i) {
                return Err(format!("{source} · Profile {} · {reason}.", i + 1));
            }
        }
    }
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| "Invalid torque data length.".into())
}

impl Plan {
    pub fn for_torque(live: &Component, draft: &Component) -> Result<Self, String> {
        Self::validate_controller(live, draft)?;
        if !restricted_m820(live)
            || live.id.hardware.as_deref() != Some("CR X30P.250.FC 2.1")
            || draft.blocks.get(&0x6006) != live.blocks.get(&0x6006)
        {
            return Err("Torque writes require the matching M820 controller, firmware and Para V1.0 profile.".into());
        }
        if !live
            .blocks
            .get(&MAIN)
            .is_some_and(|b| valid(MAIN, b) && b[13] == 0)
        {
            return Err(
                "Read the controller settings and confirm torque sensor mode first.".into(),
            );
        }
        // A backup must be restorable using the same checks as a new edit.
        let before = checked_block(live, "Reference")?;
        let after = checked_block(draft, "Profile")?;
        let mut wanted = before;
        for base in OFFSETS {
            wanted[base..base + PROFILES].copy_from_slice(&after[base..base + PROFILES]);
        }
        if wanted == before {
            return Err("No torque changes to review.".into());
        }
        wanted[63] = sum(&wanted[..63]);
        Ok(Self {
            original: live.clone(),
            wanted: wanted.to_vec(),
            expected: wanted.to_vec(),
            target: WriteTarget::Torque,
        })
    }
}
