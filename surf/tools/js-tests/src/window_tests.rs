use crate::{
    javascript::{Report, Runtime},
    javascript_dom::{self, SharedWindowMetrics, WindowMetrics},
    scripts::Scripts,
};
use surf_quickjs::Engine;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

fn content_metrics(frame_width: u32, frame_height: u32) -> WindowMetrics {
    WindowMetrics::new(frame_width, frame_height)
}

fn fixture() -> (Engine, SharedWindowMetrics) {
    let document = Rc::new(RefCell::new(rp5::parse("<p id='message'>before</p>")));
    let metrics = Rc::new(Cell::new(content_metrics(1280, 752)));
    let mut engine = Engine::new().unwrap();
    javascript_dom::install_with_window(&mut engine, document, metrics.clone()).unwrap();
    (engine, metrics)
}
fn evaluate(engine: &mut Engine, source: &str) {
    engine
        .eval(source.as_bytes(), "window-fixture.js", false)
        .unwrap();
}

#[test]
fn navigator_has_virtual_identity_and_lazy_empty_plugin_collections() {
    let (mut engine, _) = fixture();
    evaluate(
        &mut engine,
        r#"
        if(window.navigator!==navigator||clientInformation!==navigator||!(navigator instanceof Navigator))throw Error('navigator identity');
        if(navigator.userAgent!=='TRUEOS net-fetch'||navigator.platform!=='TRUEOS'||navigator.language!=='en-US'||
            navigator.languages.length!==1||navigator.languages[0]!=='en-US'||navigator.pdfViewerEnabled!==false)throw Error('virtual identity');
        const plugins=navigator.plugins,mimes=navigator.mimeTypes;
        if(plugins!==navigator.plugins||mimes!==navigator.mimeTypes||!(plugins instanceof PluginArray)||!(mimes instanceof MimeTypeArray))throw Error('collection identity');
        if(plugins.length!==0||mimes.length!==0||plugins[0]!==undefined||plugins['Shockwave Flash']!==undefined)throw Error('phantom plugin');
        if(plugins.item(0)!==null||plugins.namedItem('Shockwave Flash')!==null||mimes.namedItem('video/mp4')!==null||[...plugins].length||[...mimes].length)throw Error('empty collection');
        plugins.refresh();
        for(const name of ['serviceWorker','userAgentData','mediaDevices','gpu','geolocation','hardwareConcurrency','onLine'])if(name in navigator)throw Error('invented capability '+name);
        let failed=false;try{Object.getOwnPropertyDescriptor(Navigator.prototype,'userAgent').get.call({})}catch(e){failed=e instanceof TypeError}if(!failed)throw Error('brand');
        failed=false;try{plugins.namedItem()}catch(e){failed=e instanceof TypeError}if(!failed)throw Error('required argument');
        failed=false;try{new Navigator()}catch(e){failed=e instanceof TypeError}if(!failed)throw Error('constructor');
    "#,
    );
}

#[test]
fn virtual_navigator_is_fresh_on_navigation() {
    let mut runtime = Runtime::start().unwrap();
    runtime.update_viewport(1280, 720);
    begin(
        &mut runtime,
        301,
        "<script>navigator.previousPage=1;navigator.plugins.previousPage=1;</script>",
    );
    let (_, reports) = snapshot(&mut runtime, 301);
    assert_success(&reports);
    begin(
        &mut runtime,
        302,
        "<script>if(navigator.previousPage!==undefined||navigator.plugins.previousPage!==undefined)throw Error('old navigator');</script>",
    );
    let (_, reports) = snapshot(&mut runtime, 302);
    assert_success(&reports);
}
fn begin(runtime: &mut Runtime, generation: u64, html: &str) {
    let document = rp5::parse(html);
    let mut scripts = Scripts::default();
    scripts.extract(&document, "https://fixture.test/page");
    runtime.begin_page(
        generation,
        "https://fixture.test/page",
        scripts.sources,
        document,
    );
}
fn snapshot(runtime: &mut Runtime, generation: u64) -> (rp5::Document, Vec<Report>) {
    let mut reports = Vec::new();
    let waiting = std::time::Instant::now();
    while waiting.elapsed() < std::time::Duration::from_secs(3) {
        std::thread::yield_now();
        reports.extend(runtime.poll());
        if let Some(document) = runtime.take_initial_document(generation) {
            reports.extend(runtime.poll());
            return (document, reports);
        }
    }
    panic!("window-backed page did not initialize: {reports:?}");
}
fn assert_success(reports: &[Report]) {
    for report in reports {
        match report {
            Report::Evaluated { result, .. } | Report::Pasted { result, .. } => {
                assert!(result.is_ok(), "{report:?}")
            }
            Report::JobError { .. } => panic!("{report:?}"),
            _ => {}
        }
    }
}

