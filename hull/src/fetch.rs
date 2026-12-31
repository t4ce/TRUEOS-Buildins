//! Hull's bounded in-memory fetch facade. Trauma owns the socket and returns
//! status, final URL, content type and body through a per-run reply token.

#[cfg(target_os = "trueos")]
use alloc::{boxed::Box, format, string::String, vec, vec::Vec};
#[cfg(target_os = "trueos")]
use core::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll, Waker},
};

#[cfg(target_os = "trueos")]
const FETCH_PATH: &[u8] = b"vFile:hulldownloads/fetch";
#[cfg(target_os = "trueos")]
const MAX_URL: usize = 4096;
#[cfg(target_os = "trueos")]
const MAX_REFERRER: usize = 4096;
#[cfg(target_os = "trueos")]
const MAX_REQUEST_BODY: usize = 1024 * 1024;

#[cfg(not(target_os = "trueos"))]
use alloc::{string::String, vec::Vec};
#[cfg(not(target_os = "trueos"))]
#[derive(Default)]
pub(super) struct Client;

#[cfg(target_os = "trueos")]
#[derive(Default)]
pub(super) struct Client {
    next_handle: u32,
    operations: Vec<Operation>,
}

#[cfg(target_os = "trueos")]
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "trueos")]
struct Operation {
    handle: u32,
    token: u64,
    stage: Stage,
}

#[cfg(target_os = "trueos")]
enum Stage {
    Submitting(Pin<Box<dyn Future<Output = Result<(), i32>>>>),
    Awaiting(Option<Pin<Box<dyn Future<Output = Result<Vec<u8>, i32>>>>>),
    Ready(Result<Reply, i32>),
}

#[cfg(target_os = "trueos")]
#[derive(Clone)]
struct Reply {
    status: u16,
    url: String,
    content_type: String,
    body: Vec<u8>,
}

#[cfg(target_os = "trueos")]
impl Client {
    fn start(
        &mut self,
        method: u8,
        document: bool,
        url: &str,
        referrer: Option<&str>,
        body: &[u8],
    ) -> Result<u32, i32> {
        if self.operations.len() >= 64
            || url.is_empty()
            || url.len() > MAX_URL
            || referrer.is_some_and(|value| value.len() > MAX_REFERRER)
            || body.len() > MAX_REQUEST_BODY
            || (method == 1 && !body.is_empty())
            || (method == 2 && body.is_empty())
            || (document && method != 1)
        {
            return Err(-4);
        }
        self.next_handle = self.next_handle.wrapping_add(1).max(1);
        let handle = self.next_handle;
        let token = loop {
            let value = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
            if value != 0 {
                break value;
            }
        };
        let referrer = referrer.unwrap_or("");
        let mut payload = Vec::with_capacity(18 + url.len() + referrer.len() + body.len());
        payload.extend_from_slice(&token.to_le_bytes());
        payload.push(method);
        payload.push(u8::from(document));
        payload.extend_from_slice(&(url.len() as u16).to_le_bytes());
        payload.extend_from_slice(&(referrer.len() as u16).to_le_bytes());
        payload.extend_from_slice(&(body.len() as u32).to_le_bytes());
        payload.extend_from_slice(url.as_bytes());
        payload.extend_from_slice(referrer.as_bytes());
        payload.extend_from_slice(body);
        let future =
            Box::pin(async move { trueos::async_fs::write_file(FETCH_PATH, &payload).await });
        self.operations.push(Operation {
            handle,
            token,
            stage: Stage::Submitting(future),
        });
        Ok(handle)
    }

    pub fn get(&mut self, url: &str) -> Result<u32, i32> {
        self.start(1, false, url, None, &[])
    }

    pub fn get_document(&mut self, url: &str) -> Result<u32, i32> {
        self.start(1, true, url, None, &[])
    }

    pub fn get_with_referrer(&mut self, url: &str, referrer: &str) -> Result<u32, i32> {
        self.start(1, false, url, Some(referrer), &[])
    }

    pub fn post_json(&mut self, url: &str, body: &str) -> Result<u32, i32> {
        self.start(2, false, url, None, body.as_bytes())
    }

    fn poll(&mut self, handle: u32) -> bool {
        let Some(index) = self
            .operations
            .iter()
            .position(|operation| operation.handle == handle)
        else {
            return false;
        };
        let operation = &mut self.operations[index];
        if let Stage::Submitting(future) = &mut operation.stage {
            match future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            {
                Poll::Pending => return false,
                Poll::Ready(Ok(())) => operation.stage = Stage::Awaiting(None),
                Poll::Ready(Err(code)) => {
                    let result = Err(code);
                    operation.stage = Stage::Ready(result);
                    return true;
                }
            }
        }
        if let Stage::Awaiting(pending) = &mut operation.stage {
            let future = pending.get_or_insert_with(|| {
                let path = format!("vFile:hulldownloads/reply/{}", operation.token);
                Box::pin(async move { trueos::async_fs::read_file(path.as_bytes()).await })
            });
            match future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            {
                Poll::Pending => return false,
                Poll::Ready(Ok(bytes)) if bytes == b"W" => {
                    *pending = None;
                    return false;
                }
                Poll::Ready(Ok(bytes)) => {
                    let result = decode_reply(&bytes);
                    operation.stage = Stage::Ready(result);
                    return true;
                }
                Poll::Ready(Err(code)) => {
                    let result = Err(code);
                    operation.stage = Stage::Ready(result);
                    return true;
                }
            }
        }
        matches!(operation.stage, Stage::Ready(_))
    }

