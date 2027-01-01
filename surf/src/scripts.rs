//! Extract inert script sources. Extraction never parses or executes JavaScript.
use alloc::{string::{String, ToString}, vec::Vec, borrow::ToOwned, vec};

use rp5::{Document, Namespace, NodeId};
use trueos::logl;
use url::Url;

#[derive(Default)]
pub(super) struct Scripts {
    pub sources: Vec<ScriptSource>,
}

#[derive(Clone)]
pub(super) struct ScriptSource {
    pub nodes: Vec<NodeId>,
    pub origin: String,
    pub kind: String,
    pub bytes: Option<Vec<u8>>,
}

impl Scripts {
    pub fn extract(&mut self, document: &Document, page_url: &str) {
        self.extract_quiet(document,page_url);
        self.report_counts();
    }
    pub fn extract_quiet(&mut self, document: &Document, page_url: &str) {
        let Ok(mut base) = Url::parse(page_url) else {
            return;
        };
        let mut nodes = Vec::new();
        let mut pending = vec![document.root];
        while let Some(id) = pending.pop() {
            nodes.push(id);
            pending.extend(document.nodes[id].children.iter().rev().copied());
        }
        for &id in &nodes {
            if let Some(("base", Namespace::Html, attrs)) = document.element(id) {
                if let Some(href) = attribute(attrs, "href") {
                    if let Ok(url) = base.join(href) {
                        base = url;
                    }
                    break;
                }
            }
        }
        for id in nodes {
            let Some(("script", namespace, attrs)) = document.element(id) else {
                continue;
            };
            if !matches!(namespace, Namespace::Html | Namespace::Svg) {
                continue;
            }
            let kind = attribute(attrs, "type")
                .unwrap_or("text/javascript")
                .to_owned();
            let src = attribute(attrs, "src").or_else(|| attribute(attrs, "href"));
            if let Some(src) = src {
                let mut url = match base.join(src) {
                    Ok(url) => url,
                    Err(error) => {
                        report(format_args!("script URL {src:?}: {error}"));
                        continue;
                    }
                };
                if !kind
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("module")
                {
                    url.set_fragment(None);
                }
                let origin = url.to_string();
                self.sources.push(ScriptSource {
                    nodes: vec![id],
                    origin,
                    kind,
                    bytes: None,
                });
                // Keep each element in document order. The resource loader
                // deduplicates downloads; classic execution is per element.
            } else {
                self.sources.push(ScriptSource {
                    nodes: vec![id],
                    origin: base.to_string(),
                    kind,
                    bytes: Some(document.text_content(id).into_bytes()),
                });
            }
        }
    }

    fn report_counts(&self) {
        crate::logging::log(
            logl::level::INFO,
            format_args!(
                "surf: scripts collected={} (external bodies are loader-owned)",
                self.sources.len(),
            ),
        );
    }
}

fn attribute<'a>(attrs: &'a [rp5::Attribute], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|attr| attr.namespace.is_none() && attr.name == name)
        .map(|attr| attr.value.as_str())
}

fn report(message: core::fmt::Arguments<'_>) {
    crate::logging::log(logl::level::ERROR, format_args!("surf: {message}"));
}
