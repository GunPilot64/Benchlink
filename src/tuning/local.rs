//! Optional loopback-only chat provider.
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::Duration,
};
const OFFLINE: &str = "LM Studio is unavailable. Start the local server on port 1234 with a chat model or use built-in commands.";

fn post(port: u16, model: &str, text: &str) -> Result<Value, String> {
    let body=json!({
        "model":model,"temperature":0,"max_tokens":900,"stream":false,
        "messages":[{"role":"system","content":super::chat::instructions()},{"role":"user","content":text}],
        "response_format":{"type":"json_schema","json_schema":{"name":"tuning","strict":true,"schema":super::chat::schema()}}
    }).to_string();
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|_| OFFLINE)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(45)))
        .map_err(|_| OFFLINE)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|_| OFFLINE)?;
    // HTTP/1.0 with a closing connection. Never follow redirects or proxies.
    write!(stream,"POST /v1/chat/completions HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).map_err(|_|OFFLINE)?;
    let mut response = String::new();
    stream
        .take(65537)
        .read_to_string(&mut response)
        .map_err(|_| OFFLINE)?;
    let (header, payload) = response.split_once("\r\n\r\n").ok_or(OFFLINE)?;
    if response.len() > 65536 || header.split_whitespace().nth(1) != Some("200") {
        return Err(
            "Local model request failed. Check the model ID and structured output support.".into(),
        );
    }
    serde_json::from_str(payload).map_err(|_| "Invalid LM Studio response.".into())
}
pub(super) fn ask(model: &str, text: &str) -> Result<String, String> {
    decode(post(1234, model, text)?)
}
fn decode(reply: Value) -> Result<String, String> {
    reply["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "Invalid LM Studio response.".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_chat_uses_structured_responses() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut b = vec![];
            loop {
                let mut buf = [0; 1024];
                let n = stream.read(&mut buf).unwrap();
                assert_ne!(n, 0);
                b.extend_from_slice(&buf[..n]);
                if let Some((_, body)) = std::str::from_utf8(&b).unwrap().split_once("\r\n\r\n")
                    && serde_json::from_str::<Value>(body).is_ok()
                {
                    break;
                }
            }
            let reply = json!({"choices":[{"message":{"content":json!({"reply":"This shortens the delay.","command":"Reduce overrun by 50%"}).to_string()}}]});
            write!(stream, "HTTP/1.0 200 OK\r\n\r\n{reply}").unwrap();
        });
        let text = "Cut lingering power in half";
        let result = post(port, "test", text).unwrap();
        worker.join().unwrap();
        assert!(decode(json!({})).is_err());
        assert_eq!(
            decode(result).unwrap(),
            json!({"reply":"This shortens the delay.","command":"Reduce overrun by 50%"})
                .to_string()
        );
    }
}
