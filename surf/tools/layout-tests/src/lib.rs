#![allow(dead_code)]
extern crate alloc;
#[path = "../../../src/execution.rs"]
mod execution;
#[path = "../../../src/fetch.rs"]
mod fetch;
#[path = "../../../src/scene_ir.rs"]
mod scene_ir;

pub struct BenchMetrics {
    pub parse_ms: f64,
    pub css_ms: f64,
    pub layout_ms: f64,
    pub ir_ms: f64,
    pub total_ms: f64,
    pub dom_nodes: usize,
    pub boxes: usize,
    pub text_runs: usize,
    pub ir_bytes: usize,
}

pub fn bench_page(html: &str, url: &str, viewport: (u32, u32)) -> Result<BenchMetrics, String> {
    use std::time::Instant;
    let t0 = Instant::now();
    let doc = rp5::parse(html);
    let t1 = Instant::now();
    let mut css_sheet = css::Css::default();
    css_sheet.parse_document(&doc, url);
    let t2 = Instant::now();
    let export = layout::compute_for_render(&doc, &css_sheet, viewport)
        .map_err(|e| format!("{e}"))?;
    let t3 = Instant::now();
    let hash = scene_ir::fnv1a64(html.as_bytes());
    let compiled = scene_ir::CompiledScene::from_export(&export, viewport, hash);
    compiled.verify().map_err(|e| format!("verify: {e:?}"))?;
    let ir_bytes = compiled.to_bytes().len();
    let t4 = Instant::now();
    Ok(BenchMetrics {
        parse_ms: (t1 - t0).as_secs_f64() * 1000.0,
        css_ms: (t2 - t1).as_secs_f64() * 1000.0,
        layout_ms: (t3 - t2).as_secs_f64() * 1000.0,
        ir_ms: (t4 - t3).as_secs_f64() * 1000.0,
        total_ms: (t4 - t0).as_secs_f64() * 1000.0,
        dom_nodes: doc.nodes.len(),
        boxes: export.background_quads.len(),
        text_runs: export.text_runs.len(),
        ir_bytes,
    })
}
extern crate self as trueos;
pub mod logl {
    use std::cell::RefCell;
    thread_local! { static MESSAGES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; }
    pub mod level {
        pub const INFO: u32 = 1;
        pub const ERROR: u32 = 2;
    }
    pub fn log(_: u32, message: std::fmt::Arguments<'_>) {
        MESSAGES.with(|messages| messages.borrow_mut().push(message.to_string()));
    }
    pub fn take_messages() -> Vec<String> {
        MESSAGES.with(|messages| std::mem::take(&mut *messages.borrow_mut()))
    }
}
pub mod logging {
    pub const TRACE: u32 = 5;
    pub fn log(level: u32, message: core::fmt::Arguments<'_>) {
        crate::logl::log(level, message);
    }
}
pub mod netfs {
    use std::cell::RefCell;
    #[derive(Default)]
    struct Network {
        requests: Vec<(u32, String, Option<Vec<u8>>)>,
        next: u32,
    }
    thread_local! {static NET:RefCell<Network>=RefCell::new(Network::default());}
    pub fn fetch_bytes(url: &[u8]) -> Result<u32, i32> {
        NET.with(|net| {
            let mut net = net.borrow_mut();
            net.next += 1;
            let id = net.next;
            net.requests
                .push((id, String::from_utf8(url.to_vec()).unwrap(), None));
            Ok(id)
        })
    }
    pub fn fetch_bytes_happy_eyeballs(url: &[u8]) -> Result<u32, i32> {
        fetch_bytes(url)
    }
    pub fn fetch_bytes_with_referrer(url: &[u8], _referrer: &[u8]) -> Result<u32, i32> {
        fetch_bytes(url)
    }
    pub fn fetch_post_json_bytes(url: &[u8], _body: &[u8], _bearer: Option<&[u8]>) -> Result<u32, i32> {
        fetch_bytes(url)
    }
    pub fn fetch_bytes_final_url(id: u32) -> Result<String, i32> {
        NET.with(|net| {
            net.borrow()
                .requests
                .iter()
                .find(|(operation, _, _)| *operation == id)
                .map(|(_, url, _)| url.clone())
                .ok_or(-8)
        })
    }
    pub fn fetch_bytes_result_len(id: u32) -> Result<usize, i32> {
        NET.with(|net| {
            net.borrow()
                .requests
                .iter()
                .find(|(operation, _, _)| *operation == id)
                .and_then(|(_, _, body)| body.as_ref())
                .map(Vec::len)
                .ok_or(-8)
        })
    }
    pub fn fetch_bytes_read(id: u32) -> Result<Vec<u8>, i32> {
        NET.with(|net| {
            net.borrow()
                .requests
                .iter()
                .find(|(operation, _, _)| *operation == id)
                .and_then(|(_, _, body)| body.clone())
                .ok_or(-8)
        })
    }
    pub fn fetch_bytes_discard(id: u32) -> i32 {
        NET.with(|net| {
            net.borrow_mut()
                .requests
                .retain(|(operation, _, _)| *operation != id)
        });
        0
    }
    pub fn complete(url: &str, body: &str) {
        NET.with(|net| {
            let mut net = net.borrow_mut();
            let request = net
                .requests
                .iter_mut()
                .find(|(_, request, _)| request == url)
                .unwrap();
            request.2 = Some(body.as_bytes().to_vec());
        });
    }
}
#[path = "../../../src/chrome.rs"]
mod chrome;
#[path = "../../../src/resource_url.rs"]
mod resource_url;
#[path = "../../../src/css.rs"]
mod css;
#[path = "../../../src/favicon.rs"]
mod favicon;
#[path = "../../../src/javascript_dom.rs"]
mod javascript_dom;
pub mod vshell {
    #[derive(Debug)]
    pub enum TerminalLeaseError {
        Unsupported,
        NotActive,
        Stale,
        Detached,
        Busy,
        Transport(i32),
    }
    pub struct TerminalLease;
    impl TerminalLease {
        pub fn acknowledge_ready(&self) -> Result<(), TerminalLeaseError> {
            Ok(())
        }
        pub fn release_to_shell(self) -> Result<TerminalParkingTicket, TerminalLeaseError> {
            Ok(TerminalParkingTicket)
        }
    }
    pub struct TerminalParkingTicket;
    pub enum TerminalReentry {
        Pending,
        Ready(TerminalLease),
    }
    impl TerminalParkingTicket {
        pub fn poll_reentry(&self) -> Result<TerminalReentry, TerminalLeaseError> {
            Ok(TerminalReentry::Pending)
        }
    }
    pub fn terminal_initial_lease() -> Result<TerminalLease, TerminalLeaseError> {
        Err(TerminalLeaseError::Unsupported)
    }
    pub fn linef(_: std::fmt::Arguments<'_>) {}
}
#[path = "../../../src/layout.rs"]
mod layout;
#[cfg(test)]
mod start_page_tests;
#[path = "../../../src/links.rs"]
mod links;
#[path = "../../../src/selectors.rs"]
mod selectors;
#[path = "../../../src/shellio.rs"]
mod shellio;
#[path = "../../../src/console.rs"]
mod console;
#[path = "../../../src/viewport.rs"]
mod viewport;
#[cfg(test)]
mod tests {
    use super::*;
    use static_self::IntoOwned;

    #[test]
    fn javascript_dom_initialization_changes_first_layout_and_later_writes_leave_it_frozen() {
        use std::{cell::RefCell, rc::Rc};

        fn render(document: &rp5::Document) -> layout::Export {
            let mut css = css::Css::default();
            css.parse_document(document, "https://fixture.test/page");
            layout::compute(document, &css, (200, 100)).unwrap()
        }

        let live = Rc::new(RefCell::new(rp5::parse(
            "<!doctype html><style>#message{color:red;background-color:black}</style><div id='message'>before<b>child</b></div>",
        )));
        let mut engine = surf_quickjs::Engine::new().unwrap();
        javascript_dom::install(&mut engine, live.clone()).unwrap();
        engine.eval(
            br"const message=document.querySelector('#message');message.textContent='initialized';message.setAttribute('style','color:rgb(12,34,56);background-color:rgb(78,90,123);width:180px;height:24px')",
            "initial-render.js",
            false,
        ).unwrap();

        let frozen = live.borrow().clone();
        let first = render(&frozen);
        assert_eq!(first.text_runs.len(), 1);
        assert_eq!(first.text_runs[0].text, "initialized");
        assert_eq!(first.text_runs[0].color, [12, 34, 56, 255]);
        assert!(
            first
                .background_quads
                .iter()
                .any(|quad| quad.color == [78, 90, 123, 255])
        );
        assert!(first.svg.contains(">initialized</text>"));
        assert!(first.svg.contains("fill=\"#0c2238\""));
        assert!(!first.svg.contains("before"));
        assert!(!first.svg.contains(">child</text>"));

        engine.eval(
            br"message.textContent='later';message.setAttribute('style','color:red;background-color:lime;width:180px;height:24px')",
            "after-freeze.js",
            false,
        ).unwrap();
        let later = render(&live.borrow());
        assert_eq!(later.text_runs[0].text, "later");
        // The live geometry view tracks normal last-write-wins inline styles.
        // The already frozen render snapshot remains immutable.
        assert_eq!(later.text_runs[0].color, [255, 0, 0, 255]);
        assert!(
            later
                .background_quads
                .iter()
                .any(|quad| quad.color == [0, 255, 0, 255])
        );

        let frozen_again = render(&frozen);
        assert_eq!(frozen_again.svg, first.svg);
        assert_eq!(frozen_again.text_runs[0].text, "initialized");
        assert_eq!(frozen_again.text_runs[0].color, [12, 34, 56, 255]);
        assert!(
            frozen_again
                .background_quads
                .iter()
                .any(|quad| quad.color == [78, 90, 123, 255])
        );
    }

    #[test]
    fn overflow_containers_clip_paint_and_do_not_inflate_document_scroll_extent() {
        let (_, clipped) = export(
            "<div id=guard><div id=probe style='width:32768px;height:32768px;background:red'>x</div></div>",
            "html,body{margin:0;width:100%;height:100%;overflow:hidden}#guard{width:100px;height:50px;overflow:hidden}#probe{background:red}",
        );
        assert_eq!(clipped.line_extent, (1280, 720));
        let red: Vec<_> = clipped
            .background_quads
            .iter()
            .filter(|quad| quad.color == [255, 0, 0, 255])
            .collect();
        assert!(!red.is_empty());
        assert!(red.iter().all(|quad| quad.rect[2] <= 100.0 && quad.rect[3] <= 50.0));
        assert!(clipped.text_runs.iter().any(|run| run.text == "x" && run.clip.is_some()));

        let (_, visible) = export(
            "<div id=probe style='width:2000px;height:2000px'></div>",
            "html,body{margin:0}",
        );
        assert_eq!(visible.line_extent, (2000, 2000));

        let (_, body_scroll) = export(
            "<div id=probe style='width:2000px;height:2000px'></div>",
            "html,body{margin:0;overflow:auto}",
        );
        assert_eq!(body_scroll.line_extent, (2000, 2000));
    }

    #[test]
    fn body_overflow_hidden_contains_monaco_style_large_internal_guards() {
        let (_, output) = export(
            "<main id=editor><div class=monaco><div class=guard><div class=lines style='width:16777216px;height:16777216px'></div></div></div></main>",
            "html,body{margin:0;height:100%;overflow:hidden}.monaco{width:1280px;height:600px}.guard{width:100%;height:100%;overflow:hidden}.lines{position:absolute;overflow:hidden}",
        );
        assert_eq!(output.line_extent, (1280, 720));
    }

