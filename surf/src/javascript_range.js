// DOM Range and Selection are Surf-owned views over text-node code units.
const rangeStates = new WeakMap();

function rangeState(range) {
    const state = rangeStates.get(range);
    if (!state) throw new TypeError('Illegal Range invocation');
    return state;
}

function rangeFromState(state) {
    const range = Object.create(Range.prototype);
    rangeStates.set(range, state);
    return range;
}

function nodeArgument(args, index) {
    if (index >= args.length) throw new TypeError('Expected a Node');
    return state(args[index]).id;
}

function offsetArgument(args, index) {
    if (index >= args.length) throw new TypeError('Expected an offset');
    return Number(args[index]) >>> 0;
}

class Range {
    constructor() {
        if (new.target !== Range) throw new TypeError('Range cannot be subclassed');
        rangeStates.set(this, request('rangeCreate'));
    }
    get startContainer() { return wrap(rangeState(this)[0]); }
    get startOffset() { return rangeState(this)[1]; }
    get endContainer() { return wrap(rangeState(this)[2]); }
    get endOffset() { return rangeState(this)[3]; }
    get collapsed() {
        const state = rangeState(this);
        return state[0] === state[2] && state[1] === state[3];
    }
    get commonAncestorContainer() {
        const ancestors = new Set();
        let node = this.startContainer;
        while (node) { ancestors.add(node); node = node.parentNode; }
        node = this.endContainer;
        while (node && !ancestors.has(node)) node = node.parentNode;
        return node;
    }
    setStart(node, offset) {
        if (arguments.length < 2) throw new TypeError('Expected a Node and offset');
        const boundary = request('rangeSetStart', rangeState(this),
            state(node).id, offsetArgument(arguments, 1));
        rangeStates.set(this, boundary);
    }
    setEnd(node, offset) {
        if (arguments.length < 2) throw new TypeError('Expected a Node and offset');
        const boundary = request('rangeSetEnd', rangeState(this),
            state(node).id, offsetArgument(arguments, 1));
        rangeStates.set(this, boundary);
    }
    selectNodeContents(node) {
        if (!arguments.length) throw new TypeError('Expected a Node');
        rangeStates.set(this, request('rangeSelectNodeContents', rangeState(this), state(node).id));
    }
    selectNode(node) {
        if (!arguments.length) throw new TypeError('Expected a Node');
        rangeStates.set(this, request('rangeSelectNode', rangeState(this), state(node).id));
    }
    collapse(toStart = false) {
        rangeStates.set(this, request('rangeCollapse', rangeState(this), toStart ? 1 : 0));
    }
    cloneRange() { return rangeFromState([...rangeState(this)]); }
    compareBoundaryPoints(how, sourceRange) {
        if (arguments.length < 2) throw new TypeError('Expected a comparison mode and Range');
        return request('rangeCompare', rangeState(this), rangeState(sourceRange), (Number(how) >>> 0).toString());
    }
    detach() {}
    toString() { return request('rangeString', rangeState(this)); }
}
for (const [name, value] of Object.entries({
    START_TO_START: 0, START_TO_END: 1, END_TO_END: 2, END_TO_START: 3,
})) {
    Object.defineProperty(Range, name, {value, enumerable: true});
    Object.defineProperty(Range.prototype, name, {value, enumerable: true});
}

class Selection {
    constructor() { throw new TypeError('Illegal constructor'); }
    _state() { return request('selectionState'); }
    get anchorNode() { const s = this._state(); return wrap(s.anchorNode); }
    get anchorOffset() { return this._state().anchorOffset; }
    get focusNode() { const s = this._state(); return wrap(s.focusNode); }
    get focusOffset() { return this._state().focusOffset; }
    get rangeCount() { return this._state().range ? 1 : 0; }
    get isCollapsed() {
        const s = this._state();
        return s.anchorNode === s.focusNode && s.anchorOffset === s.focusOffset;
    }
    get type() {
        const s = this._state();
        if (s.anchorNode === null) return 'None';
        return this.isCollapsed ? 'Caret' : 'Range';
    }
    getRangeAt(index) {
        if (!arguments.length) throw new TypeError('Expected a range index');
        return rangeFromState(request('selectionGetRangeAt', Number(index) >>> 0));
    }
    setBaseAndExtent(anchorNode, anchorOffset, focusNode, focusOffset) {
        if (arguments.length < 4) throw new TypeError('Expected two boundary points');
        request('selectionSetBaseAndExtent', state(anchorNode).id, offsetArgument(arguments, 1),
            state(focusNode).id, offsetArgument(arguments, 3));
        selectionDidChange();
    }
    collapse(node, offset = 0) {
        if (!arguments.length) throw new TypeError('Expected a Node');
        request('selectionCollapse', state(node).id, offsetArgument(arguments, 1));
        selectionDidChange();
    }
    extend(node, offset = 0) {
        if (!arguments.length) throw new TypeError('Expected a Node');
        request('selectionExtend', state(node).id, offsetArgument(arguments, 1));
        selectionDidChange();
    }
    selectAllChildren(node) {
        if (!arguments.length) throw new TypeError('Expected a Node');
        request('selectionSelectAllChildren', state(node).id);
        selectionDidChange();
    }
    addRange(range) {
        rangeState(range);
        request('selectionAddRange', rangeState(range));
        selectionDidChange();
    }
    removeAllRanges() { request('selectionRemoveAllRanges'); selectionDidChange(); }
    collapseToStart() { request('selectionCollapseToStart'); selectionDidChange(); }
    collapseToEnd() { request('selectionCollapseToEnd'); selectionDidChange(); }
    toString() {
        const state = this._state();
        return state.range ? request('rangeString', state.range) : '';
    }
}

const documentSelection = eventWindow === null ? null : Object.create(Selection.prototype);

function selectionDidChange() {
    if (eventWindow !== null) dispatchEventAt(document, new Event('selectionchange'), false);
}

let surfClipboard = '';
function applyContextAction(record) {
    if (record.action === 'copy') {
        surfClipboard = documentSelection ? documentSelection.toString() : '';
        return true;
    }
    if (record.action === 'paste') {
        if (surfClipboard) {
            request('selectionPaste', surfClipboard);
            selectionDidChange();
        }
        return true;
    }
    return false;
}

if (eventWindow !== null) {
    Object.defineProperty(Document.prototype, 'createRange', {
        value: function createRange() { return new Range(); }, writable: true, configurable: true,
    });
    Object.defineProperty(Document.prototype, 'getSelection', {
        value: function getSelection() { return documentSelection; }, writable: true, configurable: true,
    });
    Object.defineProperty(Node.prototype, 'hasChildNodes', {
        value: function hasChildNodes() { return this.childNodes.length > 0; },
        writable: true, configurable: true,
    });
    Object.defineProperty(eventWindow, 'getSelection', {
        value: function getSelection() { return documentSelection; }, writable: true, configurable: true,
    });
    for (const Constructor of [Range, Selection]) {
        Object.defineProperty(Constructor.prototype, Symbol.toStringTag, {
            value: Constructor.name, configurable: true,
        });
        Object.defineProperty(eventWindow, Constructor.name, {
            value: Constructor, writable: true, configurable: true,
        });
    }
}
