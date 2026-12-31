// Window metrics, media queries and frame resize observation are views over
// the same kernel-backed UI4 viewport snapshot. No second layout state exists.
const mediaQueryLists = new Set();
const resizeObservers = new Set();

function applyWindowEnvironment(record) {
    const width = record.innerWidth;
    const height = record.innerHeight;
    const ratio = record.devicePixelRatio;
    for (const list of [...mediaQueryLists]) {
        const matches = request('matchMedia', list._query);
        if (matches === list._matches) continue;
        list._matches = matches;
        const event = new Event('change');
        Object.defineProperties(event, {
            matches: {value: matches, enumerable: true},
            media: {value: list._query, enumerable: true},
        });
        list.dispatchEvent(event);
    }
    for (const observer of [...resizeObservers]) {
        if (!observer._targets.size) continue;
        const entries = [...observer._targets].map(target => {
            let rect = null;
            try { rect = geometryRect(target); }
            catch {}
            if (!rect) rect = resizeRect({left:0, top:0, width, height});
            return resizeEntry(target, rect, ratio);
        });
        try { observer._callback(entries, observer); }
        catch (error) { globalThis.console?.error(String(error)); }
    }
}

function resizeRect(value) {
    const left = +value.left || 0, top = +value.top || 0, width = +value.width || 0, height = +value.height || 0;
    const rect = {x: left, y: top, width, height, top, right: left + width, bottom: top + height, left};
    rect.toJSON = function () {
        return {x: this.x, y: this.y, width: this.width, height: this.height,
            top: this.top, right: this.right, bottom: this.bottom, left: this.left};
    };
    return rect;
}

function resizeEntry(target, rect, ratio) {
    const width = rect.width, height = rect.height;
    const box = {inlineSize: width, blockSize: height};
    const physicalBox = {
        inlineSize: Math.round(width * ratio),
        blockSize: Math.round(height * ratio),
    };
    return {
        target,
        contentRect: resizeRect(rect),
        contentBoxSize: [box],
        borderBoxSize: [box],
        devicePixelContentBoxSize: [physicalBox],
    };
}

if (eventWindow !== null) {
    for (const [name, value] of [['fetch', fetchResource], ['Response', Response]]) {
        Object.defineProperty(eventWindow, name, {
            value,
            writable: true,
            configurable: true,
        });
    }
    Object.defineProperty(eventWindow, 'getComputedStyle', {
        value: getComputedStyle,
        writable: true,
        configurable: true,
    });
    class MediaQueryList extends EventTarget {
        constructor(query) {
            if (!new.target) throw new TypeError('MediaQueryList requires new');
            super();
            if (!arguments.length) throw new TypeError('Expected a media query');
            this._query = string(query).trim();
            this._matches = request('matchMedia', this._query);
            mediaQueryLists.add(this);
        }
        get media() { return this._query; }
        get matches() { return request('matchMedia', this._query); }
        addListener(callback) { this.addEventListener('change', callback); }
        removeListener(callback) { this.removeEventListener('change', callback); }
    }

    class ResizeObserver {
        constructor(callback) {
            if (!new.target) throw new TypeError('ResizeObserver requires new');
            if (typeof callback !== 'function') throw new TypeError('Expected a callback');
            this._callback = callback;
            this._targets = new Set();
            resizeObservers.add(this);
        }
        observe(target) {
            if (state(target).type !== 1) throw new TypeError('Expected an Element');
            this._targets.add(target);
        }
        unobserve(target) { this._targets.delete(target); }
        disconnect() { this._targets.clear(); resizeObservers.delete(this); }
    }

    Object.defineProperty(eventWindow, 'devicePixelRatio', {
        get() { return request('window').devicePixelRatio; },
        enumerable: true,
        configurable: true,
    });
    Object.defineProperty(eventWindow, 'matchMedia', {
        value: function matchMedia(query) {
            if (!arguments.length) throw new TypeError('Expected a media query');
            return new MediaQueryList(query);
        },
        writable: true,
        configurable: true,
    });
    for (const name of ['scrollX', 'scrollY', 'pageXOffset', 'pageYOffset']) {
        Object.defineProperty(eventWindow, name, {
            get() { return 0; },
            enumerable: true,
            configurable: true,
        });
    }
    for (const Constructor of [MediaQueryList, ResizeObserver]) {
        Object.defineProperty(Constructor.prototype, Symbol.toStringTag, {
            value: Constructor.name,
            configurable: true,
        });
        Object.defineProperty(eventWindow, Constructor.name, {
            value: Constructor,
            writable: true,
            configurable: true,
        });
    }
}
