// Small, synchronous helpers. Binary strings contain bytes, not UTF-8 text.
(() => {
    'use strict';
    const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    const fromCharCode = String.fromCharCode;
    function invalid() {
        const error = new Error('Invalid Base64 character or byte string');
        error.name = 'InvalidCharacterError';
        throw error;
    }
    function btoa(value) {
        if (!arguments.length) throw new TypeError('btoa requires one argument');
        const text = `${value}`, output = [];
        for (let index = 0; index < text.length; index += 3) {
            const a = text.charCodeAt(index);
            const b = index + 1 < text.length ? text.charCodeAt(index + 1) : 0;
            const c = index + 2 < text.length ? text.charCodeAt(index + 2) : 0;
            if (a > 255 || b > 255 || c > 255) invalid();
            output.push(alphabet[a >> 2], alphabet[((a & 3) << 4) | (b >> 4)],
                index + 1 < text.length ? alphabet[((b & 15) << 2) | (c >> 6)] : '=',
                index + 2 < text.length ? alphabet[c & 63] : '=');
        }
        return output.join('');
    }
    function atob(value) {
        if (!arguments.length) throw new TypeError('atob requires one argument');
        let text = `${value}`.replace(/[\t\n\f\r ]/g, '');
        if (text.length % 4 === 0) text = text.replace(/={1,2}$/, '');
        if (text.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(text)) invalid();
        const output = [];
        let buffer = 0, bits = 0;
        for (let index = 0; index < text.length; index++) {
            buffer = (buffer << 6) | alphabet.indexOf(text[index]);
            bits += 6;
            if (bits >= 8) {
                bits -= 8;
                output.push(fromCharCode((buffer >> bits) & 255));
            }
        }
        return output.join('');
    }

    // Monaco decodes UTF-8 buffers and UTF-16 language tables. Keep the decoder
    // in the page realm, bounded per call, on top of QuickJS typed arrays.
    const decoderEncodings = {
        'utf-8': 'utf-8', utf8: 'utf-8', 'unicode-1-1-utf-8': 'utf-8',
        'utf-16le': 'utf-16le', utf16le: 'utf-16le', 'utf-16': 'utf-16le',
        'utf-16be': 'utf-16be', utf16be: 'utf-16be',
    };
    const MAX_DECODE_BYTES = 4 * 1024 * 1024;
    function decoderBytes(input) {
        if (input === undefined) return new Uint8Array(0);
        if (input instanceof ArrayBuffer) return new Uint8Array(input);
        if (ArrayBuffer.isView(input)) {
            return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
        }
        throw new TypeError('TextDecoder input must be an ArrayBuffer or ArrayBufferView');
    }
    function decodeCodePoints(points) {
        let text = '';
        for (let index = 0; index < points.length; index += 2048) {
            text += String.fromCodePoint(...points.slice(index, index + 2048));
        }
        return text;
    }
    function decodeUtf8(bytes, fatal, ignoreBom) {
        const points = [];
        let index = 0;
        if (!ignoreBom && bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) index = 3;
        while (index < bytes.length) {
            const first = bytes[index++];
            if (first < 0x80) { points.push(first); continue; }
            let continuation, value, minimum;
            if (first >= 0xc2 && first <= 0xdf) { continuation = 1; value = first & 0x1f; minimum = 0x80; }
            else if (first >= 0xe0 && first <= 0xef) { continuation = 2; value = first & 0x0f; minimum = 0x800; }
            else if (first >= 0xf0 && first <= 0xf4) { continuation = 3; value = first & 0x07; minimum = 0x10000; }
            else {
                if (fatal) throw new TypeError('Invalid UTF-8 byte sequence');
                points.push(0xfffd);
                continue;
            }
            let complete = index + continuation <= bytes.length;
            if (complete) {
                for (let offset = 0; offset < continuation; offset++) {
                    const next = bytes[index + offset];
                    if ((next & 0xc0) !== 0x80) { complete = false; break; }
                    value = (value << 6) | (next & 0x3f);
                }
            }
            if (!complete) {
                if (fatal) throw new TypeError('Invalid UTF-8 byte sequence');
                points.push(0xfffd);
                continue;
            }
            index += continuation;
            if (value < minimum || value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) {
                if (fatal) throw new TypeError('Invalid UTF-8 code point');
                points.push(0xfffd);
            } else points.push(value);
        }
        return decodeCodePoints(points);
    }
    function decodeUtf16(bytes, littleEndian, fatal, ignoreBom) {
        if (fatal && (bytes.length & 1)) throw new TypeError('Incomplete UTF-16 code unit');
        const even = bytes.length & ~1;
        let index = 0;
        if (!ignoreBom && even >= 2) {
            const mark = littleEndian
                ? bytes[0] === 0xff && bytes[1] === 0xfe
                : bytes[0] === 0xfe && bytes[1] === 0xff;
            if (mark) index = 2;
        }
        const units = [];
        for (; index < even; index += 2) {
            units.push(littleEndian
                ? bytes[index] | (bytes[index + 1] << 8)
                : (bytes[index] << 8) | bytes[index + 1]);
        }
        if (bytes.length & 1) units.push(0xfffd);
        let text = '';
        for (let offset = 0; offset < units.length; offset += 2048) {
            text += String.fromCharCode(...units.slice(offset, offset + 2048));
        }
        return text;
    }
    class TextDecoder {
        constructor(label = 'utf-8', options = {}) {
            const key = `${label}`.trim().toLowerCase();
            const encoding = decoderEncodings[key];
            if (!encoding) throw new RangeError(`Unsupported TextDecoder encoding: ${label}`);
            this._encoding = encoding;
            this._fatal = !!(options && options.fatal);
            this._ignoreBOM = !!(options && options.ignoreBOM);
        }
        get encoding() { return this._encoding; }
        get fatal() { return this._fatal; }
        get ignoreBOM() { return this._ignoreBOM; }
        decode(input, options = {}) {
            if (options && options.stream) throw new TypeError('TextDecoder streaming is not supported');
            const bytes = decoderBytes(input);
            if (bytes.length > MAX_DECODE_BYTES) throw new RangeError('TextDecoder input exceeds 4 MiB');
            if (this._encoding === 'utf-8') return decodeUtf8(bytes, this._fatal, this._ignoreBOM);
            return decodeUtf16(bytes, this._encoding === 'utf-16le', this._fatal, this._ignoreBOM);
        }
    }
    Object.defineProperty(TextDecoder.prototype, Symbol.toStringTag, {value:'TextDecoder', configurable:true});

    // Monaco records input-latency marks and reads their measures back. Keep a
    // small bounded timeline on the existing performance.now() clock.
    if (typeof performance === 'object' && performance !== null && typeof performance.now === 'function') {
        const timeline = [];
        const TIMELINE_LIMIT = 512;
        function entry(name, entryType, startTime, duration, detail) {
            const value = {name, entryType, startTime, duration, detail};
            value.toJSON = function () {
                return {name:this.name, entryType:this.entryType, startTime:this.startTime, duration:this.duration, detail:this.detail};
            };
            return value;
        }
        function push(value) {
            timeline.push(value);
            while (timeline.length > TIMELINE_LIMIT) timeline.shift();
            return value;
        }
        function entryName(value) {
            const name = `${value}`;
            if (name.length > 256) throw new RangeError('performance entry name exceeds 256 characters');
            return name;
        }
        function markTime(value) {
            if (typeof value === 'number' && Number.isFinite(value)) return value;
            if (value && typeof value === 'object' && Number.isFinite(+value.startTime)) return +value.startTime;
            const name = `${value}`;
            for (let index = timeline.length - 1; index >= 0; index--) {
                const item = timeline[index];
                if (item.entryType === 'mark' && item.name === name) return item.startTime;
            }
            throw new TypeError(`Performance mark not found: ${name}`);
        }
        Object.defineProperties(performance, {
            mark: {value:function (name, options) {
                if (!arguments.length) throw new TypeError('performance.mark requires a name');
                const entryNameValue = entryName(name);
                let startTime = performance.now();
                if (options && options.startTime !== undefined) {
                    startTime = +options.startTime;
                    if (!Number.isFinite(startTime)) throw new TypeError('Invalid performance mark startTime');
                }
                return push(entry(entryNameValue, 'mark', startTime, 0, options && options.detail));
            }, writable:true, configurable:true, enumerable:true},
            measure: {value:function (name, startOrOptions, endMark) {
                if (!arguments.length) throw new TypeError('performance.measure requires a name');
                const entryNameValue = entryName(name);
                let startTime = 0, endTime;
                let options = startOrOptions;
                if (options && typeof options === 'object' && ('start' in options || 'end' in options || 'duration' in options)) {
                    if (options.start !== undefined) startTime = markTime(options.start);
                    if (options.end !== undefined) endTime = markTime(options.end);
                    else if (options.duration !== undefined) endTime = startTime + Number(options.duration);
                    else endTime = performance.now();
                } else {
                    if (options !== undefined) startTime = markTime(options);
                    endTime = endMark === undefined ? performance.now() : markTime(endMark);
                }
                if (!Number.isFinite(endTime)) throw new TypeError('Invalid performance measure end');
                return push(entry(entryNameValue, 'measure', startTime, Math.max(0, endTime - startTime), options && options.detail));
            }, writable:true, configurable:true, enumerable:true},
            getEntries: {value:function () { return timeline.slice(); }, writable:true, configurable:true, enumerable:true},
            getEntriesByName: {value:function (name, type) {
                const wanted = `${name}`;
                return timeline.filter(item => item.name === wanted && (type === undefined || item.entryType === `${type}`));
            }, writable:true, configurable:true, enumerable:true},
            getEntriesByType: {value:function (type) {
                const wanted = `${type}`;
                return timeline.filter(item => item.entryType === wanted);
            }, writable:true, configurable:true, enumerable:true},
            clearMarks: {value:function (name) {
                if (name === undefined) {
                    for (let index = timeline.length - 1; index >= 0; index--) if (timeline[index].entryType === 'mark') timeline.splice(index, 1);
                } else {
                    const wanted = `${name}`;
                    for (let index = timeline.length - 1; index >= 0; index--) if (timeline[index].entryType === 'mark' && timeline[index].name === wanted) timeline.splice(index, 1);
                }
            }, writable:true, configurable:true, enumerable:true},
            clearMeasures: {value:function (name) {
                if (name === undefined) {
                    for (let index = timeline.length - 1; index >= 0; index--) if (timeline[index].entryType === 'measure') timeline.splice(index, 1);
                } else {
                    const wanted = `${name}`;
                    for (let index = timeline.length - 1; index >= 0; index--) if (timeline[index].entryType === 'measure' && timeline[index].name === wanted) timeline.splice(index, 1);
                }
            }, writable:true, configurable:true, enumerable:true},
        });
    }
    Object.defineProperties(globalThis, {
        atob: {value:atob, writable:true, configurable:true, enumerable:true},
        btoa: {value:btoa, writable:true, configurable:true, enumerable:true},
        TextDecoder: {value:TextDecoder, writable:true, configurable:true, enumerable:true},
    });
})();
