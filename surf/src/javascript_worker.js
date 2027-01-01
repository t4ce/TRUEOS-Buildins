    // Web Worker API + MessageEvent / ErrorEvent on the page realm.
    const workerInstances = new Map();
    const workerUrls = new WeakMap();
    function resolveObjectUrlText(url) {
        const fn = typeof globalThis.URL === 'function' ? globalThis.URL.__surfObjectUrlText : null;
        return typeof fn === 'function' ? fn(url) : null;
    }

    class MessageEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            this.data = options && 'data' in options ? options.data : null;
            this.origin = options?.origin ?? '';
            this.lastEventId = options?.lastEventId ?? '';
            this.source = options?.source ?? null;
            this.ports = options?.ports ?? [];
        }
    }
    class ErrorEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            this.message = options?.message ?? '';
            this.filename = options?.filename ?? '';
            this.lineno = options?.lineno | 0;
            this.colno = options?.colno | 0;
            this.error = options?.error ?? null;
        }
    }

    class Worker extends EventTarget {
        constructor(scriptURL, _options = undefined) {
            super();
            required(arguments, 1);
            const raw = string(scriptURL);
            let resolved = raw;
            let inlineSource = null;
            if (raw.startsWith('blob:')) {
                if (!resolveObjectUrlText) throw new DOMException('Blob worker URLs are unavailable', 'SecurityError');
                inlineSource = resolveObjectUrlText(raw);
                if (inlineSource === null) throw new DOMException('Unknown or revoked Blob URL', 'NetworkError');
            } else {
                resolved = new URL(raw, globalThis.document.baseURI).href;
            }
            const id = request('workerSpawn', resolved, inlineSource);
            workerUrls.set(this, { id, terminated: false });
            workerInstances.set(id, this);
            this.onmessage = null;
            this.onerror = null;
            this.onmessageerror = null;
        }
        postMessage(data) {
            const meta = workerUrls.get(this);
            if (!meta || meta.terminated) return;
            const encoded = JSON.stringify(data === undefined ? null : data);
            if (encoded === undefined || encoded.length > 1048576) {
                throw new RangeError('Worker message exceeds 1 MiB budget');
            }
            request('workerPost', meta.id, encoded);
        }
        terminate() {
            const meta = workerUrls.get(this);
            if (!meta || meta.terminated) return;
            meta.terminated = true;
            workerInstances.delete(meta.id);
            request('workerTerminate', meta.id);
        }
    }

    function receiveWorkerRecord(record) {
        if (!record || record.kind !== '__surf_worker_event') return false;
        const worker = workerInstances.get(record.id);
        if (!worker) return true;
        if (record.event === 'message') {
            let data = null;
            try { data = JSON.parse(record.data); } catch (_) {}
            const event = new MessageEvent('message', { data });
            if (typeof worker.onmessage === 'function') {
                try { worker.onmessage.call(worker, event); } catch (_) {}
            }
            worker.dispatchEvent(event);
        } else if (record.event === 'error') {
            const event = new ErrorEvent('error', { message: `${record.message || 'Worker error'}` });
            if (typeof worker.onerror === 'function') {
                try { worker.onerror.call(worker, event); } catch (_) {}
            }
            worker.dispatchEvent(event);
        }
        return true;
    }

    for (const Constructor of [MessageEvent, ErrorEvent, Worker]) {
        Object.defineProperty(Constructor.prototype, Symbol.toStringTag, { value: Constructor.name, configurable: true });
        Object.defineProperty(globalThis, Constructor.name, { value: Constructor, writable: true, configurable: true });
    }
