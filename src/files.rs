use crate::{
    protocol::Node,
    scan::{Component, Identity},
    settings::{hex, keys, valid},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

pub(crate) fn sha256(b: &[u8]) -> Result<String, String> {
    let mut hash = [0; 32];
    // SAFETY: Windows' SHA-256 handle needs no secret. Both buffers are valid
    // for the lengths passed and the input has already been size bounded.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            b.as_ptr(),
            b.len() as u32,
            hash.as_mut_ptr(),
            32,
        )
    };
    if status < 0 {
        Err("Windows could not calculate SHA-256.".into())
    } else {
        Ok(hex(&hash))
    }
}

pub(crate) fn bounded(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Choose a regular file.".into());
    }
    let mut bytes = vec![];
    file.take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.is_empty() || bytes.len() > max {
        return Err(format!("Expected 1 to {max} bytes."));
    }
    Ok(bytes)
}

fn unhex(v: &str) -> Result<Vec<u8>, String> {
    if v.is_empty() || !v.len().is_multiple_of(2) || !v.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err("Invalid hex length.".into());
    }
    (0..v.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&v[i..i + 2], 16).map_err(|_| "Invalid hex data.".into()))
        .collect()
}

pub(crate) fn encode(devices: &[Component]) -> Result<Vec<u8>, String> {
    let records:Vec<_>=devices.iter().map(|d|{
        let blocks:BTreeMap<_,_>=d.blocks.iter().map(|(k,b)|(format!("{k:04X}"),hex(b))).collect();
        json!({"device":d.node.label(),"bus":d.bus,"hardware":d.id.hardware,"firmware":d.id.firmware,"serial":d.id.serial,"blocks":blocks})
    }).collect();
    let data = json!(records);
    let digest = sha256(data.to_string().as_bytes())?;
    serde_json::to_vec_pretty(&json!({"format":"benchlink-1","devices":data,"sha256":digest}))
        .map_err(|e| e.to_string())
}

pub(crate) fn parse(raw: &[u8]) -> Result<Vec<Component>, String> {
    let doc: Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    let data = &doc["devices"];
    if doc["format"] != "benchlink-1" || doc["sha256"] != sha256(data.to_string().as_bytes())? {
        return Err("Unsupported or damaged Benchlink profile.".into());
    }
    let records = data
        .as_array()
        .filter(|v| (1..=4).contains(&v.len()))
        .ok_or("Invalid device list.")?;
    let mut out = vec![];
    for d in records {
        let node = Node::ALL
            .into_iter()
            .find(|n| d["device"] == n.label())
            .ok_or("Unknown device.")?;
        if out.iter().any(|c: &Component| c.node == node) {
            return Err("Duplicate device.".into());
        }
        let bus = match d["bus"].as_str() {
            Some("CAN") => "CAN",
            Some("UART") => "UART",
            _ => return Err("Unknown bus.".into()),
        };
        let field = |k: &str| -> Result<Option<String>, String> {
            match d.get(k) {
                Some(Value::Null) => Ok(None),
                Some(Value::String(v))
                    if (1..=128).contains(&v.len())
                        && v.bytes().all(|c| c == 32 || c.is_ascii_graphic()) =>
                {
                    Ok(Some(v.clone()))
                }
                _ => Err("Invalid identity.".into()),
            }
        };
        let id = Identity {
            hardware: field("hardware")?,
            firmware: field("firmware")?,
            serial: field("serial")?,
        };
        if !id.present() {
            return Err("Device identity missing.".into());
        }
        let mut blocks = BTreeMap::new();
        for (name, v) in d["blocks"].as_object().ok_or("No block map.")? {
            let key = u16::from_str_radix(name, 16).map_err(|_| "Invalid block.")?;
            let b = unhex(v.as_str().ok_or("Invalid block data.")?)?;
            if bus != "CAN"
                || !keys(node).contains(&key)
                || !valid(key, &b)
                || blocks.insert(key, b).is_some()
            {
                return Err(format!("Invalid or unsupported block {name}."));
            }
        }
        out.push(Component {
            node,
            bus,
            id,
            blocks,
        });
    }
    Ok(out)
}

pub fn load(path: &Path) -> Result<Vec<Component>, String> {
    parse(&bounded(path, 256 * 1024)?)
}

pub fn save(path: &Path, devices: &[Component], backup: bool) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("json"))
    {
        return Err("Choose a .json filename.".into());
    }
    let raw = encode(devices)?;
    if parse(&raw)? != devices {
        return Err("Profile verification failed.".into());
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = File::create_new(&tmp).map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(&raw).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        if load(&tmp)? != devices {
            return Err("Saved file verification failed.".into());
        }
        if backup && path.exists() {
            return Err("Choose a new backup filename.".into());
        }
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

pub struct Image {
    pub name: String,
    pub digest: String,
    pub info: String,
}

pub fn inspect(path: &Path) -> Result<Image, String> {
    let raw = bounded(path, 32 * 1024 * 1024)?;
    let info = match path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "hex" => format!(
            "Intel HEX · {} data bytes · record checksums passed",
            check_hex(&raw)?
        ),
        "bin" => {
            if raw.len() < 32 || raw.starts_with(b"MZ") || raw.iter().all(|v| *v == raw[0]) {
                return Err("Empty, executable or invalid binary.".into());
            }
            format!("Binary · {} bytes · format unverified", raw.len())
        }
        _ => return Err("Select a .bin or Intel .hex file.".into()),
    };
    Ok(Image {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        digest: sha256(&raw)?,
        info,
    })
}

fn check_hex(raw: &[u8]) -> Result<usize, String> {
    let mut base = 0u64;
    let mut done = false;
    let mut ranges = Vec::new();
    let mut total = 0;
    for (i, line) in std::str::from_utf8(raw)
        .map_err(|_| "Expected Intel HEX text.")?
        .lines()
        .enumerate()
    {
        let error = || format!("Invalid Intel HEX record on line {}.", i + 1);
        if done || line.len() > 521 || i >= 500000 {
            return Err(error());
        }
        let record = unhex(line.strip_prefix(':').ok_or_else(error)?)?;
        let n = record[0] as usize;
        if record.len() != n + 5 || record.iter().copied().fold(0u8, u8::wrapping_add) != 0 {
            return Err(error());
        }
        let offset = u16::from_be_bytes([record[1], record[2]]) as u64;
        match record[3] {
            0 if n > 0 => {
                let start = base + offset;
                let end = start + n as u64;
                if end > 1 << 32 || offset + n as u64 > 65536 {
                    return Err(error());
                }
                ranges.push((start, end));
                total += n;
            }
            1 if n == 0 && offset == 0 => done = true,
            ty @ (2 | 4) if n == 2 && offset == 0 => {
                base = (u16::from_be_bytes([record[4], record[5]]) as u64)
                    << if ty == 2 { 4 } else { 16 }
            }
            3 | 5 if n == 4 && offset == 0 => {}
            _ => return Err(error()),
        }
    }
    ranges.sort_unstable();
    if !done || total == 0 || ranges.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err("Missing data, missing end record or overlapping addresses.".into());
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inspect_records() {
        assert_eq!(check_hex(b":020000000102FB\n:00000001FF").unwrap(), 2);
        assert!(check_hex(b":020000000102FA\n:00000001FF").is_err());
        assert!(check_hex(b":020000000102FB\n:020000000102FB\n:00000001FF").is_err());
        assert!(check_hex(b":020000000102FB").is_err());
        assert_eq!(
            sha256(b"abc").unwrap(),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }
}
