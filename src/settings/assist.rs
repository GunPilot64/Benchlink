use super::{Component, Node, Setting};

pub const STATUS: u16 = 0x6300;
pub const COUNTS: [u8; 4] = [3, 4, 5, 9];

pub fn count(devices: &[Component]) -> Option<u8> {
    let display = devices
        .iter()
        .find(|d| d.node == Node::Display && d.bus == "CAN")?;
    let data = display.blocks.get(&STATUS)?;
    super::valid(STATUS, data).then(|| data[0] & 15)
}

// One-based controller slots corresponding to the display's CAN level codes.
// Empty means no reliable mapping. Level zero (assist off) isn't a setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layout(pub Option<u8>);

impl Layout {
    pub fn slots(self) -> &'static [usize] {
        match self.0 {
            Some(3) => &[3, 5, 9],
            Some(4) => &[1, 3, 6, 9],
            Some(5) => &[2, 4, 6, 8, 9],
            Some(9) => &[1, 2, 3, 4, 5, 6, 7, 8, 9],
            _ => &[],
        }
    }

    pub fn level(self, slot: usize) -> Option<usize> {
        self.slots().iter().position(|&s| s == slot).map(|i| i + 1)
    }

    pub fn filter(self, fields: &mut Vec<Setting>) {
        fields.retain_mut(|f| {
            if !f.assist() {
                return true;
            }
            let Some(level) = self.level(f.slot()) else {
                return false;
            };
            f.label = format!("Level {level}");
            true
        });
    }

    // Estimates only. Never materialize an interpolated value in the profile.
    pub fn estimate(self, values: &[u8], slot: usize) -> Option<u8> {
        if values.len() != 9 || !(1..=9).contains(&slot) || self.level(slot).is_some() {
            return None;
        }
        let mut left = 0;
        for &right in self.slots() {
            if slot < right {
                let low = if left == 0 {
                    0
                } else {
                    values[left - 1] as usize
                };
                let high = values[right - 1] as usize;
                if low > 100 || high > 100 {
                    return None;
                }
                return Some(
                    ((low * (right - slot) + high * (slot - left)) / (right - left)) as u8,
                );
            }
            left = right;
        }
        None
    }
}

impl Setting {
    pub fn slot(&self) -> usize {
        1 + (self.position() - 40) % 9
    }

    pub fn level_warning(&self, b: &[u8], layout: Layout) -> Option<&'static str> {
        if self.assist() && self.raw(b) <= 100 {
            let slot = self.slot();
            let prev = layout.slots().iter().rev().find(|&&s| s < slot)?;
            return (b[self.position()] < b[self.position() - slot + prev])
                .then_some("Below previous display level");
        }
        self.warning(b)
    }
}
