    // Small DOM compatibility layer built on the existing rp5 gateway. These
    // interfaces retain page-visible identity and stay inside the DOM budgets.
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
            tokens[index] = newToken;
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
