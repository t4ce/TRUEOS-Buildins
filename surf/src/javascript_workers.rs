//! Bounded QuickJS Web Worker realms for Surf pages.
//! Each Worker owns an isolated QuickJS Engine without DOM/window globals and
//! communicates with the page realm via JSON-bounded MessageEvent queues.
use alloc::{
    collections::VecDeque,
    format,
    rc::Rc,
    string::{String, ToString},
    vec::Vec,
};
use core::cell::RefCell;
use core::time::Duration;
use surf_quickjs::Engine;
use serde_json::{Value, json};
use url::Url;

use super::{DomResult, Gateway, failure, input};

const MAX_WORKERS: usize = 4;
const MAX_QUEUED_MESSAGES: usize = 128;
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_SCRIPT_BYTES: usize = 4 * 1024 * 1024;
const WORKER_EXECUTION_BUDGET: Duration = Duration::from_millis(250);
const IMPORT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) type SharedWorkers = Rc<RefCell<Workers>>;

#[derive(Default)]
pub(crate) struct Workers {
    next_id: u32,
    instances: Vec<WorkerInstance>,
}

struct WorkerInstance {
    id: u32,
    url: String,
    source: Option<String>,
    pending_fetch: Option<u32>,
    fetch: crate::fetch::Client,
    engine: Option<Engine>,
    initialized: bool,
    closed: Rc<RefCell<bool>>,
    to_worker: VecDeque<String>,
    to_page: Rc<RefCell<VecDeque<WorkerOutbound>>>,
}

enum WorkerOutbound {
    Message(String),
    Error(String),
}

impl Workers {
    pub(crate) fn has_pending(&self) -> bool {
        self.instances
            .iter()
            .any(|w| !*w.closed.borrow() && (!w.initialized || w.pending_fetch.is_some() || !w.to_worker.is_empty() || !w.to_page.borrow().is_empty()))
    }
    pub(super) fn close(&mut self) {
        for instance in self.instances.drain(..) {
            *instance.closed.borrow_mut() = true;
            if let Some(handle) = instance.pending_fetch {
                let mut fetch = instance.fetch;
                let _ = fetch.discard(handle);
            }
        }
    }
}

const WORKER_BOOTSTRAP: &str = r#"(() => {
    'use strict';
    const host = globalThis.__surfWorkerHost;
    delete globalThis.__surfWorkerHost;
    const listeners = new Map();
    const timers = new Map();
    let nextTimer = 1;
    function dispatchLocal(type, event) {
        const prop = globalThis['on' + type];
        if (typeof prop === 'function') {
            try { prop.call(globalThis, event); } catch (err) { host(['error', String(err && err.message || err)]); }
        }
        const list = [...(listeners.get(type) || [])];
        for (const entry of list) {
            if (entry.once) removeEventListener(type, entry.fn);
            try { entry.fn.call(globalThis, event); } catch (err) { host(['error', String(err && err.message || err)]); }
        }
    }
    function addEventListener(type, fn, opts) {
        if (typeof fn !== 'function') return;
        type = String(type);
        const list = listeners.get(type) || [];
        if (!list.some(e => e.fn === fn)) list.push({ fn, once: !!(opts && opts.once) });
        listeners.set(type, list);
    }
    function removeEventListener(type, fn) {
        type = String(type);
        const list = listeners.get(type);
        if (list) listeners.set(type, list.filter(e => e.fn !== fn));
    }
    function postMessage(data) {
        const encoded = JSON.stringify(data === undefined ? null : data);
        if (encoded === undefined || encoded.length > 1048576) {
            throw new RangeError('Worker message exceeds 1 MiB budget');
        }
        host(['post', encoded]);
    }
    function importScripts(...urls) {
        for (const raw of urls) {
            const text = String(raw);
            const base = globalThis.location && /^https?:/.test(globalThis.location.href) ? globalThis.location.href : undefined;
            const resolved = /^(data|https?):/.test(text) ? text : new URL(text, base).href;
            const res = host(['import', resolved]);
            if (!res || !res.ok) throw new Error(res && res.error ? res.error : 'importScripts failed');
            (0, eval)(res.code + '\n//# sourceURL=' + resolved);
        }
    }
    function close() { host(['close']); }
    function setTimeout(fn, delay = 0, ...args) {
        if (typeof fn !== 'function') throw new TypeError('setTimeout requires a callback');
        const id = nextTimer++;
        timers.set(id, { fn, args });
        queueMicrotask(() => {
            const entry = timers.get(id);
            if (!entry) return;
            timers.delete(id);
            entry.fn.apply(globalThis, entry.args);
        });
        return id;
    }
    function clearTimeout(id) { timers.delete(id | 0); }
    Object.defineProperties(globalThis, {
        self: { value: globalThis, enumerable: true, configurable: true },
        onmessage: { value: null, writable: true, enumerable: true, configurable: true },
        onerror: { value: null, writable: true, enumerable: true, configurable: true },
        addEventListener: { value: addEventListener, writable: true, enumerable: true, configurable: true },
        removeEventListener: { value: removeEventListener, writable: true, enumerable: true, configurable: true },
        dispatchEvent: { value: (ev) => { dispatchLocal(String(ev && ev.type || ''), ev); return true; }, writable: true, configurable: true },
        postMessage: { value: postMessage, writable: true, enumerable: true, configurable: true },
        importScripts: { value: importScripts, writable: true, enumerable: true, configurable: true },
        close: { value: close, writable: true, enumerable: true, configurable: true },
        setTimeout: { value: setTimeout, writable: true, enumerable: true, configurable: true },
        clearTimeout: { value: clearTimeout, writable: true, enumerable: true, configurable: true },
        setInterval: { value: setTimeout, writable: true, enumerable: true, configurable: true },
        clearInterval: { value: clearTimeout, writable: true, enumerable: true, configurable: true },
        __surfInputReceive: { value: (record) => {
            if (record && record.kind === '__surf_worker_message') {
                let data = null;
                try { data = JSON.parse(record.data); } catch (_) {}
                dispatchLocal('message', { type: 'message', data, origin: '', lastEventId: '', source: null, ports: [] });
            }
        }, configurable: true },
    });
})();"#;

