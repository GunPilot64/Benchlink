#![windows_subsystem = "windows"]

mod app;
mod files;
mod history;
mod mcp;
mod power;
mod protocol;
mod scan;
mod settings;
mod tuning;
mod usb;

fn show_id(name: &str, identity: &scan::Identity) {
    println!(
        "{name}   Hardware: {}   Firmware: {}   Serial: {}",
        identity.hardware.as_deref().unwrap_or("-"),
        identity.firmware.as_deref().unwrap_or("-"),
        identity.serial.as_deref().unwrap_or("-")
    );
}

fn run_scan() -> Result<(), String> {
    let result = scan::scan(|adapter| show_id("BESST", adapter))?;
    if let Some(message) = result.message {
        return Err(message);
    }
    for component in &result.components {
        show_id(
            &format!("{} [{}]", component.node.label(), component.bus),
            &component.id,
        );
    }
    for node in result.observed {
        if !result.components.iter().any(|c| c.node == node) {
            println!("{} [CAN]   Activity only, ID unavailable", node.label());
        }
    }
    println!("Components identified: {}", result.components.len());
    Ok(())
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next();
    if action.as_deref() == Some(std::ffi::OsStr::new("--mcp")) {
        return mcp::serve();
    }
    if action.as_deref() == Some(std::ffi::OsStr::new("--offline-mcp")) {
        let path = args
            .next()
            .ok_or("Provide a Benchlink profile for offline preview.")?;
        return app::run(Some(std::path::Path::new(&path)));
    }
    let export = action.as_deref() == Some(std::ffi::OsStr::new("--save-profile"));
    if !export && action.as_deref() != Some(std::ffi::OsStr::new("--scan")) {
        return app::run(None);
    }
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: AttachConsole takes a process identifier and no pointers.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
    if export {
        let path = args
            .next()
            .ok_or("Specify a new .json file for the profile.")?;
        let reader = scan::open_reader()?;
        let mut snapshot = scan::scan_reader(&reader, |_| {})?;
        if snapshot.components.is_empty() {
            return Err("No components replied.".into());
        }
        for warning in settings::read(&reader, &mut snapshot, |_, _| {})? {
            println!("{warning}")
        }
        for c in &snapshot.components {
            println!("{}   {}   {} blocks", c.node.label(), c.bus, c.blocks.len());
        }
        files::save(std::path::Path::new(&path), &snapshot.components, true)
    } else {
        run_scan()
    }
}
