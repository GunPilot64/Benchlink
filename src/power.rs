use crate::{
    protocol::{Field, Node, Reader},
    scan::{self, Identity, Snapshot},
};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Scan,
    Read,
    Apply,
    On,
    Off,
}

#[derive(Clone, Copy, Default)]
pub struct Status {
    pub requested_since: Option<Instant>,
    pub last_check: Option<bool>,
}

pub fn supported(adapter: &Identity) -> bool {
    adapter.hardware.as_deref() == Some("BESST.UC 3.0.3")
        && adapter.firmware.as_deref() == Some("BSF33.062")
}

pub fn responding(snapshot: &Snapshot, node: Node) -> bool {
    snapshot
        .components
        .iter()
        .any(|c| c.node == node && c.bus == "CAN")
        || snapshot.observed.contains(&node)
}

pub fn state_label(snapshot: &Snapshot, status: Status) -> &'static str {
    if status.requested_since.is_some() {
        return match status.last_check {
            Some(true) => "On · controller online",
            Some(false) => "On requested · no controller reply",
            None => "Checking power…",
        };
    }
    if responding(snapshot, Node::Controller) {
        return "On · controller online";
    }
    if responding(snapshot, Node::Display) {
        return "Display online · controller silent";
    }
    if responding(snapshot, Node::Battery) {
        return "Controller silent · battery online";
    }
    "Power state unknown"
}

// Keep the original handle while we own a power request. Never carry a request
// to a replacement adapter or pulse the key again during a hold.
#[derive(Default)]
pub struct Session {
    reader: Option<Reader>,
    pub status: Status,
}

impl Session {
    pub fn with_reader<T>(
        &self,
        work: impl FnOnce(&Reader) -> Result<T, String>,
    ) -> Result<T, String> {
        if let Some(reader) = &self.reader {
            reader.discard_pending()?;
            work(reader)
        } else {
            work(&scan::open_reader()?)
        }
    }

    pub fn start(&mut self) -> Result<bool, String> {
        let needs_key = self.reader.is_none();
        if needs_key {
            let reader = verified_adapter()?;
            reader.power_key(true)?;
            self.reader = Some(reader);
            self.status.requested_since = Some(Instant::now());
            self.status.last_check = None;
        }
        Ok(needs_key)
    }

    pub fn release(&mut self) -> Result<(), String> {
        if let Some(reader) = &self.reader {
            reader.power_key(false)?;
        } else {
            verified_adapter()?.power_key(false)?;
        }
        self.reader = None;
        self.status = Status::default();
        Ok(())
    }

    pub fn scan(&mut self, notify: impl FnOnce(&Identity)) -> Result<Snapshot, String> {
        let snapshot = match &self.reader {
            Some(reader) => {
                reader.discard_pending()?;
                scan::scan_reader(reader, notify)?
            }
            None => scan::scan(notify)?,
        };
        if self.status.requested_since.is_some() {
            self.status.last_check = Some(responding(&snapshot, Node::Controller));
        }
        Ok(snapshot)
    }

    pub fn check_controller(&mut self) -> Result<(), String> {
        if let Some(reader) = &self.reader {
            reader.discard_pending()?;
            let mut observed = Vec::new();
            let id = reader.can(Node::Controller, Field::Hardware, &mut observed)?;
            self.status.last_check = Some(id.is_some() || observed.contains(&Node::Controller));
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(reader) = &self.reader {
            let _ = reader.power_key(false);
        }
    }
}

fn verified_adapter() -> Result<Reader, String> {
    let reader = scan::open_reader()?;
    let adapter = Identity::read(|field| reader.adapter(field))?;
    if !supported(&adapter) {
        return Err("Power control requires BESST.UC 3.0.3 with BSF33.062.".into());
    }
    Ok(reader)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_on_uses_the_latest_controller_reply_over_the_previous_scan() {
        let scan = Snapshot {
            observed: vec![Node::Controller],
            ..Default::default()
        };
        let mut status = Status {
            requested_since: Some(Instant::now()),
            last_check: Some(false),
        };
        assert_eq!(
            state_label(&scan, status),
            "On requested · no controller reply"
        );
        status.last_check = Some(true);
        assert_eq!(
            state_label(&Snapshot::default(), status),
            "On · controller online"
        );
    }
}
