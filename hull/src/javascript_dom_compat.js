    // Small DOM compatibility layer built on the existing rp5 gateway. These
    // interfaces retain page-visible identity and stay inside the DOM budgets.
    const cssObject = globalThis.CSS ?? {};
    if (typeof cssObject.escape !== 'function') {
        cssObject.escape = function escape(value) {
            const input = `${value}`;
            let output = '';
            for (let index = 0; index < input.length; index++) {
                const code = input.charCodeAt(index);
                if (code === 0) { output += '\ufffd'; continue; }
                if ((code >= 1 && code <= 0x1f) || code === 0x7f
                    || index === 0 && code >= 0x30 && code <= 0x39
                    || index === 1 && code >= 0x30 && code <= 0x39 && input.charCodeAt(0) === 0x2d) {
                    output += `\\${code.toString(16)} `;
                    continue;
                }
                if (index === 0 && code === 0x2d && input.length === 1) { output += '\\-'; continue; }
                if (code >= 0x80 || code === 0x2d || code === 0x5f
                    || code >= 0x30 && code <= 0x39
                    || code >= 0x41 && code <= 0x5a
                    || code >= 0x61 && code <= 0x7a) {
                    output += input[index];
                } else output += `\\${input[index]}`;
            }
            return output;
        };
        if (globalThis.CSS === undefined) {
            Object.defineProperty(globalThis, 'CSS', {value:cssObject, writable:true, configurable:true, enumerable:true});
        }
    }

    const tokenLists = new WeakMap(), classLists = new WeakMap();
    const classWhitespace = /[\t\n\f\r ]/;
    function classListElement(value) {
        const element = tokenLists.get(value);
        if (!element) throw new TypeError('Illegal DOMTokenList invocation');
        return element;
    }
    function classListTokens(element) {
        const raw = attribute(element, 'get', 'class') ?? '';
        const tokens = [];
        for (const token of raw.split(/[\t\n\f\r ]+/)) {
            if (token && !tokens.includes(token)) tokens.push(token);
        }
        return tokens;
    }
    function classToken(value) {
        const token = string(value);
        if (token === '') throw new DOMException('The token provided must not be empty.', 'SyntaxError');
        if (classWhitespace.test(token)) throw new DOMException('The token provided contains HTML space characters.', 'InvalidCharacterError');
        return token;
    }
    function setClassList(element, tokens, oldValue) {
        const value = tokens.join(' ');
        if (value === (oldValue ?? '')) return false;
        attribute(element, 'set', 'class', value);
        notifyAttribute(element, 'class', oldValue);
        return true;
    }
    class DOMTokenList {
        constructor(key, element) {
            if (key !== token) throw new TypeError('Illegal constructor');
            tokenLists.set(this, element);
        }
        get length() { return classListTokens(classListElement(this)).length; }
        get value() { return attribute(classListElement(this), 'get', 'class') ?? ''; }
        set value(value) {
            const element = classListElement(this), oldValue = attribute(element, 'get', 'class');
            const next = string(value);
            if (next === (oldValue ?? '')) return;
            attribute(element, 'set', 'class', next);
            notifyAttribute(element, 'class', oldValue);
        }
        item(index) {
            required(arguments, 1);
            const value = +index;
            const at = Number.isFinite(value) ? ((Math.trunc(value) % 4294967296) + 4294967296) % 4294967296 : 0;
            return classListTokens(classListElement(this))[at] ?? null;
        }
        contains(value) { return classListTokens(classListElement(this)).includes(classToken(value)); }
        add(...values) {
            const element = classListElement(this), additions = values.map(classToken);
            const oldValue = attribute(element, 'get', 'class'), tokens = classListTokens(element);
            for (const value of additions) if (!tokens.includes(value)) tokens.push(value);
            setClassList(element, tokens, oldValue);
        }
        remove(...values) {
            const element = classListElement(this), removals = values.map(classToken);
            const oldValue = attribute(element, 'get', 'class'), tokens = classListTokens(element);
            const kept = tokens.filter(value => !removals.includes(value));
            setClassList(element, kept, oldValue);
        }
        toggle(value, force) {
            const element = classListElement(this), tokenValue = classToken(value);
            const oldValue = attribute(element, 'get', 'class'), tokens = classListTokens(element);
            const present = tokens.includes(tokenValue);
            const next = force === undefined ? !present : !!force;
            if (next === present) return next;
            if (next) tokens.push(tokenValue); else tokens.splice(tokens.indexOf(tokenValue), 1);
            setClassList(element, tokens, oldValue);
            return next;
        }
        replace(value, replacement) {
            const element = classListElement(this), oldToken = classToken(value), newToken = classToken(replacement);
            const oldValue = attribute(element, 'get', 'class'), tokens = classListTokens(element);
            const index = tokens.indexOf(oldToken);
            if (index < 0) return false;
            const existing = tokens.indexOf(newToken);
            if (existing >= 0 && existing !== index) tokens.splice(index, 1);
            else tokens[index] = newToken;
            setClassList(element, tokens, oldValue);
            return true;
        }
        forEach(callback, thisArg) {
            if (typeof callback !== 'function') throw new TypeError('Expected a callback');
            const tokens = classListTokens(classListElement(this));
            for (let index = 0; index < tokens.length; index++) apply(callback, thisArg, [tokens[index], index, this]);
        }
        *keys() { for (let index = 0; index < this.length; index++) yield index; }
        *values() { yield* classListTokens(classListElement(this)); }
        *entries() { const tokens = classListTokens(classListElement(this)); for (let index = 0; index < tokens.length; index++) yield [index, tokens[index]]; }
        [Symbol.iterator]() { return this.values(); }
        toString() { return this.value; }
    }
    function classListFor(element) {
        if (classLists.has(element)) return classLists.get(element);
        const target = Object.create(DOMTokenList.prototype);
        tokenLists.set(target, element);
        const proxy = new Proxy(target, {
            get(target, key, receiver) {
                const index = arrayIndex(key);
                return index === null ? Reflect.get(target, key, receiver) : (DOMTokenList.prototype.item.call(proxy, index) ?? undefined);
            },
            has(target, key) { const index = arrayIndex(key); return index === null ? Reflect.has(target, key) : index < classListTokens(element).length; },
            ownKeys(target) { return [...classListTokens(element).keys()].map(String).concat(Reflect.ownKeys(target)); },
            getOwnPropertyDescriptor(target, key) {
                const index = arrayIndex(key);
                return index !== null && index < classListTokens(element).length
                    ? {value:DOMTokenList.prototype.item.call(proxy, index), enumerable:true, configurable:true, writable:false}
                    : Reflect.getOwnPropertyDescriptor(target, key);
            },
            set(target, key, value, receiver) { return arrayIndex(key) === null ? Reflect.set(target, key, value, receiver) : false; },
            defineProperty(target, key, descriptor) { return arrayIndex(key) === null ? Reflect.defineProperty(target, key, descriptor) : false; },
            deleteProperty(target, key) { const index = arrayIndex(key); return index === null ? Reflect.deleteProperty(target, key) : index >= classListTokens(element).length; },
        });
        tokenLists.set(proxy, element);
        classLists.set(element, proxy);
        return proxy;
    }
    Object.defineProperty(Element.prototype, 'classList', {
        configurable: true, enumerable: true,
        get() {
            if (state(this).type !== 1) throw new TypeError('Expected an Element');
            return classListFor(this);
        },
    });

    class DOMRect {
        constructor(x = 0, y = 0, width = 0, height = 0) {
            this.x = +x || 0; this.y = +y || 0; this.width = +width || 0; this.height = +height || 0;
        }
        get left() { return this.width < 0 ? this.x + this.width : this.x; }
        get top() { return this.height < 0 ? this.y + this.height : this.y; }
        get right() { return this.width < 0 ? this.x : this.x + this.width; }
        get bottom() { return this.height < 0 ? this.y : this.y + this.height; }
        toJSON() { return {x:this.x, y:this.y, width:this.width, height:this.height, top:this.top, right:this.right, bottom:this.bottom, left:this.left}; }
        static fromRect(rect = {}) { return new DOMRect(rect.x, rect.y, rect.width, rect.height); }
    }
    function geometryRect(element) {
        if (state(element).type !== 1) throw new TypeError('Expected an Element');
        const rect = request('geometry', state(element).id);
        return rect === null ? null : new DOMRect(rect[0], rect[1], rect[2], rect[3]);
    }
    const queuedScrolls = new Set();
    function queueScrollEvent(element) {
        if (queuedScrolls.has(element)) return;
        queuedScrolls.add(element);
        queueMicrotask(() => {
            queuedScrolls.delete(element);
            if (element.isConnected) dispatchTrusted(element, new Event('scroll'));
        });
    }
    Object.defineProperties(Element.prototype, {
        getBoundingClientRect: {configurable:true, writable:true, value:function getBoundingClientRect() { return geometryRect(this) ?? new DOMRect(); }},
        getClientRects: {configurable:true, writable:true, value:function getClientRects() {
            const rect = geometryRect(this);
            return rect && rect.width > 0 && rect.height > 0 ? [rect] : [];
        }},
        clientWidth: {configurable:true, get() { const rect = geometryRect(this); return rect ? Math.round(rect.width) : 0; }},
        clientHeight: {configurable:true, get() { const rect = geometryRect(this); return rect ? Math.round(rect.height) : 0; }},
        offsetWidth: {configurable:true, get() { const rect = geometryRect(this); return rect ? Math.round(rect.width) : 0; }},
        offsetHeight: {configurable:true, get() { const rect = geometryRect(this); return rect ? Math.round(rect.height) : 0; }},
        scrollWidth: {configurable:true, get() {
            const extent = request('scrollExtent', state(this).id);
            if (extent) return Math.round(extent[0]);
            const rect = geometryRect(this); return rect ? Math.round(rect.width) : 0;
        }},
        scrollHeight: {configurable:true, get() {
            const extent = request('scrollExtent', state(this).id);
            if (extent) return Math.round(extent[1]);
            const rect = geometryRect(this); return rect ? Math.round(rect.height) : 0;
        }},
        offsetLeft: {configurable:true, get() { const rect = geometryRect(this); return rect ? Math.round(rect.left) : 0; }},
        offsetTop: {configurable:true, get() { const rect = geometryRect(this); return rect ? Math.round(rect.top) : 0; }},
        scrollLeft: {configurable:true,
            get() { return +request('scrollPosition', state(this).id, 'left') || 0; },
            set(value) { request('scrollSet', state(this).id, 'left', Number(value) || 0); queueScrollEvent(this); }},
        scrollTop: {configurable:true,
            get() { return +request('scrollPosition', state(this).id, 'top') || 0; },
            set(value) { request('scrollSet', state(this).id, 'top', Number(value) || 0); queueScrollEvent(this); }},
        scrollTo: {configurable:true, writable:true, value:function scrollTo(xOrOptions, y) {
            if (xOrOptions && typeof xOrOptions === 'object') {
                if (xOrOptions.left !== undefined) this.scrollLeft = Number(xOrOptions.left) || 0;
                if (xOrOptions.top !== undefined) this.scrollTop = Number(xOrOptions.top) || 0;
            } else {
                if (arguments.length >= 1) this.scrollLeft = Number(xOrOptions) || 0;
                if (arguments.length >= 2) this.scrollTop = Number(y) || 0;
            }
        }},
        scrollBy: {configurable:true, writable:true, value:function scrollBy(xOrOptions, y) {
            if (xOrOptions && typeof xOrOptions === 'object') {
                if (xOrOptions.left !== undefined) this.scrollLeft = this.scrollLeft + (Number(xOrOptions.left) || 0);
                if (xOrOptions.top !== undefined) this.scrollTop = this.scrollTop + (Number(xOrOptions.top) || 0);
            } else {
                if (arguments.length >= 1) this.scrollLeft = this.scrollLeft + (Number(xOrOptions) || 0);
                if (arguments.length >= 2) this.scrollTop = this.scrollTop + (Number(y) || 0);
            }
        }},
        scrollIntoView: {configurable:true, writable:true, value:function scrollIntoView(_arg) {
            const rect = geometryRect(this);
            const parent = this.parentElement;
            if (!rect || !parent) return;
            const parentRect = geometryRect(parent);
            if (!parentRect) return;
            if (rect.top < parentRect.top) {
                parent.scrollTop = Math.max(0, parent.scrollTop - (parentRect.top - rect.top));
            } else if (rect.bottom > parentRect.bottom) {
                parent.scrollTop = parent.scrollTop + (rect.bottom - parentRect.bottom);
            }
        }},
    });
    Object.defineProperties(Document.prototype, {
        elementFromPoint: {configurable:true, writable:true, value:function elementFromPoint(x, y) {
            required(arguments, 2);
            const id = request('elementAt', Number(x), Number(y));
            return id === null ? null : wrap(id);
        }},
        elementsFromPoint: {configurable:true, writable:true, value:function elementsFromPoint(x, y) {
            const element = Document.prototype.elementFromPoint.call(this, x, y);
            return element ? [element] : [];
        }},
    });

    const htmlNamespace = 'http://www.w3.org/1999/xhtml';
    const svgNamespace = 'http://www.w3.org/2000/svg';
    const mathMlNamespace = 'http://www.w3.org/1998/Math/MathML';
    Object.defineProperty(Document.prototype, 'createElementNS', {
        configurable: true, writable: true,
        value: function createElementNS(namespace, qualifiedName) {
            const s = state(this);
            if (s.type !== 9) throw new TypeError('Expected a Document');
            required(arguments, 2);
            if (namespace === null) throw new DOMException('No-namespace elements are not supported', 'NotSupportedError');
            const uri = string(namespace);
            if (uri !== htmlNamespace && uri !== svgNamespace && uri !== mathMlNamespace)
                throw new DOMException('Unsupported element namespace', 'NotSupportedError');
            return wrap(request('createNS', s.id, uri, string(qualifiedName)));
        },
    });
    Object.defineProperties(Document.prototype, {
        queryCommandSupported: {configurable:true, writable:true, value:function () { return false; }},
        queryCommandEnabled: {configurable:true, writable:true, value:function () { return false; }},
        queryCommandState: {configurable:true, writable:true, value:function () { return false; }},
        queryCommandValue: {configurable:true, writable:true, value:function () { return ''; }},
        execCommand: {configurable:true, writable:true, value:function () { return false; }},
    });

    const canvasContexts = new WeakMap();
    function canvasContext(canvas) {
        if (canvasContexts.has(canvas)) return canvasContexts.get(canvas);
        const noop = function () {};
        const context = {
            canvas, fillStyle:'#000000', strokeStyle:'#000000', globalAlpha:1,
            globalCompositeOperation:'source-over', font:'10px sans-serif', textAlign:'start',
            textBaseline:'alphabetic', lineWidth:1, lineCap:'butt', lineJoin:'miter',
            imageSmoothingEnabled:true, shadowColor:'transparent', shadowBlur:0,
            shadowOffsetX:0, shadowOffsetY:0,
            save:noop, restore:noop, scale:noop, rotate:noop, translate:noop, transform:noop,
            setTransform:noop, resetTransform:noop, clearRect:noop, fillRect:noop, strokeRect:noop,
            beginPath:noop, closePath:noop, moveTo:noop, lineTo:noop, bezierCurveTo:noop,
            quadraticCurveTo:noop, arc:noop, arcTo:noop, ellipse:noop, rect:noop, fill:noop,
            stroke:noop, clip:noop, fillText:noop, strokeText:noop, drawImage:noop,
            putImageData:noop,
            createLinearGradient(){ return {addColorStop:noop}; },
            createRadialGradient(){ return {addColorStop:noop}; },
            createPattern(){ return null; },
            measureText(text) {
                const size = parseFloat(`${this.font}`) || 10;
                // Hull's only font is the fixed 6:11 microfont.
                const width = `${text}`.length * size * 6 / 11;
                return {width, actualBoundingBoxAscent:size * 0.8, actualBoundingBoxDescent:size * 0.2, fontBoundingBoxAscent:size * 0.8, fontBoundingBoxDescent:size * 0.2};
            },
            getImageData(x, y, width, height) {
                width = Math.max(0, width | 0); height = Math.max(0, height | 0);
                if (!Number.isFinite(width) || !Number.isFinite(height) || width * height > 1024 * 1024)
                    throw new RangeError('canvas image data exceeds 1 MiB');
                return {width, height, data:new Uint8ClampedArray(width * height * 4)};
            },
            createImageData(width, height) {
                width = Math.max(0, width | 0); height = Math.max(0, height | 0);
                if (width * height > 1024 * 1024) throw new RangeError('canvas image data exceeds 1 MiB');
                return {width, height, data:new Uint8ClampedArray(width * height * 4)};
            },
            isPointInPath(){ return false; },
            isPointInStroke(){ return false; },
        };
        canvasContexts.set(canvas, context);
        return context;
    }
    Object.defineProperty(Element.prototype, 'getContext', {
        configurable: true, writable: true,
        value: function getContext(type) {
            if (state(this).name !== 'CANVAS' || state(this).namespace !== htmlNamespace) return null;
            return `${type}` === '2d' ? canvasContext(this) : null;
        },
    });

    function nodeArguments(values) {
        const nodes = [];
        for (const value of values) {
            nodes.push(value instanceof Node ? value : globalThis.document.createTextNode(string(value)));
        }
        return nodes;
    }
    Object.defineProperties(Node.prototype, {
        contains: {configurable:true, writable:true, value:function contains(other) {
            if (other == null) return false;
            if (!(other instanceof Node)) throw new TypeError('Expected a Node');
            let current = other;
            while (current) {
                if (current === this) return true;
                current = current.parentNode;
            }
            return false;
        }},
        hasChildNodes: {configurable:true, writable:true, value:function hasChildNodes() { return this.firstChild !== null; }},
        replaceChild: {configurable:true, writable:true, value:function replaceChild(child, oldChild) {
            required(arguments, 2);
            if (child === oldChild) return oldChild;
            if (oldChild.parentNode !== this) throw new DOMException('Node is not a child of this parent', 'NotFoundError');
            this.insertBefore(child, oldChild);
            this.removeChild(oldChild);
            return oldChild;
        }},
        append: {configurable:true, writable:true, value:function append(...values) {
            for (const node of nodeArguments(values)) this.appendChild(node);
        }},
        prepend: {configurable:true, writable:true, value:function prepend(...values) {
            const anchor = this.firstChild;
            for (const node of nodeArguments(values)) this.insertBefore(node, anchor);
        }},
        replaceChildren: {configurable:true, writable:true, value:function replaceChildren(...values) {
            while (this.firstChild) this.removeChild(this.firstChild);
            for (const node of nodeArguments(values)) this.appendChild(node);
        }},
        before: {configurable:true, writable:true, value:function before(...values) {
            if (!this.parentNode) return;
            for (const node of nodeArguments(values)) this.parentNode.insertBefore(node, this);
        }},
        after: {configurable:true, writable:true, value:function after(...values) {
            if (!this.parentNode) return;
            const anchor = this.nextSibling;
            for (const node of nodeArguments(values)) this.parentNode.insertBefore(node, anchor);
        }},
        replaceWith: {configurable:true, writable:true, value:function replaceWith(...values) {
            if (!this.parentNode) return;
            for (const node of nodeArguments(values)) this.parentNode.insertBefore(node, this);
            this.parentNode.removeChild(this);
        }},
        remove: {configurable:true, writable:true, value:function remove() {
            if (this.parentNode) this.parentNode.removeChild(this);
        }},
    });
    Object.defineProperties(Element.prototype, {
        insertAdjacentHTML: {configurable:true, writable:true, value:function insertAdjacentHTML(position, text) {
            required(arguments, 2);
            const where = string(position).toLowerCase();
            const holder = globalThis.document.createElement('div');
            holder.innerHTML = string(text);
            const nodes = [...holder.childNodes];
            if (where === 'beforebegin') this.before(...nodes);
            else if (where === 'afterbegin') this.prepend(...nodes);
            else if (where === 'beforeend') this.append(...nodes);
            else if (where === 'afterend') this.after(...nodes);
            else throw new DOMException('Invalid insertion position', 'SyntaxError');
        }},
        insertAdjacentText: {configurable:true, writable:true, value:function insertAdjacentText(position, text) {
            required(arguments, 2);
            const node = globalThis.document.createTextNode(string(text));
            const where = string(position).toLowerCase();
            if (where === 'beforebegin') this.before(node);
            else if (where === 'afterbegin') this.prepend(node);
            else if (where === 'beforeend') this.append(node);
            else if (where === 'afterend') this.after(node);
            else throw new DOMException('Invalid insertion position', 'SyntaxError');
        }},
    });

    // MutationObserver: bounded attribute and child-list records delivered in
    // the existing microtask queue. Attribute hooks cover the DOM methods;
    // child-list hooks cover the mutation gateways already admitted to pages.
    const mutationObservers = new Set();
    const MUTATION_RECORDS = 512;
    let mutationFlushQueued = false;
    function descendantOf(node, ancestor) {
        let current = node;
        while (current) {
            if (current === ancestor) return true;
            current = current.parentNode;
        }
        return false;
    }
    function mutationMatches(registration, target, type, attributeName) {
        if (type === 'attributes' && !registration.attributes) return false;
        if (type === 'childList' && !registration.childList) return false;
        if (type === 'characterData' && !registration.characterData) return false;
        if (type === 'attributes' && registration.attributeFilter && !registration.attributeFilter.has(attributeName)) return false;
        return target === registration.target || registration.subtree && descendantOf(target, registration.target);
    }
    class MutationRecord {
        constructor(type, target, data) {
            this.type = type;
            this.target = target;
            this.addedNodes = data.addedNodes ?? [];
            this.removedNodes = data.removedNodes ?? [];
            this.previousSibling = data.previousSibling ?? null;
            this.nextSibling = data.nextSibling ?? null;
            this.attributeName = data.attributeName ?? null;
            this.attributeNamespace = null;
            this.oldValue = data.oldValue ?? null;
        }
    }
    function scheduleMutationFlush() {
        if (!mutationFlushQueued) {
            mutationFlushQueued = true;
            queueMicrotask(flushMutationObservers);
        }
    }
    function flushMutationObservers() {
        mutationFlushQueued = false;
        for (const observer of [...mutationObservers]) {
            if (!observer._records.length) continue;
            const records = observer.takeRecords();
            try { apply(observer._callback, observer, [records, observer]); }
            catch (error) { globalThis.console?.error(String(error)); }
        }
    }
    function notifyMutation(type, target, data) {
        if (!mutationObservers.size) return;
        for (const observer of [...mutationObservers]) observer._notify(type, target, data);
    }
    function notifyAttribute(target, name, oldValue) {
        notifyMutation('attributes', target, {attributeName:name, oldValue:oldValue ?? null});
    }
    function notifyCharacterData(target, oldValue) {
        notifyMutation('characterData', target, {oldValue:oldValue ?? null});
    }
    function notifyChildList(target, addedNodes, removedNodes, previousSibling, nextSibling) {
        notifyMutation('childList', target, {addedNodes, removedNodes, previousSibling, nextSibling});
    }
    class MutationObserver {
        constructor(callback) {
            if (!new.target) throw new TypeError('MutationObserver requires new');
            if (typeof callback !== 'function') throw new TypeError('Expected a callback');
            this._callback = callback;
            this._targets = [];
            this._records = [];
        }
        observe(target, options = {}) {
            state(target);
            if (options == null) options = {};
            const filter = options.attributeFilter !== undefined
                ? new Set(Array.from(options.attributeFilter, value => string(value)))
                : null;
            let attributes = !!options.attributes || filter !== null || options.attributeOldValue !== undefined;
            let characterData = !!options.characterData || options.characterDataOldValue !== undefined;
            let childList = !!options.childList;
            if (!attributes && !characterData && !childList) childList = true;
            const registration = {
                target, childList, attributes, characterData, subtree: !!options.subtree,
                attributeFilter: filter, attributeOldValue: !!options.attributeOldValue,
                characterDataOldValue: !!options.characterDataOldValue,
            };
            this._targets = this._targets.filter(item => item.target !== target);
            this._targets.push(registration);
            mutationObservers.add(this);
        }
        disconnect() { this._targets = []; this._records = []; mutationObservers.delete(this); }
        takeRecords() { const records = this._records; this._records = []; return records; }
        _notify(type, target, data) {
            let accepted = false, oldValue = null;
            for (const registration of this._targets) {
                if (!mutationMatches(registration, target, type, data.attributeName)) continue;
                accepted = true;
                if (type === 'attributes' && registration.attributeOldValue) oldValue = data.oldValue ?? null;
                if (type === 'characterData' && registration.characterDataOldValue) oldValue = data.oldValue ?? null;
            }
            if (!accepted || this._records.length >= MUTATION_RECORDS) return;
            this._records.push(new MutationRecord(type, target, {...data, oldValue}));
            scheduleMutationFlush();
        }
    }
    function childNodesOf(node) {
        const nodes = [];
        for (const child of node.childNodes) nodes.push(child);
        return nodes;
    }

    const appendChild = Node.prototype.appendChild;
    Object.defineProperty(Node.prototype, 'appendChild', {configurable:true, writable:true, value:function appendChildNode(child) {
        if (!mutationObservers.size) return apply(appendChild, this, arguments);
        required(arguments, 1);
        const added = state(child).type === 11 ? childNodesOf(child) : [child];
        const previousSibling = this.lastChild, oldParent = child.parentNode;
        const oldPrevious = child.previousSibling, oldNext = child.nextSibling;
        const result = apply(appendChild, this, arguments);
        if (oldParent) notifyChildList(oldParent, [], [child], oldPrevious, oldNext);
        notifyChildList(this, added, [], previousSibling, null);
        return result;
    }});

    const insertBefore = Node.prototype.insertBefore;
    Object.defineProperty(Node.prototype, 'insertBefore', {configurable:true, writable:true, value:function insertBeforeNode(child, before) {
        if (!mutationObservers.size) return apply(insertBefore, this, arguments);
        required(arguments, 2);
        const added = state(child).type === 11 ? childNodesOf(child) : [child];
        const previousSibling = before == null ? this.lastChild : before.previousSibling, oldParent = child.parentNode;
        const oldPrevious = child.previousSibling, oldNext = child.nextSibling;
        const result = apply(insertBefore, this, arguments);
        if (oldParent) notifyChildList(oldParent, [], [child], oldPrevious, oldNext);
        notifyChildList(this, added, [], previousSibling, before == null ? null : before);
        return result;
    }});

    const removeChild = Node.prototype.removeChild;
    Object.defineProperty(Node.prototype, 'removeChild', {configurable:true, writable:true, value:function removeChildNode(child) {
        if (!mutationObservers.size) return apply(removeChild, this, arguments);
        required(arguments, 1);
        const previousSibling = child.previousSibling, nextSibling = child.nextSibling;
        const result = apply(removeChild, this, arguments);
        notifyChildList(this, [], [child], previousSibling, nextSibling);
        return result;
    }});

    const textContent = Object.getOwnPropertyDescriptor(Node.prototype, 'textContent');
    Object.defineProperty(Node.prototype, 'textContent', {configurable:true, enumerable:textContent.enumerable, get:textContent.get, set:function(value) {
        if (!mutationObservers.size) { apply(textContent.set, this, [value]); return; }
        const s = state(this);
        if (s.type === 3 || s.type === 8) {
            const oldValue = get(this, 'nodeValue');
            apply(textContent.set, this, [value]);
            notifyCharacterData(this, oldValue);
        } else {
            const before = childNodesOf(this);
            apply(textContent.set, this, [value]);
            notifyChildList(this, childNodesOf(this), before, null, null);
        }
    }});

    const characterData = Object.getOwnPropertyDescriptor(CharacterData.prototype, 'data');
    Object.defineProperty(CharacterData.prototype, 'data', {configurable:true, enumerable:characterData.enumerable, get:characterData.get, set:function(value) {
        if (!mutationObservers.size) { apply(characterData.set, this, [value]); return; }
        const oldValue = get(this, 'nodeValue');
        apply(characterData.set, this, [value]);
        notifyCharacterData(this, oldValue);
    }});

    const innerHTML = Object.getOwnPropertyDescriptor(Element.prototype, 'innerHTML');
    Object.defineProperty(Element.prototype, 'innerHTML', {configurable:true, enumerable:innerHTML.enumerable, get:innerHTML.get, set:function(value) {
        if (!mutationObservers.size) { apply(innerHTML.set, this, [value]); return; }
        const before = childNodesOf(this);
        apply(innerHTML.set, this, [value]);
        notifyChildList(this, childNodesOf(this), before, null, null);
    }});

    const setAttribute = Element.prototype.setAttribute;
    Object.defineProperty(Element.prototype, 'setAttribute', {configurable:true, writable:true, value:function setElementAttribute(name, value) {
        if (!mutationObservers.size) return apply(setAttribute, this, arguments);
        required(arguments, 2);
        const key = string(name), oldValue = attribute(this, 'get', key);
        const result = apply(setAttribute, this, arguments);
        const nextValue = attribute(this, 'get', key);
        if (oldValue !== nextValue) notifyAttribute(this, key, oldValue);
        return result;
    }});

    const removeAttribute = Element.prototype.removeAttribute;
    Object.defineProperty(Element.prototype, 'removeAttribute', {configurable:true, writable:true, value:function removeElementAttribute(name) {
        if (!mutationObservers.size) return apply(removeAttribute, this, arguments);
        required(arguments, 1);
        const key = string(name), oldValue = attribute(this, 'get', key);
        const result = apply(removeAttribute, this, arguments);
        if (oldValue !== null) notifyAttribute(this, key, oldValue);
        return result;
    }});

    const className = Object.getOwnPropertyDescriptor(Element.prototype, 'className');
    Object.defineProperty(Element.prototype, 'className', {configurable:true, enumerable:className.enumerable, get:className.get, set:function(value) {
        if (!mutationObservers.size) { apply(className.set, this, [value]); return; }
        const oldValue = attribute(this, 'get', 'class');
        apply(className.set, this, [value]);
        const nextValue = attribute(this, 'get', 'class');
        if (oldValue !== nextValue) notifyAttribute(this, 'class', oldValue);
    }});

    const id = Object.getOwnPropertyDescriptor(Element.prototype, 'id');
    Object.defineProperty(Element.prototype, 'id', {configurable:true, enumerable:id.enumerable, get:id.get, set:function(value) {
        if (!mutationObservers.size) { apply(id.set, this, [value]); return; }
        const oldValue = attribute(this, 'get', 'id');
        apply(id.set, this, [value]);
        const nextValue = attribute(this, 'get', 'id');
        if (oldValue !== nextValue) notifyAttribute(this, 'id', oldValue);
    }});

    for (const Constructor of [DOMTokenList, MutationObserver, MutationRecord]) {
        Object.defineProperty(Constructor.prototype, Symbol.toStringTag, {value:Constructor.name, configurable:true});
        Object.defineProperty(globalThis, Constructor.name, {value:Constructor, writable:true, configurable:true});
    }
    Object.defineProperty(DOMRect.prototype, Symbol.toStringTag, {value:'DOMRect', configurable:true});
    Object.defineProperty(globalThis, 'DOMRect', {value:DOMRect, writable:true, configurable:true});
