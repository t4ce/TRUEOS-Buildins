use crate::{javascript::{Report, Runtime}, netfs, scripts::Scripts};
use std::time::{Duration, Instant};

fn runtime() -> Runtime {
    netfs::install([
        ("https://fixture.test/api/data".into(), br#"{"answer":42}"#.to_vec()),
        ("https://fixture.test/api/save".into(), br#"{"saved":true}"#.to_vec()),
    ]);
    netfs::delay("https://fixture.test/api/data", 1);
    let document = rp5::parse("<main id=app>loading</main>");
    let mut scripts = Scripts::default();
    scripts.extract(&document, "https://fixture.test/page");
    let mut runtime = Runtime::start().unwrap();
    runtime.update_viewport(800, 600);
    runtime.enable_resource_loading();
    runtime.begin_page(1, "https://fixture.test/page", scripts.sources, document);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        runtime.poll();
        if runtime.take_initial_document(1).is_some() {
            return runtime;
        }
        std::thread::yield_now();
    }
    panic!("fetch fixture did not initialize");
}

fn console_until(runtime: &mut Runtime, expected: &str) -> String {
    let started = Instant::now();
    let mut output = String::new();
    while started.elapsed() < Duration::from_secs(3) {
        for report in runtime.poll() {
            if let Report::Console { batch, .. } = report {
                for message in batch.messages {
                    output.push_str(&message.text);
                    output.push('\n');
                }
                if output.contains(expected) {
                    return output;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("missing console {expected:?}; got {output:?}");
}

#[test]
fn same_origin_fetch_gets_text_and_posts_bounded_json() {
    let mut runtime = runtime();
    runtime
        .execute_pasted(
            r#"
            fetch('/api/data').then(async response => {
                if (!response.ok || response.status !== 200 || response.headers.get('content-type') !== 'application/json')
                    throw Error('response metadata');
                const data = await response.json();
                const saved = await fetch('/api/save', {
                    method: 'POST', headers: {'content-type':'application/json'}, body: JSON.stringify({answer:data.answer})
                });
                const result = await saved.json();
                console.log('FETCH_OK ' + data.answer + ' ' + result.saved);
            }).catch(error => console.log('FETCH_ERR ' + error));
            "#
                .into(),
        )
        .unwrap();
    assert!(console_until(&mut runtime, "FETCH_OK 42 true").contains("FETCH_OK 42 true"));
    assert_eq!(
        netfs::posted(),
        vec![("https://fixture.test/api/save".into(), r#"{"answer":42}"#.into())]
    );
    assert!(netfs::active() == 0, "completed fetch tickets must be discarded");
}

#[test]
fn fetch_rejects_cross_origin_urls_and_get_bodies_before_network_io() {
    let mut runtime = runtime();
    runtime
        .execute_pasted(
            r#"
            Promise.all([
                fetch('https://evil.test/private').then(() => 'BAD', error => error.name),
                fetch('/api/data', {method:'GET', body:'nope'}).then(() => 'BAD', error => error.name),
            ]).then(values => console.log('FETCH_BLOCKED ' + values.join(' ')));
            "#
                .into(),
        )
        .unwrap();
    let output = console_until(&mut runtime, "FETCH_BLOCKED");
    assert!(output.contains("FETCH_BLOCKED SecurityError TypeError"), "{output}");
    assert!(!netfs::requested().iter().any(|url| url.contains("evil.test")));
}