fn fetch_sync_text(url: &str) -> Result<String, String> {
    if let Some((_mime, bytes)) = super::base64_codec::decode_data_url(url) {
        if bytes.len() > MAX_SCRIPT_BYTES {
            return Err("Worker script exceeds 4 MiB limit".into());
        }
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    let parsed = Url::parse(url).map_err(|_| "Invalid worker importScripts URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Worker importScripts only supports http(s) and data URLs".into());
    }
    let mut client = crate::fetch::Client::default();
    let handle = client
        .get(parsed.as_str())
        .map_err(|code| format!("Worker importScripts start failed: {code}"))?;
    let started = crate::execution::Instant::now();
    loop {
        if started.elapsed() >= IMPORT_TIMEOUT {
            let _ = client.discard(handle);
            return Err("Worker importScripts timed out".into());
        }
        match client.result_len(handle) {
            Err(-8) => {
                #[cfg(target_os = "trueos")]
                trueos_runtime::thread::sleep(Duration::from_millis(1));
                #[cfg(not(target_os = "trueos"))]
                core::hint::spin_loop();
                continue;
            }
            Err(code) => {
                let _ = client.discard(handle);
                return Err(format!("Worker importScripts failed: {code}"));
            }
            Ok(len) if len > MAX_SCRIPT_BYTES => {
                let _ = client.discard(handle);
                return Err("Worker script exceeds 4 MiB limit".into());
            }
            Ok(_) => {
                if !matches!(client.status(handle), Ok(200..=299)) {
                    let _ = client.discard(handle);
                    return Err("Worker importScripts HTTP error".into());
                }
                let bytes = client
                    .read(handle)
                    .map_err(|code| format!("Worker importScripts read failed: {code}"))?;
                let _ = client.discard(handle);
                return String::from_utf8(bytes)
                    .map_err(|_| "Worker script is not valid UTF-8".to_string());
            }
        }
    }
}

