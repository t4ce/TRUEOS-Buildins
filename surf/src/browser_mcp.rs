//! One stock MCP endpoint per live Surf browser instance.
//!
//! The endpoint uses TRUEOS's polled loopback transport and never owns page
//! state. Tool calls cross to the UI lane as owned JSON and return there.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use mio::io::{Read, Write};
use mio::net::{TcpListener, TcpStream};
use serde_json::{Value, json};
use trueos::tokio::sync::oneshot;

use crate::execution::{Duration, Instant};

const MAX_BODY_BYTES: usize = 128 * 1024;
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub struct Command {
    pub name: String,
    pub arguments: Value,
    pub reply: oneshot::Sender<Result<Value, String>>,
}

struct Pending {
    connection: u64,
    id: Value,
    reply: oneshot::Receiver<Result<Value, String>>,
}

struct Connection {
    id: u64,
    stream: TcpStream,
    input: Vec<u8>,
    output: Vec<u8>,
    reading: bool,
    closing: bool,
    opened: Instant,
}

pub struct Service {
    port: u16,
    slot: String,
    vm: u8,
    listener: Option<TcpListener>,
    listener_retry: Instant,
    bind_failures: u32,
    connections: Vec<Connection>,
    next_connection: u64,
    pending: Vec<Pending>,
}

impl Service {
    pub fn start(port: u16, slot: String, vm: u8) -> Result<Self, String> {
        Ok(Self {
            port,
            slot,
            vm,
            listener: None,
            listener_retry: Instant::now(),
            bind_failures: 0,
            connections: Vec::new(),
            next_connection: 1,
            pending: Vec::new(),
        })
    }

    pub fn poll(&mut self) -> Vec<Command> {
        self.finish_pending();
        self.flush_connections();
        self.connections.retain(|connection| {
            connection.closing || connection.opened.elapsed() < Duration::from_secs(10)
        });
        let mut commands = Vec::new();
        if self.listener.is_none() && Instant::now() >= self.listener_retry {
            match TcpListener::bind(core::net::SocketAddr::from(([127, 0, 0, 1], self.port))) {
                Ok(listener) => {
                    if self.bind_failures != 0 {
                        crate::logging::log(
                            trueos::logl::level::INFO,
                            format_args!(
                                "surf: instance MCP listening port={} after {} retries",
                                self.port, self.bind_failures
                            ),
                        );
                    }
                    self.listener = Some(listener);
                }
                Err(error) => {
                    if self.bind_failures == 0 {
                        crate::logging::log(
                            trueos::logl::level::WARN,
                            format_args!(
                                "surf: instance MCP bind pending port={} error={error}",
                                self.port
                            ),
                        );
                    }
                    self.bind_failures = self.bind_failures.saturating_add(1);
                    self.listener_retry = Instant::now() + Duration::from_millis(250);
                }
            }
        }
        while let Some(listener) = &self.listener {
            match listener.accept() {
                Ok((stream, _)) => {
                    if self.connections.len() >= 8 {
                        continue;
                    }
                    let id = self.next_connection;
                    self.next_connection = self.next_connection.wrapping_add(1).max(1);
                    self.connections.push(Connection {
                        id,
                        stream,
                        input: Vec::new(),
                        output: Vec::new(),
                        reading: true,
                        closing: false,
                        opened: Instant::now(),
                    });
                }
                Err(error) if error.kind() == mio::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        let mut buffer = [0u8; 4096];
        let mut requests = Vec::new();
        let mut remove = Vec::new();
        let mut oversized = Vec::new();
        for connection in &mut self.connections {
            if !connection.reading || connection.closing {
                continue;
            }
            loop {
                match connection.stream.read(&mut buffer) {
                    Ok(0) => {
                        remove.push(connection.id);
                        break;
                    }
                    Ok(read) => {
                        if connection.input.len().saturating_add(read) > MAX_BODY_BYTES + 16 * 1024
                        {
                            oversized.push(connection.id);
                            break;
                        }
                        connection.input.extend_from_slice(&buffer[..read]);
                    }
                    Err(error) if error.kind() == mio::io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        remove.push(connection.id);
                        break;
                    }
                }
            }
            if let Some(request_len) = complete_request_len(&connection.input) {
                requests.push((connection.id, connection.input[..request_len].to_vec()));
                connection.reading = false;
            }
        }
        self.connections
            .retain(|connection| !remove.contains(&connection.id));
        for connection in oversized {
            self.respond_to(connection, (413, String::new()));
        }
        for (connection, request) in requests {
            match self.dispatch(request) {
                Dispatch::Immediate(response) => self.respond_to(connection, response),
                Dispatch::Deferred(command, id, reply) => {
                    self.pending.push(Pending {
                        connection,
                        id,
                        reply,
                    });
                    commands.push(command);
                }
            }
        }
        commands
    }

    fn flush_connections(&mut self) {
        let mut remove = Vec::new();
        for connection in &mut self.connections {
            while !connection.output.is_empty() {
                match connection.stream.write(&connection.output) {
                    Ok(0) => {
                        connection.closing = true;
                        break;
                    }
                    Ok(written) => {
                        connection.output.drain(..written);
                    }
                    Err(error) if error.kind() == mio::io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        connection.closing = true;
                        connection.output.clear();
                        break;
                    }
                }
            }
            if connection.closing && connection.output.is_empty() {
                remove.push(connection.id);
            }
        }
        self.connections
            .retain(|connection| !remove.contains(&connection.id));
    }

