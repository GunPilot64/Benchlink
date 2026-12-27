//! MCP stdio server and opt-in localhost bridge. Only the UI owns the draft.
//! A short-lived token is kept in the current Windows user's local app data.
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, Read, Write},
    net::{Ipv4Addr, UdpSocket},
    path::PathBuf,
    time::Duration,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

fn descriptor() -> Result<PathBuf, String> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Missing local app data directory.")?)
            .join("Benchlink")
            .join("mcp-session.json"),
    )
}
fn local() -> io::Result<UdpSocket> {
    UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
}
pub fn token() -> Result<String, String> {
    let mut data = [0; 24];
    // SAFETY: the system RNG takes no provider handle and writes exactly this buffer.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            data.as_mut_ptr(),
            data.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err("Unable to start a private session.".into());
    }
    Ok(crate::settings::hex(&data))
}

pub struct Bridge {
    socket: UdpSocket,
    path: PathBuf,
    secret: String,
}
impl Bridge {
    pub fn open() -> Result<Self, String> {
        Self::at(descriptor()?)
    }
    pub(crate) fn at(path: PathBuf) -> Result<Self, String> {
        let secret = token()?;
        let socket = local().map_err(|e| e.to_string())?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = socket.local_addr().map_err(|e| e.to_string())?.port();
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(&path, json!({"port":port,"secret":secret}).to_string())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            socket,
            path,
            secret,
        })
    }
    pub fn poll(&self, mut call: impl FnMut(&str, &Value) -> Result<Value, String>) {
        let mut buf = [0; 4096];
        for _ in 0..4 {
            let Ok((n, addr)) = self.socket.recv_from(&mut buf) else {
                break;
            };
            let Ok(req) = serde_json::from_slice::<Value>(&buf[..n]) else {
                continue;
            };
            if !addr.ip().is_loopback() || req["secret"] != self.secret {
                continue;
            }
            let result = match call(req["name"].as_str().unwrap_or(""), &req["arguments"]) {
                Ok(data) => json!({"data":data}),
                Err(e) => json!({"error":e}),
            };
            let _ = self.socket.send_to(result.to_string().as_bytes(), addr);
        }
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        if fs::read_to_string(&self.path).is_ok_and(|v| v.contains(&self.secret)) {
            let _ = fs::remove_file(&self.path);
        }
    }
}
fn forward(path: &std::path::Path, name: &str, args: &Value) -> Result<Value, String> {
    let offline = "Open Benchlink and enable MCP on the tuning card.";
    let session: Value =
        serde_json::from_slice(&fs::read(path).map_err(|_| offline)?).map_err(|_| offline)?;
    let port = u16::try_from(session["port"].as_u64().ok_or(offline)?).map_err(|_| offline)?;
    let socket = local().map_err(|e| e.to_string())?;
    socket
        .connect((Ipv4Addr::LOCALHOST, port))
        .map_err(|_| offline)?;
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|_| offline)?;
    let request = json!({"secret":session["secret"],"name":name,"arguments":args}).to_string();
    if request.len() > 4000 {
        return Err("Request too large.".into());
    }
    socket.send(request.as_bytes()).map_err(|_| offline)?;
    let mut buf = [0; 16384];
    let n = socket.recv(&mut buf).map_err(|_| offline)?;
    let resp: Value = serde_json::from_slice(&buf[..n]).map_err(|_| offline)?;
    if let Some(e) = resp["error"].as_str() {
        return Err(e.to_string());
    }
    Ok(resp["data"].clone())
}

fn tools() -> Value {
    json!({"tools":[
        {"name":"benchlink_context","description":"Read open tuning values, revision, examples and last offline command. Supply a topic such as climbing or overrun to retrieve sourced evidence. Distinguish rider reports from manuals. No private feedback, chat history or USB access.","inputSchema":{"type":"object","properties":{"topic":{"type":"string","minLength":1,"maxLength":160}},"additionalProperties":false},"annotations":{"readOnlyHint":true,"openWorldHint":false}},
        {"name":"benchlink_propose","description":"Preview one request in Benchlink after benchlink_context. Preserve the rider's exact scope. Never translate assist levels into torque profile numbers. Timing per assist level returns unsupported_scope without edits. Only the user can stage and approve locally.","inputSchema":{"type":"object","properties":{"revision":{"type":"string"},"request":{"type":"string","maxLength":600}},"required":["revision","request"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}}
    ]})
}

#[derive(Default)]
struct Server {
    initialized: bool,
    ready: bool,
}
impl Server {
    fn response(
        &mut self,
        msg: &Value,
        call: impl FnOnce(&str, &Value) -> Result<Value, String>,
    ) -> Option<Value> {
        let id = &msg["id"];
        let method = msg["method"].as_str().unwrap_or("");
        let err = |code: i32, message: &str| {
            Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
        };
        if msg["jsonrpc"] != "2.0" || method.is_empty() {
            return err(-32600, "Invalid request");
        }
        if msg.get("id").is_none() {
            if method == "notifications/initialized" && self.initialized {
                self.ready = true;
            }
            return None;
        }
        if !id.is_number() && !id.is_string() {
            return err(-32600, "Invalid id");
        }
        let p = &msg["params"];
        let result = match method {
            "initialize" if !self.initialized => {
                self.initialized = true;
                let version = p["protocolVersion"]
                    .as_str()
                    .filter(|v| {
                        matches!(
                            *v,
                            "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                        )
                    })
                    .unwrap_or("2025-11-25");
                json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"benchlink","version":env!("CARGO_PKG_VERSION")},"instructions":"Draft proposals only. The rider reviews changes in Benchlink. Never claim a proposal was applied."})
            }
            "ping" => json!({}),
            _ if !self.ready => return err(-32002, "Initialize first"),
            "tools/list" => tools(),
            "tools/call" => {
                let name = p["name"].as_str().unwrap_or("");
                let empty = json!({});
                let a = p.get("arguments").unwrap_or(&empty);
                let Some(map) = a.as_object() else {
                    return err(-32602, "Expected an arguments object");
                };
                match name {
                    "benchlink_context"
                        if map.is_empty()
                            || (map.len() == 1
                                && a["topic"]
                                    .as_str()
                                    .is_some_and(|s| (1..=160).contains(&s.chars().count()))) => {}
                    "benchlink_propose"
                        if map.len() == 2
                            && a["revision"].is_string()
                            && a["request"]
                                .as_str()
                                .is_some_and(|s| (1..=600).contains(&s.len())) => {}
                    _ => return err(-32602, "Unknown tool or invalid arguments"),
                }
                match call(name, a) {
                    Ok(data) => {
                        json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data,"isError":false})
                    }
                    Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
                }
            }
            _ => return err(-32601, "Method not found"),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
pub fn serve() -> Result<(), String> {
    let mut server = Server::default();
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        let n = input
            .by_ref()
            .take(65537)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        if n > 65536 {
            return Err("MCP message too large".into());
        }
        let response = match serde_json::from_slice(&line) {
            Ok(v) => server.response(&v, |name, args| forward(&descriptor()?, name, args)),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(r) = response {
            writeln!(output, "{r}")
                .and_then(|_| output.flush())
                .map_err(|e| e.to_string())?;
        }
    }
}