fn create_worker_engine(
    base_url: &str,
    to_page: Rc<RefCell<VecDeque<WorkerOutbound>>>,
    closed: Rc<RefCell<bool>>,
) -> Result<Engine, String> {
    let mut engine = Engine::new()?;
    engine.set_execution_budget(WORKER_EXECUTION_BUDGET);
    engine.install_console()?;
    engine.install_clock()?;
    super::base64_codec::install(&mut engine)?;
    engine.eval(
        include_bytes!("javascript_helpers.js"),
        "surf:worker-helpers",
        false,
    )?;
    super::url_api::install(&mut engine)?;
    let location_script = format!(
        "Object.defineProperty(globalThis,'location',{{value:Object.freeze({{href:{}}}),enumerable:true,configurable:true}});",
        serde_json::to_string(base_url).map_err(|e| e.to_string())?
    );
    engine.eval(location_script.as_bytes(), "surf:worker-location", false)?;

    let outbound = to_page.clone();
    let closed_flag = closed.clone();

    engine.bind_host_handler("__surfWorkerHost", move |payload| {
        let request: Value = serde_json::from_slice(payload).map_err(|e| e.to_string())?;
        let args = request.as_array().ok_or("Expected worker request")?;
        let op = args.first().and_then(Value::as_str).unwrap_or("");
        let response = match op {
            "post" => {
                if let Some(data) = args.get(1).and_then(Value::as_str) {
                    let mut queue = outbound.borrow_mut();
                    if queue.len() < MAX_QUEUED_MESSAGES {
                        queue.push_back(WorkerOutbound::Message(data.to_string()));
                    }
                }
                json!({ "ok": true })
            }
            "error" => {
                let message = args
                    .get(1)
                    .and_then(Value::as_str)
                    .unwrap_or("Worker error");
                let mut queue = outbound.borrow_mut();
                if queue.len() < MAX_QUEUED_MESSAGES {
                    queue.push_back(WorkerOutbound::Error(message.to_string()));
                }
                json!({ "ok": true })
            }
            "close" => {
                *closed_flag.borrow_mut() = true;
                json!({ "ok": true })
            }
            "import" => {
                let url = args.get(1).and_then(Value::as_str).unwrap_or("");
                match fetch_sync_text(url) {
                    Ok(code) if code.len() <= 900 * 1024 => {
                        json!({ "ok": true, "code": code })
                    }
                    Ok(_) => json!({ "ok": false, "error": "Worker importScripts exceeds 900 KiB bridge limit" }),
                    Err(error) => json!({ "ok": false, "error": error }),
                }
            }
            _ => json!({ "ok": false, "error": "Unknown worker op" }),
        };
        serde_json::to_vec(&response).map_err(|e| e.to_string())
    })?;

    engine.eval(WORKER_BOOTSTRAP.as_bytes(), "surf:worker-bootstrap", false)?;
    engine.bind_message_handler("__surfInputReceive")?;
    Ok(engine)
}

pub(super) fn call(gateway: &mut Gateway, args: &[Value]) -> DomResult<Value> {
    match input(args, 0)? {
        "workerSpawn" => {
            let url = input(args, 1)?;
            let inline = args.get(2).and_then(Value::as_str);
            if url.len() > 4096 || inline.is_some_and(|s| s.len() > MAX_SCRIPT_BYTES) {
                return Err(failure("RangeError", "Worker script exceeds budget"));
            }
            let mut workers = gateway.workers.borrow_mut();
            let active = workers.instances.iter().filter(|w| !*w.closed.borrow()).count();
            if active >= MAX_WORKERS {
                return Err(failure("QuotaExceededError", "Worker quota exceeded"));
            }
            workers.next_id = workers.next_id.wrapping_add(1).max(1);
            let id = workers.next_id;
            let mut fetch = crate::fetch::Client::default();
            let (source, pending_fetch) = if let Some(code) = inline {
                (Some(code.to_string()), None)
            } else {
                let handle = fetch
                    .get(url)
                    .map_err(|code| failure("NetworkError", format!("Worker fetch failed: {code}")))?;
                (None, Some(handle))
            };
            workers.instances.push(WorkerInstance {
                id,
                url: url.to_string(),
                source,
                pending_fetch,
                fetch,
                engine: None,
                initialized: false,
                closed: Rc::new(RefCell::new(false)),
                to_worker: VecDeque::new(),
                to_page: Rc::new(RefCell::new(VecDeque::new())),
            });
            Ok(json!(id))
        }
        "workerPost" => {
            let id = args
                .get(1)
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| failure("TypeError", "Invalid worker id"))?;
            let data = input(args, 2)?;
            if data.len() > MAX_MESSAGE_BYTES {
                return Err(failure("RangeError", "Worker message exceeds 1 MiB budget"));
            }
            let mut workers = gateway.workers.borrow_mut();
            if let Some(worker) = workers.instances.iter_mut().find(|w| w.id == id) {
                if !*worker.closed.borrow() && worker.to_worker.len() < MAX_QUEUED_MESSAGES {
                    worker.to_worker.push_back(data.to_string());
                }
            }
            Ok(Value::Null)
        }
        "workerTerminate" => {
            let id = args
                .get(1)
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| failure("TypeError", "Invalid worker id"))?;
            let mut workers = gateway.workers.borrow_mut();
            if let Some(pos) = workers.instances.iter().position(|w| w.id == id) {
                let mut worker = workers.instances.remove(pos);
                *worker.closed.borrow_mut() = true;
                if let Some(handle) = worker.pending_fetch.take() {
                    let _ = worker.fetch.discard(handle);
                }
            }
            Ok(Value::Null)
        }
        _ => Err(failure("TypeError", "Unsupported worker operation")),
    }
}

