//! Headless, incremental Hull download worker. The kernel owns queue admission,
//! generation authentication, crash recovery, and atomic drained retirement.
use alloc::string::{String, ToString};

/// Shared disk-relative location for Hull downloads and resume checkpoints.
pub const DOWNLOAD_DIRECTORY: &str = "common/hulldownloads";

/// Recognize a worker launch without acquiring an interactive terminal lease.
/// An explicit malformed worker directive fails closed instead of opening UI.
pub fn launch_generation(script: &[u8]) -> Result<Option<u64>, String> {
    let script =
        core::str::from_utf8(script).map_err(|_| "launch script is not UTF-8".to_string())?;
    let mut generation = None;
    for line in script.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("download-worker") {
            continue;
        }
        if generation.is_some() {
            return Err("duplicate download-worker directive".to_string());
        }
        let value = words
            .next()
            .ok_or_else(|| "missing worker generation".to_string())?;
        if !value.bytes().all(|b| b.is_ascii_digit()) || words.next().is_some() {
            return Err("invalid worker generation".to_string());
        }
        let value: u64 = value
            .parse()
            .map_err(|_| "invalid worker generation".to_string())?;
        if value == 0 {
            return Err("invalid worker generation".to_string());
        }
        generation = Some(value);
    }
    Ok(generation)
}

#[cfg(any(target_os = "trueos", target_os = "zkvm"))]
pub use executor::run;

#[cfg(any(target_os = "trueos", target_os = "zkvm", test))]
mod executor {
    use super::*;
    use crate::{
        checkpoint::fingerprint,
        download::{Download, Status},
        transport,
    };
    use alloc::{
        collections::{BTreeSet, VecDeque},
        format,
        string::{String, ToString},
        vec::Vec,
    };
    use core::{future::Future, time::Duration};
    use futures_util::{
        future::{select, Either},
        stream::FuturesUnordered,
        StreamExt,
    };

    const CAPACITY: usize = 32;
    const POLL_INTERVAL: Duration = Duration::from_millis(25);

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum JobKind {
        Download,
        Received,
        Fetch,
    }

    struct Job {
        id: u64,
        payload: Vec<u8>,
        kind: JobKind,
    }
    enum Message {
        Drained,
        Wait,
        Job(Job),
    }
    fn decode(bytes: Vec<u8>) -> Result<Message, String> {
        match bytes.as_slice() {
            b"D" => Ok(Message::Drained),
            b"W" => Ok(Message::Wait),
            [kind @ (b'J' | b'P' | b'F'), rest @ ..] if rest.len() >= 8 => {
                let id = u64::from_le_bytes(rest[..8].try_into().expect("job id length"));
                if id == 0 {
                    return Err("invalid broker job id".to_string());
                }
                Ok(Message::Job(Job {
                    id,
                    payload: rest[8..].to_vec(),
                    kind: match kind {
                        b'J' => JobKind::Download,
                        b'P' => JobKind::Received,
                        b'F' => JobKind::Fetch,
                        _ => unreachable!(),
                    },
                }))
            }
            _ => Err("invalid download broker response".to_string()),
        }
    }