    fn finish_pending(&mut self) {
        let mut pending = Vec::new();
        let waiting = core::mem::take(&mut self.pending);
        for mut item in waiting {
            match item.reply.try_recv() {
                Ok(result) => {
                    let result = match result {
                        Ok(value) => {
                            json!({"content":[{"type":"text","text":value.to_string()}],"isError":false})
                        }
                        Err(error) => {
                            json!({"content":[{"type":"text","text":json!({"error":error}).to_string()}],"isError":true})
                        }
                    };
                    self.respond_to(
                        item.connection,
                        (
                            200,
                            json!({"jsonrpc":"2.0","id":item.id,"result":result}).to_string(),
                        ),
                    );
                }
                Err(oneshot::error::TryRecvError::Empty) => pending.push(item),
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.respond_to(
                        item.connection,
                        (
                            200,
                            rpc_error(item.id, -32603, "Browser command was canceled").to_string(),
                        ),
                    );
                }
            }
        }
        self.pending = pending;
    }

    fn dispatch(&self, bytes: Vec<u8>) -> Dispatch {
        let Some(header_end) = bytes
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map(|end| end + 4)
        else {
            return Dispatch::Immediate((400, String::new()));
        };
        let Ok(headers) = core::str::from_utf8(&bytes[..header_end - 4]) else {
            return Dispatch::Immediate((400, String::new()));
        };
        let mut lines = headers.lines();
        let mut request_line = lines.next().unwrap_or("").split_ascii_whitespace();
        let method = request_line.next().unwrap_or("");
        let path = request_line.next().unwrap_or("");
        if path != "/mcp" {
            return Dispatch::Immediate((404, String::new()));
        }
        let expected_host = format!("127.0.0.1:{}", self.port);
        let mut host = None;
        let mut origin = false;
        let mut protocol = None;
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                return Dispatch::Immediate((400, String::new()));
            };
            let value = value.trim();
            if name.eq_ignore_ascii_case("host") {
                host = Some(value);
            } else if name.eq_ignore_ascii_case("origin") {
                origin = true;
            } else if name.eq_ignore_ascii_case("mcp-protocol-version") {
                protocol = Some(value);
            }
        }
        if origin || host != Some(expected_host.as_str()) {
            return Dispatch::Immediate((403, String::new()));
        }
        if method != "POST" {
            return Dispatch::Immediate((405, String::new()));
        }
        if protocol.is_some_and(|version| !VERSIONS.contains(&version)) {
            return Dispatch::Immediate((400, String::new()));
        }
        let Ok(request) = serde_json::from_slice::<Value>(&bytes[header_end..]) else {
            return Dispatch::Immediate((
                200,
                rpc_error(Value::Null, -32700, "Parse error").to_string(),
            ));
        };
        if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || request.get("method").and_then(Value::as_str).is_none()
        {
            return Dispatch::Immediate((
                200,
                rpc_error(
                    request.get("id").cloned().unwrap_or(Value::Null),
                    -32600,
                    "Invalid Request",
                )
                .to_string(),
            ));
        }
        let Some(id) = request.get("id").cloned() else {
            return Dispatch::Immediate((202, String::new()));
        };
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        match request.get("method").and_then(Value::as_str).unwrap_or("") {
            "initialize" => {
                let version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|version| VERSIONS.contains(version))
                    .unwrap_or(VERSIONS[1]);
                let result = json!({
                    "protocolVersion":version,
                    "capabilities":{"tools":{}},
                    "serverInfo":{"name":format!("surf-instance-{}-{}", self.slot, self.vm),"version":env!("CARGO_PKG_VERSION")},
                    "instructions":"Controls only this live Surf browser page. Use browser_state and browser_snapshot before actions. browser_eval runs an expression in the page's QuickJS realm. DOM changes remain live but do not automatically repaint Surf."
                });
                Dispatch::Immediate((
                    200,
                    json!({"jsonrpc":"2.0","id":id,"result":result}).to_string(),
                ))
            }
            "ping" => Dispatch::Immediate((
                200,
                json!({"jsonrpc":"2.0","id":id,"result":{}}).to_string(),
            )),
            "tools/list" => Dispatch::Immediate((
                200,
                json!({"jsonrpc":"2.0","id":id,"result":tool_list()}).to_string(),
            )),
            "tools/call" => {
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return Dispatch::Immediate((
                        200,
                        rpc_error(id, -32602, "missing tool name").to_string(),
                    ));
                };
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let (reply, receiver) = oneshot::channel();
                Dispatch::Deferred(
                    Command {
                        name: name.to_string(),
                        arguments,
                        reply,
                    },
                    id,
                    receiver,
                )
            }
            _ => Dispatch::Immediate((200, rpc_error(id, -32601, "Method not found").to_string())),
        }
    }

    fn respond_to(&mut self, connection: u64, response: (u16, String)) {
        let Some(connection) = self
            .connections
            .iter_mut()
            .find(|open| open.id == connection)
        else {
            return;
        };
        let (status, body) = response;
        let reason = match status {
            200 => "OK",
            202 => "Accepted",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            413 => "Payload Too Large",
            _ => "Error",
        };
        let headers = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        connection.output.extend_from_slice(headers.as_bytes());
        connection.output.extend_from_slice(body.as_bytes());
        connection.closing = true;
    }
}

