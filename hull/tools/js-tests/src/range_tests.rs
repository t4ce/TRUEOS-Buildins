use std::{cell::{Cell, RefCell}, rc::Rc};

use hull_quickjs::Engine;

use crate::javascript_dom::{self, WindowMetrics};

fn fixture() -> Engine {
    let mut engine = Engine::new().unwrap();
    engine.install_console().unwrap();
    let document = Rc::new(RefCell::new(rp5::parse(
        "<p id='first'>alpha😀beta</p><p id='second'>second</p>",
    )));
    javascript_dom::install_with_window(
        &mut engine,
        document,
        Rc::new(Cell::new(WindowMetrics::new(1280, 752))),
    )
    .unwrap();
    engine
}

#[test]
fn ranges_use_real_tree_order_and_utf16_text_offsets() {
    let mut engine = fixture();
    engine.eval(r#"
        const p = document.getElementById('first');
        const text = p.firstChild;
        const range = new Range();
        if(!(range instanceof Range) || !range.collapsed) throw Error('range construction');
        range.setStart(text, 1);
        range.setEnd(text, 9);
        if(range.startContainer !== text || range.startOffset !== 1 ||
            range.endContainer !== text || range.endOffset !== 9 || range.collapsed) throw Error('boundaries');
        if(range.toString() !== 'lpha😀be') throw Error('UTF-16 text slice: ' + range.toString());
        if(range.commonAncestorContainer !== text) throw Error('common ancestor');
        const clone = range.cloneRange();
        range.collapse(true);
        if(!range.collapsed || clone.toString() !== 'lpha😀be') throw Error('clone independence');
        clone.selectNodeContents(p);
        if(clone.startContainer !== p || clone.startOffset !== 0 || clone.endContainer !== p ||
            clone.endOffset !== 1 || clone.toString() !== 'alpha😀beta') throw Error('select node contents');
        const second = document.getElementById('second');
        const forward = document.createRange();
        forward.setStart(text, 2); forward.setEnd(second.firstChild, 3);
        const reverse = document.createRange();
        reverse.setStart(text, 2); reverse.setEnd(second.firstChild, 3);
        const earlier = document.createRange();
        earlier.setStart(text, 1); earlier.setEnd(second.firstChild, 3);
        if(forward.compareBoundaryPoints(Range.START_TO_START, reverse) !== 0 ||
            earlier.compareBoundaryPoints(Range.START_TO_START, forward) !== -1) throw Error('tree comparison');
        let failed = false;
        try { forward.setStart(text, 12); } catch(error) { failed = error instanceof DOMException && error.name === 'IndexSizeError'; }
        if(!failed) throw Error('offset validation');
    "#.as_bytes(), "range-test.js", false).unwrap();
}

#[test]
fn document_selection_tracks_direction_ranges_and_events() {
    let mut engine = fixture();
    engine.eval(r#"
        const p = document.getElementById('first');
        const text = p.firstChild;
        const selection = document.getSelection();
        if(!(selection instanceof Selection) || selection !== window.getSelection() ||
            selection.rangeCount !== 0 || selection.type !== 'None' || selection.anchorNode !== null) throw Error('empty selection');
        const changes = [];
        document.addEventListener('selectionchange', () => changes.push(selection.rangeCount));
        selection.setBaseAndExtent(text, 8, text, 1);
        if(selection.anchorNode !== text || selection.anchorOffset !== 8 ||
            selection.focusNode !== text || selection.focusOffset !== 1 || selection.isCollapsed ||
            selection.type !== 'Range' || selection.rangeCount !== 1) throw Error('base and extent');
        const selected = selection.getRangeAt(0);
        if(selected.startOffset !== 1 || selected.endOffset !== 8 || selected.toString() !== 'lpha😀b') throw Error('selection range');
        selection.collapse(text, 4);
        if(!selection.isCollapsed || selection.type !== 'Caret' || selection.anchorOffset !== 4 || selection.toString() !== '') throw Error('collapse');
        selection.selectAllChildren(p);
        if(selection.anchorOffset !== 0 || selection.focusOffset !== 1 || selection.toString() !== 'alpha😀beta') throw Error('select children');
        const added = document.createRange(); added.setStart(text, 2); added.setEnd(text, 5);
        selection.addRange(added);
        if(selection.toString() !== 'pha') throw Error('add range');
        selection.removeAllRanges();
        if(selection.rangeCount !== 0 || selection.type !== 'None' || selection.anchorNode !== null) throw Error('clear');
        if(changes.length < 5 || changes.at(-1) !== 0) throw Error('selectionchange events');
    "#.as_bytes(), "selection-test.js", false).unwrap();
}

#[test]
fn hull_context_actions_copy_and_paste_the_live_selection_internally() {
    let mut engine = fixture();
    engine.eval(
        r#"
        const text = document.getElementById('first').firstChild;
        const selection = document.getSelection();
        selection.setBaseAndExtent(text, 1, text, 9);
        "#.as_bytes(),
        "context-copy-fixture.js",
        false,
    ).unwrap();
    engine.dispatch_json(br#"{"kind":"__hull_context_action","action":"copy"}"#).unwrap();
    engine.eval(
        r#"
        selection.collapse(text, 10);
        "#.as_bytes(),
        "context-paste-fixture.js",
        false,
    ).unwrap();
    engine.dispatch_json(br#"{"kind":"__hull_context_action","action":"paste"}"#).unwrap();
    engine.eval(
        r#"
        if(text.data !== 'alpha😀betlpha😀bea')throw Error('pasted text: ' + text.data);
        if(selection.rangeCount !== 1 || !selection.isCollapsed || selection.anchorNode !== text ||
            selection.anchorOffset !== 18)throw Error('paste selection');
        "#.as_bytes(),
        "context-paste-result.js",
        false,
    ).unwrap();
}
