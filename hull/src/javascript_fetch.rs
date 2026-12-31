//! Same-origin page fetch over Hull's bounded asynchronous network tickets.
//!
//! The guest receives only a ticket handle. Rust validates the resolved URL
//! before starting I/O, bounds request and response bodies, and reads one
//! completed body before discarding the native operation.
use alloc::{borrow::ToOwned, string::{String, ToString}, vec::Vec};

use super::{DomResult, Gateway, failure};
use serde_json::{Value, json};
use url::Url;

const MAX_FETCHES: usize = 8;
const MAX_REQUESTS: usize = 64;
const MAX_REQUEST_BODY: usize = 1024 * 1024;
const MAX_RESPONSE_BODY: usize = 1024 * 1024;

#[derive(Default)]
pub(super) struct FetchState {
    tickets: Vec<Ticket>,
    requests: usize,
    fetch: crate::fetch::Client,
}

struct Ticket {
    handle: u32,
    operation: u32,
    url: String,
    json_response: bool,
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
    if gateway.fetch.requests >= MAX_REQUESTS {
        return Err(failure(
            "QuotaExceededError",
            "Page fetch request budget exceeded",
        ));
    }
    if gateway.fetch.tickets.len() >= MAX_FETCHES {
        return Err(failure("QuotaExceededError", "Too many active page fetches"));
    }
    let page = Url::parse(&gateway.page_url)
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
        "GET" if body.is_empty() => (
            gateway.fetch.fetch.get(target.as_str()),
            false,
        ),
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
            (
                gateway.fetch.fetch.post_json(target.as_str(), body),
                true,
            )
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
    gateway.fetch.requests += 1;
    let handle = gateway.fetch.requests as u32;
    gateway.fetch.tickets.push(Ticket {
        handle,
        operation,
        url: target.to_string(),
        json_response,
    });
    Ok(json!(handle))
}

pub(super) fn poll(gateway: &mut Gateway, handle: u32) -> DomResult<Value> {
    let Some(ticket) = gateway.fetch.ticket(handle) else {
        return Ok(json!({"ok":false,"error":"fetch handle is no longer active"}));
    };
    match gateway.fetch.fetch.result_len(ticket.operation) {
        Err(-8) => return Ok(json!({"pending":true})),
        Err(code) => {
            let ticket = gateway.fetch.remove(handle).expect("ticket disappeared");
            let _ = gateway.fetch.fetch.discard(ticket.operation);
            return Ok(json!({"ok":false,"error":alloc::format!("Network request failed: {code}")}));
        }
        Ok(length) if length > MAX_RESPONSE_BODY => {
            let ticket = gateway.fetch.remove(handle).expect("ticket disappeared");
            let _ = gateway.fetch.fetch.discard(ticket.operation);
            return Ok(json!({"ok":false,"error":"Response exceeds the 1 MiB page fetch budget"}));
        }
        Ok(_) => {}
    }
    let ticket = gateway.fetch.remove(handle).expect("ticket disappeared");
    let status = gateway.fetch.fetch.status(ticket.operation).unwrap_or(200);
    let response_content_type = gateway.fetch.fetch.content_type(ticket.operation).unwrap_or_default();
    let final_url = gateway.fetch.fetch.final_url(ticket.operation).unwrap_or(ticket.url);
    let bytes = gateway.fetch.fetch.read(ticket.operation);
    let _ = gateway.fetch.fetch.discard(ticket.operation);
    let bytes = bytes.map_err(|code| {
        failure(
            "NetworkError",
            alloc::format!("Network response could not be read: {code}"),
        )
    })?;
    let body = String::from_utf8_lossy(&bytes).into_owned();
    let content_type = if !response_content_type.is_empty() {
        response_content_type
    } else if ticket.json_response
        || body.trim_start().starts_with('{')
        || body.trim_start().starts_with('[')
    {
        "application/json".to_owned()
    } else {
        "text/plain".to_owned()
    };
    Ok(json!({
        "ok":true,
        "ok": (200..300).contains(&status),
        "status":status,
        "statusText": if (200..300).contains(&status) { "OK" } else { "" },
        "url":final_url,
        "contentType":content_type,
        "body":body,
    }))
}

pub(super) fn cancel(gateway: &mut Gateway, handle: u32) -> Value {
    if let Some(ticket) = gateway.fetch.remove(handle) {
        let _ = gateway.fetch.fetch.discard(ticket.operation);
    }
    Value::Null
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}
