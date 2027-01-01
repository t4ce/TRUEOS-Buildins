// Lazy, identity-preserving wrappers for the Rust-owned rp5 tree. This exposes
// only the implemented standard DOM members, without browser/network services.
(() => {
    'use strict';
    const native = globalThis.__surfDom;
    delete globalThis.__surfDom;
    const states = new WeakMap(), lists = new WeakMap(), wrappers = new Map();
    const token = {}, apply = Reflect.apply, wellFormed = String.prototype.isWellFormed;
    const setPrototypeOf = Object.setPrototypeOf, own = Object.hasOwn, toWellFormed = String.prototype.toWellFormed;
    const exceptionCodes = {IndexSizeError:1, DOMStringSizeError:2, HierarchyRequestError:3,
        WrongDocumentError:4, InvalidCharacterError:5, NoDataAllowedError:6,
        NoModificationAllowedError:7, NotFoundError:8, NotSupportedError:9,
        InUseAttributeError:10, InvalidStateError:11, SyntaxError:12,
        InvalidModificationError:13, NamespaceError:14, InvalidAccessError:15,
        ValidationError:16, TypeMismatchError:17, SecurityError:18, NetworkError:19,
        AbortError:20, URLMismatchError:21, QuotaExceededError:22, TimeoutError:23,
        InvalidNodeTypeError:24, DataCloneError:25};
    class DOMException extends Error {
        constructor(message = '', name = 'Error') {
            super(`${message}`);
            this.name = `${name}`;
        }
        get code() { return own(exceptionCodes, this.name) ? exceptionCodes[this.name] : 0; }
    }
    function string(value) {
        const text = `${value}`;
        // rp5 stores Unicode scalar strings. Reject the unrepresentable case
        // explicitly rather than silently changing DOMString code units.
        if (!apply(wellFormed, text, [])) throw new DOMException('Unpaired UTF-16 surrogates are not supported by this DOM gateway', 'NotSupportedError');
        return text;
    }
    function required(args, count) {
        if (args.length < count) throw new TypeError(`Expected at least ${count} argument(s)`);
    }
    function request(...args) {
        setPrototypeOf(args, null); // Do not invoke page-defined inherited toJSON.
        const response = native(args);
        if (!response.ok) {
            if (response.name === 'TypeError') throw new TypeError(response.message);
            if (response.name === 'RangeError') throw new RangeError(response.message);
            throw new DOMException(response.message, response.name);
        }
        return response.value;
    }
    function state(value) {
        const result = states.get(value);
        if (!result) throw new TypeError('Illegal invocation');
        return result;
    }
    function get(value, name) { return request('get', state(value).id, name); }
    function attribute(value, action, name, content) {
        return request('attribute', state(value).id, action, string(name), content);
    }
    /* SURF_DOM_EVENTS */
    class Node extends EventTarget {
        constructor(key, id, description) {
            super();
            if (key !== token) throw new TypeError('Illegal constructor');
            states.set(this, {id, ...description});
            eventTarget(this).parent=()=>description.type===9 ? (id===request('root') ? eventWindow : null) : wrap(get(this,'parentNode'));
        }
        get nodeType() { return state(this).type; }
        get nodeName() { return state(this).name; }
        get nodeValue() { return get(this, 'nodeValue'); }
        set nodeValue(value) { request('set', state(this).id, 'nodeValue', value == null ? '' : string(value)); }
        get textContent() { return get(this, 'textContent'); }
        set textContent(value) { request('set', state(this).id, 'textContent', value == null ? '' : string(value)); }
        get parentNode() { return wrap(get(this, 'parentNode')); }
        get parentElement() { return wrap(get(this, 'parentElement')); }
        get ownerDocument() { return wrap(get(this, 'ownerDocument')); }
        get childNodes() {
            const s=state(this);
            if(!s.childNodes)s.childNodes=new NodeList(token,()=>request('children',s.id));
            return s.childNodes;
        }
        get firstChild() { return wrap(get(this, 'firstChild')); }
        get lastChild() { return wrap(get(this, 'lastChild')); }
        get nextSibling() { return wrap(get(this, 'nextSibling')); }
        get previousSibling() { return wrap(get(this, 'previousSibling')); }
        get isConnected() { return get(this, 'isConnected'); }
        get baseURI() { return get(this, 'baseURI'); }
        appendChild(child) { required(arguments,1); return wrap(request('appendChild',state(this).id,state(child).id)); }
        insertBefore(child, before) { required(arguments,2); return wrap(request('insertBefore',state(this).id,state(child).id,before==null?null:state(before).id)); }
        removeChild(child) { required(arguments,1); return wrap(request('removeChild',state(this).id,state(child).id)); }
        cloneNode(deep=false) { return wrap(request('clone',state(this).id,!!deep)); }
    }
    class CharacterData extends Node {
        get data() {
            if(![3,8].includes(state(this).type))throw new TypeError('Expected CharacterData');
            return get(this,'nodeValue');
        }
        set data(value) {
            const s=state(this);if(![3,8].includes(s.type))throw new TypeError('Expected CharacterData');
            request('set',s.id,'nodeValue',string(value));
        }
        get length() { return this.data.length; }
    }
    class Text extends CharacterData {
        constructor(key='',id,description) {
            if(key!==token)return wrap(request('create',state(document).id,'text',string(key)));
            super(key,id,description);
        }
    }
    class Comment extends CharacterData {
        constructor(key='',id,description) {
            if(key!==token)return wrap(request('create',state(document).id,'comment',string(key)));
            super(key,id,description);
        }
    }
    /* SURF_STYLE */
    /* SURF_FETCH */
    class Element extends Node {
        get innerHTML() { return request('innerHTML',state(this).id); }
        set innerHTML(value) { request('innerHTML',state(this).id,value==null?'':string(value)); }
        get innerText() { return innerTextOf(this); }
        set innerText(value) { this.textContent=value==null?'':string(value); }
        get children() {
            const s=state(this);
            if(!s.elementChildren)s.elementChildren=new HTMLCollection(token,s.id,'',true);
            return s.elementChildren;
        }
        get childElementCount() { return this.children.length; }
        get firstElementChild() { return this.children.item(0); }
        get lastElementChild() {
            const children=this.children;
            return children.item(children.length-1);
        }
        get nextElementSibling() {
            for(let node=this.nextSibling;node;node=node.nextSibling)if(node.nodeType===1)return node;
            return null;
        }
        get previousElementSibling() {
            for(let node=this.previousSibling;node;node=node.previousSibling)if(node.nodeType===1)return node;
            return null;
        }
        get style(){return inlineStyle(this);}
        set style(value){inlineStyle(this).cssText=value;}
        get tagName() { return state(this).name; }
        get localName() { return get(this, 'localName'); }
        get namespaceURI() { return get(this, 'namespaceURI'); }
        get id() { return attribute(this, 'get', 'id') ?? ''; }
        set id(value) { attribute(this, 'set', 'id', string(value)); }
        get hidden() { return attribute(this, 'get', 'hidden') !== null; }
        set hidden(value) {
            if (value) this.setAttribute('hidden', '');
            else this.removeAttribute('hidden');
        }
        get disabled() { return attribute(this, 'get', 'disabled') !== null; }
        set disabled(value) {
            if (value) this.setAttribute('disabled', '');
            else this.removeAttribute('disabled');
        }
        get readOnly() { return attribute(this, 'get', 'readonly') !== null; }
        set readOnly(value) {
            if (value) this.setAttribute('readonly', '');
            else this.removeAttribute('readonly');
        }
        get className() {
            if (get(this, 'namespaceURI') !== 'http://www.w3.org/1999/xhtml') throw new DOMException('SVGAnimatedString is not implemented', 'NotSupportedError');
            return attribute(this, 'get', 'class') ?? '';
        }
        set className(value) {
            if (get(this, 'namespaceURI') !== 'http://www.w3.org/1999/xhtml') throw new DOMException('SVGAnimatedString is not implemented', 'NotSupportedError');
            attribute(this, 'set', 'class', string(value));
        }
        getAttribute(name) { required(arguments, 1); return attribute(this, 'get', name); }
        hasAttribute(name) { required(arguments, 1); return attribute(this, 'has', name); }
        setAttribute(name, value) { required(arguments, 2); attribute(this, 'set', name, string(value)); }
        removeAttribute(name) { required(arguments, 1); attribute(this, 'remove', name); }
        querySelector(selector) { required(arguments, 1); return wrap(request('query', state(this).id, string(selector))[0] ?? null); }
        querySelectorAll(selector) { required(arguments, 1); return new NodeList(token, request('query', state(this).id, string(selector))); }
        getElementsByTagName(name) { const s=state(this); if(s.type!==1)throw new TypeError('Illegal invocation'); required(arguments, 1); return new HTMLCollection(token, s.id, string(name)); }
        insertAdjacentElement(position,element) {
            if(state(this).type!==1)throw new TypeError('Expected an Element');
            required(arguments,2);position=string(position).replace(/[A-Z]/g,c=>c.toLowerCase());
            if(state(element).type!==1)throw new TypeError('Expected an Element');
            switch(position) {
                case 'beforebegin': if(!this.parentNode)return null;this.parentNode.insertBefore(element,this);break;
                case 'afterbegin': this.insertBefore(element,this.firstChild);break;
                case 'beforeend': this.appendChild(element);break;
                case 'afterend': if(!this.parentNode)return null;this.parentNode.insertBefore(element,this.nextSibling);break;
                default: throw new DOMException('Invalid insertion position','SyntaxError');
            }
            return element;
        }
    }
    const implementations = new WeakMap();
    let documentCapLogged = false;
    class DOMImplementation {
        constructor(key, document) {
            if(key!==token)throw new TypeError('Illegal constructor');
            implementations.set(this, document);
        }
        createHTMLDocument(title) {
            const document = implementations.get(this);
            if(!document)throw new TypeError('Illegal invocation');
            const id = request('createHTMLDocument', state(document).id, arguments.length ? string(title) : null);
            if(id===null) {
                if(!documentCapLogged) {
                    documentCapLogged=true;
                    globalThis.console?.warn('surf: document soft cap exceeded (10 total); further document creation blocked');
                }
                throw new DOMException('Document soft cap exceeded (10 total)', 'QuotaExceededError');
            }
            return wrap(id);
        }
    }
    const documentImplementations = new WeakMap();
    class Document extends Node {
        get implementation() {
            if(state(this).type!==9)throw new TypeError('Expected a Document');
            if(!documentImplementations.has(this))documentImplementations.set(this,new DOMImplementation(token,this));
            return documentImplementations.get(this);
        }
        get defaultView() { return state(this).id===request('root') ? eventWindow : null; }
        createEvent(interfaceName) {
            if(state(this).type!==9)throw new TypeError('Expected a Document');
            required(arguments,1);
            const name=string(interfaceName).toLowerCase();
            let event;
            if(['event','events','htmlevents'].includes(name))event=new Event('');
            else if(name==='customevent')event=new CustomEvent('');
            else throw new DOMException('Unsupported event interface','NotSupportedError');
            eventState(event).initialized=false;
            return event;
        }
        get URL() { return get(this,'URL'); }
        get documentURI() { return get(this,'documentURI'); }
        createElement(name,options) {
            const s=state(this);if(s.type!==9)throw new TypeError('Expected a Document');required(arguments,1);
            if(options!=null&&typeof options!=='string'&&(options.is!==undefined||options.customElementRegistry!==undefined))
                throw new DOMException('Custom element creation is not implemented','NotSupportedError');
            return wrap(request('create',s.id,'element',string(name)));
        }
        createTextNode(value) { const s=state(this);if(s.type!==9)throw new TypeError('Expected a Document');required(arguments,1);return wrap(request('create',s.id,'text',string(value))); }
        createComment(value) { const s=state(this);if(s.type!==9)throw new TypeError('Expected a Document');required(arguments,1);return wrap(request('create',s.id,'comment',string(value))); }
        createDocumentFragment() { const s=state(this);if(s.type!==9)throw new TypeError('Expected a Document');return wrap(request('create',s.id,'fragment')); }
        get readyState() {
            if(state(this).type!==9)throw new TypeError('Expected a Document');
            return state(this).id===request("root") ? documentReadyState : "complete";
        }
        get currentScript() { return wrap(get(this, 'currentScript')); }
        get documentElement() { return wrap(get(this, 'documentElement')); }
        get head() { return wrap(get(this, 'head')); }
        get body() { return wrap(get(this, 'body')); }
        getElementById(id) { required(arguments, 1); return wrap(request('id', state(this).id, string(id))); }
        querySelector(selector) { required(arguments, 1); return wrap(request('query', state(this).id, string(selector))[0] ?? null); }
        querySelectorAll(selector) { required(arguments, 1); return new NodeList(token, request('query', state(this).id, string(selector))); }
        getElementsByTagName(name) { const s=state(this); if(s.type!==9)throw new TypeError('Illegal invocation'); required(arguments, 1); return new HTMLCollection(token, s.id, string(name)); }
    }
    class HTMLElement extends Element {}
    function linkAttribute(value,action,name,content){
        const s=state(value);
        if(s.type!==1||s.name!=='LINK'||s.namespace!=='http://www.w3.org/1999/xhtml')throw new TypeError('Expected an HTMLLinkElement');
        return attribute(value,action,name,content);
    }
    class HTMLLinkElement extends HTMLElement {
        get href() { return get(this,'linkHref'); }
        set href(value) { linkAttribute(this,'set','href',apply(toWellFormed,`${value}`,[])); }
        get rel() { return linkAttribute(this,'get','rel')??''; }
        set rel(value) { linkAttribute(this,'set','rel',string(value)); }
        get as() {
            const value=(linkAttribute(this,'get','as')??'').toLowerCase();
            return ['fetch','font','image','script','style','track','json','text','audioworklet','paintworklet','serviceworker','sharedworker','worker'].includes(value)?value:'';
        }
        set as(value) { linkAttribute(this,'set','as',string(value)); }
        get crossOrigin() {
            const value=linkAttribute(this,'get','crossorigin');
            return value===null?null:value.toLowerCase()==='use-credentials'?'use-credentials':'anonymous';
        }
        set crossOrigin(value) { if(value==null)linkAttribute(this,'remove','crossorigin');else linkAttribute(this,'set','crossorigin',string(value)); }
    }
    class HTMLScriptElement extends HTMLElement {
        get src() { return get(this,'scriptSrc'); }
        set src(value) { attribute(this,'set','src',apply(toWellFormed,`${value}`,[])); }
        get type() { return attribute(this,'get','type')??''; }
        set type(value) { attribute(this,'set','type',string(value)); }
        get text() { return this.textContent; }
        set text(value) { this.textContent=string(value); }
        get onload() { return state(this).onload??null; }
        set onload(value) { setScriptHandler(this,'load',value); }
        get onerror() { return state(this).onerror??null; }
        set onerror(value) { setScriptHandler(this,'error',value); }
    }
    function setScriptHandler(node,type,value) {
        const s=state(node),key='on'+type;
        if(s[key])node.removeEventListener(type,s[key]);
        s[key]=typeof value==='function'?value:null;
        if(s[key])node.addEventListener(type,s[key]);
    }
    class HTMLTemplateElement extends HTMLElement {get content(){return wrap(get(this,'templateContent'));}}
    /* SURF_MEDIA */
    class DocumentFragment extends Node {
        querySelector(selector){required(arguments,1);return wrap(request('query',state(this).id,string(selector))[0]??null);}
        querySelectorAll(selector){required(arguments,1);return new NodeList(token,request('query',state(this).id,string(selector)));}
    }
    function list(value) {
        const ids = lists.get(value);
        if (!ids) throw new TypeError('Illegal invocation');
        return typeof ids==='function'?ids():ids;
    }
    class NodeList {
        constructor(key, ids) {
            if (key !== token) throw new TypeError('Illegal constructor');
            lists.set(this, ids);
            if(typeof ids==='function') {
                const proxy=new Proxy(this,{
                    get(target,key,receiver) { const i=arrayIndex(key);return i===null?Reflect.get(target,key,receiver):wrap(list(target)[i]??null)??undefined; },
                    has(target,key) { const i=arrayIndex(key);return i===null?Reflect.has(target,key):i<list(target).length; },
                    ownKeys(target) { return [...list(target).keys()].map(String).concat(Reflect.ownKeys(target)); },
                    getOwnPropertyDescriptor(target,key) { const i=arrayIndex(key);return i!==null&&i<list(target).length?{value:wrap(list(target)[i]),enumerable:true,configurable:true,writable:false}:Reflect.getOwnPropertyDescriptor(target,key); },
                    set(target,key,value,receiver) { return arrayIndex(key)===null?Reflect.set(target,key,value,receiver):false; },
                    defineProperty(target,key,value) { return arrayIndex(key)===null?Reflect.defineProperty(target,key,value):false; },
                    deleteProperty(target,key) { const i=arrayIndex(key);return i===null?Reflect.deleteProperty(target,key):i>=list(target).length; }
                });
                lists.set(proxy,ids);return proxy;
            }
            for (let i = 0; i < ids.length; i++) {
                Object.defineProperty(this, i, {get:() => wrap(ids[i]), enumerable:true});
            }
        }
        get length() { return list(this).length; }
        item(index) { required(arguments, 1); return wrap(list(this)[(+index) >>> 0] ?? null); }
        forEach(callback, thisArg) {
            if (typeof callback !== 'function') throw new TypeError('Expected a callback');
            const ids = list(this);
            for (let i = 0; i < ids.length; i++) apply(callback, thisArg, [wrap(ids[i]), i, this]);
        }
        *keys() { for (let i = 0; i < list(this).length; i++) yield i; }
        *values() { for (let i=0;i<list(this).length;i++) yield wrap(list(this)[i]); }
        *entries() { for (let i=0;i<list(this).length;i++) yield [i,wrap(list(this)[i])]; }
        [Symbol.iterator]() { return this.values(); }
    }
    const collections = new WeakMap();
    function collectionIds(value) {
        const c = collections.get(value);
        if (!c) throw new TypeError('Illegal invocation');
        return c.direct ? request('elementChildren', c.root) : request('tags', c.root, c.name);
    }
    function collectionNames(value, ids = collectionIds(value)) {
        const names = [];
        for (const id of ids) {
            const node = wrap(id);
            const idName = attribute(node, 'get', 'id') ?? '';
            const nameName = get(node, 'namespaceURI') === 'http://www.w3.org/1999/xhtml' ? attribute(node, 'get', 'name') : null;
            for (const name of [idName, nameName]) {
                if (name && !names.includes(name) && !Object.prototype.hasOwnProperty.call(value, name) && !hasCollectionPrototypeProperty(value, name)) names.push(name);
            }
        }
        return names;
    }
    function hasCollectionPrototypeProperty(value, name) {
        for (let prototype = Reflect.getPrototypeOf(value); prototype !== null; prototype = Reflect.getPrototypeOf(prototype)) {
            if (Object.prototype.hasOwnProperty.call(prototype, name)) return true;
        }
        return false;
    }
    function collectionNamedItem(value, name) {
        if (name === '') return null;
        for (const id of collectionIds(value)) {
            const node = wrap(id);
            if (attribute(node, 'get', 'id') === name || get(node, 'namespaceURI') === 'http://www.w3.org/1999/xhtml' && attribute(node, 'get', 'name') === name) return node;
        }
        return null;
    }
    function arrayIndex(key) {
        if (typeof key !== 'string' || !/^(0|[1-9][0-9]*)$/.test(key)) return null;
        const value = Number(key);
        return Number.isInteger(value) && value < 4294967295 ? value : null;
    }
    class HTMLCollection {
        constructor(key, root, name, direct=false) {
            if (key !== token) throw new TypeError('Illegal constructor');
            const proxy = new Proxy(this, {
                get(target, property, receiver) {
                    const index = arrayIndex(property);
                    if (index !== null) {
                        const id = collectionIds(target)[index];
                        if (id !== undefined) return wrap(id);
                        return Reflect.get(target, property, receiver);
                    }
                    if (typeof property === 'string' && !Reflect.has(target, property) && collectionNames(target).includes(property)) return collectionNamedItem(target, property);
                    return Reflect.get(target, property, receiver);
                },
                has(target, property) {
                    const index = arrayIndex(property);
                    if (index !== null) return index < collectionIds(target).length || Reflect.has(target, property);
                    return Reflect.has(target, property) || typeof property === 'string' && collectionNames(target).includes(property);
                },
                set(target, property, value, receiver) {
                    const index = arrayIndex(property);
                    if (index !== null) return index < collectionIds(target).length ? false : Reflect.set(target, property, value, receiver);
                    if (typeof property === 'string' && collectionNames(target).includes(property)) return false;
                    return Reflect.set(target, property, value, receiver);
                },
                defineProperty(target, property, descriptor) {
                    const index = arrayIndex(property);
                    if (index !== null) return false;
                    if (typeof property === 'string' && collectionNames(target).includes(property)) return false;
                    return Reflect.defineProperty(target, property, descriptor);
                },
                deleteProperty(target, property) {
                    const index = arrayIndex(property);
                    if (index !== null) return index >= collectionIds(target).length;
                    if (typeof property === 'string' && collectionNames(target).includes(property)) return false;
                    return Reflect.deleteProperty(target, property);
                },
                ownKeys(target) {
                    const ids = collectionIds(target);
                    return [...new Set([...Reflect.ownKeys(target), ...ids.map((_, index) => `${index}`), ...collectionNames(target, ids)])];
                },
                getOwnPropertyDescriptor(target, property) {
                    const index = arrayIndex(property);
                    if (index !== null) {
                        const id = collectionIds(target)[index];
                        if (id !== undefined) return {value:wrap(id), writable:false, enumerable:true, configurable:true};
                        return Reflect.getOwnPropertyDescriptor(target, property);
                    }
                    if (typeof property === 'string' && collectionNames(target).includes(property)) return {value:collectionNamedItem(target, property), writable:false, enumerable:false, configurable:true};
                    return Reflect.getOwnPropertyDescriptor(target, property);
                },
            });
            collections.set(this, {root, name, direct}); collections.set(proxy, {root, name, direct});
            return proxy;
        }
        get length() { return collectionIds(this).length; }
        item(index) { required(arguments, 1); const n = +index; const ix = Number.isFinite(n) ? ((Math.trunc(n) % 4294967296) + 4294967296) % 4294967296 : 0; return wrap(collectionIds(this)[ix] ?? null); }
        namedItem(name) {
            required(arguments, 1); return collectionNamedItem(this, string(name));
        }
        *[Symbol.iterator]() { for (let i = 0; i < this.length; i++) yield this.item(i); }
    }
    function wrap(id) {
        if (id === null) return null;
        if (wrappers.has(id)) return wrappers.get(id);
        const description = request('describe', id);
        let Constructor=description.type===9?Document:description.type===11?DocumentFragment:description.type===3?Text:description.type===8?Comment:description.type===1?Element:Node;
        if(description.type===1&&description.namespace==='http://www.w3.org/1999/xhtml')
            Constructor=description.name==='SCRIPT'?HTMLScriptElement:description.name==='LINK'?HTMLLinkElement:description.name==='TEMPLATE'?HTMLTemplateElement:description.name==='VIDEO'?HTMLVideoElement:HTMLElement;
        const node = new Constructor(token, id, description);
        wrappers.set(id, node);
        return node;
    }
    /* SURF_DOM_COMPAT */
    /* SURF_DOM_INPUT */
    for (const Constructor of [EventTarget, Event, CustomEvent, UIEvent, MouseEvent, PointerEvent, KeyboardEvent, FocusEvent, InputEvent, WheelEvent, DragEvent, ClipboardEvent, Node, CharacterData, Text, Comment, Element, HTMLElement, HTMLMediaElement, HTMLVideoElement, HTMLLinkElement, HTMLScriptElement, HTMLTemplateElement, DocumentFragment, Document, DOMImplementation, NodeList, HTMLCollection, DOMException]) {
        Object.defineProperty(Constructor.prototype, Symbol.toStringTag, {value:Constructor.name, configurable:true});
        Object.defineProperty(globalThis, Constructor.name, {value:Constructor, writable:true, configurable:true});
    }
    for (const [name, value] of Object.entries({ELEMENT_NODE:1, ATTRIBUTE_NODE:2, TEXT_NODE:3,
        CDATA_SECTION_NODE:4, ENTITY_REFERENCE_NODE:5, ENTITY_NODE:6, PROCESSING_INSTRUCTION_NODE:7,
        COMMENT_NODE:8, DOCUMENT_NODE:9, DOCUMENT_TYPE_NODE:10, DOCUMENT_FRAGMENT_NODE:11, NOTATION_NODE:12})) {
        Object.defineProperty(Node, name, {value, enumerable:true});
        Object.defineProperty(Node.prototype, name, {value, enumerable:true});
    }
    /* SURF_COOKIES */
    Object.defineProperty(globalThis, 'document', {value:wrap(request('root')), writable:false, configurable:false});
    if (request('window') !== null) {
        const pageGlobal = globalThis, define = Object.defineProperty;
        eventWindow=pageGlobal;
        registerEventTarget(pageGlobal);
        for(const name of ['addEventListener','removeEventListener','dispatchEvent']) {
            const method=EventTarget.prototype[name];
            define(pageGlobal,name,{value:function(...args){return eventApply(method,this ?? pageGlobal,args)},writable:true,configurable:true});
        }
        // The single page realm owns its global identity; replacing the ordinary
        // globalThis property must not change the window getter's target.
        define(pageGlobal, 'window', {get:() => pageGlobal, enumerable:true, configurable:false});
        function replaceable(name, getter) {
            define(pageGlobal, name, {
                get:getter,
                set(value) { define(pageGlobal, name, {value, writable:true, enumerable:true, configurable:true}); },
                enumerable:true, configurable:true,
            });
        }
        replaceable('self', () => pageGlobal);
        replaceable('innerWidth', () => request('window').innerWidth);
        replaceable('innerHeight', () => request('window').innerHeight);
    }
    /* SURF_NATIVE_JQUERY */
    /* SURF_NATIVE_URL */
    /* SURF_NAVIGATION */
    /* SURF_NAVIGATOR */
    /* SURF_WINDOW_ENVIRONMENT */
    /* SURF_RANGE */
    if(request('timers'))Object.defineProperty(globalThis,'__surfTimerSchedule',{value:args=>request('timer',args[0],args[1],args[2]??0),configurable:true});
    /* SURF_INPUT_EVENTS */
    /* SURF_PAGE_API */
})();