    #[test]
    fn live_inline_styles_refresh_without_reparsing_frozen_stylesheets() {
        let mut document = rp5::parse("<style>.box{display:block}</style><div id=box class=box></div>");
        let mut css = css::Css::default();
        css.parse_document(&document, "https://fixture.test/");
        css.freeze();
        let node = document
            .nodes
            .iter()
            .enumerate()
            .find(|(id, _)| document.name(*id) == "div")
            .unwrap()
            .0;
        let first = layout::compute(&document, &css, (1280, 720)).unwrap();
        assert_eq!(first.node_rects[node].unwrap()[2], 1280.0);

        let rp5::NodeKind::Element { attrs, .. } = &mut document.nodes[node].kind else {
            unreachable!()
        };
        attrs.push(rp5::Attribute {
            name: "style".into(),
            value: "width:240px;height:40px".into(),
            namespace: None,
            prefix: None,
        });
        css.refresh_inline(&document);
        let second = layout::compute(&document, &css, (1280, 720)).unwrap();
        assert_eq!(second.node_rects[node].unwrap()[2], 240.0);
        assert_eq!(second.node_rects[node].unwrap()[3], 40.0);
    }

    #[test]
    fn button_feedback_collects_only_visible_enabled_controls_and_keeps_css_color() {
        let (_, painted) = export(
            "<button>yes</button><button disabled>no</button><button hidden>hidden</button><button style='display:none'>none</button><input type=submit><input type=text>",
            "button {border-color:rgb(20,40,60)}",
        );
        assert_eq!(painted.button_boxes.len(), 2);
        assert_eq!(painted.button_boxes[0].border_color, [20, 40, 60, 255]);
        assert!(
            painted
                .border_quads
                .iter()
                .any(|border| border.color == [20, 40, 60, 255])
        );
        assert!(
            painted
                .background_quads
                .iter()
                .any(|quad| quad.color == [255; 4])
        );
    }

    fn run(html: &str, css_text: &str) -> (rp5::Document, serde_json::Value) {
        let (doc, output) = export(html, css_text);
        (doc, serde_json::from_str(&output.json).unwrap())
    }
    fn export(html: &str, css_text: &str) -> (rp5::Document, layout::Export) {
        let doc = rp5::parse(html);
        let mut css = css::Css::default();
        css.add_sheet(
            lightningcss::stylesheet::StyleSheet::parse(css_text, Default::default())
                .unwrap()
                .into_owned(),
        );
        for id in 0..doc.nodes.len() {
            if let Some((_, _, attrs)) = doc.element(id) {
                if let Some(attr) = attrs.iter().find(|attr| attr.name == "style") {
                    css.add_attribute(
                        id,
                        lightningcss::stylesheet::StyleAttribute::parse(
                            &attr.value,
                            Default::default(),
                        )
                        .unwrap()
                        .into_owned(),
                    );
                }
            }
        }
        let output = layout::compute(&doc, &css, (1280, 720)).unwrap();
        assert!(output.svg.starts_with("<svg"));
        (doc, output)
    }
    #[test]
    fn build_page_columns_and_math_use_the_containing_block() {
        let (doc, json) = run(
            r#"<main id="shell"><section id="hero">
              <div></div>
              <div id="diagram"></div>
            </section>
            <div id="builder">
              <div id="form"><div id="cards"><div id="card"></div><div></div></div>
            <div id="nested"></div></div>
              <aside id="summary"></aside>
            </div></main>"#,
            "*{box-sizing:border-box}body{margin:0}
             #shell{width:min(1240px,calc(100% - 88px));margin-inline:auto}
             #hero{display:grid;grid-template-columns:1fr 370px;gap:80px}
             #builder{display:grid;grid-template-columns:minmax(0,1fr) 350px;gap:40px}
             #cards{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px}
             #nested{width:calc(100% - 20px);height:10px}",
        );
        let rect = |id| node(&doc, &json, id)["rect"].clone();
        assert_eq!(rect("shell")["left"], 44.0);
        assert_eq!(rect("shell")["width"], 1192.0);
        assert_eq!(rect("diagram")["width"], 370.0);
        assert_eq!(rect("diagram")["left"], 866.0);
        assert_eq!(rect("form")["width"], 802.0);
        assert_eq!(rect("summary")["width"], 350.0);
        assert_eq!(rect("summary")["left"], 886.0);
        assert_eq!(rect("card")["width"], 396.0);
        assert_eq!(rect("nested")["width"], 782.0);
    }

    #[test]
    fn backgrounds_resolve_cascade_shorthand_currentcolor_and_do_not_inherit() {
        let (_, output) = export(
            r#"<div id="parent"><div id="child"></div></div>
            <div id="current"></div><div id="reset"></div>"#,
            "div { width:40px; height:20px } #parent { background:red }
             #current { background-color:currentColor; color:rgba(0,0,255,0.5) }
             #reset { background-color:green; background:none }",
        );
        assert_eq!(output.background_quads.len(), 2);
        assert_eq!(output.background_quads[0].color, [255, 0, 0, 255]);
        assert_eq!(output.background_quads[1].color, [0, 0, 255, 128]);
        assert!(output.line_rects.len() > output.background_quads.len());
    }

    #[test]
    fn backgrounds_obey_important_inline_visibility_and_opacity() {
        let (_, output) = export(
            r#"<div id="parent" style="background:blue"><div id="child"></div></div>
            <div style="opacity:0;background:red"><div style="opacity:1;background:blue"></div></div>
            <div style="display:contents;background:red"><div></div></div>"#,
            "div { width:40px; height:20px } #parent { background:red !important; visibility:hidden }
             #child { visibility:visible; background:rgba(0,255,0,0.25) }",
        );
        assert_eq!(output.background_quads.len(), 1);
        assert_eq!(output.background_quads[0].color, [0, 255, 0, 64]);
        let (_, output) = export(
            r#"<div style="background:blue"></div>"#,
            "div { width:40px; height:20px; background:red !important }",
        );
        assert_eq!(output.background_quads[0].color, [255, 0, 0, 255]);
    }

    #[test]
    fn authored_border_radius_and_color_use_the_same_pink_boxes() {
        let (_, output) = export(
            r#"<div id="plain"><div id="child"></div></div><div id="round" style="border-radius:10px 20%;border-top-left-radius:5px 8px;color:blue;border-color:currentColor"></div>"#,
            "div { width:100px; height:50px; box-sizing:border-box } #plain, #round { border:3px solid } #plain { border-radius:12px; border-color:red }",
        );
        assert_eq!(output.border_quads.len(), 2);
        for border in &output.border_quads {
            assert!(output.line_rects.contains(&border.rect));
        }
        let round = output.border_quads.last().unwrap();
        assert_eq!(round.color, [0, 0, 255, 255]);
        assert_eq!(
            round.radii,
            [[5.0, 8.0], [20.0, 10.0], [10.0, 10.0], [20.0, 10.0]]
        );
        assert_eq!(output.border_quads[0].color, [255, 0, 0, 255]);
    }

    #[test]
    fn hyperlinks_default_blue_and_authored_css_overrides_it() {
        let (_, output) = export(
            r#"<div style="color:red"><a href="/">blue<span>child</span></a><a>plain</a><a href="/" style="color:green">styled</a></div>"#,
            "",
        );
        for (text, expected) in [
            ("blue", [0, 0, 255, 255]),
            ("child", [0, 0, 255, 255]),
            ("plain", [255, 0, 0, 255]),
            ("styled", [0, 128, 0, 255]),
        ] {
            assert_eq!(
                output
                    .text_runs
                    .iter()
                    .find(|run| run.text == text)
                    .unwrap()
                    .color,
                expected
            );
        }
    }

    #[test]
    fn default_zero_and_none_borders_emit_no_native_loops() {
        let (_, output) = export(
            r#"<div></div><a href="/">link</a><div style="border-radius:10px;border-color:red"></div><div style="border:0 solid red"></div><div style="border:3px solid red;border:none"></div>"#,
            "div { width:100px; height:50px }",
        );
        assert!(!output.line_rects.is_empty());
        assert!(output.border_quads.is_empty());
    }

