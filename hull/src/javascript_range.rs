//! Hull-owned DOM Range and Selection state over the rp5 node arena.
use alloc::{string::String, vec::Vec};

use rp5::NodeKind;
use serde_json::{Value, json};

use super::{DomResult, Gateway, failure, input};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Point {
    node: usize,
    offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RangeState {
    start: Point,
    end: Point,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SelectionState {
    anchor: Option<Point>,
    focus: Option<Point>,
    ranges: Vec<RangeState>,
}

pub(super) fn call(gateway: &mut Gateway, args: &[Value]) -> DomResult<Value> {
    match input(args, 0)? {
        "rangeCreate" => {
            let root = gateway.document.borrow().root;
            Ok(encode(RangeState {
                start: Point { node: root, offset: 0 },
                end: Point { node: root, offset: 0 },
            }))
        }
        "rangeSetStart" => {
            let mut range = decode_range(args, 1)?;
            let point = point(gateway, number(args, 2)?, number(args, 3)?)?;
            range.start = point;
            if compare(gateway, point, range.end).is_gt() {
                range.end = point;
            }
            Ok(encode(range))
        }
        "rangeSetEnd" => {
            let mut range = decode_range(args, 1)?;
            let point = point(gateway, number(args, 2)?, number(args, 3)?)?;
            range.end = point;
            if compare(gateway, point, range.start).is_lt() {
                range.start = point;
            }
            Ok(encode(range))
        }
        "rangeSelectNodeContents" => {
            let mut range = decode_range(args, 1)?;
            let node = number(args, 2)?;
            let end = boundary_len(gateway, node)?;
            range.start = Point { node, offset: 0 };
            range.end = Point { node, offset: end };
            Ok(encode(range))
        }
        "rangeSelectNode" => {
            let mut range = decode_range(args, 1)?;
            let node = number(args, 2)?;
            let doc = gateway.document.borrow();
            let parent = doc.nodes.get(node).ok_or_else(|| {
                failure("NotFoundError", "Invalid node handle")
            })?.parent.ok_or_else(|| {
                failure("InvalidStateError", "Cannot select a root node")
            })?;
            let index = doc.nodes[parent].children.iter().position(|&child| child == node)
                .ok_or_else(|| failure("NotFoundError", "Node has no parent"))?;
            range.start = Point { node: parent, offset: index };
            range.end = Point { node: parent, offset: index + 1 };
            Ok(encode(range))
        }
        "rangeCollapse" => {
            let mut range = decode_range(args, 1)?;
            let start = number(args, 2)? != 0;
            if start { range.end = range.start; } else { range.start = range.end; }
            Ok(encode(range))
        }
        "rangeCompare" => {
            let left = decode_range(args, 1)?;
            let right = decode_range(args, 2)?;
            let how = input(args, 3)?;
            let (a, b) = match how {
                "0" => (left.start, right.start),
                "1" => (left.start, right.end),
                "2" => (left.end, right.end),
                "3" => (left.end, right.start),
                _ => return Err(failure("TypeError", "Invalid compareBoundaryPoints mode")),
            };
            Ok(json!(match compare(gateway, a, b) {
                core::cmp::Ordering::Less => -1,
                core::cmp::Ordering::Equal => 0,
                core::cmp::Ordering::Greater => 1,
            }))
        }
        "rangeString" => {
            let range = decode_range(args, 1)?;
            Ok(Value::String(range_string(gateway, range)?))
        }
        "selectionState" => Ok(encode_selection(&gateway.selection)),
        "selectionSetBaseAndExtent" => {
            let anchor = point(gateway, number(args, 1)?, number(args, 2)?)?;
            let focus = point(gateway, number(args, 3)?, number(args, 4)?)?;
            set_selection(gateway, anchor, focus, Some(normalized(gateway, anchor, focus)));
            Ok(Value::Null)
        }
        "selectionCollapse" => {
            let point = point(gateway, number(args, 1)?, number(args, 2)?)?;
            set_selection(gateway, point, point, Some(collapsed(point)));
            Ok(Value::Null)
        }
        "selectionSelectAllChildren" => {
            let node = number(args, 1)?;
            let end = boundary_len(gateway, node)?;
            let start = Point { node, offset: 0 };
            let end = Point { node, offset: end };
            set_selection(gateway, start, end, Some(RangeState { start, end }));
            Ok(Value::Null)
        }
        "selectionExtend" => {
            let focus = point(gateway, number(args, 1)?, number(args, 2)?)?;
            let anchor = gateway.selection.anchor.ok_or_else(|| {
                failure("InvalidStateError", "Selection has no anchor")
            })?;
            set_selection(gateway, anchor, focus, Some(normalized(gateway, anchor, focus)));
            Ok(Value::Null)
        }
        "selectionRemoveAllRanges" => {
            gateway.selection = SelectionState::default();
            Ok(Value::Null)
        }
        "selectionAddRange" => {
            let range = decode_range(args, 1)?;
            set_selection(gateway, range.start, range.end, Some(range));
            Ok(Value::Null)
        }
        "selectionGetRangeAt" => {
            let index = number(args, 1)?;
            gateway.selection.ranges.get(index).copied().map(encode).ok_or_else(|| {
                failure("IndexSizeError", "Selection range index out of bounds")
            })
        }
        "selectionCollapseToStart" | "selectionCollapseToEnd" => {
            let to_start = input(args, 0)? == "selectionCollapseToStart";
            let range = gateway.selection.ranges.first().copied().ok_or_else(|| {
                failure("InvalidStateError", "Selection has no range")
            })?;
            let point = if to_start { range.start } else { range.end };
            set_selection(gateway, point, point, Some(collapsed(point)));
            Ok(Value::Null)
        }
        "selectionPaste" => {
            let value = input(args, 1)?;
            if value.len() > 256 * 1024 {
                return Err(failure("QuotaExceededError", "Clipboard text budget exceeded"));
            }
            let Some(range) = gateway.selection.ranges.first().copied() else {
                return Ok(Value::Null);
            };
            if range.start.node != range.end.node {
                return Err(failure(
                    "NotSupportedError",
                    "Paste across multiple nodes requires DOM replacement support",
                ));
            }
            let node = range.start.node;
            gateway.charge(value.len(), false)?;
            let inserted_end = {
                let mut doc = gateway.document.borrow_mut();
                let NodeKind::Text(text) = &mut doc.nodes.get_mut(node).ok_or_else(|| {
                    failure("NotFoundError", "Invalid node handle")
                })?.kind else {
                    return Err(failure("NotSupportedError", "Paste target is not a text node"));
                };
                let start_byte = byte_index(text, range.start.offset).ok_or_else(|| {
                    failure("IndexSizeError", "Invalid selection start")
                })?;
                let end_byte = byte_index(text, range.end.offset).ok_or_else(|| {
                    failure("IndexSizeError", "Invalid selection end")
                })?;
                let mut replaced = String::with_capacity(text.len() + value.len());
                replaced.push_str(&text[..start_byte]);
                replaced.push_str(value);
                replaced.push_str(&text[end_byte..]);
                *text = replaced;
                range.start.offset + text_units(value)
            };
            gateway.script_state.borrow_mut().dirty = true;
            let point = Point { node, offset: inserted_end };
            set_selection(gateway, point, point, Some(collapsed(point)));
            Ok(Value::Null)
        }
        _ => Err(failure("NotSupportedError", "Unsupported range operation")),
    }
}

fn set_selection(gateway: &mut Gateway, anchor: Point, focus: Point, range: Option<RangeState>) {
    gateway.selection.anchor = Some(anchor);
    gateway.selection.focus = Some(focus);
    gateway.selection.ranges.clear();
    if let Some(range) = range { gateway.selection.ranges.push(range); }
}

fn normalized(gateway: &Gateway, anchor: Point, focus: Point) -> RangeState {
    if compare(gateway, anchor, focus).is_gt() {
        RangeState { start: focus, end: anchor }
    } else {
        RangeState { start: anchor, end: focus }
    }
}

fn collapsed(point: Point) -> RangeState {
    RangeState { start: point, end: point }
}

fn number(args: &[Value], index: usize) -> DomResult<usize> {
    args.get(index).and_then(Value::as_u64).and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| failure("TypeError", "Expected a non-negative integer"))
}

fn decode_range(args: &[Value], index: usize) -> DomResult<RangeState> {
    let values = args.get(index).and_then(Value::as_array).ok_or_else(|| {
        failure("TypeError", "Expected range boundaries")
    })?;
    if values.len() != 4 {
        return Err(failure("TypeError", "Expected four range boundaries"));
    }
    Ok(RangeState {
        start: Point { node: number(values, 0)?, offset: number(values, 1)? },
        end: Point { node: number(values, 2)?, offset: number(values, 3)? },
    })
}

fn encode(range: RangeState) -> Value {
    json!([range.start.node, range.start.offset, range.end.node, range.end.offset])
}

fn encode_selection(selection: &SelectionState) -> Value {
    let range = selection.ranges.first().copied();
    json!({
        "anchorNode": selection.anchor.map(|point| point.node),
        "anchorOffset": selection.anchor.map_or(0, |point| point.offset),
        "focusNode": selection.focus.map(|point| point.node),
        "focusOffset": selection.focus.map_or(0, |point| point.offset),
        "range": range.map(encode),
    })
}

fn point(gateway: &Gateway, node: usize, offset: usize) -> DomResult<Point> {
    let limit = boundary_len(gateway, node)?;
    if offset > limit {
        return Err(failure("IndexSizeError", "Range offset exceeds boundary"));
    }
    let doc = gateway.document.borrow();
    if let NodeKind::Text(text) | NodeKind::Comment(text) = &doc.nodes[node].kind {
        let mut units = 0usize;
        for character in text.chars() {
            if units == offset { break; }
            units += character.len_utf16();
            if units > offset {
                return Err(failure(
                    "NotSupportedError",
                    "Range cannot split a UTF-16 surrogate pair",
                ));
            }
        }
    }
    Ok(Point { node, offset })
}

fn boundary_len(gateway: &Gateway, node: usize) -> DomResult<usize> {
    let doc = gateway.document.borrow();
    let entry = doc.nodes.get(node).ok_or_else(|| failure("NotFoundError", "Invalid node handle"))?;
    match &entry.kind {
        NodeKind::Text(text) | NodeKind::Comment(text) => Ok(text_units(text)),
        NodeKind::Document | NodeKind::Fragment | NodeKind::Element { .. } => Ok(entry.children.len()),
        _ => Err(failure("InvalidStateError", "Node cannot contain a Range boundary")),
    }
}

fn compare(gateway: &Gateway, a: Point, b: Point) -> core::cmp::Ordering {
    if a.node == b.node { return a.offset.cmp(&b.offset); }
    let doc = gateway.document.borrow();
    let common = common_ancestor(&doc, a.node, b.node);
    if common == a.node {
        let child = child_under(&doc, a.node, b.node);
        return if a.offset <= child { core::cmp::Ordering::Less } else { core::cmp::Ordering::Greater };
    }
    if common == b.node {
        let child = child_under(&doc, b.node, a.node);
        return if b.offset <= child { core::cmp::Ordering::Greater } else { core::cmp::Ordering::Less };
    }
    child_under(&doc, common, a.node).cmp(&child_under(&doc, common, b.node))
}

fn common_ancestor(doc: &rp5::Document, a: usize, b: usize) -> usize {
    let mut a_ancestors = Vec::new();
    let mut current = Some(a);
    while let Some(node) = current {
        a_ancestors.push(node);
        current = doc.nodes[node].parent;
    }
    let mut current = Some(b);
    while let Some(node) = current {
        if a_ancestors.contains(&node) { return node; }
        current = doc.nodes[node].parent;
    }
    doc.root
}

fn child_under(doc: &rp5::Document, ancestor: usize, mut node: usize) -> usize {
    while let Some(parent) = doc.nodes[node].parent {
        if parent == ancestor {
            return doc.nodes[parent].children.iter().position(|&child| child == node).unwrap();
        }
        node = parent;
    }
    0
}

fn text_units(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

fn byte_index(text: &str, offset: usize) -> Option<usize> {
    let mut units = 0usize;
    for (byte, character) in text.char_indices() {
        if units == offset { return Some(byte); }
        units += character.len_utf16();
        if units > offset { return None; }
    }
    (units == offset).then_some(text.len())
}

fn slice_units(text: &str, start: usize, end: usize) -> DomResult<String> {
    let mut result = String::new();
    let mut units = 0usize;
    for character in text.chars() {
        let next = units + character.len_utf16();
        if next <= start { units = next; continue; }
        if units >= end { break; }
        if units < start || next > end {
            return Err(failure("NotSupportedError", "Range splits a UTF-16 surrogate pair"));
        }
        result.push(character);
        units = next;
    }
    Ok(result)
}

fn range_string(gateway: &Gateway, range: RangeState) -> DomResult<String> {
    if compare(gateway, range.start, range.end).is_gt() {
        return Err(failure("InvalidStateError", "Range start follows its end"));
    }
    let doc = gateway.document.borrow();
    let mut result = String::new();
    let mut top = range.start.node;
    while let Some(parent) = doc.nodes[top].parent { top = parent; }
    collect_text(&doc, top, gateway, range, &mut result)?;
    Ok(result)
}

fn collect_text(
    doc: &rp5::Document,
    node: usize,
    gateway: &Gateway,
    range: RangeState,
    output: &mut String,
) -> DomResult<()> {
    if let NodeKind::Text(text) = &doc.nodes[node].kind {
        let start = Point { node, offset: 0 };
        let end = Point { node, offset: text_units(text) };
        if compare(gateway, end, range.start).is_gt() && compare(gateway, start, range.end).is_lt() {
            let from = if compare(gateway, start, range.start).is_lt() { range.start.offset } else { 0 };
            let to = if compare(gateway, end, range.end).is_gt() { range.end.offset } else { text_units(text) };
            output.push_str(&slice_units(text, from, to)?);
        }
    }
    for &child in &doc.nodes[node].children {
        collect_text(doc, child, gateway, range, output)?;
    }
    Ok(())
}
