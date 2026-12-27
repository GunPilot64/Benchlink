use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

// Windows can see the USB parent before the HID interface starts, or even when
// the HID driver fails to start. Only watch the adapter family supported here.
#[derive(PartialEq, Eq)]
pub struct Presence {
    devices: Vec<Vec<u16>>,
    pub problem: Option<u32>,
}

pub fn presence() -> Option<Presence> {
    let filter = windows_sys::core::w!("USB");
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut len = 0;
    // SAFETY: the driver supplies the required count in UTF-16 code units.
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, filter, flags) } != CR_SUCCESS || len == 0 {
        return None;
    }
    let mut ids = vec![0u16; len as usize];
    // SAFETY: the buffer is writable for len code units. Topology changes can
    // cause CR_BUFFER_SMALL; leave the last snapshot alone until the next poll.
    if unsafe { CM_Get_Device_ID_ListW(filter, ids.as_mut_ptr(), len, flags) } != CR_SUCCESS {
        return None;
    }
    let mut devices = Vec::new();
    let mut problem = None;
    for id in ids.split(|&ch| ch == 0).take_while(|id| !id.is_empty()) {
        if !String::from_utf16_lossy(id)
            .to_ascii_uppercase()
            .starts_with(r"USB\VID_0323&PID_0627\")
        {
            continue;
        }
        let mut name = id.to_vec();
        name.push(0);
        let (mut dev, mut status, mut code) = (0, 0, 0);
        // SAFETY: name is terminated and all output pointers refer to local values.
        unsafe {
            if CM_Locate_DevNodeW(&mut dev, name.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS
                && CM_Get_DevNode_Status(&mut status, &mut code, dev, 0) == CR_SUCCESS
                && status & DN_HAS_PROBLEM != 0
            {
                problem = Some(code);
            }
        }
        devices.push(name);
    }
    devices.sort();
    Some(Presence { devices, problem })
}

pub fn problem_message() -> Option<String> {
    let state = presence()?;
    if let Some(code) = state.problem {
        return Some(format!(
            "Windows reports Code {code} for the USB adapter. Try a different USB port."
        ));
    }
    (!state.devices.is_empty()).then(|| "Windows sees the USB adapter, but the HID interface is unavailable. Check device access and scan again.".into())
}