    pub fn result_len(&mut self, handle: u32) -> Result<usize, i32> {
        if !self.poll(handle) {
            return Err(-8);
        }
        match self
            .operations
            .iter()
            .find(|operation| operation.handle == handle)
        {
            Some(Operation {
                stage: Stage::Ready(Ok(reply)),
                ..
            }) => Ok(reply.body.len()),
            Some(Operation {
                stage: Stage::Ready(Err(code)),
                ..
            }) => Err(*code),
            _ => Err(-8),
        }
    }

    pub fn status(&mut self, handle: u32) -> Result<u16, i32> {
        self.metadata(handle).map(|reply| reply.status)
    }

    pub fn final_url(&mut self, handle: u32) -> Result<String, i32> {
        self.metadata(handle).map(|reply| reply.url.clone())
    }

    pub fn content_type(&mut self, handle: u32) -> Result<String, i32> {
        self.metadata(handle)
            .map(|reply| reply.content_type.clone())
    }

    pub fn read(&mut self, handle: u32) -> Result<Vec<u8>, i32> {
        if !self.poll(handle) {
            return Err(-8);
        }
        let position = self
            .operations
            .iter()
            .position(|operation| operation.handle == handle)
            .ok_or(-8)?;
        match &self.operations[position].stage {
            Stage::Ready(Ok(_)) => {
                let Stage::Ready(Ok(reply)) = self.operations.remove(position).stage else {
                    unreachable!()
                };
                Ok(reply.body)
            }
            Stage::Ready(Err(code)) => Err(*code),
            _ => Err(-8),
        }
    }

    pub fn discard(&mut self, handle: u32) -> i32 {
        if let Some(position) = self
            .operations
            .iter()
            .position(|operation| operation.handle == handle)
        {
            self.operations.remove(position);
        }
        0
    }

    pub fn close(&mut self) {
        self.operations.clear();
    }

    fn metadata(&mut self, handle: u32) -> Result<&Reply, i32> {
        if !self.poll(handle) {
            return Err(-8);
        }
        match self
            .operations
            .iter()
            .find(|operation| operation.handle == handle)
        {
            Some(Operation {
                stage: Stage::Ready(Ok(reply)),
                ..
            }) => Ok(reply),
            Some(Operation {
                stage: Stage::Ready(Err(code)),
                ..
            }) => Err(*code),
            _ => Err(-8),
        }
    }
}

#[cfg(target_os = "trueos")]
fn decode_reply(bytes: &[u8]) -> Result<Reply, i32> {
    if bytes.len() < 18 || &bytes[..4] != b"HFR1" || bytes[5] != 0 {
        return Err(-12);
    }
    let kind = bytes[4];
    let url_len = usize::from(u16::from_le_bytes(bytes[6..8].try_into().map_err(|_| -12)?));
    let content_type_len = usize::from(u16::from_le_bytes(
        bytes[8..10].try_into().map_err(|_| -12)?,
    ));
    let body_len = u32::from_le_bytes(bytes[10..14].try_into().map_err(|_| -12)?) as usize;
    let status_or_code = i32::from_le_bytes(bytes[14..18].try_into().map_err(|_| -12)?);
    let expected = 18usize
        .checked_add(url_len)
        .and_then(|len| len.checked_add(content_type_len))
        .and_then(|len| len.checked_add(body_len))
        .ok_or(-12)?;
    if expected != bytes.len() || body_len > 4 * 1024 * 1024 {
        return Err(-12);
    }
    match kind {
        0 if url_len == 0 && content_type_len == 0 && body_len == 0 && status_or_code < 0 => {
            Err(status_or_code)
        }
        1 => Ok(Reply {
            status: status_or_code.try_into().map_err(|_| -12)?,
            url: String::from_utf8(bytes[18..18 + url_len].to_vec()).map_err(|_| -12)?,
            content_type: String::from_utf8(
                bytes[18 + url_len..18 + url_len + content_type_len].to_vec(),
            )
            .map_err(|_| -12)?,
            body: bytes[18 + url_len + content_type_len..].to_vec(),
        }),
        _ => Err(-12),
    }
}

#[cfg(not(target_os = "trueos"))]
impl Client {
    pub fn get(&mut self, url: &str) -> Result<u32, i32> {
        trueos::netfs::fetch_bytes_happy_eyeballs(url.as_bytes())
    }
    pub fn get_document(&mut self, url: &str) -> Result<u32, i32> {
        trueos::netfs::fetch_bytes_happy_eyeballs(url.as_bytes())
    }
    pub fn get_with_referrer(&mut self, url: &str, referrer: &str) -> Result<u32, i32> {
        trueos::netfs::fetch_bytes_with_referrer(url.as_bytes(), referrer.as_bytes())
    }
    pub fn post_json(&mut self, url: &str, body: &str) -> Result<u32, i32> {
        trueos::netfs::fetch_post_json_bytes(url.as_bytes(), body.as_bytes(), None)
    }
    pub fn result_len(&mut self, handle: u32) -> Result<usize, i32> {
        trueos::netfs::fetch_bytes_result_len(handle)
    }
    pub fn status(&mut self, _handle: u32) -> Result<u16, i32> {
        Ok(200)
    }
    pub fn final_url(&mut self, handle: u32) -> Result<String, i32> {
        trueos::netfs::fetch_bytes_final_url(handle)
    }
    pub fn content_type(&mut self, _handle: u32) -> Result<String, i32> {
        Ok(String::new())
    }
    pub fn read(&mut self, handle: u32) -> Result<Vec<u8>, i32> {
        trueos::netfs::fetch_bytes_read(handle)
    }
    pub fn discard(&mut self, handle: u32) -> i32 {
        trueos::netfs::fetch_bytes_discard(handle)
    }
    pub fn close(&mut self) {}
}
