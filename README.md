# Benchlink

Benchlink is a Windows desktop application for inspecting and tuning Bafang CAN e-bikes through a BESST USB adapter. It is an independent Rust implementation. The single Windows executable supports offline diagnostics and profile editing without an account. AI assistance is optional.

**Version 0.6.0 · Early beta** — Hardware testing has focused on one M820 system. Check the hardware and firmware identifiers before relying on a setting.

![Benchlink main screen showing the BESST adapter, bike power controls, Vibe tuning and three detected CAN components](docs/images/benchlink-main.png)

*Example M820 session with demo serial numbers.*

## First use

1. Launch `benchlink.exe`. The diagnostics window scans for an adapter and connected components.
2. Select **Read settings** with the bike on, or **Load profile…** to open a saved Benchlink JSON file. Either creates a working copy. A previously loaded profile may stay open for comparison after a read.
3. Use the **…** beside a component to inspect settings. Save an untouched baseline under a separate filename before editing.
4. Edit the working copy or request a preview under **Vibe tuning**. **Stage in tuner** changes the working copy only.
5. Review the entire settings group, including manual changes. A live transfer requires local confirmation and a verified backup. If readback differs or a refresh fails, stop and check the bike before trying another change.

Keep the bike stationary and the drive area clear. Power On requests power through the adapter and holds the request until released. Treat the drive as capable of moving while powered. Avoid operating the pedals, throttle or walk assist during diagnostics. Maintain stable power during transfers.

## Hardware coverage and limits

| Feature | Current scope |
| --- | --- |
| Device scan | Identifies the adapter and responding CAN components. Available settings depend on the device. |
| Power control | Gated to BESST.UC 3.0.3 with firmware BSF33.062. |
| Controller tuning | Assist and torque changes were exercised on CR X30P.250.FC 2.1, firmware CRX30PC4313E102001.3, with a five-level display. |
| Assist levels | Benchlink uses the detected display layout. The tested five-level controller recalculates intermediate slots. Six torque profiles have no verified one-to-one mapping to assist levels. |
| Other configuration | Wheel, electrical, motor and sensor, and response transfers are experimental. Host tests do not establish hardware compatibility. |
| Firmware | Local BIN identification and Intel HEX inspection only. No flashing. |

## Tuning and privacy

**Offline commands** previews a supported request such as “Reduce overrun by 10%”. The [tuning library](src/tuning/evidence.json) ships inside the executable and distinguishes technical references from rider reports. Its source links open in a browser.

**Codex** uses an installed, signed-in Codex client. **LM Studio** uses a local server on `127.0.0.1:1234` with structured output support. Sending a chat message shares the question, recent conversation, relevant tuning values, prior preview and selected references with the chosen provider. Neither provider can approve a transfer.

**Ride history** stores snapshots and feedback under `%LOCALAPPDATA%\Benchlink\rides`. Select **Rate last tune** or expand a verified entry to rate an earlier change. Sharing up to three relevant records with chat is opt-in. Saved profiles and backups can contain device identifiers. Keep them private.

**External tools** enables a local MCP bridge. Configure the client to launch the executable with `--mcp`. The two tools are `benchlink_context` and `benchlink_propose`. They expose limited settings, the last offline request and optional topic references, and can propose a preview. Chat and ride notes stay outside MCP. Use `--offline-mcp <profile.json>` for a profile window without a USB worker.

## Build and test on Windows x64

Install Rust with the MSVC toolchain, Visual Studio C++ build tools and a Windows SDK. Run from the repository root in PowerShell. The first build needs access to the packages pinned in `Cargo.lock`.

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --release --locked --target x86_64-pc-windows-msvc
cargo test --locked --target x86_64-pc-windows-msvc -- --include-ignored
```

The executable is `target\x86_64-pc-windows-msvc\release\benchlink.exe`. Build it first because the MCP integration test starts that executable. The host tests need no bike. Leave `BENCHLINK_TEST_CODEX` unset for offline tests. Setting it enables optional live Codex checks with synthetic examples.

```powershell
cargo fmt --check
cargo clippy --locked --all-targets --target x86_64-pc-windows-msvc -- -D warnings
```

## License

[MIT](LICENSE). Benchlink is unaffiliated with Bafang. The repository excludes the vendor installer and extracted software. Third-party dependencies and linked references retain their respective licenses.