pub(super) fn poll_events(workers: &SharedWorkers) -> Vec<Value> {
    let mut events = Vec::new();
    let mut state = workers.borrow_mut();
    for worker in &mut state.instances {
        if *worker.closed.borrow() {
            continue;
        }
        if let Some(handle) = worker.pending_fetch {
            match worker.fetch.result_len(handle) {
                Err(-8) => {}
                Err(code) => {
                    let _ = worker.fetch.discard(handle);
                    worker.pending_fetch = None;
                    *worker.closed.borrow_mut() = true;
                    events.push(json!({
                        "kind": "__surf_worker_event",
                        "id": worker.id,
                        "event": "error",
                        "message": format!("Worker script load failed: {code}"),
                    }));
                    continue;
                }
                Ok(len) if len > MAX_SCRIPT_BYTES => {
                    let _ = worker.fetch.discard(handle);
                    worker.pending_fetch = None;
                    *worker.closed.borrow_mut() = true;
                    events.push(json!({
                        "kind": "__surf_worker_event",
                        "id": worker.id,
                        "event": "error",
                        "message": "Worker script exceeds 4 MiB limit",
                    }));
                    continue;
                }
                Ok(_) => {
                    let ok = matches!(worker.fetch.status(handle), Ok(200..=299));
                    let body = if ok { worker.fetch.read(handle) } else { Err(-12) };
                    let _ = worker.fetch.discard(handle);
                    worker.pending_fetch = None;
                    match body.and_then(|b| String::from_utf8(b).map_err(|_| -12)) {
                        Ok(text) => worker.source = Some(text),
                        Err(code) => {
                            *worker.closed.borrow_mut() = true;
                            events.push(json!({
                                "kind": "__surf_worker_event",
                                "id": worker.id,
                                "event": "error",
                                "message": format!("Worker script read failed: {code}"),
                            }));
                            continue;
                        }
                    }
                }
            }
        }
        if !worker.initialized
            && let Some(source) = worker.source.take()
        {
            worker.initialized = true;
            match create_worker_engine(&worker.url, worker.to_page.clone(), worker.closed.clone()) {
                Ok(mut engine) => {
                    if let Err(err) = engine.eval(source.as_bytes(), &worker.url, false) {
                        events.push(json!({
                            "kind": "__surf_worker_event",
                            "id": worker.id,
                            "event": "error",
                            "message": err,
                        }));
                    } else {
                        for _ in 0..16 {
                            match engine.execute_pending_job() {
                                Ok(true) => continue,
                                Ok(false) => break,
                                Err(err) => {
                                    events.push(json!({
                                        "kind": "__surf_worker_event",
                                        "id": worker.id,
                                        "event": "error",
                                        "message": err,
                                    }));
                                    break;
                                }
                            }
                        }
                    }
                    worker.engine = Some(engine);
                }
                Err(err) => {
                    *worker.closed.borrow_mut() = true;
                    events.push(json!({
                        "kind": "__surf_worker_event",
                        "id": worker.id,
                        "event": "error",
                        "message": err,
                    }));
                }
            }
        }
        if worker.initialized && !*worker.closed.borrow() {
            if let Some(engine) = &mut worker.engine {
                while let Some(msg) = worker.to_worker.pop_front() {
                    let payload = json!({ "kind": "__surf_worker_message", "data": msg });
                    if let Ok(bytes) = serde_json::to_vec(&payload) {
                        if let Err(err) = engine.dispatch_json(&bytes) {
                            events.push(json!({
                                "kind": "__surf_worker_event",
                                "id": worker.id,
                                "event": "error",
                                "message": err,
                            }));
                        }
                    }
                    for _ in 0..16 {
                        match engine.execute_pending_job() {
                            Ok(true) => continue,
                            Ok(false) => break,
                            Err(_) => break,
                        }
                    }
                }
            }
        }
        let mut outbound = worker.to_page.borrow_mut();
        while let Some(item) = outbound.pop_front() {
            match item {
                WorkerOutbound::Message(data) => events.push(json!({
                    "kind": "__surf_worker_event",
                    "id": worker.id,
                    "event": "message",
                    "data": data,
                })),
                WorkerOutbound::Error(message) => events.push(json!({
                    "kind": "__surf_worker_event",
                    "id": worker.id,
                    "event": "error",
                    "message": message,
                })),
            }
        }
    }
    state.instances.retain(|w| !*w.closed.borrow());
    events
}
