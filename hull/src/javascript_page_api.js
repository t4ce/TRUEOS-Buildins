// A bounded page-control surface used by Hull's instance MCP. These helpers
// operate on the same live DOM and realm as page scripts; they do not create a
// second browser or a privileged scripting context.
(() => {
    'use strict';
    const define = Object.defineProperty;
    const attrs = ['id','name','type','role','href','action','method','placeholder','aria-label','value','checked','disabled','selected'];
    function text(value, limit = 200000) {
        value = value == null ? '' : String(value);
        return value.length > limit ? value.slice(0, limit) + '\n[truncated]' : value;
    }
    function one(selector) {
        const node = document.querySelector(String(selector));
        if (!node) throw new DOMException('No element matches ' + selector, 'NotFoundError');
        return node;
    }
    function parent(node) {
        while (node && node.nodeType !== 1) node = node.parentNode;
        return node;
    }
    function selector(node) {
        const id = node.getAttribute('id');
        if (id) return '#' + CSS.escape(id);
        const name = node.getAttribute('name');
        if (name) return node.localName + '[name="' + name.replace(/["\\]/g, '\\$&') + '"]';
        const parts = [];
        while (node && node.nodeType === 1 && node.localName !== 'html') {
            let index = 1, sibling = node.previousSibling;
            while (sibling) {
                if (sibling.nodeType === 1 && sibling.localName === node.localName) index++;
                sibling = sibling.previousSibling;
            }
            parts.unshift(node.localName + ':nth-of-type(' + index + ')');
            node = parent(node.parentNode);
        }
        return parts.join(' > ');
    }
    function describe(node) {
        const out = {tag:node.localName, selector:selector(node), text:text(node.textContent, 2000)};
        for (const name of attrs) {
            const value = node.getAttribute(name);
            if (value !== null) out[name] = text(value, 4000);
        }
        if (node.classList) out.classes = Array.from(node.classList);
        return out;
    }
    function findForm(node) {
        node = parent(node);
        while (node) {
            if (node.localName === 'form') return node;
            node = parent(node.parentNode);
        }
        return null;
    }
    function fieldValue(node) {
        const type = (node.getAttribute('type') || '').toLowerCase();
        if ((type === 'checkbox' || type === 'radio') && node.getAttribute('checked') === null) return null;
        if (node.localName === 'select') {
            const chosen = node.querySelector('option[selected]') || node.querySelector('option');
            return chosen ? text(chosen.getAttribute('value') ?? chosen.textContent, 4000) : '';
        }
        return text(node.getAttribute('value') ?? '', 4000);
    }
    function submission(form) {
        if (!form) throw new DOMException('No form is associated with that element', 'NotFoundError');
        const fields = {};
        const controls = form.querySelectorAll('input[name],select[name],textarea[name]');
        for (const control of controls) {
            if (control.getAttribute('disabled') !== null) continue;
            const value = fieldValue(control);
            if (value !== null) fields[control.getAttribute('name')] = value;
        }
        const action = form.getAttribute('action') || document.URL;
        return {
            action:new URL(action, document.URL).href,
            method:(form.getAttribute('method') || 'get').toLowerCase(),
            enctype:(form.getAttribute('enctype') || 'application/x-www-form-urlencoded').toLowerCase(),
            fields,
        };
    }
    const page = Object.freeze({
        state() {
            const title = document.querySelector('title');
            return {url:document.URL, title:title ? text(title.textContent, 2000) : '', ready:true};
        },
        snapshot(options = {}) {
            const selectorText = options.selector == null ? '*' : String(options.selector);
            const limit = Math.max(1, Math.min(500, Number(options.limit) || 200));
            const roots = document.querySelectorAll(selectorText);
            const elements = [];
            let total = 0;
            for (const node of roots) {
                if (node.nodeType !== 1) continue;
                total++;
                if (elements.length < limit) elements.push(describe(node));
            }
            return {state:this.state(), total, truncated:total > elements.length, elements, body:text(document.body ? document.body.textContent : '', 200000)};
        },
        fill(selector, value) {
            const node = one(selector);
            if (!['input','textarea','select'].includes(node.localName)) throw new TypeError('fill requires an input, textarea, or select');
            node.setAttribute('value', String(value));
            node.dispatchEvent(new InputEvent('input', {bubbles:true, inputType:'insertText', data:String(value)}));
            node.dispatchEvent(new Event('change', {bubbles:true}));
            return describe(node);
        },
        click(selector) {
            const node = one(selector);
            const event = new MouseEvent('click', {bubbles:true, cancelable:true, button:0});
            const accepted = node.dispatchEvent(event);
            const result = {accepted, element:describe(node)};
            if (node.localName === 'a' && node.href) result.navigate = node.href;
            if ((node.localName === 'button' || (node.localName === 'input' && (node.getAttribute('type') || '').toLowerCase() === 'submit')) && accepted) {
                const form = findForm(node);
                if (form) result.submit = submission(form);
            }
            return result;
        },
        submit(selector) {
            const node = one(selector);
            return submission(node.localName === 'form' ? node : findForm(node));
        },
        text(selector) {
            const node = selector == null ? document.body : one(selector);
            return {text:text(node ? node.textContent : '', 200000)};
        },
    });
    define(globalThis, '__hullPage', {value:page, writable:false, enumerable:false, configurable:false});
})();
