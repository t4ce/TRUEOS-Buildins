use super::{css, layout};

const START_PAGE: &str = include_str!("../../../src/start_page.html");

fn element_by_id(document: &rp5::Document, id: &str) -> rp5::NodeId {
    document
        .nodes
        .iter()
        .enumerate()
        .find_map(|(node, entry)| match &entry.kind {
            rp5::NodeKind::Element { attrs, .. }
                if attrs.iter().any(|attr| {
                    attr.namespace.is_none() && attr.name == "id" && attr.value == id
                }) =>
            {
                Some(node)
            }
            _ => None,
        })
        .unwrap()
}

#[test]
fn start_page_embeds_its_drawer_script_and_three_equal_rows() {
    let mut document = rp5::parse(START_PAGE);
    let mut scripts = crate::scripts::Scripts::default();
    scripts.extract(&document, "about:blank");
    assert_eq!(scripts.sources.len(), 1);
    let script = scripts.sources[0].bytes.as_deref().unwrap();
    let script = std::str::from_utf8(script).unwrap();
    assert!(script.contains("requestAnimationFrame"));
    assert!(script.contains("addEventListener(\"click\""));

    let drawer = element_by_id(&document, "surf-drawer");
    let items: Vec<_> = (0..document.nodes.len())
        .filter(|&node| document.name(node) == "li")
        .collect();
    assert_eq!(
        items
            .iter()
            .map(|&node| document.text_content(node))
            .collect::<Vec<_>>(),
        ["One", "Two", "Three"]
    );

    let mut closed_css = css::Css::default();
    closed_css.parse_document(&document, "about:blank");
    let closed = layout::compute(&document, &closed_css, (1280, 720)).unwrap();
    assert!(closed.node_rects[drawer].is_none());

    let rp5::NodeKind::Element { attrs, .. } = &mut document.nodes[drawer].kind else {
        unreachable!()
    };
    let style = attrs.iter_mut().find(|attr| attr.name == "style").unwrap();
    style.value = "display: flex; transform: translateX(0%)".into();

    let mut open_css = css::Css::default();
    open_css.parse_document(&document, "about:blank");
    let open = layout::compute(&document, &open_css, (1280, 720)).unwrap();
    assert_eq!(open.node_rects[drawer], Some([0.0, 0.0, 280.0, 720.0]));
    for (item, top) in items.into_iter().zip([0.0, 240.0, 480.0]) {
        let rect = open.node_rects[item].unwrap();
        assert_eq!(rect[0], 0.0);
        assert_eq!(rect[2], 280.0);
        assert!((rect[1] - top).abs() <= 1.0);
        assert!((rect[3] - 240.0).abs() <= 1.0);
    }
}