    fn planned(job: Job) -> Result<Planned, String> {
        if job.kind == JobKind::Fetch {
            return Err("fetch job is not a file download".to_string());
        }
        let separator = job
            .payload
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| "missing filename separator".to_string())?;
        let (url, mut hint) = (&job.payload[..separator], &job.payload[separator + 1..]);
        let received = if job.kind == JobKind::Received {
            let split = hint
                .iter()
                .position(|byte| *byte == 0)
                .ok_or_else(|| "missing received-body separator".to_string())?;
            let body = hint[split + 1..].to_vec();
            if body.len() > 4 * 1024 * 1024 {
                return Err("received body too large".to_string());
            }
            hint = &hint[..split];
            Some(body)
        } else {
            None
        };
        let text = core::str::from_utf8(url).map_err(|_| "job URL is not UTF-8".to_string())?;
        let hint =
            core::str::from_utf8(hint).map_err(|_| "filename hint is not UTF-8".to_string())?;
        let mut url =
            crate::transport::Url::parse(text).map_err(|_| "invalid download URL".to_string())?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err("worker only accepts HTTP(S) URLs".to_string());
        }
        url.set_fragment(None);
        let suggested = if hint.is_empty() {
            url.path_segments()
                .and_then(|mut segments| segments.next_back())
                .unwrap_or("")
        } else {
            hint
        };
        let name = safe_name(suggested, &url);
        let download = Download::builder()
            .url(url)
            .map_err(|e| e.to_string())?
            .filename_override(name.clone())
            .build();
        Ok(Planned {
            id: job.id,
            name,
            download,
            received,
        })
    }

    struct FetchRequest {
        method: transport::Method,
        url: transport::Url,
        referrer: Option<String>,
        body: Option<Vec<u8>>,
        document: bool,
    }

    fn fetch_request(job: Job) -> Result<FetchRequest, String> {
        if job.kind != JobKind::Fetch || job.payload.len() < 18 {
            return Err("invalid fetch job".to_string());
        }
        let method = match job.payload[8] {
            1 => transport::Method::GET,
            2 => transport::Method::POST,
            _ => return Err("invalid fetch method".to_string()),
        };
        let document = match job.payload[9] {
            0 => false,
            1 => true,
            _ => return Err("invalid fetch document flag".to_string()),
        };
        let url_len = usize::from(u16::from_le_bytes(
            job.payload[10..12].try_into().expect("fetch URL length"),
        ));
        let referrer_len = usize::from(u16::from_le_bytes(
            job.payload[12..14]
                .try_into()
                .expect("fetch referrer length"),
        ));
        let body_len = u32::from_le_bytes(
            job.payload[14..18]
                .try_into()
                .expect("fetch body length"),
        ) as usize;
        let expected = 18usize
            .checked_add(url_len)
            .and_then(|len| len.checked_add(referrer_len))
            .and_then(|len| len.checked_add(body_len))
            .ok_or_else(|| "fetch lengths overflow".to_string())?;
        if expected != job.payload.len()
            || url_len == 0
            || referrer_len > 4096
            || body_len > 1024 * 1024
            || (method == transport::Method::GET && body_len != 0)
            || (method == transport::Method::POST && body_len == 0)
            || (document && method != transport::Method::GET)
        {
            return Err("invalid fetch frame lengths".to_string());
        }
        let url = core::str::from_utf8(&job.payload[18..18 + url_len])
            .map_err(|_| "fetch URL is not UTF-8".to_string())?;
        let url = transport::Url::parse(url).map_err(|_| "invalid fetch URL".to_string())?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err("worker only accepts HTTP(S) fetch URLs".to_string());
        }
        let referrer = if referrer_len == 0 {
            None
        } else {
            Some(
                core::str::from_utf8(
                    &job.payload[18 + url_len..18 + url_len + referrer_len],
                )
                .map_err(|_| "fetch referrer is not UTF-8".to_string())?
                .to_string(),
            )
        };
        let body = (body_len != 0).then(|| job.payload[18 + url_len + referrer_len..].to_vec());
        Ok(FetchRequest {
            method,
            url,
            referrer,
            body,
            document,
        })
    }

    const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
    const FETCH_BODY_LIMIT: usize = 4 * 1024 * 1024;

    fn reply_failure(code: i32) -> Vec<u8> {
        let mut reply = Vec::with_capacity(18);
        reply.extend_from_slice(b"HFR1");
        reply.push(0);
        reply.push(0);
        reply.extend_from_slice(&0u16.to_le_bytes());
        reply.extend_from_slice(&0u16.to_le_bytes());
        reply.extend_from_slice(&0u32.to_le_bytes());
        reply.extend_from_slice(&code.to_le_bytes());
        reply
    }

    fn reply_response(status: u16, url: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
        let mut reply = Vec::with_capacity(18 + url.len() + content_type.len() + body.len());
        reply.extend_from_slice(b"HFR1");
        reply.push(1);
        reply.push(0);
        reply.extend_from_slice(&(url.len() as u16).to_le_bytes());
        reply.extend_from_slice(&(content_type.len() as u16).to_le_bytes());
        reply.extend_from_slice(&(body.len() as u32).to_le_bytes());
        reply.extend_from_slice(&i32::from(status).to_le_bytes());
        reply.extend_from_slice(url.as_bytes());
        reply.extend_from_slice(content_type.as_bytes());
        reply.extend_from_slice(body);
        reply
    }

    fn fetch_default_headers() -> transport::HeaderMap {
        let mut headers = transport::HeaderMap::new();
        headers.insert(
            transport::header::ACCEPT,
            transport::header::HeaderValue::from_static("*/*"),
        );
        headers.insert(
            transport::header::USER_AGENT,
            transport::header::HeaderValue::from_static("TRUEOS Hull fetch/1"),
        );
        headers.insert(
            transport::header::ACCEPT_ENCODING,
            transport::header::HeaderValue::from_static("identity"),
        );
        headers
    }

    fn fetch_client() -> transport::Client {
        #[cfg(target_os = "trueos")]
        {
            transport::Client::new(fetch_default_headers(), 1)
        }
        #[cfg(not(target_os = "trueos"))]
        {
            let client = reqwest::Client::builder()
                .default_headers(fetch_default_headers())
                .build()
                .expect("fetch client configuration");
            reqwest_middleware::ClientBuilder::new(client).build()
        }
    }

    fn fetch_request_headers(request: &FetchRequest) -> Result<transport::HeaderMap, i32> {
        let mut headers = transport::HeaderMap::new();
        if request.document {
            headers.insert(
                transport::header::ACCEPT,
                transport::header::HeaderValue::from_static(
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                ),
            );
        }
        if let Some(referrer) = request.referrer.as_deref() {
            let Ok(value) = transport::header::HeaderValue::from_str(referrer) else {
                return Err(-4);
            };
            headers.insert(transport::header::REFERER, value);
        }
        if request.method == transport::Method::POST {
            headers.insert(
                transport::header::CONTENT_TYPE,
                transport::header::HeaderValue::from_static("application/json"),
            );
        }
        Ok(headers)
    }

    async fn fetch_in_memory(request: FetchRequest, client: &transport::Client) -> Vec<u8> {
        let headers = match fetch_request_headers(&request) {
            Ok(headers) => headers,
            Err(code) => return reply_failure(code),
        };
        let exchange = async {
            let response = transport::send_with_body(
                client,
                request.method,
                request.url,
                headers,
                request.body,
            )
            .await
            .map_err(|_| -12)?;
            let status = response.status().as_u16();
            let url = response.url().as_str().to_string();
            if url.len() > 65_535 {
                return Err(-7);
            }
            let content_type = response
                .headers()
                .get(transport::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_string();
            if content_type.len() > 1024 {
                return Err(-7);
            }
            let mut body = Vec::new();
            let mut stream = alloc::boxed::Box::pin(response.bytes_stream());
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| -12)?;
                if chunk.len() > FETCH_BODY_LIMIT.saturating_sub(body.len()) {
                    return Err(-7);
                }
                if body.try_reserve(chunk.len()).is_err() {
                    return Err(-3);
                }
                body.extend_from_slice(&chunk);
            }
            Ok((status, url, content_type, body))
        };
        match tokio::time::timeout(FETCH_TIMEOUT, exchange).await {
            Err(_) => reply_failure(-14),
            Ok(Err(code)) => reply_failure(code),
            Ok(Ok((status, url, content_type, body))) => {
                reply_response(status, &url, &content_type, &body)
            }
        }
    }

    fn safe_name(hint: &str, url: &crate::transport::Url) -> String {
        // Treat either platform's separators as untrusted input. The restricted
        // ASCII alphabet excludes drive prefixes, control characters and devices.
        let basename = hint.rsplit(['/', '\\']).next().unwrap_or("");
        let mut name: String = basename
            .chars()
            .take(120)
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        if name.trim_matches('.').is_empty() {
            name = "download".to_string();
        }
        let hash = fingerprint(url);
        // Keep the extension useful while disambiguating all URLs on every run,
        // not only collisions currently visible inside one worker generation.
        match name.rsplit_once('.').filter(|(stem, extension)| {
            !stem.is_empty()
                && !extension.is_empty()
                && extension.len() <= 16
                && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }) {
            Some((stem, extension)) => format!("{stem}--{hash}.{extension}"),
            None => format!("{name}--{hash}"),
        }
    }
    struct Planned {
        id: u64,
        name: String,
        download: Download,
        received: Option<Vec<u8>>,
    }
    struct Completion {
        id: u64,
        name: Option<String>,
        outcome: Outcome,
    }
    enum Outcome {
        Download(Status),
        Fetch(Vec<u8>),
    }
    trait Broker {
        async fn next(&mut self) -> Result<Vec<u8>, String>;
        async fn reply(&mut self, id: u64, bytes: &[u8]) -> Result<(), String>;
        async fn done(&mut self, id: u64) -> Result<(), String>;
    }

    enum Running<D, F> {
        Download(core::pin::Pin<alloc::boxed::Box<D>>),
        Fetch(core::pin::Pin<alloc::boxed::Box<F>>),
    }
    impl<D, F> Future for Running<D, F>
    where
        D: Future<Output = Completion>,
        F: Future<Output = Completion>,
    {
        type Output = Completion;
        fn poll(
            self: core::pin::Pin<&mut Self>,
            cx: &mut core::task::Context<'_>,
        ) -> core::task::Poll<Self::Output> {
            match self.get_mut() {
                Self::Download(future) => future.as_mut().poll(cx),
                Self::Fetch(future) => future.as_mut().poll(cx),
            }
        }
    }

    // Drive active transfers while broker I/O is pending. A queue read may have
    // atomically claimed a job, so it must never be cancelled by a winning download.
    async fn alongside<F, R>(
        io: F,
        running: &mut FuturesUnordered<R>,
    ) -> (F::Output, Vec<Completion>)
    where
        F: Future,
        R: Future<Output = Completion>,
    {
        let mut io = alloc::boxed::Box::pin(io);
        let mut completed = Vec::new();
        loop {
            if running.is_empty() {
                return (io.await, completed);
            }
            match select(io, running.next()).await {
                Either::Left((result, _)) => return (result, completed),
                Either::Right((Some(result), pending_io)) => {
                    completed.push(result);
                    io = pending_io;
                }
                Either::Right((None, pending_io)) => {
                    io = pending_io;
                }
            }
        }
    }

    async fn execute<B, A, DF, G, FF>(
        broker: &mut B,
        mut action: A,
        mut fetch_action: G,
    ) -> Result<(), String>
    where
        B: Broker,
        A: FnMut(Download, Option<Vec<u8>>) -> DF,
        DF: Future<Output = Status>,
        G: FnMut(FetchRequest, &transport::Client) -> FF,
        FF: Future<Output = Vec<u8>>,
    {
        let fetch_client = fetch_client();
        let mut running = FuturesUnordered::new();
        let mut pending: VecDeque<Planned> = VecDeque::new();
        let mut completed: VecDeque<Completion> = VecDeque::new();
        let mut names = BTreeSet::new();
        let mut claimed = BTreeSet::new();
        loop {
            // Acknowledgments are terminal for successful and failed transfers.
            // Retry after a crashed worker is the kernel observer's responsibility.
            while let Some(job) = completed.pop_front() {
                let (result, mut more) = match &job.outcome {
                    Outcome::Fetch(bytes) => {
                        let (result, more) = alongside(broker.reply(job.id, bytes), &mut running).await;
                        (result, more)
                    }
                    Outcome::Download(_) => (Ok(()), Vec::new()),
                };
                result?;
                match &job.outcome {
                    Outcome::Fetch(_) => println!("Trauma: returned in-memory fetch {}", job.id),
                    Outcome::Download(Status::Success) => {
                        println!("Trauma: completed download {}", job.id)
                    }
                    Outcome::Download(Status::Skipped(_)) => {
                        println!("Trauma: download {} already saved and verified", job.id)
                    }
                    Outcome::Download(Status::Fail(error)) => {
                        println!("Trauma: failed download {}: {error}", job.id)
                    }
                    Outcome::Download(Status::NotStarted) => {
                        println!("Trauma: failed download {}: transfer did not start", job.id)
                    }
                }
                let (ack, trailing) = alongside(broker.done(job.id), &mut running).await;
                ack?;
                more.extend(trailing);
                completed.extend(more);
                claimed.remove(&job.id);
                if let Some(name) = job.name {
                    names.remove(&name);
                }
            }
            for _ in 0..pending.len() {
                let job = pending.pop_front().expect("pending length");
                if names.insert(job.name.clone()) {
                    let future = action(job.download, job.received);
                    running.push(Running::Download(alloc::boxed::Box::pin(async move {
                        let outcome = future.await;
                        Completion {
                            id: job.id,
                            name: Some(job.name),
                            outcome: Outcome::Download(outcome),
                        }
                    })));
                } else {
                    pending.push_back(job);
                }
            }
            if claimed.len() < CAPACITY {
                let (response, finished) = alongside(broker.next(), &mut running).await;
                completed.extend(finished);
                match decode(response?)? {
                    Message::Drained => {
                        if claimed.is_empty() && pending.is_empty() && running.is_empty() {
                            println!("Trauma: download queue drained; worker retired");
                            return Ok(());
                        }
                        return Err("broker retired a generation with unfinished jobs".to_string());
                    }
                    Message::Wait => {
                        // W can also occur briefly before the launch observer binds
                        // the owner VM, including when no local transfer exists yet.
                        if completed.is_empty() {
                            let (_, finished) =
                                alongside(tokio::time::sleep(POLL_INTERVAL), &mut running).await;
                            completed.extend(finished);
                        }
                    }
                    Message::Job(job) => {
                        let id = job.id;
                        if !claimed.insert(id) {
                            return Err("broker repeated an in-flight job id".to_string());
                        }
                        if job.kind == JobKind::Fetch {
                            match fetch_request(job) {
                                Ok(job) => {
                                    println!("Trauma: accepted in-memory fetch {id}");
                                    let future = fetch_action(job, &fetch_client);
                                    running.push(Running::Fetch(alloc::boxed::Box::pin(async move {
                                        let reply = future.await;
                                        Completion {
                                            id,
                                            name: None,
                                            outcome: Outcome::Fetch(reply),
                                        }
                                    })));
                                }
                                Err(error) => {
                                    println!("Trauma: rejected fetch {id}: {error}");
                                    completed.push_back(Completion {
                                        id,
                                        name: None,
                                        outcome: Outcome::Fetch(reply_failure(-4)),
                                    });
                                }
                            }
                            continue;
                        }
                        match planned(job) {
                            Ok(job) => {
                                println!("Trauma: accepted download {id}: {}", job.name);
                                pending.push_back(job);
                            }
                            Err(error) => {
                                println!("Trauma: accepted download {id}");
                                completed.push_back(Completion {
                                    id,
                                    name: None,
                                    outcome: Outcome::Download(Status::Fail(error)),
                                });
                            }
                        }
                    }
                }
            } else {
                let job = running
                    .next()
                    .await
                    .ok_or_else(|| "blocked worker without an active transfer".to_string())?;
                completed.push_back(job);
            }
        }
    }

    /// Run an authenticated kernel worker generation without terminal ownership.
    #[cfg(any(target_os = "trueos", target_os = "zkvm"))]
    pub async fn run(generation: u64) -> Result<(), String> {
        use crate::downloader::Downloader;
        struct KernelBroker {
            next: String,
            reply: String,
            done: String,
        }
        impl Broker for KernelBroker {
            async fn next(&mut self) -> Result<Vec<u8>, String> {
                trueos::async_fs::read_file(self.next.as_bytes())
                    .await
                    .map_err(|e| format!("download queue read: {e:?}"))
            }
            async fn reply(&mut self, id: u64, bytes: &[u8]) -> Result<(), String> {
                let path = format!("{}/{id}", self.reply);
                loop {
                    match trueos::async_fs::write_file(path.as_bytes(), bytes).await {
                        Ok(()) => return Ok(()),
                        Err(-3) => tokio::time::sleep(POLL_INTERVAL).await,
                        Err(error) => return Err(format!("fetch reply: {error:?}")),
                    }
                }
            }
            async fn done(&mut self, id: u64) -> Result<(), String> {
                trueos::async_fs::write_file(self.done.as_bytes(), &id.to_le_bytes())
                    .await
                    .map_err(|e| format!("download acknowledgment: {e:?}"))
            }
        }
        let prepared = Downloader::builder()
            .directory(DOWNLOAD_DIRECTORY)
            .build()
            .prepare()
            .map_err(|e| e.to_string())?;
        println!("Trauma: Hull download worker {generation}; saving to {DOWNLOAD_DIRECTORY}");
        let mut broker = KernelBroker {
            next: format!("vFile:hulldownloads/next/{generation}"),
            reply: format!("vFile:hulldownloads/reply/{generation}"),
            done: format!("vFile:hulldownloads/done/{generation}"),
        };
        execute(
            &mut broker,
            |download, received| {
                let prepared = &prepared;
                async move {
                    if let Some(bytes) = received {
                        crate::downloader::Downloader::builder()
                            .directory(DOWNLOAD_DIRECTORY)
                            .build()
                            .save_received(&download, &bytes)
                            .await
                    } else {
                        prepared.download_one(&download).await.status().clone()
                    }
                }
            },
            |request, client| fetch_in_memory(request, client),
        )
        .await
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn received_body_is_saved_without_any_http_request() {
            use crate::{
                downloader::Downloader,
                test_support::{Directory, Server},
            };
            let server = Server::new(vec![]);
            let directory = Directory::new();
            let mut message = frame(1, &server.url, "archive.zip");
            message[0] = b'P';
            message.push(0);
            message.extend_from_slice(b"PK\x03\x04saved body");
            let Message::Job(job) = decode(message).unwrap() else {
                panic!()
            };
            let job = planned(job).unwrap();
            runtime().block_on(async {
                let downloader = Downloader::builder().directory(directory.path()).build();
                assert!(matches!(
                    downloader
                        .save_received(&job.download, job.received.as_ref().unwrap())
                        .await,
                    Status::Success
                ));
                assert_eq!(
                    tokio::fs::read(directory.path().join(&job.name))
                        .await
                        .unwrap(),
                    b"PK\x03\x04saved body"
                );
            });
            assert!(server.requests().is_empty());
        }

        use alloc::{rc::Rc, vec};
        use core::cell::RefCell;
        fn runtime() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        }
        fn frame(id: u64, url: &str, hint: &str) -> Vec<u8> {
            let mut frame = vec![b'J'];
            frame.extend_from_slice(&id.to_le_bytes());
            frame.extend_from_slice(url.as_bytes());
            frame.push(0);
            frame.extend_from_slice(hint.as_bytes());
            frame
        }
        #[derive(Default)]
        struct State {
            queue: VecDeque<Vec<u8>>,
            leased: BTreeSet<u64>,
            replies: Vec<(u64, Vec<u8>)>,
            done: Vec<u64>,
            active: BTreeSet<String>,
            max_active: usize,
            max_claimed: usize,
            starts: usize,
            late_started_concurrently: bool,
            inject_late: bool,
            cancelled_io: bool,
        }
        struct FakeBroker {
            state: Rc<RefCell<State>>,
            startup_waits: usize,
            fail_done: bool,
            delay: bool,
        }
        struct IoGuard {
            state: Rc<RefCell<State>>,
            returned: bool,
        }
        impl Drop for IoGuard {
            fn drop(&mut self) {
                if !self.returned {
                    self.state.borrow_mut().cancelled_io = true;
                }
            }
        }
        impl Broker for FakeBroker {
            async fn next(&mut self) -> Result<Vec<u8>, String> {
                if self.startup_waits > 0 {
                    self.startup_waits -= 1;
                    return Ok(vec![b'W']);
                }
                let response = {
                    let mut state = self.state.borrow_mut();
                    if let Some(frame) = state.queue.pop_front() {
                        if let Ok(Message::Job(job)) = decode(frame.clone()) {
                            assert!(state.leased.insert(job.id));
                        }
                        state.max_claimed = state.max_claimed.max(state.leased.len());
                        frame
                    } else if state.leased.is_empty() {
                        vec![b'D']
                    } else {
                        vec![b'W']
                    }
                };
                let mut guard = IoGuard {
                    state: self.state.clone(),
                    returned: false,
                };
                if self.delay {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                guard.returned = true;
                Ok(response)
            }
            async fn reply(&mut self, _id: u64, _bytes: &[u8]) -> Result<(), String> {
                self.state.borrow_mut().replies.push((_id, _bytes.to_vec()));
                Ok(())
            }
            async fn done(&mut self, id: u64) -> Result<(), String> {
                if self.fail_done {
                    return Err("injected broker failure".to_string());
                }
                let mut guard = IoGuard {
                    state: self.state.clone(),
                    returned: false,
                };
                if self.delay {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                let mut state = self.state.borrow_mut();
                assert!(state.leased.remove(&id));
                assert!(!state.done.contains(&id));
                state.done.push(id);
                guard.returned = true;
                Ok(())
            }
        }
        #[test]
        fn dynamic_jobs_are_bounded_serialized_and_never_cancel_claiming_io() {
            runtime().block_on(async {
                let state = Rc::new(RefCell::new(State {
                    inject_late: true,
                    ..State::default()
                }));
                for id in 1..=80 {
                    // Two identical destinations must be serialized; other URLs
                    // sharing the suggested name receive stable distinct hashes.
                    let url = if id == 2 {
                        "http://fixture.test/1".to_string()
                    } else {
                        format!("http://fixture.test/{id}")
                    };
                    state
                        .borrow_mut()
                        .queue
                        .push_back(frame(id, &url, "same.bin"));
                }
                let mut broker = FakeBroker {
                    state: state.clone(),
                    startup_waits: 1,
                    fail_done: false,
                    delay: true,
                };
                execute(&mut broker, |download, received| {
                    assert!(received.is_none());
                    let state = state.clone();
                    async move {
                        let name = download.filename_override().unwrap().clone();
                        let late = download.url_as_str().ends_with("/late");
                        {
                            let mut state = state.borrow_mut();
                            if late {
                                state.late_started_concurrently = !state.active.is_empty();
                            }
                            assert!(
                                state.active.insert(name.clone()),
                                "conflicting active writers"
                            );
                            state.max_active = state.max_active.max(state.active.len());
                            state.starts += 1;
                            if state.inject_late {
                                state.inject_late = false;
                                state.queue.push_front(frame(
                                    1000,
                                    "http://fixture.test/late",
                                    "same.bin",
                                ));
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        assert!(state.borrow_mut().active.remove(&name));
                        Status::Success
                    }
                }, |_, _| async { reply_failure(-4) })
                .await
                .unwrap();
                let state = state.borrow();
                assert_eq!(state.starts, 81);
                assert_eq!(state.done.len(), 81);
                assert!(state.max_active > 1 && state.max_active <= CAPACITY);
                assert_eq!(state.max_claimed, CAPACITY);
                assert!(state.late_started_concurrently);
                assert!(!state.cancelled_io);
                assert!(state.active.is_empty() && state.leased.is_empty());
            });
        }
        #[test]
        fn in_memory_fetch_is_replied_before_the_job_is_acknowledged() {
            runtime().block_on(async {
                let state = Rc::new(RefCell::new(State::default()));
                let url = "https://fixture.test/page?q=1";
                let referrer = "https://fixture.test/";
                let body = b"{\"value\":true}";
                let mut frame = vec![b'F'];
                frame.extend_from_slice(&7u64.to_le_bytes());
                frame.extend_from_slice(&0x55u64.to_le_bytes());
                frame.push(2);
                frame.push(0);
                frame.extend_from_slice(&(url.len() as u16).to_le_bytes());
                frame.extend_from_slice(&(referrer.len() as u16).to_le_bytes());
                frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
                frame.extend_from_slice(url.as_bytes());
                frame.extend_from_slice(referrer.as_bytes());
                frame.extend_from_slice(body);
                state.borrow_mut().queue.push_back(frame);
                let mut broker = FakeBroker {
                    state: state.clone(),
                    startup_waits: 0,
                    fail_done: false,
                    delay: false,
                };
                execute(
                    &mut broker,
                    |_, _| async { panic!("fetch must not enter the file downloader") },
                    |request, _| async move {
                        assert_eq!(request.method, transport::Method::POST);
                        assert_eq!(request.url.as_str(), url);
                        assert_eq!(request.referrer.as_deref(), Some(referrer));
                        assert_eq!(request.body.as_deref(), Some(body.as_slice()));
                        reply_response(201, "https://fixture.test/final", "application/json", b"{}")
                    },
                )
                .await
                .unwrap();
                let state = state.borrow();
                assert_eq!(state.replies.len(), 1);
                assert_eq!(state.replies[0].0, 7);
                assert_eq!(state.done, vec![7]);
                assert_eq!(state.leased.len(), 0);
            });
        }
        #[test]
        fn invalid_payloads_are_acknowledged_without_execution_and_broker_failure_propagates() {
            runtime().block_on(async {
                let state = Rc::new(RefCell::new(State::default()));
                state.borrow_mut().queue.extend([
                    frame(1, "file:///secret", "../escape"),
                    frame(2, "not a URL", "x"),
                    frame(3, "http://fixture.test/ok", "ok"),
                    [
                        vec![b'J'],
                        4u64.to_le_bytes().to_vec(),
                        b"missing separator".to_vec(),
                    ]
                    .concat(),
                ]);
                let mut broker = FakeBroker {
                    state: state.clone(),
                    startup_waits: 0,
                    fail_done: false,
                    delay: false,
                };
                execute(&mut broker, |_, received| {
                    assert!(received.is_none());
                    state.borrow_mut().starts += 1;
                    async { Status::Success }
                }, |_, _| async { reply_failure(-4) })
                .await
                .unwrap();
                assert_eq!(state.borrow().starts, 1);
                assert_eq!(state.borrow().done.len(), 4);
                state
                    .borrow_mut()
                    .queue
                    .push_back(frame(5, "http://fixture.test/ok", "ok"));
                broker.fail_done = true;
                assert!(execute(
                    &mut broker,
                    |_, _| async { Status::Success },
                    |_, _| async { reply_failure(-4) },
                )
                    .await
                    .is_err());
                assert!(state.borrow().leased.contains(&5)); // observer can requeue
            });
        }
        #[test]
        fn launch_and_protocol_validation_fail_closed() {
            assert_eq!(launch_generation(b""), Ok(None));
            assert_eq!(
                launch_generation(b"fs-scope trueosfs\ndownload-worker 42\n"),
                Ok(Some(42))
            );
            for script in [
                b"download-worker".as_slice(),
                b"download-worker 0",
                b"download-worker -1",
                b"download-worker 2 extra",
                b"download-worker 18446744073709551616",
                b"download-worker 1\ndownload-worker 2",
                b"\xff",
            ] {
                assert!(launch_generation(script).is_err());
            }
            for frame in [b"".as_slice(), b"DX", b"Jshort", b"X", b"J\0\0\0\0\0\0\0\0"] {
                assert!(decode(frame.to_vec()).is_err());
            }
        }
        #[test]
        fn filename_hints_cannot_escape_or_conflict_across_urls() {
            let url = reqwest::Url::parse("https://fixture.test/file?token=secret").unwrap();
            for hint in [
                "../../escape.txt",
                "C:\\windows\\secret.bin",
                "..",
                "",
                "/absolute",
                "x\n\0:y",
                "💣/文件.bin",
                &"a".repeat(400),
            ] {
                let name = safe_name(hint, &url);
                assert!(name.len() < 200);
                assert!(name.is_ascii());
                assert!(!name.contains(['/', '\\', ':', '\0', '\n']));
                assert_eq!(crate::path::Path::new(&name).components().count(), 1);
                assert!(name.contains(&fingerprint(&url)));
            }
            assert_ne!(
                safe_name("foo.trauma-resume", &url),
                format!("{}.trauma-resume", safe_name("foo", &url))
            );
            assert_eq!(safe_name("SAME.BIN", &url), safe_name("same.bin", &url));
            let other = reqwest::Url::parse("https://other.test/file?token=secret").unwrap();
            assert_ne!(safe_name("same.bin", &url), safe_name("same.bin", &other));
            let a = planned(Job {
                id: 1,
                payload: b"https://fixture.test/a#one\0same.bin".to_vec(),
                kind: JobKind::Download,
            })
            .unwrap();
            let b = planned(Job {
                id: 2,
                payload: b"https://fixture.test/a#two\0same.bin".to_vec(),
                kind: JobKind::Download,
            })
            .unwrap();
            assert_eq!(a.name, b.name);
            assert_eq!(a.download.url_as_str(), "https://fixture.test/a");
        }
    }
}
