    // Spec-shaped no-op Canvas 2D surf: preserves state stack, transforms,
    // dimensions, TextMetrics, ImageData, Path2D, DOMMatrix, and gradients
    // without allocating a rasterizer or GPU surface.
    const MAX_CANVAS_PIXELS = 1024 * 1024;
    const TRANSPARENT_PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=';

    class DOMMatrixReadOnly {
        constructor(init) {
            let m = [1, 0, 0, 1, 0, 0];
            if (Array.isArray(init) || ArrayBuffer.isView(init)) {
                if (init.length === 6) m = [...init].map(Number);
                else if (init.length === 16) m = [init[0], init[1], init[4], init[5], init[12], init[13]].map(Number);
            } else if (init && typeof init === 'object' && 'a' in init) {
                m = [init.a, init.b, init.c, init.d, init.e, init.f].map(v => Number(v) || 0);
            }
            this.a = m[0]; this.b = m[1]; this.c = m[2]; this.d = m[3]; this.e = m[4]; this.f = m[5];
        }
        get m11() { return this.a; } set m11(v) { this.a = +v; }
        get m12() { return this.b; } set m12(v) { this.b = +v; }
        get m21() { return this.c; } set m21(v) { this.c = +v; }
        get m22() { return this.d; } set m22(v) { this.d = +v; }
        get m41() { return this.e; } set m41(v) { this.e = +v; }
        get m42() { return this.f; } set m42(v) { this.f = +v; }
        get is2D() { return true; }
        get isIdentity() { return this.a === 1 && this.b === 0 && this.c === 0 && this.d === 1 && this.e === 0 && this.f === 0; }
        translate(tx = 0, ty = 0) { return new DOMMatrix([this.a, this.b, this.c, this.d, this.e + this.a * tx + this.c * ty, this.f + this.b * tx + this.d * ty]); }
        scale(sx = 1, sy = sx) { return new DOMMatrix([this.a * sx, this.b * sx, this.c * sy, this.d * sy, this.e, this.f]); }
        rotate(angle = 0) {
            const rad = (+angle) * Math.PI / 180, cos = Math.cos(rad), sin = Math.sin(rad);
            return new DOMMatrix([
                this.a * cos + this.c * sin, this.b * cos + this.d * sin,
                this.c * cos - this.a * sin, this.d * cos - this.b * sin,
                this.e, this.f,
            ]);
        }
        multiply(other) {
            const o = new DOMMatrixReadOnly(other);
            return new DOMMatrix([
                this.a * o.a + this.c * o.b, this.b * o.a + this.d * o.b,
                this.a * o.c + this.c * o.d, this.b * o.c + this.d * o.d,
                this.a * o.e + this.c * o.f + this.e, this.b * o.e + this.d * o.f + this.f,
            ]);
        }
        inverse() {
            const det = this.a * this.d - this.b * this.c;
            if (!det) return new DOMMatrix([NaN, NaN, NaN, NaN, NaN, NaN]);
            return new DOMMatrix([
                this.d / det, -this.b / det, -this.c / det, this.a / det,
                (this.c * this.f - this.d * this.e) / det, (this.b * this.e - this.a * this.f) / det,
            ]);
        }
        transformPoint(point = {}) {
            const x = +point.x || 0, y = +point.y || 0, z = +point.z || 0, w = point.w === undefined ? 1 : +point.w;
            return { x: this.a * x + this.c * y + this.e, y: this.b * x + this.d * y + this.f, z, w };
        }
        toJSON() { return { a: this.a, b: this.b, c: this.c, d: this.d, e: this.e, f: this.f }; }
    }
    class DOMMatrix extends DOMMatrixReadOnly {
        translateSelf(tx = 0, ty = 0) { const m = this.translate(tx, ty); this.e = m.e; this.f = m.f; return this; }
        scaleSelf(sx = 1, sy = sx) { const m = this.scale(sx, sy); this.a = m.a; this.b = m.b; this.c = m.c; this.d = m.d; return this; }
        rotateSelf(angle = 0) { const m = this.rotate(angle); this.a = m.a; this.b = m.b; this.c = m.c; this.d = m.d; return this; }
        multiplySelf(other) { const m = this.multiply(other); Object.assign(this, m); return this; }
        invertSelf() { const m = this.inverse(); Object.assign(this, m); return this; }
    }

    class CanvasGradient {
        addColorStop() {}
    }
    class CanvasPattern {
        setTransform() {}
    }
    class TextMetrics {
        constructor(width, size) {
            this.width = width;
            this.actualBoundingBoxLeft = 0;
            this.actualBoundingBoxRight = width;
            this.actualBoundingBoxAscent = size * 0.8;
            this.actualBoundingBoxDescent = size * 0.2;
            this.fontBoundingBoxAscent = size * 0.8;
            this.fontBoundingBoxDescent = size * 0.2;
            this.emHeightAscent = size * 0.8;
            this.emHeightDescent = size * 0.2;
        }
    }
    class ImageData {
        constructor(dataOrWidth, widthOrHeight, maybeHeight) {
            if (dataOrWidth instanceof Uint8ClampedArray) {
                const width = Math.max(0, widthOrHeight | 0);
                if (!width || dataOrWidth.length % (width * 4) !== 0)
                    throw new DOMException('Invalid ImageData dimensions', 'IndexSizeError');
                const height = maybeHeight === undefined ? dataOrWidth.length / (width * 4) : Math.max(0, maybeHeight | 0);
                if (width * height > MAX_CANVAS_PIXELS || dataOrWidth.length !== width * height * 4)
                    throw new DOMException('Invalid ImageData buffer size', 'IndexSizeError');
                this.width = width;
                this.height = height;
                this.data = dataOrWidth;
            } else {
                const width = Math.max(0, dataOrWidth | 0);
                const height = Math.max(0, widthOrHeight | 0);
                if (!width || !height) throw new DOMException('ImageData dimensions must be positive', 'IndexSizeError');
                if (width * height > MAX_CANVAS_PIXELS) throw new RangeError('canvas image data exceeds 1 MiB');
                this.width = width;
                this.height = height;
                this.data = new Uint8ClampedArray(width * height * 4);
            }
        }
    }
    class Path2D {
        addPath() {}
        closePath() {}
        moveTo() {}
        lineTo() {}
        bezierCurveTo() {}
        quadraticCurveTo() {}
        arc() {}
        arcTo() {}
        ellipse() {}
        rect() {}
        roundRect() {}
    }

    const canvasContexts = new WeakMap();
    const contextStates = new WeakMap();
    const noop = function () {};
    function defaultCanvasState() {
        return {
            fillStyle: '#000000', strokeStyle: '#000000', globalAlpha: 1,
            globalCompositeOperation: 'source-over', font: '10px sans-serif',
            textAlign: 'start', textBaseline: 'alphabetic', direction: 'ltr',
            fontKerning: 'auto', letterSpacing: '0px', wordSpacing: '0px',
            lineWidth: 1, lineCap: 'butt', lineJoin: 'miter', miterLimit: 10,
            lineDashOffset: 0, lineDash: [], filter: 'none',
            imageSmoothingEnabled: true, imageSmoothingQuality: 'low',
            shadowColor: 'rgba(0, 0, 0, 0)', shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0,
            transform: [1, 0, 0, 1, 0, 0],
        };
    }

    class CanvasRenderingContext2D {
        save() {
            const entry = contextStates.get(this);
            if (!entry || entry.stack.length >= 256) return;
            entry.stack.push({ ...entry.current, lineDash: [...entry.current.lineDash], transform: [...entry.current.transform] });
        }
        restore() {
            const entry = contextStates.get(this);
            if (!entry || !entry.stack.length) return;
            entry.current = entry.stack.pop();
            Object.assign(this, entry.current);
        }
        reset() {
            const entry = contextStates.get(this);
            if (!entry) return;
            entry.stack.length = 0;
            entry.current = defaultCanvasState();
            Object.assign(this, entry.current);
        }
        isContextLost() { return false; }
        getContextAttributes() { return { alpha: true, desynchronized: false, colorSpace: 'srgb', willReadFrequently: false }; }
        getTransform() { return new DOMMatrix(contextStates.get(this)?.current.transform ?? [1, 0, 0, 1, 0, 0]); }
        setTransform(a, b, c, d, e, f) {
            const entry = contextStates.get(this);
            if (!entry) return;
            if (a && typeof a === 'object') {
                const m = new DOMMatrixReadOnly(a);
                entry.current.transform = [m.a, m.b, m.c, m.d, m.e, m.f];
            } else if (arguments.length === 0) {
                entry.current.transform = [1, 0, 0, 1, 0, 0];
            } else {
                entry.current.transform = [+a || 0, +b || 0, +c || 0, +d || 0, +e || 0, +f || 0];
            }
        }
        resetTransform() { this.setTransform(1, 0, 0, 1, 0, 0); }
        transform(a, b, c, d, e, f) {
            const m = this.getTransform().multiply(new DOMMatrixReadOnly([+a || 0, +b || 0, +c || 0, +d || 0, +e || 0, +f || 0]));
            this.setTransform(m);
        }
        translate(x, y) { this.setTransform(this.getTransform().translate(+x || 0, +y || 0)); }
        scale(x, y) { this.setTransform(this.getTransform().scale(x === undefined ? 1 : +x, y === undefined ? (+x || 1) : +y)); }
        rotate(rad) { this.setTransform(this.getTransform().rotate(((+rad || 0) * 180) / Math.PI)); }
        getLineDash() { return [...(contextStates.get(this)?.current.lineDash ?? [])]; }
        setLineDash(segments) {
            const entry = contextStates.get(this);
            if (!entry || !segments || typeof segments[Symbol.iterator] !== 'function') return;
            const list = [...segments].map(Number);
            if (list.some(v => !Number.isFinite(v) || v < 0)) return;
            entry.current.lineDash = list.length % 2 === 1 ? [...list, ...list] : list;
        }
        createLinearGradient() { return new CanvasGradient(); }
        createRadialGradient() { return new CanvasGradient(); }
        createConicGradient() { return new CanvasGradient(); }
        createPattern() { return new CanvasPattern(); }
        measureText(text) {
            const size = parseFloat(`${this.font}`) || 10;
            // Surf's only font is the fixed 6:11 microfont.
            return new TextMetrics(`${text}`.length * size * 6 / 11, size);
        }
        getImageData(x, y, width, height) { return new ImageData(Math.max(1, width | 0), Math.max(1, height | 0)); }
        createImageData(widthOrData, height) {
            if (widthOrData && typeof widthOrData === 'object' && 'width' in widthOrData && 'height' in widthOrData) {
                return new ImageData(widthOrData.width, widthOrData.height);
            }
            return new ImageData(Math.max(1, widthOrData | 0), Math.max(1, height | 0));
        }
        isPointInPath() { return false; }
        isPointInStroke() { return false; }
    }
    for (const method of [
        'clearRect', 'fillRect', 'strokeRect', 'beginPath', 'closePath',
        'moveTo', 'lineTo', 'bezierCurveTo', 'quadraticCurveTo', 'arc', 'arcTo',
        'ellipse', 'rect', 'roundRect', 'fill', 'stroke', 'clip', 'fillText',
        'strokeText', 'drawImage', 'putImageData', 'drawFocusIfNeeded',
    ]) {
        CanvasRenderingContext2D.prototype[method] = noop;
    }

    function canvasContext(canvas) {
        if (canvasContexts.has(canvas)) return canvasContexts.get(canvas);
        const context = Object.create(CanvasRenderingContext2D.prototype);
        const initial = defaultCanvasState();
        Object.defineProperty(context, 'canvas', { value: canvas, enumerable: true, configurable: true });
        Object.assign(context, initial);
        contextStates.set(context, { current: initial, stack: [] });
        canvasContexts.set(canvas, context);
        return context;
    }

    function isCanvasElement(node) {
        return state(node).name === 'CANVAS' && state(node).namespace === htmlNamespace;
    }
    function canvasDimension(node, attr, fallback) {
        const raw = attribute(node, 'get', attr);
        if (raw === null) return fallback;
        const parsed = Number.parseInt(raw, 10);
        return Number.isFinite(parsed) && parsed >= 0 ? parsed : fallback;
    }

    Object.defineProperties(Element.prototype, {
        getContext: {configurable:true, writable:true, value:function getContext(type) {
            if (!isCanvasElement(this)) return null;
            return `${type}` === '2d' ? canvasContext(this) : null;
        }},
        width: {configurable:true, get() { return isCanvasElement(this) ? canvasDimension(this, 'width', 300) : undefined; }, set(value) {
            if (isCanvasElement(this)) attribute(this, 'set', 'width', String(Math.max(0, Number(value) | 0)));
        }},
        height: {configurable:true, get() { return isCanvasElement(this) ? canvasDimension(this, 'height', 150) : undefined; }, set(value) {
            if (isCanvasElement(this)) attribute(this, 'set', 'height', String(Math.max(0, Number(value) | 0)));
        }},
        toDataURL: {configurable:true, writable:true, value:function toDataURL() {
            if (!isCanvasElement(this)) return undefined;
            return TRANSPARENT_PNG;
        }},
        toBlob: {configurable:true, writable:true, value:function toBlob(callback, type = 'image/png') {
            if (!isCanvasElement(this) || typeof callback !== 'function') return;
            const blob = typeof Blob === 'function' ? new Blob([''], { type: `${type || 'image/png'}` }) : null;
            queueMicrotask(() => callback(blob));
        }},
    });

    for (const Constructor of [DOMMatrixReadOnly, DOMMatrix, CanvasRenderingContext2D, CanvasGradient, CanvasPattern, TextMetrics, ImageData, Path2D]) {
        Object.defineProperty(Constructor.prototype, Symbol.toStringTag, { value: Constructor.name, configurable: true });
        Object.defineProperty(globalThis, Constructor.name, { value: Constructor, writable: true, configurable: true });
    }