    #[test]
    fn fractional_heading_offsets_do_not_split_an_exact_word_fit() {
        for offset in [0.0, 0.1, 0.4, 0.6, 0.9] {
            let (_, output) = export(
                "<h1><span>Technik</span></h1>",
                &format!("h1 {{ font-size:19.8px;line-height:1.375;margin-left:{offset}px }}"),
            );
            assert_eq!(output.text_runs.len(), 1, "offset={offset}");
            assert_eq!(output.text_runs[0].text, "Technik");
            assert!(output.svg.contains(">Technik</text>"));
            let json: serde_json::Value = serde_json::from_str(&output.json).unwrap();
            let heading = json["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|node| node["tag"] == "h1")
                .unwrap();
            assert!(heading["rect"]["height"].as_f64().unwrap() < 60.0);
        }
    }

    #[test]
    fn double_precision_wrapping_keeps_real_subpixel_width_constraints() {
        let (_, output) = export(
            "<div>Technik</div>",
            "div { font-size:19.8px;white-space:pre-wrap;width:150px }",
        );
        let lines: Vec<_> = output
            .text_runs
            .iter()
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(lines, ["Techni", "k"]);
    }

    #[test]
    fn inherited_custom_property_colors_the_entire_empty_page_canvas() {
        let (_, output) = export(
            "<body></body>",
            "html { --main-background:#161616 } body { background:var(--main-background) }",
        );
        assert_eq!(output.canvas_color, [22, 22, 22, 255]);
        assert!(output.background_quads.is_empty());
        assert!(output.svg.contains("fill=\"#161616\""));
    }

    #[test]
    fn custom_properties_follow_cascade_scope_and_computed_inheritance() {
        let (_, output) = export(
            r#"<section id="scope" style="--base:blue"><div id="child"></div></section><div id="sibling"></div>"#,
            "html {--base:red;--alias:var(--base)} #scope {--base:green!important}
             div {width:40px;height:20px;background:var(--base)}
             #child {background:var(--alias)}",
        );
        assert_eq!(output.background_quads.len(), 2);
        assert_eq!(output.background_quads[0].color, [255, 0, 0, 255]);
        assert_eq!(output.background_quads[1].color, [255, 0, 0, 255]);
        let (_, output) = export(
            r#"<div style="--base:red"></div>"#,
            "div {--base:green!important;background:var(--base);width:40px;height:20px}",
        );
        assert_eq!(output.background_quads[0].color, [0, 128, 0, 255]);
    }

    #[test]
    fn variable_fallbacks_nested_functions_and_dimensions_use_typed_properties() {
        let (_, output) = export(
            "<div>text</div>",
            "html{--channel:128;--width:40px;--ink:blue}
             div{width:var(--width);height:20px;color:var(--ink);
                 background:var(--missing,rgba(var(--channel),0,0,.5))}",
        );
        assert_eq!(output.background_quads[0].color, [128, 0, 0, 128]);
        assert_eq!(output.background_quads[0].rect[2], 40.0);
        assert_eq!(output.text_runs[0].color, [0, 0, 255, 255]);
    }

    #[test]
    fn cyclic_variables_in_functions_and_unused_fallbacks_are_invalid() {
        for vars in [
            "--a:rgb(var(--a))",
            "--a:var(--b);--b:var(--a)",
            "--existing:red;--a:var(--existing,var(--a))",
        ] {
            let (_, output) = export(
                "<body></body>",
                &format!("html {{{vars}}} body {{background:var(--a,#161616)}}"),
            );
            assert_eq!(output.canvas_color, [22, 22, 22, 255]);
        }
    }

    #[test]
    fn invalid_winning_variable_background_does_not_reveal_lower_declaration() {
        let (_, output) = export(
            "<body></body>",
            "body {background:red;background:var(--missing)}",
        );
        // An invalid winning declaration computes to transparent, without
        // revealing the earlier red declaration or flattening onto white.
        assert_eq!(output.canvas_color, [0; 4]);
        let (_, output) = export(
            "<body style='--bg:initial'></body>",
            "html {--bg:red} body {background:var(--bg,blue)}",
        );
        assert_eq!(output.canvas_color, [0, 0, 255, 255]);
    }

    #[test]
    fn canvas_alpha_survives_and_root_background_precedes_body() {
        let (_, output) = export("<body>short</body>", "body {background:rgba(0,0,0,.5)}");
        assert_eq!(output.canvas_color, [0, 0, 0, 128]);
        assert!(output.svg.contains("fill-opacity=\"0.5019608\""));
        assert!(output.background_quads.is_empty());
        let (_, output) = export(
            "<body>short</body>",
            "html {background:red} body {background:blue}",
        );
        assert_eq!(output.canvas_color, [255, 0, 0, 255]);
        assert_eq!(output.background_quads.len(), 1);
        assert_eq!(output.background_quads[0].color, [0, 0, 255, 255]);
    }

    #[test]
    fn transparent_canvas_and_opaque_children_keep_independent_alpha() {
        let (_, output) = export(
            "<body><div>Readable</div></body>",
            "body {background:rgba(237,242,240,.5);color:#223c36} div {background:white}",
        );
        assert_eq!(output.canvas_color, [237, 242, 240, 128]);
        assert_eq!(output.background_quads.len(), 1);
        assert_eq!(output.background_quads[0].color, [255; 4]);
        assert!(output.text_runs.iter().all(|run| run.color == [34, 60, 54, 255]));
        let (_, output) = export("<body>Clear</body>", "body {background:transparent}");
        assert_eq!(output.canvas_color, [0; 4]);
        let (_, output) = export("<body>Default</body>", "");
        assert_eq!(output.canvas_color, [255; 4]);
        let (_, output) = export("<body>Propagated</body>",
            "html {background:transparent} body {background:rgba(0,0,255,.5)}");
        assert_eq!(output.canvas_color, [0, 0, 255, 128]);
    }

    #[test]
    fn expanding_custom_properties_are_bounded_and_allow_consumer_fallback() {
        let mut css = String::from("html {--a0:red;");
        for index in 1..=16 {
            css.push_str(&format!(
                "--a{index}:var(--a{}) var(--a{});",
                index - 1,
                index - 1
            ));
        }
        css.push_str("} body {background:var(--a16,#161616)}");
        let (_, output) = export("<body></body>", &css);
        assert_eq!(output.canvas_color, [22, 22, 22, 255]);
    }

    #[test]
    fn link_fragments_cover_nested_text_and_images_but_not_hidden_content() {
        let (document, output) = export(
            "<a href='/next'><span>nested link</span><img width='30' height='20'></a><a href='/hidden' style='display:none'>hidden</a><a>unlinked</a>",
            "",
        );
        let anchor = (0..document.nodes.len())
            .find(|&id| document.name(id) == "a")
            .unwrap();
        assert!(!output.link_boxes.is_empty());
        assert!(output.link_boxes.iter().all(|hit| hit.node == anchor));
        for run in &output.text_runs {
            if run.text == "nested" || run.text == "link" {
                assert!(
                    output
                        .link_boxes
                        .iter()
                        .any(|hit| hit.rect[0] == run.x && hit.rect[2] == run.advance_px)
                );
            }
        }
        let image = output.image_boxes[0].rect;
        assert!(output.link_boxes.iter().any(|hit| hit.rect[0] <= image[0]
            && hit.rect[1] <= image[1]
            && hit.rect[0] + hit.rect[2] >= image[0] + image[2]
            && hit.rect[1] + hit.rect[3] >= image[1] + image[3]));
    }

    #[test]
    fn link_hover_follows_painted_text_color_without_permanent_borders() {
        let (document, output) = export(
            "<a href='/next'>blue</a><a href='/red' style='color:red'><span>red</span></a><a href='/image'><img width='30' height='20'></a><a href='/hidden' style='visibility:hidden'>hidden</a><a href='/transparent' style='color:transparent'>invisible</a><a href='javascript:void(0)'>unsupported</a><a>plain</a>",
            "",
        );
        let fragments: Vec<_> = output
            .link_boxes
            .iter()
            .filter(|hit| hit.hover_color.is_some())
            .collect();
        assert!(
            fragments
                .iter()
                .any(|hit| hit.hover_color == Some([0, 0, 255, 255]))
        );
        assert!(
            fragments
                .iter()
                .any(|hit| hit.hover_color == Some([255, 0, 0, 255]))
        );
        assert!(output.border_quads.is_empty());
        let first = fragments[0].node;
        let region = fragments[0].rect;
        let links = links::Links::new(&document, output.link_boxes, "https://example.test/");
        let mut viewport = viewport::Viewport::default();
        viewport.resize(1280, 720);
        let x = f64::from(region[0] + region[2] / 2.0);
        let y = f64::from(region[1] + region[3] / 2.0);
        assert_eq!(links.hovered_at(x, y, &viewport), Some(first));
    }

    #[test]
    fn wrapped_link_hover_has_one_outline_per_painted_line() {
        let (document, output) = export(
            "<a href='/next' style='display:block;width:60px'>one two three four five six seven</a>",
            "",
        );
        let fragments: Vec<_> = output
            .link_boxes
            .iter()
            .filter(|hit| hit.hover_color.is_some())
            .copied()
            .collect();
        assert!(fragments.len() > 1);
        for fragment in &fragments {
            assert!(
                output
                    .text_runs
                    .iter()
                    .any(|run| run.x == fragment.rect[0] && run.advance_px == fragment.rect[2])
            );
        }
        let links = links::Links::new(&document, output.link_boxes, "https://example.test/");
        let mut viewport = viewport::Viewport::default();
        viewport.resize_with_origin(1280, 720, 0, 32);
        for fragment in fragments {
            let rect = viewport.clip_rect(fragment.rect).unwrap();
            let x = f64::from(rect[0] + rect[2] / 2.0);
            let y = f64::from(rect[1] + rect[3] / 2.0);
            assert_eq!(links.hovered_at(x, y, &viewport), Some(fragment.node));
        }
    }

    #[test]
    fn css_hover_computes_dark_blue_link_text_without_changing_the_static_color() {
        let (_, output) = export(
            "<p>plain</p><a href='/next'>app</a>",
            "a { color: pink; } a:hover { color: darkblue; }",
        );
        let app = output
            .text_runs
            .iter()
            .find(|run| run.text == "app")
            .unwrap();
        assert_eq!(app.color, [255, 192, 203, 255]);
        assert_eq!(app.hover_color, Some([0, 0, 139, 255]));
        assert!(app.link.is_some());
        assert_eq!(app.paint_color(None), [255, 192, 203, 255]);
        assert_eq!(app.paint_color(app.link), [0, 0, 139, 255]);
        let plain = output
            .text_runs
            .iter()
            .find(|run| run.text == "plain")
            .unwrap();
        assert_eq!(plain.link, None);
        assert_eq!(plain.hover_color, None);
    }

    #[test]
    fn mathml_tokens_are_hidden_and_fallback_images_stay_visible() {
        let (_, output) = export(
            "<math><semantics><mrow><mi>ZZMATH</mi><mo>=</mo><mn>1</mn></mrow><annotation>ZZANNOTATION</annotation></semantics></math><img class='mwe-math-fallback-image-inline' width='40' height='20' alt='formula'>",
            "img { display: none; }",
        );
        assert!(!output.svg.contains("ZZMATH"), "MathML tokens reached layout");
        assert!(!output.svg.contains("ZZANNOTATION"), "annotation reached layout");
        assert_eq!(output.image_boxes.len(), 1);
        assert!((output.image_boxes[0].rect[2] - 40.0).abs() < 1.0);
        assert!((output.image_boxes[0].rect[3] - 20.0).abs() < 1.0);
    }

    #[test]
    fn single_line_select_keeps_options_out_of_taffy_and_paints_one_label() {
        let (document, output) = export(
            "<select style='width:150px;min-height:34px;padding:7px 9px'><option>Rust</option><option selected>TypeScript</option><option>Plain Text</option></select>",
            "",
        );
        let select = (0..document.nodes.len())
            .find(|&id| document.name(id) == "select")
            .unwrap();
        let options: Vec<_> = (0..document.nodes.len())
            .filter(|&id| document.name(id) == "option")
            .collect();
        assert_eq!(options.len(), 3);
        assert!(output.node_rects[select].is_some());
        assert!(options.iter().all(|&id| output.node_rects[id].is_none()));
        assert_eq!(output.select_boxes.len(), 1);
        let select_box = &output.select_boxes[0];
        assert_eq!(select_box.node, select);
        assert_eq!(select_box.labels, ["Rust", "TypeScript", "Plain Text"]);
        assert_eq!(select_box.selected, 1);
        assert_eq!(select_box.option_nodes.len(), 3);
        assert!(select_box.font_size > 0.0);
        let texts: Vec<_> = output.text_runs.iter().map(|run| run.text.as_str()).collect();
        assert!(texts.contains(&"TypeScript"));
        assert!(texts.contains(&"v"));
        assert!(!texts.contains(&"Rust"));
        assert!(!texts.contains(&"Plain Text"));
        assert!(output.node_rects[select].unwrap()[3] <= 60.0);
    }

    #[test]
    fn closed_details_keeps_only_its_first_summary_visible() {
        let (document, output) = export(
            "<details id=closed><summary id=summary>folder</summary><div id=contents><p id=deep>secret</p></div></details>\
             <details id=open open><summary>open</summary><div id=shown>visible</div></details>\
             <details id=outer><summary>outer</summary><details id=inner open><summary>inner</summary><span id=inner-content>nested secret</span></details></details>",
            "#contents{display:block!important}#shown{display:block}",
        );
        let by_id = |wanted: &str| {
            (0..document.nodes.len())
                .find(|&id| {
                    document.element(id).is_some_and(|(_, _, attrs)| {
                        attrs.iter().any(|attr| {
                            attr.namespace.is_none() && attr.name == "id" && attr.value == wanted
                        })
                    })
                })
                .unwrap()
        };
        assert!(output.node_rects[by_id("summary")].is_some());
        assert!(output.node_rects[by_id("contents")].is_none());
        assert!(output.node_rects[by_id("deep")].is_none());
        assert!(output.node_rects[by_id("shown")].is_some());
        assert!(output.node_rects[by_id("inner")].is_none());
        assert!(output.node_rects[by_id("inner-content")].is_none());
        assert!(!output.svg.contains("secret"));
        assert!(output.svg.contains(">visible</text>"));
    }

    fn node<'a>(
        doc: &rp5::Document,
        result: &'a serde_json::Value,
        html_id: &str,
    ) -> &'a serde_json::Value {
        let id = doc
            .nodes
            .iter()
            .enumerate()
            .find(|(id, _)| {
                doc.element(*id).is_some_and(|(_, _, attrs)| {
                    attrs
                        .iter()
                        .any(|attr| attr.name == "id" && attr.value == html_id)
                })
            })
            .unwrap()
            .0;
        result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["node"] == id)
            .unwrap()
    }
    fn text_rect<'a>(
        doc: &rp5::Document,
        result: &'a serde_json::Value,
        html_id: &str,
    ) -> &'a serde_json::Value {
        let parent = doc
            .nodes
            .iter()
            .enumerate()
            .find(|(id, _)| {
                doc.element(*id).is_some_and(|(_, _, attrs)| {
                    attrs
                        .iter()
                        .any(|attr| attr.name == "id" && attr.value == html_id)
                })
            })
            .unwrap()
            .0;
        let child = doc.nodes[parent]
            .children
            .iter()
            .copied()
            .find(|id| matches!(doc.nodes[*id].kind, rp5::NodeKind::Text(_)))
            .unwrap();
        result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["node"] == child)
            .unwrap()
    }
    #[test]
    fn text_runs_and_svg_share_baselines_widths_and_escaped_unicode() {
        let doc = rp5::parse("<div>A&amp;Ω\nB&lt;</div><span class='hide'>invisible</span>");
        let mut css = css::Css::default();
        css.add_sheet(
            lightningcss::stylesheet::StyleSheet::parse(
                "div{font-size:22px;line-height:30px;white-space:pre}.hide{display:none}",
                Default::default(),
            )
            .unwrap()
            .into_owned(),
        );
        let output = layout::compute(&doc, &css, (1280, 720)).unwrap();
        assert_eq!(output.text_runs.len(), 2);
        assert_eq!(output.svg.matches("<text ").count(), 2);
        for run in &output.text_runs {
            assert_eq!(run.size_px, 44.0);
            assert_eq!(run.advance_px, layout::estimate_text_width(&run.text, 44.0));
            assert!(output.svg.contains(&format!(
                "<text x=\"{}\" y=\"{}\" font-size=\"{}\"",
                run.x, run.baseline_y, run.size_px,
            )));
            assert!(
                output
                    .svg
                    .contains(&format!("textLength=\"{}\"", run.advance_px))
            );
        }
        assert_eq!(output.text_runs[0].text, "A&Ω");
        assert_eq!(output.text_runs[1].text, "B<");
        assert!(
            (output.text_runs[1].baseline_y - output.text_runs[0].baseline_y - 60.0).abs() < 0.001
        );
        assert!(output.svg.contains("A&amp;Ω</text>"));
        assert!(output.svg.contains("B&lt;</text>"));
    }
    #[test]
    fn text_color_inherits_and_uses_the_cascade_without_changing_geometry() {
        let doc = rp5::parse("<div><span>A</span><b>B</b><i>C</i></div>");
        let mut css = css::Css::default();
        css.add_sheet(
            lightningcss::stylesheet::StyleSheet::parse(
            "div{color:#123456}b{color:red!important}b{color:blue}i{color:red;color:currentColor}",
                Default::default(),
            )
            .unwrap()
            .into_owned(),
        );
        let output = layout::compute(&doc, &css, (1280, 720)).unwrap();
        let colors: Vec<_> = output.text_runs.iter().map(|run| run.color).collect();
        assert_eq!(
            colors,
            [
                [0x12, 0x34, 0x56, 255],
                [255, 0, 0, 255],
                [0x12, 0x34, 0x56, 255]
            ]
        );
        assert!(output.svg.contains("fill=\"#123456\""));
        assert!(output.svg.contains("fill=\"#ff0000\""));
    }
    #[test]
    fn zero_size_subtree_and_whitespace_do_not_emit_invalid_or_empty_ink_runs() {
        let (doc, output) = export(
            "<div id='zero'>zero<span>inherited zero</span></div><div id='space'>   </div><div>ink</div>",
            "#zero{font-size:0}#space{white-space:pre}",
        );
        assert_eq!(
            output
                .text_runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<Vec<_>>(),
            ["ink"]
        );
        assert_eq!(output.svg.matches("<text ").count(), 1);
        assert!(
            output
                .text_runs
                .iter()
                .all(|run| run.size_px.is_finite() && run.size_px > 0.0)
        );
        let json = serde_json::from_str(&output.json).unwrap();
        assert_eq!(text_rect(&doc, &json, "zero")["rect"]["height"], 0.0);
        assert_eq!(text_rect(&doc, &json, "space")["rect"]["height"], 22.0);
        assert_eq!(text_rect(&doc, &json, "space")["rect"]["width"], 36.0);
    }
    #[test]
    fn pre_wrap_preserves_space_columns_and_reserves_every_emitted_line() {
        let (doc, output) = export(
            "<div id='wrapped'>a        b</div><div id='next'>next</div>",
            "#wrapped{white-space:pre-wrap;width:24px}",
        );
        let json = serde_json::from_str(&output.json).unwrap();
        let wrapped = &text_rect(&doc, &json, "wrapped")["rect"];
        assert_eq!(wrapped["height"], 110.0);
        assert!(
            node(&doc, &json, "next")["rect"]["top"].as_f64().unwrap()
                >= wrapped["bottom"].as_f64().unwrap()
        );
        let a = output
            .text_runs
            .iter()
            .find(|run| run.text.starts_with('a'))
            .unwrap();
        let b = output
            .text_runs
            .iter()
            .find(|run| run.text.ends_with('b'))
            .unwrap();
        assert_eq!(b.baseline_y - a.baseline_y, 88.0);
        assert!(
            output
                .text_runs
                .iter()
                .all(|run| !run.text.trim().is_empty())
        );
    }
    #[test]
    fn normal_trailing_space_reserves_advance_without_a_phantom_line() {
        let (doc, output) = export(
            "<div id='wrapped'>aa </div><div id='next'>next</div>",
            "#wrapped{width:24px}",
        );
        let json = serde_json::from_str(&output.json).unwrap();
        assert_eq!(text_rect(&doc, &json, "wrapped")["rect"]["height"], 22.0);
        assert_eq!(output.text_runs[0].text, "aa");
        assert_eq!(output.text_runs[0].advance_px, 24.0);
        assert!(
            output
                .text_runs
                .iter()
                .all(|run| !run.text.trim().is_empty())
        );
    }
    #[test]
    fn zero_opacity_fade_slides_keep_layout_but_only_the_current_slide_paints() {
        let (doc, output) = export(
            "<div data-animation-type='fade'><div data-wrapper><div><h2 id='old'>Old headline</h2><h2 id='current' data-current>Current headline</h2></div></div></div>",
            "[data-animation-type=fade] [data-wrapper]>div>*{position:absolute;opacity:0}[data-animation-type=fade] [data-wrapper]>div>*[data-current]{opacity:1;z-index:1}",
        );
        let json = serde_json::from_str(&output.json).unwrap();
        for id in ["old", "current"] {
            assert!(!node(&doc, &json, id)["rect"].is_null());
        }
        assert_eq!(node(&doc, &json, "old")["paint_visible"], false);
        assert_eq!(node(&doc, &json, "current")["paint_visible"], true);
        let ink = output
            .text_runs
            .iter()
            .map(|run| run.text.as_str())
            .collect::<String>();
        assert_eq!(ink, "Currentheadline");
        let old_id = node(&doc, &json, "old")["node"].as_u64().unwrap();
        let current_id = node(&doc, &json, "current")["node"].as_u64().unwrap();
        assert!(
            !output
                .svg
                .contains(&format!("<title>node {old_id}</title>"))
        );
        assert!(
            output
                .svg
                .contains(&format!("<title>node {current_id}</title>"))
        );
    }
    #[test]
    fn zero_opacity_ancestor_cannot_be_overridden_but_own_cascade_can() {
        let (doc, output) = export(
            "<div id='zero'><span id='child'>Hidden</span></div><div id='winner'>Visible</div>",
            "#zero{opacity:0}#child{opacity:1}#winner{opacity:0;opacity:1}",
        );
        let json = serde_json::from_str(&output.json).unwrap();
        assert_eq!(node(&doc, &json, "child")["paint_visible"], false);
        assert_eq!(node(&doc, &json, "winner")["paint_visible"], true);
        assert!(!node(&doc, &json, "zero")["rect"].is_null());
        assert_eq!(
            output
                .text_runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<Vec<_>>(),
            ["Visible"]
        );
    }
    #[test]
    fn translate_and_opacity_animation_reaches_layout_with_block_glyphs() {
        let doc = rp5::parse("<pre id='logo'>\u{2588}\u{2591}\u{2592}\u{2593}</pre>");
        let mut css = css::Css::default();
        css.add_sheet(
            lightningcss::stylesheet::StyleSheet::parse(
                "#logo{opacity:0;transform:translateX(-24px);animation:reveal 1.5s cubic-bezier(.23,.73,.76,.26) forwards}\n@keyframes reveal{0%,10%{transform:translateX(-24px);opacity:0}100%{transform:translateX(0);opacity:1}}",
                Default::default(),
            )
            .unwrap()
            .into_owned(),
        );
        let hidden = layout::compute_at(&doc, &css, (1280, 720), 0.0).unwrap();
        assert!(hidden.text_runs.is_empty());
        let revealing = layout::compute_at(&doc, &css, (1280, 720), 800.0).unwrap();
        assert_eq!(revealing.text_runs.len(), 1);
        assert!(revealing.text_runs[0].color[3] > 0);
        assert!(revealing.text_runs[0].color[3] < 255);
        let finished = layout::compute_at(&doc, &css, (1280, 720), 1600.0).unwrap();
        assert_eq!(finished.text_runs.len(), 1);
        assert_eq!(finished.text_runs[0].color[3], 255);
        assert!(revealing.text_runs[0].x < finished.text_runs[0].x);
        assert_eq!(finished.text_runs[0].clip, None);
        assert_eq!(
            finished.text_runs[0].text,
            "\u{2588}\u{2591}\u{2592}\u{2593}"
        );
        assert_eq!(finished.animation_end_ms, Some(1500.0));
        assert!(finished.svg.contains("\u{2588}\u{2591}\u{2592}\u{2593}"));
    }
    #[test]
    fn translate_y_animation_moves_solid_paint_and_text_without_reflow() {
        let doc = rp5::parse("<div id='panel'><span id='label'>X</span></div>");
        let mut css = css::Css::default();
        css.add_sheet(
            lightningcss::stylesheet::StyleSheet::parse(
                "#panel{width:100px;height:40px;background:red;transform:translate(-4px,-10px);animation:drop 1s linear forwards}\n@keyframes drop{from{transform:translate(-4px,-10px)}to{transform:translate(0px,10px)}}",
                Default::default(),
            )
            .unwrap()
            .into_owned(),
        );
        let start = layout::compute_at(&doc, &css, (1280, 720), 0.0).unwrap();
        let end = layout::compute_at(&doc, &css, (1280, 720), 1000.0).unwrap();
        assert_eq!(start.background_quads.len(), 1);
        assert_eq!(end.background_quads.len(), 1);
        let start_run = start.text_runs.iter().find(|run| run.text == "X").unwrap();
        let end_run = end.text_runs.iter().find(|run| run.text == "X").unwrap();
        assert!(end_run.x > start_run.x);
        assert!((end_run.baseline_y - start_run.baseline_y - 20.0).abs() < 0.01);
        assert!((end.background_quads[0].rect[1] - start.background_quads[0].rect[1] - 20.0).abs() < 0.01);
        assert_eq!(end.background_quads[0].rect[3], start.background_quads[0].rect[3]);
    }
    #[test]
    fn titled_links_reserve_both_tooltip_lines_for_the_atlas() {
        let (_, output) = export(
            "<a href='/calculator.bp' title='SHA-256 8bdd67a147661ea32bf6cc91b4680e63a7d1efef43ae6019980ee1c69590ffe5'>calculator.bp</a>",
            "",
        );
        let lines: Vec<_> = output
            .tooltip_runs
            .iter()
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "SHA-256");
        assert_eq!(
            lines[1],
            "8bdd67a147661ea32bf6cc91b4680e63a7d1efef43ae6019980ee1c69590ffe5"
        );
    }
    #[test]
    fn apps_grid_places_the_catalog_in_three_columns() {
        let (_, output) = export(
            "<ul><li>one.bp</li><li>two.bp</li><li>three.bp</li><li>four.bp</li><li>five.bp</li><li>six.bp</li></ul>",
            "ul{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px 24px;padding-left:28px;margin:0}li{margin:0;min-width:0}",
        );
        let mut columns: Vec<i32> = output
            .text_runs
            .iter()
            .map(|run| run.x.round() as i32)
            .collect();
        columns.sort_unstable();
        columns.dedup();
        assert_eq!(columns.len(), 3, "text runs should occupy three grid columns");
    }
    #[test]
    fn inherited_visibility_can_be_overridden_by_a_visible_child() {
        let (doc, output) = export(
            "<div id='hidden'>Hidden<span>Inherited</span><span id='visible'>Shown</span></div><div id='collapse'>Collapsed</div>",
            "#hidden{visibility:hidden}#visible{visibility:visible}#collapse{visibility:collapse}",
        );
        let json = serde_json::from_str(&output.json).unwrap();
        assert_eq!(node(&doc, &json, "hidden")["paint_visible"], false);
        assert_eq!(node(&doc, &json, "visible")["paint_visible"], true);
        assert_eq!(node(&doc, &json, "collapse")["paint_visible"], false);
        assert!(!node(&doc, &json, "collapse")["rect"].is_null());
        assert_eq!(
            output
                .text_runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<Vec<_>>(),
            ["Shown"]
        );
    }
    #[test]
    fn default_text_doubles_the_six_by_eleven_source_cell() {
        assert_eq!(layout::estimate_text_width("xx", 11.0), 12.0);
        let (doc, json) = run("<div id='p' style='width:36px'>xx</div>", "");
        assert_eq!(text_rect(&doc, &json, "p")["rect"]["height"], 22.0);
        assert_eq!(text_rect(&doc, &json, "p")["rect"]["width"], 24.0);
    }
    #[test]
    fn inherited_font_size_scales_advance_and_normal_line_height() {
        assert_eq!(layout::estimate_text_width("x", 22.0), 12.0);
        let (doc, json) = run(
            "<div id='p' style='width:52px'><span id='c'>xx</span></div>",
            "#p{font-size:22px}",
        );
        assert_eq!(text_rect(&doc, &json, "c")["rect"]["height"], 44.0);
    }
    #[test]
    fn font_shorthand_sets_size_and_numeric_line_height() {
        let (doc, json) = run(
            "<div id='p' style='width:52px'><span id='c'>xx</span></div>",
            "#p{font:22px/2 monospace}",
        );
        assert_eq!(text_rect(&doc, &json, "c")["rect"]["height"], 88.0);
    }
    #[test]
    fn inherited_absolute_and_numeric_line_height_survive_child_font_size() {
        let (doc, json) = run(
            "<div id='p' style='width:52px'><span id='a'>xx</span><span id='b'>xx</span></div>",
            "#p{font-size:22px;line-height:30px}#a{font-size:11px}#b{font-size:22px}",
        );
        assert_eq!(text_rect(&doc, &json, "a")["rect"]["height"], 60.0);
        let (doc, json) = run(
            "<div id='p' style='width:52px'><span id='c'>xx</span></div>",
            "#p{font-size:11px;line-height:1.5}#c{font-size:22px}",
        );
        assert_eq!(text_rect(&doc, &json, "c")["rect"]["height"], 66.0);
    }
    #[test]
    fn relative_font_size_resolves_against_inherited_size_and_cascade_winner() {
        let (doc, json) = run(
            "<div id='p' style='width:24px'><span id='c' class='x'>x</span></div>",
            "#p{font-size:22px}#c{font-size:2em;line-height:50px}.x{font-size:smaller}",
        );
        assert_eq!(text_rect(&doc, &json, "c")["rect"]["height"], 100.0);
    }
    #[test]
    fn page_text_scale_is_applied_once_through_nested_relative_fonts() {
        let (doc, json) = run(
            "<html id='root'><body><div id='parent'><div id='inherited'>a</div><div id='half'><div id='em'><div id='percent'>b</div></div></div><div id='rem'>c</div><div id='larger'>d</div><div id='smaller'>e</div><div id='keyword'>f</div></div></body></html>",
            "html{font-size:10px}#parent{font-size:20px}#half{font-size:50%}#em{font-size:2em}#percent{font-size:100%}#rem{font-size:1.5rem}#larger{font-size:larger}#smaller{font-size:smaller}#keyword{font-size:medium}",
        );
        for (id, expected) in [
            ("root", 20.0),
            ("parent", 40.0),
            ("inherited", 40.0),
            ("half", 20.0),
            ("em", 40.0),
            ("percent", 40.0),
            ("rem", 30.0),
            ("larger", 48.0),
            ("smaller", 40.0 / 1.2),
            ("keyword", 32.0),
        ] {
            let actual = node(&doc, &json, id)["text_metrics"]["font_size"]
                .as_f64()
                .unwrap();
            assert!((actual - expected).abs() < 0.001, "{id}: {actual} != {expected}");
        }
    }
    #[test]
    fn font_enlargement_preserves_distance_geometry_and_the_viewport() {
        let (doc, output) = export(
            "<div id='box'></div><div id='px'>p</div><div id='mm'>m</div><div id='pt'>t</div><div id='viewport'>v</div>",
            "#box{width:10mm;height:5mm;padding:4px;border:1px solid red;box-sizing:border-box}#px{font-size:12px}#mm{font-size:10mm}#pt{font-size:9pt}#viewport{font-size:1vw}",
        );
        let json: serde_json::Value = serde_json::from_str(&output.json).unwrap();
        assert_eq!(json["viewport"], serde_json::json!({"width":1280,"height":720}));
        assert_eq!(json["page_text_scale"], 2.0);
        assert_eq!(json["default_font_size"], 22.0);
        let rect = &node(&doc, &json, "box")["rect"];
        assert_eq!(rect["width"], 38.0);
        assert_eq!(rect["height"], 19.0);
        for (text, expected) in [("p", 24.0), ("m", 20.0 * 96.0 / 25.4), ("t", 24.0), ("v", 25.6)] {
            let actual = output.text_runs.iter().find(|run| run.text == text).unwrap().size_px;
            assert!((f64::from(actual) - expected).abs() < 0.001, "{text}: {actual} != {expected}");
        }
        assert_eq!(output.line_extent.0, 1280);
        assert!(output.svg.contains("viewBox=\"0 0 1280 720\""));
    }
    #[test]
    fn line_height_lengths_and_ratios_follow_the_larger_text_once() {
        let (doc, json) = run(
            "<div id='parent'><div id='inherited'>a</div></div><div id='number'>b</div><div id='percent'>c</div><div id='em'>d</div><div id='rem'>e</div><div id='px'>f</div>",
            "html{font-size:10px}body{font-size:10px}#parent{line-height:3em}#inherited{font-size:50%}#number{line-height:1.5}#percent{line-height:150%}#em{line-height:1.5em}#rem{line-height:2rem}#px{line-height:15px}",
        );
        for (id, expected) in [
            ("parent", 60.0),
            ("inherited", 60.0),
            ("number", 30.0),
            ("percent", 30.0),
            ("em", 30.0),
            ("rem", 40.0),
            ("px", 30.0),
        ] {
            let actual = node(&doc, &json, id)["text_metrics"]["line_height"]
                .as_f64()
                .unwrap();
            assert!((actual - expected).abs() < 0.001, "{id}: {actual} != {expected}");
        }
        assert_eq!(node(&doc, &json, "inherited")["text_metrics"]["font_size"], 10.0);
    }
    #[test]
    fn larger_default_text_fits_fewer_characters_without_enlarging_the_box() {
        assert_eq!(layout::estimate_text_width("abcdef", 11.0), 36.0);
        let (doc, output) = export(
            "<div id='box'>abcdef</div>",
            "#box{width:36px;height:100px;white-space:pre-wrap}",
        );
        let json = serde_json::from_str(&output.json).unwrap();
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 36.0);
        assert_eq!(node(&doc, &json, "box")["rect"]["height"], 100.0);
        let lines: Vec<_> = output.text_runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(lines, ["abc", "def"]);
        assert!(output.text_runs.iter().all(|run| run.size_px == 22.0 && run.advance_px == 36.0));
        assert!((output.text_runs[1].baseline_y - output.text_runs[0].baseline_y - 22.0).abs() < 0.001);
    }
    #[test]
    fn wrapping_uses_available_content_width() {
        let (doc, json) = run("<div id='p' style='width:36px'>aa aa aa</div>", "");
        let r = &text_rect(&doc, &json, "p")["rect"];
        assert_eq!(r["height"], 66.0);
    }
    #[test]
    fn typed_inline_dimensions_include_padding_and_border() {
        let (doc, json) = run(
            "<div id='box' style='width:200px;height:50px;padding:10px;border:1px solid red'></div>",
            "",
        );
        let r = &node(&doc, &json, "box")["rect"];
        assert_eq!(r["width"], 222.0);
        assert_eq!(r["height"], 72.0);
        assert_eq!(
            r["right"].as_f64().unwrap() - r["left"].as_f64().unwrap(),
            222.0
        );
    }
    #[test]
    fn none_hides_descendants() {
        let (doc, json) = run(
            "<div id='outer'><div id='child'>Text</div></div>",
            "#outer{display:none}",
        );
        assert!(node(&doc, &json, "outer")["rect"].is_null());
        assert!(node(&doc, &json, "child")["rect"].is_null());
    }
    #[test]
    fn important_stylesheet_beats_normal_inline() {
        let (doc, json) = run(
            "<div id='box' class='box' style='width:200px'></div>",
            "div{width:30px}.box{width:50px}#box{width:100px!important}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 100.0);
    }
    #[test]
    fn flex_places_children_horizontally() {
        let (doc, json) = run(
            "<div style='display:flex;width:300px'><div id='a' style='width:100px;height:20px'></div><div id='b' style='width:100px;height:20px'></div></div>",
            "",
        );
        let a = &node(&doc, &json, "a")["rect"];
        let b = &node(&doc, &json, "b")["rect"];
        assert_eq!(a["top"], b["top"]);
        assert!(b["left"].as_f64().unwrap() > a["left"].as_f64().unwrap());
    }
    #[test]
    fn compact_dimensions_preserve_auto_length_and_zero() {
        use taffy::prelude::*;
        use taffy::style::{ExpandedDimension, ExpandedLengthPercentageAuto};
        assert_eq!(
            LengthPercentageAuto::from_length(0.0).expand(),
            ExpandedLengthPercentageAuto::Length(0.0)
        );
        assert_eq!(
            LengthPercentageAuto::AUTO.expand(),
            ExpandedLengthPercentageAuto::Auto
        );
        assert_eq!(
            Dimension::from_percent(0.5).expand(),
            ExpandedDimension::Percent(0.5)
        );
        let styles: Vec<Style> = vec![Style::default(); 16];
        for style in styles {
            assert_eq!(
                style.margin.top.expand(),
                ExpandedLengthPercentageAuto::Length(0.0)
            );
            assert!(style.size.height.is_auto());
        }
    }

    #[test]
    fn viewport_units_resolve_against_both_axes() {
        let (doc, json) = run(
            "<div id='box' style='width:50vw;height:25vh;box-sizing:border-box;padding:1vmin'></div>",
            "",
        );
        let rect = &node(&doc, &json, "box")["rect"];
        assert_eq!(rect["width"], 640.0);
        assert_eq!(rect["height"], 180.0);
        let (doc, json) = run(
            "<div id='box' style='width:10vmax;height:10vmin;box-sizing:border-box'></div>",
            "",
        );
        let rect = &node(&doc, &json, "box")["rect"];
        assert_eq!(rect["width"], 128.0);
        assert_eq!(rect["height"], 72.0);
    }
    #[test]
    fn maximum_sizes_and_box_sizing_are_applied() {
        let (doc, json) = run(
            "<div id='box' style='width:500px;height:500px;max-width:100px;max-height:80px;box-sizing:border-box'></div>",
            "",
        );
        let rect = &node(&doc, &json, "box")["rect"];
        assert_eq!(rect["width"], 100.0);
        assert_eq!(rect["height"], 80.0);
    }
    #[test]
    fn authored_border_changes_box_dimensions() {
        let (doc, json) = run(
            "<div id='box' style='width:100px;border:3px solid red'></div>",
            "",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 106.0);
        let (doc, json) = run(
            "<div id='box' style='width:100px;border:none;border-width:10px'></div>",
            "",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 100.0);
    }
    #[test]
    fn complex_selectors_match_ancestors_attributes_and_nth_child() {
        let (doc, json) = run(
            "<section class='panel'><div></div><div id='box' data-x='yes'></div></section>",
            ".panel > div[data-x='yes']:not(.skip):nth-child(2){width:123px}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 123.0);
        let (doc, json) = run(
            "<section><i></i><div id='box'></div></section>",
            "section i + div{width:99px}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 99.0);
    }
    #[test]
    fn viewport_media_queries_and_print_filtering() {
        let (doc, json) = run(
            "<div id='box'></div>",
            "#box{width:20px}@media screen and (min-width:1000px) and (orientation:landscape){#box{width:100px}}@media print{#box{width:999px}}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 100.0);
        let (doc, json) = run(
            "<div id='box'></div>",
            "@media (600px < width < 1400px){#box{width:88px}}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 88.0);
    }
    #[test]
    fn larger_page_text_does_not_shift_font_relative_media_breakpoints() {
        let (doc, json) = run(
            "<div id='box'></div>",
            "#box{width:20px;height:10px}@media (min-width:100em){#box{width:100px}}@media (min-width:100rem){#box{height:80px}}",
        );
        let rect = &node(&doc, &json, "box")["rect"];
        assert_eq!(rect["width"], 100.0);
        assert_eq!(rect["height"], 80.0);
    }
    #[test]
    fn inline_spans_and_links_share_a_line() {
        let (doc, json) = run(
            "<div style='width:200px'><span id='a'>xx</span><a id='b'>xx</a></div>",
            "",
        );
        let a = &node(&doc, &json, "a")["rect"];
        let b = &node(&doc, &json, "b")["rect"];
        assert_eq!(a["top"], b["top"]);
        assert_eq!(a["right"], b["left"]);
    }
    #[test]
    fn inherited_text_alignment_centers_the_inline_run() {
        let (doc, json) = run(
            "<div id='box' style='width:100px;text-align:center'>xx</div>",
            "",
        );
        let rect = &node(&doc, &json, "box")["rect"];
        let text = &text_rect(&doc, &json, "box")["rect"];
        assert_eq!(
            text["left"].as_f64().unwrap(),
            rect["left"].as_f64().unwrap() + 38.0
        );
    }
    #[test]
    fn html_source_order_wins_over_download_completion_order() {
        let doc = rp5::parse(
            "<link rel='stylesheet' href='/a.css'><link rel='stylesheet' href='/b.css'><div id='box'></div>",
        );
        let mut css = css::Css::default();
        css.parse_document(&doc, "https://order.example/");
        netfs::complete("https://order.example/b.css", "#box{width:200px}");
        css.poll_downloads();
        netfs::complete("https://order.example/a.css", "#box{width:100px}");
        css.poll_downloads();
        let export = layout::compute(&doc, &css, (1280, 720)).unwrap();
        let json: serde_json::Value = serde_json::from_str(&export.json).unwrap();
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 200.0);
    }
    #[test]
    fn imports_precede_the_importing_sheets_declarations() {
        let doc =
            rp5::parse("<style>@import '/a.css';#box{width:200px}</style><div id='box'></div>");
        let mut css = css::Css::default();
        css.parse_document(&doc, "https://imports.example/");
        netfs::complete("https://imports.example/a.css", "#box{width:100px}");
        css.poll_downloads();
        let export = layout::compute(&doc, &css, (1280, 720)).unwrap();
        let json: serde_json::Value = serde_json::from_str(&export.json).unwrap();
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 200.0);
    }
    #[test]
    fn example_page_gets_180_units_of_top_padding_and_a_width_limit() {
        let (doc, json) = run(
            "<body id='box'><p id='text'>Example page text</p></body>",
            "body{font:16px/1.6 monospace;max-width:26em;margin:auto;padding:25vh 2em 2em;text-align:center}",
        );
        let body = &node(&doc, &json, "box")["rect"];
        let paragraph = &node(&doc, &json, "text")["rect"];
        assert_eq!(body["width"], 960.0);
        assert!(paragraph["top"].as_f64().unwrap() >= 180.0);
    }
    #[test]
    fn preformatted_text_preserves_line_breaks() {
        let (doc, json) = run("<pre id='box'>aa\n bb</pre>", "");
        assert_eq!(text_rect(&doc, &json, "box")["rect"]["height"], 44.0);
    }
    #[test]
    fn index_keys_the_subject_instead_of_its_ancestor() {
        let (doc, json) = run(
            "<section id='ancestor' class='parent'><div id='box' class='child'></div></section>",
            "#ancestor > .child{width:83px}.parent #box{height:47px}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 83.0);
        assert_eq!(node(&doc, &json, "box")["rect"]["height"], 47.0);
    }
    #[test]
    fn grouped_candidate_selectors_keep_maximum_specificity_and_order() {
        let (doc, json) = run(
            "<div id='box' class='a b a'></div>",
            ".a,#box,.b{width:83px}.a.b{width:42px}#box{height:47px}#box{height:51px}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 83.0);
        assert_eq!(node(&doc, &json, "box")["rect"]["height"], 51.0);
    }
    #[test]
    fn functional_and_universal_selectors_remain_candidates() {
        let (doc, json) = run(
            "<div id='box' class='a'></div>",
            "*{height:25px}:is(.a,.b){width:83px}:not(.other){min-height:47px}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 83.0);
        assert_eq!(node(&doc, &json, "box")["rect"]["height"], 47.0);
    }
    #[test]
    fn attribute_buckets_still_check_values() {
        let (doc, json) = run(
            "<div id='box' data-size='wide'></div>",
            "[data-size]{height:47px}[data-size=wide]{width:83px}[data-size=narrow]{width:42px}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 83.0);
        assert_eq!(node(&doc, &json, "box")["rect"]["height"], 47.0);
    }
    #[test]
    fn prepared_media_rules_are_reselected_for_each_viewport() {
        let doc = rp5::parse(
            "<style>#box{width:83px}@media(max-width:600px){#box{width:42px}}</style><div id='box'></div>",
        );
        let mut css = css::Css::default();
        css.parse_document(&doc, "https://viewport.example/");
        for (width, expected) in [(1280, 83.0), (400, 42.0), (1280, 83.0)] {
            let export = layout::compute(&doc, &css, (width, 720)).unwrap();
            let json = serde_json::from_str(&export.json).unwrap();
            assert_eq!(node(&doc, &json, "box")["rect"]["width"], expected);
        }
    }
    #[test]
    fn static_rejection_does_not_prune_negated_or_alternative_pseudos() {
        let (doc, json) = run(
            "<div id='box' class='a'></div>",
            ":hover{width:42px}#box::before{width:42px}:not(:hover){width:83px}:is(:hover,.a){height:47px}",
        );
        assert_eq!(node(&doc, &json, "box")["rect"]["width"], 83.0);
        assert_eq!(node(&doc, &json, "box")["rect"]["height"], 47.0);
    }
    #[test]
    fn cached_sibling_positions_ignore_text_and_comments() {
        let (doc, json) = run(
            "<section><div id='first'></div>words<!-- ignored --><span id='middle'></span><div id='last'></div></section>",
            "div:first-of-type{width:83px}div:last-of-type{width:42px}span+div{height:47px}div~div{min-height:61px}",
        );
        assert_eq!(node(&doc, &json, "first")["rect"]["width"], 83.0);
        assert_eq!(node(&doc, &json, "last")["rect"]["width"], 42.0);
        assert_eq!(node(&doc, &json, "last")["rect"]["height"], 61.0);
    }
    #[test]
    fn cached_nth_positions_handle_reverse_and_negative_sequences() {
        let (doc, json) = run(
            "<section><div id='first'></div><span id='middle'></span><div id='last'></div></section>",
            ":nth-child(-n+2){height:47px}div:nth-last-of-type(2){width:83px}:nth-last-child(1){width:42px}",
        );
        assert_eq!(node(&doc, &json, "first")["rect"]["height"], 47.0);
        assert_eq!(node(&doc, &json, "middle")["rect"]["height"], 47.0);
        assert_eq!(node(&doc, &json, "last")["rect"]["height"], 0.0);
        assert_eq!(node(&doc, &json, "first")["rect"]["width"], 83.0);
        assert_eq!(node(&doc, &json, "last")["rect"]["width"], 42.0);
    }
}

// The image service mock transports handles and metadata only, just like the SDK.
pub mod image_mock {
    use super::ui4_scene::SurfImageInfo;
    use std::cell::RefCell;
    use std::collections::HashMap;
    #[derive(Default)]
    pub struct Service {
        pub generation: u64,
        pub requests: Vec<(String, String, String, u32, u32, u64)>,
        pub statuses: usize,
        pub live: HashMap<u32, SurfImageInfo>,
        pub released: Vec<u32>,
        pub next: u32,
        pub reset_busy: bool,
        pub request_busy: bool,
        pub status_busy: bool,
        pub release_busy: bool,
    }
    thread_local! { pub static SERVICE: RefCell<Service> = RefCell::new(Service::default()); }
    pub fn reset() {
        SERVICE.with(|service| *service.borrow_mut() = Service::default());
    }
}
pub mod ui4_scene {
    use super::{image_mock::SERVICE, ui4_winit::Error};
    pub const SURF_IMAGE_READY: u32 = 1;
    pub const SURF_IMAGE_FAILED: u32 = 2;
    #[derive(Clone, Copy, Default)]
    pub struct SurfImageInfo {
        pub state: u32,
        pub sprite_id: u32,
        pub width: u32,
        pub height: u32,
        pub generation: u64,
        pub error: i32,
    }
    pub fn surf_image_reset(_: u32, generation: u64) -> Result<(), Error> {
        SERVICE.with(|service| {
            let mut service = service.borrow_mut();
            if std::mem::take(&mut service.reset_busy) {
                return Err(Error::Busy);
            }
            service.generation = generation;
            service.live.clear();
            Ok(())
        })
    }
    pub fn surf_image_request(
        _: u32,
        url: &str,
        root: &str,
        host: &str,
        width: u32,
        height: u32,
        generation: u64,
    ) -> Result<u32, Error> {
        SERVICE.with(|service| {
            let mut service = service.borrow_mut();
            if std::mem::take(&mut service.request_busy) {
                return Err(Error::Busy);
            }
            service.next += 1;
            let ticket = service.next;
            service.requests.push((
                url.into(),
                root.into(),
                host.into(),
                width,
                height,
                generation,
            ));
            service.live.insert(
                ticket,
                SurfImageInfo {
                    generation,
                    width,
                    height,
                    ..Default::default()
                },
            );
            Ok(ticket)
        })
    }
    pub fn surf_image_status(_: u32, ticket: u32) -> Result<SurfImageInfo, Error> {
        SERVICE.with(|service| {
            let mut service = service.borrow_mut();
            service.statuses += 1;
            if std::mem::take(&mut service.status_busy) {
                return Err(Error::Busy);
            }
            service.live.get(&ticket).copied().ok_or(Error::NotFound)
        })
    }
    pub fn surf_image_release(_: u32, ticket: u32) -> Result<(), Error> {
        SERVICE.with(|service| {
            let mut service = service.borrow_mut();
            if std::mem::take(&mut service.release_busy) {
                return Err(Error::Busy);
            }
            service.released.push(ticket);
            service.live.remove(&ticket);
            Ok(())
        })
    }
}
pub mod ui4_winit {
    #[derive(Clone, Copy, Debug, Default)]
    pub struct ButtonRegion {
        pub x: i32,
        pub y: i32,
        pub width: u32,
        pub height: u32,
        pub clip_x: i32,
        pub clip_y: i32,
        pub clip_width: u32,
        pub clip_height: u32,
        pub border_rgba: u32,
    }

    #[derive(Clone, Copy, Debug)]
    pub struct SurfTextRun<'a> {
        pub text: &'a str,
        pub x: f32,
        pub baseline_y: f32,
        pub size_px: f32,
        pub advance_px: f32,
        pub rgba: u32,
    }
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Error {
        Busy,
        NotFound,
        Invalid,
        InvalidState,
    }
    #[derive(Clone, Copy, Debug, Default)]
    pub struct SpriteCorner {
        pub x: f32,
        pub y: f32,
        pub u: f32,
        pub v: f32,
    }
    #[derive(Clone, Copy, Debug, Default)]
    pub struct SpriteQuad {
        pub sprite_id: u32,
        pub c0: SpriteCorner,
        pub c1: SpriteCorner,
        pub c2: SpriteCorner,
        pub c3: SpriteCorner,
        pub color_rgba: u32,
        pub source_over: bool,
    }
    #[derive(Default)]
    pub struct SceneTarget {
        pub draws: Vec<SpriteQuad>,
        pub fail_sprite: Option<u32>,
        pub draw_error: Option<Error>,
        pub lease: bool,
        pub quarantined: bool,
        pub unretired: bool,
        pub cancel_on_sprite_error: bool,
        pub sprite_calls: usize,
        pub gpu_frame: bool,
        pub clear_color: Option<u32>,
    }
    impl SceneTarget {
        pub fn render_target(&self) -> u32 {
            1
        }
        pub fn begin(&mut self, clear: u32) -> Result<(), Error> {
            if self.quarantined {
                return Err(Error::Busy);
            }
            if self.lease {
                return Err(Error::InvalidState);
            }
            self.lease = true;
            self.clear_color = Some(clear);
            Ok(())
        }
        pub fn begin_gpu_frame(&mut self) -> Result<(), Error> {
            self.begin(0)?;
            self.gpu_frame = true;
            Ok(())
        }
        pub fn text_probe(&self) -> Result<(), Error> {
            if !self.lease || self.unretired {
                Err(Error::InvalidState)
            } else {
                Ok(())
            }
        }
        pub fn draw_sprite_quads(&mut self, quads: &[SpriteQuad]) -> Result<(), Error> {
            self.sprite_calls += 1;
            let error = self.draw_error.or_else(|| {
                if quads
                    .iter()
                    .any(|quad| Some(quad.sprite_id) == self.fail_sprite)
                {
                    Some(Error::NotFound)
                } else {
                    None
                }
            });
            if let Some(error) = error {
                if self.cancel_on_sprite_error {
                    self.lease = false;
                }
                return Err(error);
            }
            self.draws.extend_from_slice(quads);
            Ok(())
        }
    }
}
#[path = "../../../src/snapshot.rs"]
mod snapshot;
pub mod env {
    pub fn var(_: &str) -> Result<String, ()> {
        Err(())
    }
}
pub mod fs_mock {
    use std::cell::RefCell;
    pub struct Record {
        pub path: Vec<u8>,
        pub bytes: Vec<u8>,
        pub content_type: u32,
        pub key: Vec<u8>,
        pub file_id: u64,
    }
    #[derive(Default)]
    pub struct State {
        pub calls: usize,
        pub polls: usize,
        pub ready: bool,
        pub fail: bool,
        pub writes: Vec<(Vec<u8>,Vec<u8>)>,
        pub records: Vec<Record>,
        pub fail_path: Option<Vec<u8>>,
    }
    thread_local! { pub static STATE: RefCell<State> = RefCell::new(State::default()); }
}
pub mod async_fs {
    use super::fs_mock::STATE;
    use std::task::Poll;
    pub use infer::ContentTypeId;
    pub async fn create_dir_all(_: &[u8]) -> Result<(), i32> {
        operation().await
    }
    pub async fn write_file_typed_checked(
        path: &[u8], bytes: &[u8], content_type: ContentTypeId,
        create_new: bool, expected_sha256: Option<[u8; 32]>,
    ) -> Result<(), i32> {
        assert_eq!(content_type, ContentTypeId::UTF8_TEXT);
        assert!(!create_new);
        assert!(expected_sha256.is_none());
        operation().await?;
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if state.fail_path.as_deref() == Some(path) { return Err(-2); }
            if let Some(record) = state.records.iter_mut().find(|record| record.path == path) {
                record.bytes = bytes.to_vec();
            } else {
                let file_id = 100 + state.records.len() as u64;
                state.records.push(super::fs_mock::Record { path: path.to_vec(),
                    bytes: bytes.to_vec(), content_type: content_type.raw(),
                    key: b"new-record-key".to_vec(), file_id });
            }
            state.writes.push((path.to_vec(),bytes.to_vec()));
            Ok(())
        })
    }
    async fn operation() -> Result<(), i32> {
        STATE.with(|state| state.borrow_mut().calls += 1);
        std::future::poll_fn(|_| {
            STATE.with(|state| {
                let mut state = state.borrow_mut();
                state.polls += 1;
                if !state.ready {
                    Poll::Pending
                } else if state.fail {
                    Poll::Ready(Err(-2))
                } else {
                    Poll::Ready(Ok(()))
                }
            })
        })
        .await
    }
}
#[path = "../../../src/images.rs"]
mod images;
#[path = "../../../src/scripts.rs"]
mod scripts;

#[cfg(test)]
mod render_path_tests {
    use super::*;
    #[test]
    fn render_path_keeps_geometry_and_skips_diagnostic_json() {
        let document = rp5::parse(
            "<style>p{margin:4px}.box{width:120px;height:45px}</style><main><p>Hello <b>layout</b></p><img class=box><p>after</p></main>",
        );
        let mut css = css::Css::default();
        css.parse_document(&document, "https://example.com/");
        let diagnostic = layout::compute(&document, &css, (1280, 720)).unwrap();
        let render = layout::compute_for_render(&document, &css, (1280, 720)).unwrap();
        assert_eq!(render.svg, diagnostic.svg);
        assert_eq!(render.line_rects, diagnostic.line_rects);
        assert!(!diagnostic.json.is_empty());
        assert!(render.json.is_empty());
    }
}

#[cfg(test)]
mod image_layout_tests {
    use super::*;
    fn output(html: &str) -> layout::Export {
        let document = rp5::parse(html);
        let mut css = css::Css::default();
        css.parse_document(&document, "https://example.com/");
        layout::compute(&document, &css, (1280, 720)).unwrap()
    }
    #[test]
    fn malformed_unrelated_selector_keeps_responsive_images_and_surrounding_rules() {
        // The invalid selector came from a generated public stylesheet. It is
        // unrelated to these images and is inside a query inactive at every
        // tested width, so discarding that one rule must not discard the sheet.
        let source = "https://responsive.example/site.css";
        let document = rp5::parse(
            "<link rel=stylesheet href='/site.css'>\
             <p class=before>before</p>\
             <picture class='hide-phone show-tablet'><img id=desktop src=desktop.jpg width=1200 height=320></picture>\
             <picture class='show-phone hide-tablet'><img id=mobile src=mobile.jpg width=768 height=710></picture>\
             <p class=after>after</p>",
        );
        let mut css = css::Css::default();
        logl::take_messages();
        css.parse_document(&document, "https://responsive.example/");
        netfs::complete(
            source,
            ".before{color:rgb(12,34,56)}\
             @media(max-width:412px){.offer-widget-banner:not(:has(picture))-content-offer-box{width:98%}}\
             .show-phone,.show-tablet{display:none!important}\
             .hide-phone{display:block!important}\
             @media(max-width:768px){.hide-phone{display:none!important}.show-phone{display:block!important}}\
             @media(min-width:769px){.hide-tablet{display:none!important}.show-tablet{display:block!important}}\
             .after{color:rgb(65,43,21)}",
        );
        css.poll_downloads();
        assert!(logl::take_messages().iter().any(|message| {
            message.contains(source) && message.contains("recovered invalid CSS")
        }), "discarded invalid selectors must remain visible in CSS diagnostics");
        assert_eq!(
            css.sheets.len(),
            1,
            "one malformed rule must not discard its valid stylesheet"
        );
        for (width, expected_image) in [(768, "mobile"), (769, "desktop"), (1280, "desktop")] {
            let output = layout::compute(&document, &css, (width, 720)).unwrap();
            assert_eq!(
                output.image_boxes.len(),
                1,
                "viewport width {width}: hidden picture descendants must not paint"
            );
            let (_, _, attrs) = document.element(output.image_boxes[0].node).unwrap();
            let actual_image = attrs
                .iter()
                .find(|attr| attr.name == "id")
                .unwrap()
                .value
                .as_str();
            assert_eq!(actual_image, expected_image, "viewport width {width}");
            assert!(
                output
                    .text_runs
                    .iter()
                    .any(|run| run.text == "before" && run.color == [12, 34, 56, 255]),
                "valid rule before the invalid selector was lost"
            );
            assert!(
                output
                    .text_runs
                    .iter()
                    .any(|run| run.text == "after" && run.color == [65, 43, 21, 255]),
                "valid rule after the invalid selector was lost"
            );
        }
    }
    #[test]
    fn malformed_inline_declaration_keeps_valid_dimensions_before_and_after_it() {
        logl::take_messages();
        let result = output(
            "<img src=hero.jpg width=500 height=300 style='width:73px;broken-declaration;height:41px'>",
        );
        assert_eq!(result.image_boxes.len(), 1);
        assert_eq!(result.image_boxes[0].rect[2..], [73., 41.]);
        assert!(logl::take_messages().iter().any(|message| {
            message.contains("inline CSS node=") && message.contains("recovered invalid CSS")
        }), "discarded inline declarations must remain visible in CSS diagnostics");
    }
    #[test]
    fn image_css_dimensions_override_html_and_aspect_ratio_fills_missing_axis() {
        let result = output(
            "<style>.css{width:120px;height:45px}.ratio{width:160px;aspect-ratio:4/1}</style><img class=css width=500 height=300><img class=ratio><img width=2000 height=1000><img><p>after</p>",
        );
        let sizes: Vec<_> = result
            .image_boxes
            .iter()
            .map(|image| (image.rect[2], image.rect[3]))
            .collect();
        assert_eq!(
            sizes,
            [(120., 45.), (160., 40.), (1024., 512.), (300., 150.)]
        );
        assert!(result.text_runs.iter().any(|run| run.text == "after"));
    }
    #[test]
    fn malicious_image_sizes_remain_bounded_and_overbudget_images_reserve_flow() {
        let mut html = String::from(
            "<style>img{display:block;width:1e30px;height:1e30px;min-width:1e30px;min-height:1e30px}</style>",
        );
        for i in 0..12 {
            html.push_str(&format!(
                "<img src='{i}.png' width='99999999999999999999999' height='NaN'>"
            ));
        }
        html.push_str("<p>after</p>");
        let result = output(&html);
        assert_eq!(result.image_boxes.len(), 12);
        assert!(
            result
                .image_boxes
                .iter()
                .all(|image| image.rect.iter().all(|v| v.is_finite())
                    && image.rect[2] <= 1024.
                    && image.rect[3] <= 1024.)
        );
        let last = result.image_boxes.last().unwrap().rect;
        assert!(last[1] >= 11. * 1024.);
        assert!(
            result
                .text_runs
                .iter()
                .any(|run| run.text == "after" && run.baseline_y >= last[1] + last[3])
        );
    }
    #[test]
    fn hidden_images_do_not_fetch_or_paint_and_zero_geometry_stays_empty() {
        let result = output(
            "<img hidden src=a.png><img style='display:none' src=b.png><img style='visibility:hidden' src=c.png><img width=0 height=0 src=d.png><img src=e.png>",
        );
        assert_eq!(result.image_boxes.len(), 2);
        assert_eq!(result.image_boxes[0].rect[2..], [0., 0.]);
        assert_eq!(result.image_boxes[1].rect[2..], [300., 150.]);
    }
    #[test]
    fn extreme_finite_html_dimensions_do_not_overflow_aspect_projection() {
        let result = output(
            "<img height='3e38' style='aspect-ratio:1024/1'><img width='3e38' style='aspect-ratio:1/1024'><img width='1e-38' height='3e38'>",
        );
        assert_eq!(result.image_boxes.len(), 3);
        assert!(result.image_boxes.iter().all(|image| {
            image.rect.iter().all(|value| value.is_finite())
                && image.rect[2] <= 1024.0
                && image.rect[3] <= 1024.0
        }));
    }
    #[test]
    fn external_scripts_are_inspected_without_network_admission() {
        let document = rp5::parse(
            "<base href='https://cdn.example/scripts/'><script src=a.js></script><script src='a.js#dup'></script><script>inline()</script>",
        );
        let mut scripts = scripts::Scripts::default();
        scripts.extract(&document, "https://example.com/");
        assert_eq!(scripts.sources.len(), 3);
        assert_eq!(
            scripts.sources[0].origin,
            "https://cdn.example/scripts/a.js"
        );
        assert_eq!(scripts.sources[0].nodes.len(), 1);
        assert_eq!(scripts.sources[1].origin, scripts.sources[0].origin);
        assert_ne!(scripts.sources[1].nodes, scripts.sources[0].nodes);
        assert!(scripts.sources[0].bytes.is_none());
        assert!(scripts.sources[1].bytes.is_none());
        assert_eq!(
            scripts.sources[2].bytes.as_deref(),
            Some(b"inline()".as_slice())
        );
    }
    #[test]
    fn canvas_uses_replaced_sizing_and_renders_centered_placeholder() {
        let document = rp5::parse(
            "<canvas id='default'></canvas><canvas id='sized' width='640' height='360' style='display:block'></canvas>",
        );
        let mut css = css::Css::default();
        css.parse_document(&document, "https://example.com/");
        let export = layout::compute_for_render(&document, &css, (1280, 720)).unwrap();
        let geometry = layout::compute_geometry(
            &document,
            &css,
            (1280, 720),
            &hashbrown::HashMap::new(),
        )
        .unwrap();
        let mut canvas_rects = Vec::new();
        for (id, node) in document.nodes.iter().enumerate() {
            if matches!(&node.kind, rp5::NodeKind::Element { name, .. } if name == "canvas") {
                canvas_rects.push(geometry.rects[id].unwrap());
            }
        }
        assert_eq!(canvas_rects.len(), 2);
        assert_eq!((canvas_rects[0][2], canvas_rects[0][3]), (300.0, 150.0));
        assert_eq!((canvas_rects[1][2], canvas_rects[1][3]), (640.0, 360.0));
        let placeholders: Vec<_> = export
            .text_runs
            .iter()
            .filter(|run| run.text == "Canvas Placeholder")
            .collect();
        assert_eq!(placeholders.len(), 2);
        assert!(placeholders[1].x > canvas_rects[1][0]);
        assert!(placeholders[1].baseline_y > canvas_rects[1][1]);
    }

    #[test]
    fn grid_template_areas_and_grid_area_place_wikipedia_regions_without_overlap() {
        let html = r#"
            <style>
                .mw-page-container-inner {
                    display: grid;
                    column-gap: 24px;
                    grid-template: min-content 1fr min-content / 200px minmax(0, 1fr);
                    grid-template-areas: 'siteNotice siteNotice' 'columnStart pageContent' 'footer footer';
                    width: 1200px;
                }
                .site-notice { grid-area: siteNotice; height: 20px; }
                .column-start { grid-area: columnStart; height: 300px; }
                .page-content { grid-area: pageContent; height: 500px; }
                .footer { grid-area: footer; height: 80px; }
            </style>
            <div class="mw-page-container-inner">
                <div id="notice" class="site-notice"></div>
                <div id="sidebar" class="column-start"></div>
                <div id="content" class="page-content"></div>
                <div id="footer" class="footer"></div>
            </div>
        "#;
        let document = rp5::parse(html);
        let mut css = css::Css::default();
        css.parse_document(&document, "https://en.wikipedia.org/wiki/3D_projection");
        let geometry = layout::compute_geometry(
            &document,
            &css,
            (1280, 720),
            &hashbrown::HashMap::new(),
        )
        .unwrap();
        let rect_of = |target_id: &str| {
            document
                .nodes
                .iter()
                .enumerate()
                .find_map(|(id, node)| match &node.kind {
                    rp5::NodeKind::Element { attrs, .. }
                        if attrs.iter().any(|attr| attr.name == "id" && attr.value == target_id) =>
                    {
                        geometry.rects[id]
                    }
                    _ => None,
                })
                .unwrap()
        };
        let notice = rect_of("notice");
        let sidebar = rect_of("sidebar");
        let content = rect_of("content");
        let footer = rect_of("footer");

        // siteNotice spans both columns at the top
        assert_eq!(notice[2], 1200.0);
        // columnStart is on the left (200px), pageContent is to its right (200 + 24 = 224)
        assert_eq!(sidebar[2], 200.0);
        assert_eq!(content[0], sidebar[0] + 200.0 + 24.0);
        assert_eq!(content[2], 1200.0 - 200.0 - 24.0);
        // footer is below pageContent and spans full width, never overlapping content
        assert!(footer[1] >= content[1] + content[3]);
        assert_eq!(footer[2], 1200.0);
    }

    #[test]
    fn right_floated_boxes_sit_beside_lead_paragraphs_and_stack_on_the_right() {
        let html = r#"
            <style>
                .article { width: 900px; }
                .hatnote { height: 24px; }
                .thumb { float: right; clear: right; width: 260px; height: 200px; }
                .sidebar { float: right; clear: right; width: 260px; height: 300px; }
                .lead { height: 120px; }
                .after { clear: both; height: 40px; }
            </style>
            <div class="article">
                <div id="hatnote" class="hatnote"></div>
                <figure id="thumb" class="thumb"></figure>
                <div id="sidebar" class="sidebar"></div>
                <p id="lead" class="lead">Lead paragraph text</p>
                <div id="after" class="after"></div>
            </div>
        "#;
        let document = rp5::parse(html);
        let mut css = css::Css::default();
        css.parse_document(&document, "https://en.wikipedia.org/wiki/3D_projection");
        let geometry = layout::compute_geometry(
            &document,
            &css,
            (1280, 720),
            &hashbrown::HashMap::new(),
        )
        .unwrap();
        let rect_of = |target_id: &str| {
            document
                .nodes
                .iter()
                .enumerate()
                .find_map(|(id, node)| match &node.kind {
                    rp5::NodeKind::Element { attrs, .. }
                        if attrs
                            .iter()
                            .any(|attr| attr.name == "id" && attr.value == target_id) =>
                    {
                        geometry.rects[id]
                    }
                    _ => None,
                })
                .unwrap()
        };
        let hatnote = rect_of("hatnote");
        let thumb = rect_of("thumb");
        let sidebar = rect_of("sidebar");
        let lead = rect_of("lead");
        let after = rect_of("after");

        // hatnote stays full-width above the float row
        assert_eq!(hatnote[2], 900.0);
        // lead paragraph sits on the left beside the right-floated rail
        assert_eq!(lead[0], hatnote[0]);
        assert!(lead[0] + lead[2] <= thumb[0] + 0.5);
        // thumb and sidebar stack vertically on the right
        assert!(thumb[0] >= lead[0] + lead[2] - 0.5);
        assert_eq!(thumb[2], 260.0);
        assert_eq!(sidebar[0], thumb[0]);
        assert!(sidebar[1] >= thumb[1] + thumb[3] - 0.5);
        // clear: both sits below the taller right rail
        assert!(after[1] >= sidebar[1] + sidebar[3] - 0.5);
    }

    #[test]
    fn compiled_scene_ir_round_trips_verifies_and_culls_by_scroll_band() {
        let html = r#"
            <style>
                body { margin: 0; }
                .top { height: 200px; background: #eee; }
                .spacer { height: 2000px; }
                .bottom { height: 200px; background: #ddd; }
            </style>
            <div class="top">Header Alpha</div>
            <div class="spacer"></div>
            <div class="bottom">Footer Omega</div>
        "#;
        let document = rp5::parse(html);
        let mut css = css::Css::default();
        css.parse_document(&document, "https://example.com/");
        let export = layout::compute_for_render(&document, &css, (1280, 720)).unwrap();
        let content_hash = scene_ir::fnv1a64(html.as_bytes());
        let compiled = scene_ir::CompiledScene::from_export(&export, (1280, 720), content_hash);
        assert_eq!(compiled.verify(), Ok(()));

        // Round-trip binary serialization + verification
        let bytes = compiled.to_bytes();
        let decoded = scene_ir::CompiledScene::from_bytes(&bytes).expect("valid IR decodes");
        assert_eq!(decoded, compiled);

        // Tampered payload must be rejected by checksum verification
        let mut tampered = bytes.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert_eq!(
            scene_ir::CompiledScene::from_bytes(&tampered),
            Err(scene_ir::VerifyError::ChecksumMismatch)
        );

        // O(log N) scroll band culling: top viewport sees Header Alpha, not Footer Omega
        let top_texts: Vec<&str> = decoded
            .visible_text_runs(0.0, 720.0)
            .iter()
            .map(|r| decoded.text_of(r))
            .collect();
        assert!(top_texts.iter().any(|t| t.contains("Header")));
        assert!(!top_texts.iter().any(|t| t.contains("Footer")));

        // Bottom viewport sees Footer Omega, not Header Alpha
        let bottom_texts: Vec<&str> = decoded
            .visible_text_runs(2000.0, 720.0)
            .iter()
            .map(|r| decoded.text_of(r))
            .collect();
        assert!(bottom_texts.iter().any(|t| t.contains("Footer")));
        assert!(!bottom_texts.iter().any(|t| t.contains("Header")));
    }
}