fn deliver_click(runtime: &mut Runtime, x: f64, y: f64) {
    use crate::javascript::EnqueueResult;
    use serde_json::json;
    let records = [
        json!({"kind":"__surf_dom_pointermove","window_id":1,"x":x,"y":y,"pointer_id":7,"pointer_type":"mouse","primary":true}),
        json!({"kind":"__surf_dom_pointerdown","window_id":1,"x":x,"y":y,"button":0,"pointer_id":7}),
        json!({"kind":"__surf_dom_pointerup","window_id":1,"x":x,"y":y,"button":0,"pointer_id":7}),
    ];
    for record in &records {
        assert!(matches!(runtime.enqueue_input(1, record.clone()), EnqueueResult::Accepted));
    }
    let started = Instant::now();
    let mut delivered = 0;
    while started.elapsed() < Duration::from_secs(2) && delivered < records.len() {
        for report in runtime.poll() {
            if let Report::Input { result, .. } = report {
                assert!(result.is_ok(), "{result:?}");
                delivered += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(delivered, records.len());
}

fn evaluate_pasted(runtime: &mut Runtime, source: &str) {
    runtime.execute_pasted(source.into()).unwrap();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        for report in runtime.poll() {
            if let Report::Pasted { result, .. } = report {
                result.unwrap();
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("pasted evaluation did not complete");
}

#[test]
fn trusted_summary_clicks_toggle_details_without_stealing_nested_control_clicks() {
    let document = rp5::parse(
        r#"<style>
            body { margin: 0; }
            #folder { width: 240px; }
            #toggle { display: block; width: 240px; height: 40px; }
            #control { display: block; width: 60px; height: 40px; }
        </style>
        <details id="folder"><summary id="toggle"><button id="control">x</button>Folder</summary><p>contents</p></details>
        <script>
            globalThis.actions=[];
            document.getElementById('toggle').addEventListener('click',e=>actions.push(e.currentTarget.id+':'+e.isTrusted));
            document.getElementById('control').addEventListener('click',e=>actions.push('control:'+e.isTrusted));
        </script>"#,
    );
    let mut scripts = Scripts::default();
    scripts.extract(&document, "https://fixture.test/details");
    let mut runtime = Runtime::start().unwrap();
    runtime.update_viewport(800, 600);
    runtime.begin_page(1, "https://fixture.test/details", scripts.sources, document);
    let started = Instant::now();
    let frozen = loop {
        runtime.poll();
        if let Some(document) = runtime.take_initial_document(1) {
            break document;
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        std::thread::yield_now();
    };
    let mut css = crate::css::Css::default();
    css.parse_document(&frozen, "https://fixture.test/details");
    css.freeze();
    runtime.set_css_snapshot(css.snapshot(1));
    deliver_click(&mut runtime, 100.0, 20.0);
    evaluate_pasted(
        &mut runtime,
        "if(!document.getElementById('folder').open||actions.join(',')!=='toggle:true')throw Error(JSON.stringify(actions));",
    );

    deliver_click(&mut runtime, 20.0, 20.0);
    evaluate_pasted(
        &mut runtime,
        "if(!document.getElementById('folder').open||actions.join(',')!=='toggle:true,control:true,toggle:true')throw Error(JSON.stringify(actions));",
    );

    deliver_click(&mut runtime, 100.0, 20.0);
    evaluate_pasted(
        &mut runtime,
        "if(document.getElementById('folder').open||actions.join(',')!=='toggle:true,control:true,toggle:true,toggle:true')throw Error(JSON.stringify(actions));",
    );
}

#[test]
fn window_aliases_the_page_global_and_reads_live_content_dimensions() {
    let (mut engine, metrics) = fixture();
    evaluate(
        &mut engine,
        r#"
        if(window!==globalThis||self!==window||window.window!==window||window.self!==window)throw Error('global identity');
        if(window.document!==document)throw Error('document identity');
        window.businessState={value:42};
        if(globalThis.businessState.value!==42||self.businessState!==businessState)throw Error('global writes');
        if(innerWidth!==1280||innerHeight!==752||devicePixelRatio!==1)throw Error('viewport environment');
        if(typeof matchMedia!=='function'||typeof ResizeObserver!=='function'||typeof getComputedStyle!=='function'||typeof fetch!=='function'||typeof Response!=='function')throw Error('window environment bridge');
        for(const name of ['outerWidth','outerHeight','screen','screenX','screenY','closed','XMLHttpRequest','setTimeout','require','process','std','os','__surfDom']) {
            if(typeof window[name]!=='undefined')throw Error('unsupported capability exposed: '+name);
        }
        if(typeof document.hasFocus!=='undefined')throw Error('stubbed focus exposed');
        if(typeof window.addEventListener!=='function'||typeof document.addEventListener!=='function')throw Error('DOM event targets missing');
    "#,
    );
    // The UI4 frame and web viewport are the same rectangle.
    metrics.set(content_metrics(640, 400));
    evaluate(
        &mut engine,
        "if(window.innerWidth!==640||self.innerHeight!==400)throw Error('stale viewport')",
    );
    metrics.set(content_metrics(0, 0));
    evaluate(
        &mut engine,
        "if(innerWidth!==0||innerHeight!==0)throw Error('empty viewport')",
    );
}

#[test]
fn replaceable_properties_shadow_normally_and_window_keeps_the_original_global() {
    let (mut engine, metrics) = fixture();
    evaluate(
        &mut engine,
        r#"
        const actualWindow=window;
        innerWidth=17;innerHeight='script value';self='replacement';
        if(innerWidth!==17||innerHeight!=='script value'||self!=='replacement')throw Error('replaceable attributes');
        if(window!==actualWindow||actualWindow.document!==document)throw Error('window changed');
        const descriptor=Object.getOwnPropertyDescriptor(actualWindow,'window');
        if(descriptor.configurable||descriptor.set!==undefined)throw Error('window is writable');
        let refused=false;try{(()=>{'use strict';window={}})()}catch(error){refused=error instanceof TypeError}
        if(!refused||window!==actualWindow)throw Error('window assignment accepted');
        globalThis={};
        if(window!==actualWindow||window.window!==actualWindow||window.document!==document)throw Error('window depends on replaced globalThis');
    "#,
    );
    metrics.set(content_metrics(640, 400));
    evaluate(
        &mut engine,
        "if(innerWidth!==17||innerHeight!=='script value'||self!=='replacement')throw Error('host overwrote page replacements')",
    );
}

#[test]
fn viewport_updates_drive_media_queries_and_resize_observers_from_one_state() {
    let (mut engine, metrics) = fixture();
    evaluate(
        &mut engine,
        r#"
        window.observed = [];
        window.mediaChanges = [];
        window.observedTarget = document.documentElement;
        window.observer = new ResizeObserver(entries => {
            const entry = entries[0];
            window.observed.push([entry.target === observedTarget,
                entry.contentRect.width, entry.contentRect.height,
                entry.devicePixelContentBoxSize[0].inlineSize,
                entry.devicePixelContentBoxSize[0].blockSize]);
        });
        observer.observe(observedTarget);
        window.mediaQuery = matchMedia('(prefers-reduced-motion: reduce)');
        mediaQuery.addEventListener('change', event => {
            mediaChanges.push([event.matches, devicePixelRatio]);
        });
        if(mediaQuery.matches || !matchMedia('(resolution: 1dppx)').matches ||
            !matchMedia('(display-mode: browser)').matches)throw Error('initial media state');
    "#,
    );
    metrics.set(WindowMetrics {
        device_pixel_ratio: 2.0,
        reduced_motion: true,
        revision: 1,
        ..WindowMetrics::new(640, 400)
    });
    engine
        .dispatch_json(
            br#"{"kind":"__surf_viewport","revision":1,"innerWidth":640,"innerHeight":400,"devicePixelRatio":2}"#,
        )
        .unwrap();
    evaluate(
        &mut engine,
        r#"
        if(!mediaQuery.matches || !matchMedia('(resolution: 2dppx)').matches)throw Error('media did not update');
        if(mediaChanges.length!==1 || mediaChanges[0][0]!==true || mediaChanges[0][1]!==2)throw Error('media event');
        if(observed.length!==1 || observed[0][0]!==true || observed[0][1]!==640 || observed[0][2]!==400 ||
            observed[0][3]!==1280 || observed[0][4]!==800)throw Error('resize observation');
    "#,
    );
}

#[test]
fn geometry_bridge_lays_out_live_dom_and_resize_observer_uses_target_box() {
    let document = rp5::parse(
        r#"<style>#box { box-sizing: border-box; width: 300px; height: 120px; margin-left: 40px; margin-top: 20px; padding: 10px 12px; --tone: blue; } #scroll { width: 100px; height: 40px; overflow: hidden; } #long { height: 200px; }</style>
        <div id="box">hello <span>world</span><div>next</div></div>
        <div id="scroll"><div id="long"></div></div>
        <script>
            window.box = document.getElementById('box');
            new ResizeObserver(entries => {
                const rect = entries[0].contentRect;
                console.log(`RO ${Math.round(rect.width)} ${Math.round(rect.height)}`);
            }).observe(box);
        </script>"#,
    );
    let mut scripts = Scripts::default();
    scripts.extract(&document, "https://fixture.test/geometry");
    let mut runtime = Runtime::start().unwrap();
    runtime.update_viewport(800, 600);
    runtime.begin_page(1, "https://fixture.test/geometry", scripts.sources, document);
    let started = Instant::now();
    let frozen = loop {
        runtime.poll();
        if let Some(document) = runtime.take_initial_document(1) {
            break document;
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        std::thread::yield_now();
    };
    let mut css = crate::css::Css::default();
    css.parse_document(&frozen, "https://fixture.test/geometry");
    css.freeze();
    runtime.set_css_snapshot(css.snapshot(1));
    runtime.update_viewport(800, 600);
    let started = Instant::now();
    let mut observed = false;
    while started.elapsed() < Duration::from_secs(1) {
        for report in runtime.poll() {
            if let Report::Console { batch, .. } = report
                && batch.messages.iter().any(|message| message.text == "RO 300 120")
            {
                observed = true;
            }
        }
        if observed {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(observed, "ResizeObserver did not report the target box");
    runtime
        .execute_pasted(
            r#"
            const box = document.getElementById('box'), rect = box.getBoundingClientRect();
            if (Math.round(rect.left) !== 40 || Math.round(rect.top) !== 20 || Math.round(rect.width) !== 300 || Math.round(rect.height) !== 120)
                throw Error(`rect ${rect.left},${rect.top},${rect.width},${rect.height}`);
            if (box.clientWidth !== 300 || box.offsetHeight !== 120) throw Error('dimensions');
            const computed = getComputedStyle(box);
            if (computed.width !== '300px' || computed.height !== '120px' || computed.paddingTop !== '10px' ||
                computed.paddingLeft !== '12px' || computed.display !== 'block' ||
                computed.getPropertyValue('--tone') !== 'blue') throw Error('computed style');
            if (box.innerText.trim() !== 'hello world\nnext') throw Error('innerText ' + JSON.stringify(box.innerText));
            const scroller = document.getElementById('scroll'), long = document.getElementById('long');
            if (scroller.scrollHeight < 199) throw Error('scrollHeight ' + scroller.scrollHeight);
            const before = long.getBoundingClientRect().top;
            scroller.scrollTop = 50;
            if (scroller.scrollTop !== 50 || Math.round(long.getBoundingClientRect().top) !== Math.round(before - 50)) throw Error('scroll offset');
            box.style.height = '150px';
            if (Math.round(box.getBoundingClientRect().height) !== 150) throw Error('geometry invalidation');
            "#
            .into(),
        )
        .unwrap();
    let started = Instant::now();
    let mut checked = false;
    while started.elapsed() < Duration::from_secs(1) {
        for report in runtime.poll() {
            if let Report::Pasted { result, .. } = report {
                assert!(result.is_ok(), "{result:?}");
                checked = true;
            }
        }
        if checked {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(checked, "geometry check did not run");
}

#[test]
fn post_initial_dom_mutations_and_scroll_offsets_publish_for_repaint() {
    let mut runtime = Runtime::start().unwrap();
    runtime.update_viewport(800, 600);
    begin(
        &mut runtime,
        411,
        "<p id='live'>before</p><script>globalThis.node=document.getElementById('live')</script>",
    );
    let (_, reports) = snapshot(&mut runtime, 411);
    assert_success(&reports);
    runtime
        .execute_pasted(
            "node.textContent='after';node.style.overflow='hidden';node.scrollTop=37"
                .into(),
        )
        .unwrap();
    let started = Instant::now();
    let mut live = None;
    while started.elapsed() < Duration::from_secs(1) {
        runtime.poll();
        live = runtime.take_live_document(411);
        if live.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let live = live.expect("post-initial mutation did not publish");
    let node = (0..live.document.nodes.len())
        .find(|&id| live.document.name(id) == "p")
        .unwrap();
    assert_eq!(live.document.text_content(node), "after");
    assert_eq!(live.scroll.get(&node), Some(&(0.0, 37.0)));
}

#[test]
fn winit_dom_bridge_delivers_hover_focus_keyboard_and_input_events() {
    use crate::javascript::EnqueueResult;
    use serde_json::json;
    let document = rp5::parse(include_str!("fixtures/hid-events.html"));
    let mut scripts = Scripts::default();
    scripts.extract(&document, "https://fixture.test/input");
    let mut runtime = Runtime::start().unwrap();
    runtime.update_viewport(800, 600);
    runtime.begin_page(1, "https://fixture.test/input", scripts.sources, document);
    let started = Instant::now();
    let frozen = loop {
        runtime.poll();
        if let Some(document) = runtime.take_initial_document(1) {
            break document;
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        std::thread::yield_now();
    };
    let mut css = crate::css::Css::default();
    css.parse_document(&frozen, "https://fixture.test/input");
    css.freeze();
    runtime.set_css_snapshot(css.snapshot(1));
    let select_id = (0..frozen.nodes.len())
        .find(|&id| {
            frozen
                .element(id)
                .is_some_and(|(_, _, attrs)| attrs.iter().any(|a| a.name == "id" && a.value == "choice"))
        })
        .unwrap();
    let option_id = (0..frozen.nodes.len())
        .find(|&id| {
            frozen
                .element(id)
                .is_some_and(|(name, _, attrs)| name == "option" && attrs.iter().any(|a| a.name == "value" && a.value == "b"))
        })
        .unwrap();
    let mut records = vec![
        json!({"kind":"__surf_dom_pointermove","window_id":1,"x":50.0,"y":30.0,"pointer_id":7,"pointer_type":"mouse","primary":true}),
        json!({"kind":"__surf_dom_pointerdown","window_id":1,"x":50.0,"y":30.0,"button":0,"pointer_id":7}),
        json!({"kind":"__surf_dom_pointerup","window_id":1,"x":50.0,"y":30.0,"button":0,"pointer_id":7}),
        json!({"kind":"__surf_dom_keydown","window_id":1,"key":"k","code":"KeyK","text":"k","repeat":false}),
        json!({"kind":"__surf_dom_keyup","window_id":1,"key":"k","code":"KeyK","text":null,"repeat":false}),
        json!({"kind":"__surf_dom_wheel","window_id":1,"delta_x":0.0,"delta_y":48.0,"delta_mode":0}),
        json!({"kind":"__surf_dom_pointermove","window_id":1,"x":50.0,"y":140.0,"pointer_id":7,"pointer_type":"mouse","primary":true}),
        json!({"kind":"__surf_dom_pointerdown","window_id":1,"x":50.0,"y":140.0,"button":0,"pointer_id":7}),
        json!({"kind":"__surf_dom_pointerup","window_id":1,"x":50.0,"y":140.0,"button":0,"pointer_id":7}),
        json!({"kind":"__surf_dom_keydown","window_id":1,"key":"q","code":"KeyQ","text":"q","repeat":false}),
        json!({"kind":"__surf_dom_keyup","window_id":1,"key":"q","code":"KeyQ","text":null,"repeat":false}),
    ];
    records.push(json!({"kind":"__surf_dom_select","window_id":1,"select":select_id,"option":option_id}));
    for record in &records {
        assert!(matches!(runtime.enqueue_input(1, record.clone()), EnqueueResult::Accepted));
    }
    let started = Instant::now();
    let mut delivered = 0;
    while started.elapsed() < Duration::from_secs(2) && delivered < records.len() {
        for report in runtime.poll() {
            if let Report::Input { result, .. } = report {
                assert!(result.is_ok(), "{result:?}");
                delivered += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(delivered, records.len());
    runtime
        .execute_pasted(
            r#"
            const card = document.getElementById('card'), field = document.getElementById('field');
            const required = [
                'card:pointerover!', 'card:pointerenter!', 'card:pointermove!',
                'card:pointerdown!', 'card:focus!', 'card:focusin!', 'card:pointerup!',
                'card:click!', 'card:keydown:k!', 'card:keyup:k!', 'card:wheel!', 'card:pointerleave!',
                'field:pointerover!', 'field:pointerenter!', 'field:pointerdown!',
                'field:focus!', 'field:focusin!', 'field:keydown:q!', 'field:input:q!',
                'field:keyup:q!', 'choice:input!', 'choice:change!', 'choice:change-value:b',
            ];
            for (const event of required) if (!events.includes(event)) throw Error('missing ' + event + ' in ' + events);
            if (document.activeElement !== field) throw Error('activeElement');
            if (field.value !== 'q') throw Error('value ' + field.value);
            if (document.getElementById('choice').value !== 'b') throw Error('select value');
            if (document.elementFromPoint(50, 140) !== field) throw Error('elementFromPoint');
            "#
            .into(),
        )
        .unwrap();
    let started = Instant::now();
    let mut checked = false;
    while started.elapsed() < Duration::from_secs(1) {
        for report in runtime.poll() {
            if let Report::Pasted { result, .. } = report {
                assert!(result.is_ok(), "{result:?}");
                checked = true;
            }
        }
        if checked {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(checked, "input check did not run");
}

#[test]
fn actor_uses_native_viewport_updates_without_redraw_and_resets_globals_on_navigation() {
    let mut runtime = Runtime::start().unwrap();
    let initial = content_metrics(1280, 752);
    runtime.update_viewport(initial.inner_width, initial.inner_height);
    begin(
        &mut runtime,
        41,
        "<p>before</p><script>window.firstPage=true;document.querySelector('p').textContent=`${innerWidth}x${innerHeight}`</script>",
    );
    let (frozen, reports) = snapshot(&mut runtime, 41);
    assert_success(&reports);
    let p = frozen
        .nodes
        .iter()
        .enumerate()
        .find_map(|(id, _)| (frozen.name(id) == "p").then_some(id))
        .unwrap();
    assert_eq!(frozen.text_content(p), "1280x752");

    let resized = content_metrics(640, 400);
    runtime.update_viewport(resized.inner_width, resized.inner_height);
    runtime.execute_pasted("if(window.innerWidth!==640||self.innerHeight!==400)throw Error('resize');document.querySelector('p').textContent='live only';console.log(`${innerWidth}x${innerHeight}`)".into()).unwrap();
    let mut output = Vec::new();
    let mut reports = Vec::new();
    let waiting = std::time::Instant::now();
    while waiting.elapsed() < std::time::Duration::from_secs(2) {
        std::thread::yield_now();
        let turn = runtime.poll();
        for report in &turn {
            if let Report::Console { batch, .. } = report {
                output.extend(batch.messages.iter().map(|m| m.text.clone()));
            }
        }
        reports.extend(turn);
        if reports.iter().any(|r| matches!(r, Report::Pasted { .. })) {
            break;
        }
    }
    assert_success(&reports);
    assert_eq!(output, ["640x400"]);
    assert_eq!(frozen.text_content(p), "1280x752");
    assert!(
        runtime.take_initial_document(41).is_none(),
        "resize or DOM mutation generated another render snapshot"
    );

    begin(
        &mut runtime,
        42,
        "<p>next</p><script>if(typeof window.firstPage!=='undefined')throw Error('old page globals');if(innerWidth!==640||innerHeight!==400)throw Error('lost current viewport')</script>",
    );
    let (_, reports) = snapshot(&mut runtime, 42);
    assert_success(&reports);
}

#[test]
fn dom_without_a_native_window_producer_keeps_window_capabilities_absent() {
    let mut engine = Engine::new().unwrap();
    let document = Rc::new(RefCell::new(rp5::parse("<p>no native window</p>")));
    javascript_dom::install(&mut engine, document).unwrap();
    evaluate(
        &mut engine,
        "if(typeof document==='undefined')throw Error('DOM missing');for(const name of ['window','self','innerWidth','innerHeight','navigator','Navigator'])if(typeof globalThis[name]!=='undefined')throw Error('fabricated window state: '+name)",
    );

    let mut runtime = Runtime::start().unwrap();
    begin(
        &mut runtime,
        43,
        "<script>if(typeof window!=='undefined'||typeof self!=='undefined')throw Error('fabricated actor window')</script>",
    );
    let (_, reports) = snapshot(&mut runtime, 43);
    assert_success(&reports);
}

#[test]
fn blob_workers_round_trip_messages_and_import_scripts() {
    let mut runtime = Runtime::start().unwrap();
    begin(
        &mut runtime,
        44,
        r#"<script>
        const blob = new Blob([
            "importScripts('data:application/javascript,globalThis.importedVal%3D21%3B');",
            "self.onmessage = e => self.postMessage({ sum: e.data.x + globalThis.importedVal, hasDom: typeof document });",
            "self.postMessage({ ready: true });"
        ], { type: 'application/javascript' });
        const url = URL.createObjectURL(blob);
        const w = new Worker(url);
        w.onmessage = e => {
            if (e.data.ready) {
                console.log('worker:ready');
                w.postMessage({ x: 21 });
            } else {
                console.log('worker:reply:' + e.data.sum + ':' + e.data.hasDom);
                w.terminate();
            }
        };
        w.onerror = e => console.log('worker:err:' + e.message);
    </script>"#,
    );
    let (_, mut reports) = snapshot(&mut runtime, 44);
    assert_success(&reports);
    let started = Instant::now();
    let mut logs = Vec::new();
    while logs.len() < 2 && started.elapsed() < Duration::from_secs(2) {
        for report in reports.drain(..) {
            if let Report::Console { batch, .. } = report {
                for m in batch.messages {
                    logs.push(m.text);
                }
            }
        }
        if logs.len() < 2 {
            std::thread::sleep(Duration::from_millis(2));
            reports.extend(runtime.poll());
        }
    }
    assert_eq!(logs, ["worker:ready", "worker:reply:42:undefined"], "reports={reports:?}");
}
