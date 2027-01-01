//! Same-origin page fetch over Surf's bounded asynchronous network tickets.
//!
//! The guest receives only a ticket handle. Rust validates the resolved URL
//! before starting I/O, bounds request and response bodies, and reads one
//! completed body before discarding the native operation. The JavaScript lane
//! polls on the actor tick and receives receipts instead of running its own
//! setTimeout polling loop.
use alloc::{rc::Rc, string::{String, ToString}, vec::Vec};
use core::cell::RefCell;

use super::{DomResult, Gateway, failure};
use serde_json::{Value, json};
use url::Url;

use crate::execution::{Duration, Instant};

const MAX_FETCHES: usize = 8;
const MAX_REQUESTS: usize = 64;
const MAX_REQUEST_BODY: usize = 1024 * 1024;
const MAX_RESPONSE_BODY: usize = 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) type SharedFetch = Rc<RefCell<FetchState>>;

#[derive(Default)]
pub(crate) struct FetchState {
    tickets: Vec<Ticket>,
    requests: usize,
    fetch: crate::fetch::Client,
}

struct Ticket {
    handle: u32,
    operation: u32,
    url: String,
    json_response: bool,
    deadline: Instant,
}

impl FetchState {
    pub(super) fn close(&mut self) {
        for ticket in self.tickets.drain(..) {
            let _ = self.fetch.discard(ticket.operation);
        }
    }

    fn ticket(&self, handle: u32) -> Option<&Ticket> {
        self.tickets.iter().find(|ticket| ticket.handle == handle)
    }

    fn remove(&mut self, handle: u32) -> Option<Ticket> {
        let index = self
            .tickets
            .iter()
            .position(|ticket| ticket.handle == handle)?;
        Some(self.tickets.remove(index))
    }
}

pub(super) fn start(gateway: &mut Gateway, method: &str, url: &str, body: &str) -> DomResult<Value> {
    let page_url = gateway.page_url.clone();
    start_fetch(&mut gateway.fetch.borrow_mut(), &page_url, method, url, body)
}

fn start_fetch(
    fetch: &mut FetchState,
    page_url: &str,
    method: &str,
    url: &str,
    body: &str,
) -> DomResult<Value> {
    if fetch.requests >= MAX_REQUESTS {
        return Err(failure(
            "QuotaExceededError",
            "Page fetch request budget exceeded",
        ));
    }
    if fetch.tickets.len() >= MAX_FETCHES {
        return Err(failure(
            "QuotaExceededError",
            "Too many active page fetches",
        ));
    }
    let page = Url::parse(page_url)
        .map_err(|_| failure("SecurityError", "Page origin is unavailable"))?;
    let target = Url::parse(url)
        .map_err(|_| failure("TypeError", "fetch requires an absolute HTTP(S) URL"))?;
    if !matches!(target.scheme(), "http" | "https")
        || !same_origin(&page, &target)
        || !target.username().is_empty()
        || target.password().is_some()
    {
        return Err(failure(
            "SecurityError",
            "fetch is limited to the page's HTTP(S) origin",
        ));
    }
    let method = method.to_ascii_uppercase();
    let (operation, json_response) = match method.as_str() {
        "GET" if body.is_empty() => (fetch.fetch.get(target.as_str()), false),
        "POST" => {
            if body.is_empty() || body.len() > MAX_REQUEST_BODY {
                return Err(failure(
                    "QuotaExceededError",
                    "POST body exceeds the bounded fetch request budget",
                ));
            }
            if serde_json::from_str::<Value>(body).is_err() {
                return Err(failure(
                    "NotSupportedError",
                    "Page POST currently requires a JSON body",
                ));
            }
            (fetch.fetch.post_json(target.as_str(), body), true)
        }
        "GET" => {
            return Err(failure(
                "TypeError",
                "GET cannot carry a request body",
            ));
        }
        _ => {
            return Err(failure(
                "NotSupportedError",
                "Page fetch admits GET and JSON POST only",
            ));
        }
    };
    let operation = operation.map_err(|code| {
        failure(
            "NetworkError",
            alloc::format!("Network request could not start: {code}"),
        )
    })?;
    fetch.requests += 1;
    let handle = fetch.requests as u32;
    fetch.tickets.push(Ticket {
        handle,
        operation,
        url: target.to_string(),
        json_response,
        deadline: Instant::now() + FETCH_TIMEOUT,
    });
    Ok(json!(handle))
}

pub(super) fn poll_tickets(fetch: &mut FetchState, now: Instant) -> Vec<Value> {
    let handles: Vec<u32> = fetch
        .tickets
        .iter()
        .map(|ticket| ticket.handle)
        .collect();
    let mut receipts = Vec::new();
    for handle in handles {
        if let Some(receipt) = settle(fetch, handle, now) {
            receipts.push(receipt);
        }
    }
    receipts
}

fn settle(fetch: &mut FetchState, handle: u32, now: Instant) -> Option<Value> {
    let (operation, json_response, deadline, url) = {
        let ticket = fetch.ticket(handle)?;
        (
            ticket.operation,
            ticket.json_response,
            ticket.deadline,
            ticket.url.clone(),
        )
    };
    match fetch.fetch.result_len(operation) {
        Err(-8) => {
            if now < deadline {
                return None;
            }
            fetch.remove(handle);
            let _ = fetch.fetch.discard(operation);
            return Some(receipt_error(handle, "Page fetch timed out"));
        }
        Err(code) => {
            fetch.remove(handle);
            let _ = fetch.fetch.discard(operation);
            return Some(receipt_error(
                handle,
                &alloc::format!("Network request failed: {code}"),
            ));
        }
        Ok(length) if length > MAX_RESPONSE_BODY => {
            fetch.remove(handle);
            let _ = fetch.fetch.discard(operation);
            return Some(receipt_error(
                handle,
                "Response exceeds the 1 MiB page fetch budget",
            ));
        }
        Ok(_) => {}
    }
    fetch.remove(handle);
    let status = fetch.fetch.status(operation).unwrap_or(200);
    let response_content_type = fetch.fetch.content_type(operation).unwrap_or_default();
    let final_url = fetch.fetch.final_url(operation).unwrap_or(url);
    let bytes = fetch.fetch.read(operation);
    let _ = fetch.fetch.discard(operation);
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(code) => {
            return Some(receipt_error(
                handle,
                &alloc::format!("Network response could not be read: {code}"),
            ));
        }
    };
    let body = String::from_utf8_lossy(&bytes).into_owned();
    let content_type = if !response_content_type.is_empty() {
        response_content_type
    } else if json_response
        || body.trim_start().starts_with('{')
        || body.trim_start().starts_with('[')
    {
        String::from("application/json")
    } else {
        String::from("text/plain")
    };
    Some(json!({
        "kind": "__surf_fetch_receipt",
        "handle": handle,
        "transportOk": true,
        "ok": (200..300).contains(&status),
        "status": status,
        "statusText": if (200..300).contains(&status) { "OK" } else { "" },
        "url": final_url,
        "contentType": content_type,
        "body": body,
    }))
}

fn receipt_error(handle: u32, message: &str) -> Value {
    json!({
        "kind": "__surf_fetch_receipt",
        "handle": handle,
        "transportOk": false,
        "ok": false,
        "error": message,
    })
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}
