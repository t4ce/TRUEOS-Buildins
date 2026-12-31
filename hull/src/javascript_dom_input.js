    // Winit DOM input bridge. Rust supplies viewport-space pointer/key records;
    // this layer owns hit-testing, focus, and standard DOM event dispatch.
    const activeElements = new WeakMap();
    const textValues = new WeakMap();
    let domModifiers = {shift:false, control:false, alt:false, meta:false};
    let hoveredElement = null;
    let pressedElement = null;
    let pressedButton = 0;
    let pointerButtons = 0;
    let lastPointer = {x:0, y:0};

    function domTag(element) {
        if (!element || state(element).type !== 1) return '';
        return state(element).name.toLowerCase();
    }
    function isElement(value) {
        return !!value && state(value).type === 1;
    }
    function isHtmlElement(element) {
        return isElement(element) && state(element).namespace === htmlNamespace;
    }
    function isContentEditable(element) {
        if (!isElement(element)) return false;
        const value = attribute(element, 'get', 'contenteditable');
        return value !== null && value.toLowerCase() !== 'false';
    }
    function isEditable(element) {
        if (!isHtmlElement(element)) return false;
        const tag = domTag(element);
        if (tag === 'textarea') return true;
        if (tag === 'input') {
            const type = (attribute(element, 'get', 'type') ?? 'text').toLowerCase();
            return !['button','submit','reset','checkbox','radio','file','hidden','image','range','color'].includes(type);
        }
        return isContentEditable(element);
    }
    function isFocusable(element) {
        if (!isHtmlElement(element)) return false;
        const tag = domTag(element);
        if (['button','input','select','textarea'].includes(tag))
            return attribute(element, 'get', 'disabled') === null;
        if (tag === 'a' && attribute(element, 'get', 'href') !== null) return true;
        if (tag === 'summary') {
            const details = element.parentElement;
            return details !== null && domTag(details) === 'details'
                && details.firstElementChild === element;
        }
        if (isContentEditable(element)) return true;
        const tabindex = attribute(element, 'get', 'tabindex');
        return tabindex !== null && Number(tabindex) !== -1;
    }
    function focusableAncestor(element) {
        let current = isElement(element) ? element : null;
        while (current) {
            if (isFocusable(current)) return current;
            current = current.parentElement;
        }
        return null;
    }
    function activeFor(document) {
        const active = activeElements.get(document);
        if (active && active.isConnected) return active;
        return null;
    }
    function dispatchFocus(previous, next, document) {
        if (previous === next) return;
        activeElements.set(document, next);
        if (previous) {
            dispatchTrusted(previous, new FocusEvent('blur', {relatedTarget:next}));
            dispatchTrusted(previous, new FocusEvent('focusout', {bubbles:true, relatedTarget:next}));
        }
        if (next) {
            dispatchTrusted(next, new FocusEvent('focus', {relatedTarget:previous}));
            dispatchTrusted(next, new FocusEvent('focusin', {bubbles:true, relatedTarget:previous}));
        }
    }
    function focusElement(element) {
        if (!isFocusable(element)) return;
        const document = element.ownerDocument;
        if (!document) return;
        dispatchFocus(activeFor(document) || document.body || null, element, document);
    }
    function blurElement(element) {
        const document = element.ownerDocument;
        if (!document || activeFor(document) !== element) return;
        dispatchFocus(element, null, document);
    }
    Object.defineProperties(Element.prototype, {
        focus: {configurable:true, writable:true, value:function focus() { focusElement(this); }},
        blur: {configurable:true, writable:true, value:function blur() { blurElement(this); }},
        tabIndex: {configurable:true, get:function tabIndex() {
            const value = attribute(this, 'get', 'tabindex');
            if (value !== null) {
                const number = Number(value);
                return Number.isFinite(number) ? number | 0 : 0;
            }
            return isFocusable(this) ? 0 : -1;
        }, set:function tabIndex(value) {
            const number = Number(value);
            attribute(this, 'set', 'tabindex', String(Number.isFinite(number) ? number | 0 : 0));
        }},
        open: {configurable:true, get:function open() {
            if (!isHtmlElement(this) || domTag(this) !== 'details') return undefined;
            return attribute(this, 'get', 'open') !== null;
        }, set:function open(value) {
            if (!isHtmlElement(this) || domTag(this) !== 'details') return;
            if (value) attribute(this, 'set', 'open', '');
            else attribute(this, 'remove', 'open');
        }},
        value: {configurable:true, get:function value() {
            if (!isHtmlElement(this)) return undefined;
            const tag = domTag(this);
            if (tag === 'option') return attribute(this, 'get', 'value') ?? this.textContent ?? '';
            if (tag === 'select') {
                const options = this.querySelectorAll('option');
                let first = null;
                for (const option of options) {
                    const optionValue = attribute(option, 'get', 'value') ?? option.textContent ?? '';
                    if (first === null) first = optionValue;
                    if (attribute(option, 'get', 'selected') !== null) return optionValue;
                }
                return first ?? '';
            }
            if (tag !== 'input' && tag !== 'textarea') return undefined;
            if (textValues.has(this)) return textValues.get(this);
            const initial = tag === 'textarea' ? (this.textContent ?? '') : (attribute(this, 'get', 'value') ?? '');
            textValues.set(this, initial);
            return initial;
        }, set:function value(value) {
            if (!isHtmlElement(this)) return;
            const tag = domTag(this);
            const text = value == null ? '' : string(value);
            if (tag === 'input' || tag === 'textarea') {
                textValues.set(this, text);
                return;
            }
            if (tag === 'select') {
                for (const option of this.querySelectorAll('option')) {
                    const optionValue = attribute(option, 'get', 'value') ?? option.textContent ?? '';
                    if (optionValue === text) attribute(option, 'set', 'selected', '');
                    else attribute(option, 'remove', 'selected');
                }
                return;
            }
            if (tag === 'option') attribute(this, 'set', 'value', text);
        }},
        selectedIndex: {configurable:true, get:function selectedIndex() {
            if (!isHtmlElement(this) || domTag(this) !== 'select') return undefined;
            const options = [...this.querySelectorAll('option')];
            if (!options.length) return -1;
            const found = options.findIndex(option => attribute(option, 'get', 'selected') !== null);
            return found >= 0 ? found : 0;
        }, set:function selectedIndex(value) {
            if (!isHtmlElement(this) || domTag(this) !== 'select') return;
            const target = (Number(value) | 0);
            const options = [...this.querySelectorAll('option')];
            for (let i = 0; i < options.length; i++) {
                if (i === target) attribute(options[i], 'set', 'selected', '');
                else attribute(options[i], 'remove', 'selected');
            }
        }},
        options: {configurable:true, get:function options() {
            if (!isHtmlElement(this) || domTag(this) !== 'select') return undefined;
            const list = [...this.querySelectorAll('option')];
            const select = this;
            Object.defineProperty(list, 'selectedIndex', {
                get() { return select.selectedIndex; },
                set(v) { select.selectedIndex = v; },
                configurable: true,
            });
            return list;
        }},
    });
    Object.defineProperties(Document.prototype, {
        activeElement: {configurable:true, get:function activeElement() {
            const s = state(this);
            if (s.type !== 9) throw new TypeError('Expected a Document');
            return activeFor(this) || this.body || null;
        }},
    });

    function ancestorChain(element) {
        const chain = [];
        let current = isElement(element) ? element : null;
        while (current) {
            chain.push(current);
            current = current.parentElement;
        }
        return chain;
    }
    function eventPoint(record) {
        return {clientX:+record.x || 0, clientY:+record.y || 0};
    }
    function pointerOptions(record, relatedTarget, bubbles) {
        return {
            bubbles: bubbles !== false, cancelable: bubbles !== false,
            ...eventPoint(record), button:record.button | 0, buttons:pointerButtons,
            pointerId:record.pointer_id | 0, pointerType:record.pointer_type || 'mouse',
            isPrimary:record.primary !== false, relatedTarget:relatedTarget || null,
            ctrlKey:domModifiers.control, shiftKey:domModifiers.shift,
            altKey:domModifiers.alt, metaKey:domModifiers.meta,
        };
    }
    function summaryDetails(target) {
        let summary = isElement(target) ? target : null;
        while (summary && domTag(summary) !== 'summary') summary = summary.parentElement;
        if (!summary || !isHtmlElement(summary)) return null;
        // Interactive descendants in a summary retain their own click action.
        // Only a click on the summary's non-interactive surface toggles it.
        for (let current = isElement(target) ? target : null;
             current && current !== summary; current = current.parentElement) {
            if (isFocusable(current)
                || ['a','button','input','select','textarea','label'].includes(domTag(current))) return null;
        }
        const details = summary.parentElement;
        return details && isHtmlElement(details) && domTag(details) === 'details'
            && details.firstElementChild === summary ? details : null;
    }
    function activateDefault(target) {
        const details = summaryDetails(target);
        if (!details) return;
        if (details.open) details.open = false;
        else details.open = true;
    }
    function dispatchPointer(target, type, record, relatedTarget, bubbles = true) {
        if (!target) return true;
        return dispatchTrusted(target, new PointerEvent(type, pointerOptions(record, relatedTarget, bubbles)));
    }
    function dispatchMouse(target, type, record, relatedTarget, bubbles = true) {
        if (!target) return true;
        return dispatchTrusted(target, new MouseEvent(type, pointerOptions(record, relatedTarget, bubbles)));
    }
    function elementAt(record) {
        const id = request('elementAt', Number(record.x), Number(record.y));
        return id === null ? null : wrap(id);
    }
    function updateHover(record) {
        lastPointer = {x:+record.x || 0, y:+record.y || 0};
        const next = elementAt(record);
        if (next === hoveredElement) {
            dispatchPointer(next, 'pointermove', record);
            dispatchMouse(next, 'mousemove', record);
            return;
        }
        const previous = hoveredElement;
        const previousChain = ancestorChain(previous), nextChain = ancestorChain(next);
        hoveredElement = next;
        if (previous) {
            dispatchPointer(previous, 'pointerout', record, next);
            dispatchMouse(previous, 'mouseout', record, next);
            for (const element of previousChain) {
                if (!nextChain.includes(element)) {
                    dispatchPointer(element, 'pointerleave', record, next, false);
                    dispatchMouse(element, 'mouseleave', record, next, false);
                }
            }
        }
        if (next) {
            dispatchPointer(next, 'pointerover', record, previous);
            dispatchMouse(next, 'mouseover', record, previous);
            for (const element of nextChain.slice().reverse()) {
                if (!previousChain.includes(element)) {
                    dispatchPointer(element, 'pointerenter', record, previous, false);
                    dispatchMouse(element, 'mouseenter', record, previous, false);
                }
            }
        }
        dispatchPointer(next, 'pointermove', record);
        dispatchMouse(next, 'mousemove', record);
    }
    function pointerButton(record, down) {
        const target = elementAt(record) || (down ? globalThis.document.body : pressedElement);
        const button = record.button | 0;
        const mask = button === 0 ? 1 : button === 1 ? 4 : button === 2 ? 2 : 0;
        if (down) {
            pressedButton = button;
            pointerButtons |= mask;
        } else {
            pointerButtons &= ~mask;
        }
        const accepted = dispatchPointer(target, down ? 'pointerdown' : 'pointerup', record);
        dispatchMouse(target, down ? 'mousedown' : 'mouseup', record);
        if (down) {
            pressedElement = target;
            if (!accepted) return;
            const focus = focusableAncestor(target);
            if (focus) focusElement(focus);
            else dispatchFocus(activeFor(globalThis.document), null, globalThis.document);
        } else {
            if (pressedElement && target === pressedElement && pressedButton === 0) {
                if (dispatchTrusted(target, new MouseEvent('click', pointerOptions(record, null, true)))) {
                    activateDefault(target);
                }
            }
            pressedElement = null;
        }
    }
    function inputValue(element) {
        if (textValues.has(element)) return textValues.get(element);
        const tag = domTag(element);
        const initial = tag === 'textarea' ? (element.textContent ?? '') : (attribute(element, 'get', 'value') ?? '');
        textValues.set(element, initial);
        return initial;
    }
    function editableAncestor(element) {
        let current = isElement(element) ? element : null;
        while (current) {
            if (isEditable(current)) return current;
            current = current.parentElement;
        }
        return null;
    }
    function emitInput(element, data, inputType, previous) {
        dispatchTrusted(element, new InputEvent('input', {data, inputType, bubbles:true, isComposing:false}));
    }
    function insertText(element, text) {
        if (!text) return;
        if (isContentEditable(element) && domTag(element) !== 'input' && domTag(element) !== 'textarea') {
            const before = element.textContent ?? '';
            element.textContent = before + text;
            emitInput(element, text, 'insertText', before);
            return;
        }
        const before = inputValue(element);
        const next = before + text;
        textValues.set(element, next);
        emitInput(element, text, 'insertText', before);
    }
    function deleteText(element, backward) {
        if (isContentEditable(element) && domTag(element) !== 'input' && domTag(element) !== 'textarea') {
            const before = element.textContent ?? '';
            const next = backward ? before.slice(0, -1) : before.slice(1);
            element.textContent = next;
            if (next !== before) emitInput(element, null, backward ? 'deleteContentBackward' : 'deleteContentForward', before);
            return;
        }
        const before = inputValue(element);
        const next = backward ? before.slice(0, -1) : before.slice(1);
        textValues.set(element, next);
        if (next !== before) emitInput(element, null, backward ? 'deleteContentBackward' : 'deleteContentForward', before);
    }
    function moveFocus(direction) {
        const document = globalThis.document;
        const candidates = [...document.querySelectorAll('button,input,select,textarea,a[href],[tabindex]')]
            .filter(element => isFocusable(element) && (attribute(element, 'get', 'tabindex') === null || Number(attribute(element, 'get', 'tabindex')) >= 0));
        if (!candidates.length) return;
        const current = activeFor(document);
        const index = current ? candidates.indexOf(current) : -1;
        const next = candidates[(index + direction + candidates.length) % candidates.length];
        if (next) focusElement(next);
    }
    function keyboardEvent(record, down) {
        const document = globalThis.document;
        const target = activeFor(document) || document.body || document;
        const event = new KeyboardEvent(down ? 'keydown' : 'keyup', {
            key:`${record.key ?? ''}`, code:`${record.code ?? ''}`, repeat:!!record.repeat,
            bubbles:true, cancelable:true, ctrlKey:domModifiers.control, shiftKey:domModifiers.shift,
            altKey:domModifiers.alt, metaKey:domModifiers.meta,
        });
        const accepted = dispatchTrusted(target, event);
        if (!down || !accepted) return;
        const shortcut = (domModifiers.control || domModifiers.meta) && !domModifiers.alt ? event.key.toLowerCase() : '';
        if (shortcut === 'c') {
            const clipboardData = {
                getData() { return ''; },
                setData(type, data) { if (`${type}`.toLowerCase().startsWith('text')) hullClipboard = `${data ?? ''}`; },
            };
            if (dispatchTrusted(target, new ClipboardEvent('copy', {bubbles:true, cancelable:true, clipboardData}))) {
                const selected = documentSelection ? documentSelection.toString() : '';
                if (selected) hullClipboard = selected;
                else {
                    const editable = editableAncestor(target);
                    if (editable && (domTag(editable) === 'input' || domTag(editable) === 'textarea')) {
                        hullClipboard = inputValue(editable);
                    }
                }
            }
            return;
        }
        if (shortcut === 'v') {
            const clipboardData = {
                getData(type) { return `${type}`.toLowerCase().startsWith('text') ? hullClipboard : ''; },
                setData() {},
            };
            if (dispatchTrusted(target, new ClipboardEvent('paste', {bubbles:true, cancelable:true, clipboardData})) && hullClipboard) {
                const editable = editableAncestor(target);
                if (editable) insertText(editable, hullClipboard);
                else applyContextAction({action:'paste'});
            }
            return;
        }
        if (event.key === 'Tab') {
            event.preventDefault();
            moveFocus(event.shiftKey ? -1 : 1);
            return;
        }
        if (event.key === 'Enter' || event.key === ' ') {
            const focus = focusableAncestor(target);
            if (focus && ['button','a','summary'].includes(domTag(focus))) {
                if (dispatchTrusted(focus, new MouseEvent('click', {bubbles:true, cancelable:true, button:0}))) {
                    activateDefault(focus);
                }
                return;
            }
        }
        const editable = editableAncestor(target);
        if (!editable) return;
        const text = record.text == null ? '' : `${record.text}`;
        if (text && !domModifiers.control && !domModifiers.meta && !domModifiers.alt) { insertText(editable, text); return; }
        if (event.key === 'Backspace' || event.key === 'Delete') deleteText(editable, event.key === 'Backspace');
    }
    function wheelEvent(record) {
        const target = hoveredElement || elementAt(lastPointer) || globalThis.document.body;
        if (!target) return;
        const event = new WheelEvent('wheel', {
            bubbles:true, cancelable:true,
            clientX:lastPointer.x, clientY:lastPointer.y,
            screenX:lastPointer.x, screenY:lastPointer.y,
            deltaX:+record.delta_x || 0, deltaY:+record.delta_y || 0,
            deltaZ:0, deltaMode:record.delta_mode | 0,
            ctrlKey:domModifiers.control, shiftKey:domModifiers.shift,
            altKey:domModifiers.alt, metaKey:domModifiers.meta,
        });
        dispatchTrusted(target, event);
    }
    function selectCommitted(record) {
        const select=wrap(record.select), option=wrap(record.option);
        if(!select||!option||domTag(select)!=='select'||domTag(option)!=='option')return;
        const options=select.querySelectorAll('option');
        if(![...options].includes(option))return;
        for(const candidate of options)attribute(candidate,'remove','selected');
        attribute(option,'set','selected','');
        dispatchTrusted(select,new Event('input',{bubbles:true}));
        dispatchTrusted(select,new Event('change',{bubbles:true}));
    }
    function dispatchDomInputRecord(record) {
        if (record && record.kind === '__hull_worker_event' && typeof receiveWorkerRecord === 'function') {
            return receiveWorkerRecord(record);
        }
        if (!record || typeof record.kind !== 'string' || !record.kind.startsWith('__hull_dom_')) return false;
        switch (record.kind) {
            case '__hull_dom_pointermove': updateHover(record); break;
            case '__hull_dom_pointerdown': pointerButton(record, true); break;
            case '__hull_dom_pointerup': pointerButton(record, false); break;
            case '__hull_dom_pointerleave':
                if (hoveredElement) {
                    const previous = hoveredElement;
                    hoveredElement = null;
                    const previousChain = ancestorChain(previous);
                    dispatchPointer(previous, 'pointerout', record, null);
                    dispatchMouse(previous, 'mouseout', record, null);
                    for (const element of previousChain) {
                        dispatchPointer(element, 'pointerleave', record, null, false);
                        dispatchMouse(element, 'mouseleave', record, null, false);
                    }
                }
                pressedElement = null;
                pointerButtons = 0;
                break;
            case '__hull_dom_keydown': keyboardEvent(record, true); break;
            case '__hull_dom_keyup': keyboardEvent(record, false); break;
            case '__hull_dom_wheel': wheelEvent(record); break;
            case '__hull_dom_select': selectCommitted(record); break;
            case '__hull_dom_modifiers':
                domModifiers = {shift:!!record.shift, control:!!record.control, alt:!!record.alt, meta:!!record.meta};
                break;
            default: return false;
        }
        return true;
    }