enum Dispatch {
    Immediate((u16, String)),
    Deferred(Command, Value, oneshot::Receiver<Result<Value, String>>),
}

fn complete_request_len(bytes: &[u8]) -> Option<usize> {
    let header_end = bytes.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    let headers = core::str::from_utf8(&bytes[..header_end]).ok()?;
    let length = headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())
            .flatten()
    })?;
    (length <= MAX_BODY_BYTES)
        .then_some(header_end + length)
        .filter(|end| bytes.len() >= *end)
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({
        "name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":read_only,"openWorldHint":name=="browser_navigate"}
    })
}

fn tool_list() -> Value {
    let selector = json!({"type":"string","description":"CSS selector for one element"});
    json!({"tools":[
        tool("browser_state","Read this instance's URL, page readiness, Matrix slot, and VM.",json!({}),&[],true),
        tool("browser_snapshot","Return bounded DOM elements, stable selectors, live body text, and page state.",json!({"selector":{"type":"string","default":"*"},"limit":{"type":"integer","minimum":1,"maximum":500}}),&[],true),
        tool("browser_text","Read visible text from the live body or one selected element.",json!({"selector":{"type":"string"}}),&[],true),
        tool("browser_navigate","Navigate this Surf instance to an HTTPS URL.",json!({"url":{"type":"string"}}),&["url"],false),
        tool("browser_eval","Evaluate one synchronous JavaScript expression in the current page realm and return its JSON value. Side effects are real.",json!({"expression":{"type":"string"}}),&["expression"],false),
        tool("browser_fill","Set an input, textarea, or select value and dispatch input and change events.",json!({"selector":selector,"value":{"type":"string"}}),&["selector","value"],false),
        tool("browser_click","Dispatch a bubbling click and perform Surf's basic link or GET-form default action.",json!({"selector":selector}),&["selector"],false),
        tool("browser_submit","Read a form and submit a basic GET form through Surf.",json!({"selector":selector}),&["selector"],false),
    ]})
}
