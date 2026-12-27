use crate::protocol::{Field, Node, Reader};
use hidapi::HidApi;

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Identity {
    pub hardware: Option<String>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
}

impl Identity {
    pub fn present(&self) -> bool {
        self.hardware.is_some() || self.firmware.is_some() || self.serial.is_some()
    }

    pub(super) fn read(
        mut query: impl FnMut(Field) -> Result<Option<String>, String>,
    ) -> Result<Self, String> {
        Ok(Self {
            hardware: query(Field::Hardware)?,
            firmware: query(Field::Firmware)?,
            serial: query(Field::Serial)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    pub node: Node,
    pub bus: &'static str,
    pub id: Identity,
    pub blocks: std::collections::BTreeMap<u16, Vec<u8>>,
}

#[derive(Debug, Default)]
pub struct Snapshot {
    pub adapter: Identity,
    pub components: Vec<Component>,
    pub observed: Vec<Node>,
    pub message: Option<String>,
}

const USB_ID: (u16, u16) = (0x0323, 0x0627);

fn is_besst(info: &hidapi::DeviceInfo) -> bool {
    (info.vendor_id(), info.product_id()) == USB_ID
        && info
            .product_string()
            .is_some_and(|name| name.trim().eq_ignore_ascii_case("BaFang Besst"))
}

pub fn open_reader() -> Result<Reader, String> {
    let api = HidApi::new().map_err(|e| format!("Unable to enumerate USB devices ({e})"))?;
    let mut matches = api.device_list().filter(|info| is_besst(info));
    let Some(info) = matches.next() else {
        let message = if api
            .device_list()
            .any(|d| d.product_string() == Some("BaFang Besst DFU"))
        {
            "Adapter in firmware mode. Identification is unavailable.".to_owned()
        } else if api
            .device_list()
            .any(|d| (d.vendor_id(), d.product_id()) == USB_ID)
        {
            "USB ID matched, but the product name could not be verified.".to_owned()
        } else {
            crate::usb::problem_message().unwrap_or_else(|| {
                "No supported BESST adapter found. Check USB or try another port.".to_owned()
            })
        };
        return Err(message);
    };
    if matches.next().is_some() {
        return Err("Multiple adapters detected. Connect one at a time.".into());
    }
    let device = info
        .open_device(&api)
        .map_err(|e| format!("BESST detected. Cannot open USB device ({e})"))?;
    let opened = device
        .get_device_info()
        .map_err(|e| format!("USB identity check failed ({e})"))?;
    if !is_besst(&opened) {
        return Err("Adapter changed during detection. Scan again.".into());
    }
    Ok(Reader(device))
}

pub fn scan(on_adapter: impl FnOnce(&Identity)) -> Result<Snapshot, String> {
    let reader = open_reader()?;
    scan_reader(&reader, on_adapter)
}

pub fn scan_reader(
    reader: &Reader,
    on_adapter: impl FnOnce(&Identity),
) -> Result<Snapshot, String> {
    let adapter = Identity::read(|field| reader.adapter(field))?;
    if !adapter.present() {
        return Ok(Snapshot {
            message: Some("BESST detected over USB. No adapter identity reply.".into()),
            ..Default::default()
        });
    }
    on_adapter(&adapter);
    scan_components(reader, adapter)
}

pub fn scan_components(reader: &Reader, adapter: Identity) -> Result<Snapshot, String> {
    let mut components = Vec::new();
    let mut observed = Vec::new();
    for node in Node::ALL {
        let id = Identity::read(|field| reader.can(node, field, &mut observed))?;
        if id.present() {
            components.push(Component {
                node,
                bus: "CAN",
                id,
                blocks: Default::default(),
            });
        }
    }
    if observed.is_empty() {
        for node in [Node::Controller, Node::Display] {
            let id = Identity::read(|field| reader.uart(node, field))?;
            if id.present() {
                components.push(Component {
                    node,
                    bus: "UART",
                    id,
                    blocks: Default::default(),
                });
            }
        }
    }
    Ok(Snapshot {
        adapter,
        components,
        observed,
        message: None,
    })
}
