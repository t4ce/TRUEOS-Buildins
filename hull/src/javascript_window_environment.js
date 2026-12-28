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
        const entries = [...observer._targets].map(target => resizeEntry(target, width, height, ratio));
        try { observer._callback(entries, observer); }
        catch (error) { globalThis.console?.error(String(error)); }
    }
}

function resizeRect(width, height) {
    const rect = {x: 0, y: 0, width, height, top: 0, right: width, bottom: height, left: 0};
    rect.toJSON = function () {
        return {x: this.x, y: this.y, width: this.width, height: this.height,
            top: this.top, right: this.right, bottom: this.bottom, left: this.left};
    };
    return rect;
}

function resizeEntry(target, width, height, ratio) {
    const box = {inlineSize: width, blockSize: height};
    const physicalBox = {
        inlineSize: Math.round(width * ratio),
        blockSize: Math.round(height * ratio),
    };
    return {
        target,
        contentRect: resizeRect(width, height),
        contentBoxSize: [box],
        borderBoxSize: [box],
        devicePixelContentBoxSize: [physicalBox],
    };
}

if (eventWindow !== null) {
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
