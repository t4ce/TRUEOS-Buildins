use std::{env, fs, path::PathBuf};

// Keep the native value representation private to the matching QuickJS header.
// No JSValue or inline ownership operation crosses the Rust/C boundary.
const ADAPTER: &str = r#"
#include "quickjs.h"
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

#if defined(JS_PTR64) && defined(JS_NAN_BOXING)
#error Surf requires full-width pointers: TRUEOS heaps use high-half addresses
#endif

// Representation-only regression probe. Never dereference the synthetic pointer.
uintptr_t surf_quickjs_pointer_round_trip(uintptr_t bits) {
    JSValue value = JS_MKPTR(JS_TAG_OBJECT, (void *)bits);
    return (uintptr_t)JS_VALUE_GET_PTR(value);
}

#define CONSOLE_CAPACITY 64
#define CONSOLE_BYTES 4096
#define MICROTASK_CAPACITY 256
#define HOST_JSON_BYTES (1024 * 1024)
typedef struct ConsoleRecord {
    int level;
    size_t length;
    char text[CONSOLE_BYTES];
} ConsoleRecord;
typedef struct SurfModule {
    char *name, *source;
    size_t length;
    struct SurfModule *next;
} SurfModule;
typedef struct SurfImport {
    uint64_t id;
    char *base, *name;
    JSValue resolve, reject;
    int delivered;
    struct SurfImport *next;
} SurfImport;
typedef struct SurfRejection { JSValue promise, reason; int used; } SurfRejection;

/* The optional Rust raw API uses this same full-pointer layout. */
_Static_assert(sizeof(JSValue) == 16, "raw JSValue size");
_Static_assert(offsetof(JSValue, tag) == 8, "raw JSValue tag offset");
void surf_quickjs_raw_free_value(JSContext *ctx, JSValue value) { JS_FreeValue(ctx, value); }
JSValue surf_quickjs_raw_dup_value(JSContext *ctx, JSValue value) { return JS_DupValue(ctx, value); }

typedef struct SurfQuickJs {
    JSRuntime *runtime;
    JSContext *context;
    JSValue receiver;
    ConsoleRecord console[CONSOLE_CAPACITY];
    size_t console_head, console_count;
    uint64_t console_dropped;
    double (*now)(void *);
    void *clock_opaque;
    int (*host)(void *, const char *, size_t, const char **, size_t *);
    void *host_opaque;
    SurfModule *modules;
    SurfImport *imports;
    uint64_t import_sequence;
    int (*normalize)(void *, const char *, const char *, const char **, size_t *);
    void *normalize_opaque;
    SurfRejection rejections[32];
    size_t pending_microtasks;
    JSInterruptHandler *interrupt;
    void *interrupt_opaque;
    char error[8192];
} SurfQuickJs;

static JSValue surf_throw_quota(JSContext *ctx, const char *message) {
    JSValue error = JS_NewError(ctx);
    if (JS_IsException(error)) return error;
    JS_DefinePropertyValueStr(ctx, error, "name",
                              JS_NewString(ctx, "QuotaExceededError"),
                              JS_PROP_WRITABLE | JS_PROP_CONFIGURABLE);
    JS_DefinePropertyValueStr(ctx, error, "message", JS_NewString(ctx, message),
                              JS_PROP_WRITABLE | JS_PROP_CONFIGURABLE);
    return JS_Throw(ctx, error);
}

static JSValue surf_microtask_job(JSContext *ctx, int argc, JSValueConst *argv) {
    SurfQuickJs *engine = JS_GetContextOpaque(ctx);
    if (engine && engine->pending_microtasks > 0) engine->pending_microtasks--;
    if (argc < 1) return JS_UNDEFINED;
    return JS_Call(ctx, argv[0], JS_UNDEFINED, 0, NULL);
}

static JSValue queue_microtask(JSContext *ctx, JSValueConst this_val,
                               int argc, JSValueConst *argv) {
    SurfQuickJs *engine = JS_GetContextOpaque(ctx);
    (void)this_val;
    if (argc < 1 || !JS_IsFunction(ctx, argv[0]))
        return JS_ThrowTypeError(ctx, "queueMicrotask requires a function");
    if (!engine) return JS_ThrowInternalError(ctx, "microtask queue is unavailable");
    if (engine->pending_microtasks >= MICROTASK_CAPACITY)
        return surf_throw_quota(ctx, "queueMicrotask pending quota exceeded");
    if (JS_EnqueueJob(ctx, surf_microtask_job, 1, argv) < 0) return JS_EXCEPTION;
    engine->pending_microtasks++;
    return JS_UNDEFINED;
}

static int surf_install_microtasks(JSContext *context) {
    JSValue global = JS_GetGlobalObject(context);
    int status = JS_SetPropertyStr(
        context, global, "queueMicrotask",
        JS_NewCFunction(context, queue_microtask, "queueMicrotask", 1));
    JS_FreeValue(context, global);
    return status;
}

void *surf_quickjs_new(size_t heap_limit, size_t stack_limit,
                      JSInterruptHandler *interrupt, void *opaque) {
    SurfQuickJs *engine = calloc(1, sizeof(*engine));
    if (!engine) return NULL;
    engine->receiver = JS_UNDEFINED;
    engine->interrupt = interrupt;
    engine->interrupt_opaque = opaque;
    engine->runtime = JS_NewRuntime();
    if (!engine->runtime) { free(engine); return NULL; }
    JS_SetMemoryLimit(engine->runtime, heap_limit);
    JS_SetMaxStackSize(engine->runtime, stack_limit);
    JS_SetCanBlock(engine->runtime, 0);
    JS_SetInterruptHandler(engine->runtime, interrupt, opaque);
    engine->context = JS_NewContext(engine->runtime);
    if (!engine->context) { JS_FreeRuntime(engine->runtime); free(engine); return NULL; }
    JS_SetContextOpaque(engine->context, engine);
    if (surf_install_microtasks(engine->context) < 0) {
        JS_FreeContext(engine->context);
        JS_FreeRuntime(engine->runtime);
        free(engine);
        return NULL;
    }
    return engine;
}

void surf_quickjs_free(void *pointer) {
    SurfQuickJs *engine = pointer;
    JS_SetHostPromiseRejectionTracker(engine->runtime, NULL, NULL);
    for (int i = 0; i < 32; i++) if (engine->rejections[i].used) {
        JS_FreeValue(engine->context, engine->rejections[i].promise);
        JS_FreeValue(engine->context, engine->rejections[i].reason);
    }
    while (engine->imports) {
        SurfImport *entry = engine->imports; engine->imports = entry->next;
        JS_FreeValue(engine->context, entry->resolve);
        JS_FreeValue(engine->context, entry->reject);
        free(entry->base); free(entry->name); free(entry);
    }
    while (engine->modules) {
        SurfModule *entry = engine->modules; engine->modules = entry->next;
        free(entry->name); free(entry->source); free(entry);
    }
    JS_FreeValue(engine->context, engine->receiver);
    JS_FreeContext(engine->context);
    JS_FreeRuntime(engine->runtime);
    free(engine);
}

static JSValue host_call(JSContext *context, JSValueConst self,
                         int argc, JSValueConst *argv) {
    SurfQuickJs *engine = JS_GetContextOpaque(context);
    if (!engine->host) return JS_ThrowInternalError(context, "host handler is unavailable");
    if (argc != 1) return JS_ThrowTypeError(context, "host handler requires one JSON value");
    JSValue json = JS_JSONStringify(context, argv[0], JS_UNDEFINED, JS_UNDEFINED);
    if (JS_IsException(json)) return json;
    if (JS_IsUndefined(json)) return JS_ThrowTypeError(context, "host request is not a JSON value");
    size_t length;
    const char *text = JS_ToCStringLen(context, &length, json);
    JS_FreeValue(context, json);
    if (!text) return JS_EXCEPTION;
    if (length > HOST_JSON_BYTES) {
        JS_FreeCString(context, text);
        return JS_ThrowRangeError(context, "host request exceeds 1 MiB");
    }
    const char *response = NULL;
    size_t response_length = 0;
    int status = engine->host(engine->host_opaque, text, length, &response, &response_length);
    JS_FreeCString(context, text);
    if (!response || response_length > HOST_JSON_BYTES)
        return JS_ThrowInternalError(context, "invalid host response");
    if (engine->interrupt(engine->runtime, engine->interrupt_opaque))
        return JS_ThrowInternalError(context, "interrupted");
    if (status < 0)
        return JS_ThrowInternalError(context, "%.*s", (int)(response_length < 8192 ? response_length : 8192), response);
    // Response storage belongs to Rust and remains valid through this parse.
    return JS_ParseJSON(context, response, response_length, "<host-response>");
}

int surf_quickjs_bind_host_handler(void *pointer, const char *name,
                                 int (*host)(void *, const char *, size_t, const char **, size_t *),
                                 void *opaque) {
    SurfQuickJs *engine = pointer;
    JSContext *context = engine->context;
    JSValue global = JS_GetGlobalObject(context);
    int status = JS_SetPropertyStr(context, global, name,
                                  JS_NewCFunction(context, host_call, name, 1));
    JS_FreeValue(context, global);
    if (status >= 0) {
        engine->host = host;
        engine->host_opaque = opaque;
    }
    return status;
}

static JSValue console_write(JSContext *context, JSValueConst self,
                             int argc, JSValueConst *argv) {
    SurfQuickJs *engine = JS_GetContextOpaque(context);
    if (engine->console_count == CONSOLE_CAPACITY) {
        if (engine->console_dropped != UINT64_MAX) engine->console_dropped++;
        return JS_UNDEFINED;
    }
    int level;
    if (argc < 2) return JS_ThrowTypeError(context, "console record requires level and text");
    if (JS_ToInt32(context, &level, argv[0])) return JS_EXCEPTION;
    size_t length;
    const char *text = JS_ToCStringLen(context, &length, argv[1]);
    if (!text) return JS_EXCEPTION;
    size_t used = length < CONSOLE_BYTES ? length : CONSOLE_BYTES;
    // Never split a UTF-8 sequence at the bounded native record boundary.
    if (used < length) while (used && ((unsigned char)text[used] & 0xc0) == 0x80) used--;
    ConsoleRecord *record = &engine->console[(engine->console_head + engine->console_count) % CONSOLE_CAPACITY];
    record->level = level;
    record->length = used;
    memcpy(record->text, text, used);
    engine->console_count++;
    JS_FreeCString(context, text);
    return JS_UNDEFINED;
}

int surf_quickjs_install_console(void *pointer) {
    SurfQuickJs *engine = pointer;
    JSContext *context = engine->context;
    JSValue global = JS_GetGlobalObject(context);
    int status = JS_SetPropertyStr(context, global, "__surfConsoleWrite",
                                  JS_NewCFunction(context, console_write, "write", 2));
    JS_FreeValue(context, global);
    return status;
}

int surf_quickjs_console_pop(void *pointer, char *text, size_t capacity, int *level) {
    SurfQuickJs *engine = pointer;
    if (!engine->console_count) return -1;
    ConsoleRecord *record = &engine->console[engine->console_head];
    if (capacity < record->length) return -2;
    memcpy(text, record->text, record->length);
    *level = record->level;
    int length = (int)record->length;
    engine->console_head = (engine->console_head + 1) % CONSOLE_CAPACITY;
    engine->console_count--;
    return length;
}

uint64_t surf_quickjs_console_dropped(void *pointer) {
    SurfQuickJs *engine = pointer;
    uint64_t dropped = engine->console_dropped;
    engine->console_dropped = 0;
    return dropped;
}

static JSValue performance_now(JSContext *context, JSValueConst self,
                               int argc, JSValueConst *argv) {
    SurfQuickJs *engine = JS_GetContextOpaque(context);
    return JS_NewFloat64(context, engine->now(engine->clock_opaque));
}

int surf_quickjs_install_clock(void *pointer, double (*now)(void *), void *opaque) {
    SurfQuickJs *engine = pointer;
    engine->now = now;
    engine->clock_opaque = opaque;
    JSContext *context = engine->context;
    JSValue global = JS_GetGlobalObject(context);
    JSValue performance = JS_NewObject(context);
    if (JS_IsException(performance)) { JS_FreeValue(context, global); return -1; }
    int status = JS_SetPropertyStr(context, performance, "now",
                                  JS_NewCFunction(context, performance_now, "now", 0));
    if (status >= 0) status = JS_SetPropertyStr(context, global, "performance", performance);
    else JS_FreeValue(context, performance);
    JS_FreeValue(context, global);
    return status;
}

static char *surf_copy(const char *text, size_t length) {
    char *copy = malloc(length + 1);
    if (copy) { memcpy(copy, text, length); copy[length] = 0; }
    return copy;
}
static int surf_import_attributes(JSContext *ctx, void *opaque, JSValueConst attrs) {
    if (JS_IsUndefined(attrs)) return 0;
    JSPropertyEnum *names = NULL; uint32_t count = 0;
    if (JS_GetOwnPropertyNames(ctx, &names, &count, attrs, JS_GPN_STRING_MASK) < 0) return -1;
    JS_FreePropertyEnum(ctx, names, count);
    if (!count) return 0;
    JS_ThrowTypeError(ctx, "Surf module loader supports JavaScript without import attributes");
    return -1;
}
static char *surf_module_normalize(JSContext *ctx, const char *base, const char *name, void *opaque) {
    SurfQuickJs *engine = opaque;
    const char *result = NULL; size_t length = 0;
    int status = engine->normalize(engine->normalize_opaque, base, name, &result, &length);
    if (status || !result || length > 4096) {
        JS_ThrowTypeError(ctx, "module resolution: %.*s", (int)(length > 4096 ? 4096 : length), result ? result : "failed");
        return NULL;
    }
    return js_strndup(ctx, result, length);
}
static JSModuleDef *surf_module_load(JSContext *ctx, const char *name, void *opaque, JSValueConst attrs) {
    SurfQuickJs *engine = opaque;
    if (surf_import_attributes(ctx, opaque, attrs) < 0) return NULL;
    SurfModule *entry;
    for (entry = engine->modules; entry; entry = entry->next) if (!strcmp(entry->name, name)) break;
    if (!entry) { JS_ThrowReferenceError(ctx, "module is not prepared: %s", name); return NULL; }
    JSValue compiled = JS_Eval(ctx, entry->source, entry->length, name,
                              JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY);
    if (JS_IsException(compiled)) return NULL;
    JSModuleDef *module = JS_VALUE_GET_PTR(compiled);
    JSValue meta = JS_GetImportMeta(ctx, module);
    if (JS_IsException(meta) || JS_DefinePropertyValueStr(ctx, meta, "url", JS_NewString(ctx, name), JS_PROP_C_W_E) < 0) {
        JS_FreeValue(ctx, meta); JS_FreeValue(ctx, compiled); return NULL;
    }
    JS_FreeValue(ctx, meta);
    JS_FreeValue(ctx, compiled); /* context loaded_modules owns its reference */
    return module;
}
static int surf_import_wait(JSContext *ctx, const char *base, const char *name,
                            JSValueConst resolve, JSValueConst reject, JSValueConst attrs, void *opaque) {
    SurfQuickJs *engine = opaque;
    if (surf_import_attributes(ctx, opaque, attrs) < 0) return -1;
    int count = 0; for (SurfImport *p = engine->imports; p; p = p->next) count++;
    if (count >= 32 || strlen(base) > 4096 || strlen(name) > 4096) {
        JS_ThrowRangeError(ctx, "module import queue/URL budget exceeded"); return -1;
    }
    SurfImport *entry = calloc(1, sizeof(*entry));
    if (!entry) { JS_ThrowOutOfMemory(ctx); return -1; }
    entry->base = surf_copy(base, strlen(base)); entry->name = surf_copy(name, strlen(name));
    if (!entry->base || !entry->name) { free(entry->base); free(entry->name); free(entry); JS_ThrowOutOfMemory(ctx); return -1; }
    entry->id = ++engine->import_sequence;
    entry->resolve = JS_DupValue(ctx, resolve); entry->reject = JS_DupValue(ctx, reject);
    SurfImport **tail = &engine->imports; while (*tail) tail = &(*tail)->next; *tail = entry;
    return 0;
}
static void surf_rejection(JSContext *ctx, JSValueConst promise, JSValueConst reason, JS_BOOL handled, void *opaque) {
    SurfQuickJs *engine = opaque; int free_index = -1;
    for (int i = 0; i < 32; i++) {
        SurfRejection *r = &engine->rejections[i];
        if (!r->used) { if (free_index < 0) free_index = i; continue; }
        if (JS_VALUE_GET_PTR(r->promise) == JS_VALUE_GET_PTR(promise)) {
            if (handled) { r->used = 0; JS_FreeValue(ctx, r->promise); JS_FreeValue(ctx, r->reason); }
            return;
        }
    }
    if (!handled && free_index >= 0) {
        SurfRejection *r = &engine->rejections[free_index]; r->used = 1;
        r->promise = JS_DupValue(ctx, promise); r->reason = JS_DupValue(ctx, reason);
    }
}
int surf_quickjs_rejection_pop(void *pointer) {
    SurfQuickJs *engine = pointer;
    for (int i = 0; i < 32; i++) if (engine->rejections[i].used) {
        SurfRejection *r = &engine->rejections[i]; r->used = 0;
        JSValue reason = r->reason; JS_FreeValue(engine->context, r->promise);
        JS_Throw(engine->context, reason); return 1;
    }
    return 0;
}
int surf_quickjs_install_modules(void *pointer,
        int (*normalize)(void *, const char *, const char *, const char **, size_t *), void *opaque) {
    SurfQuickJs *engine = pointer; engine->normalize = normalize; engine->normalize_opaque = opaque;
    JS_SetModuleLoaderFunc2(engine->runtime, surf_module_normalize, surf_module_load, surf_import_attributes, engine);
    JS_SurfSetImportWaiter(engine->runtime, surf_import_wait, engine);
    JS_SetHostPromiseRejectionTracker(engine->runtime, surf_rejection, engine);
    return 0;
}
int surf_quickjs_add_module(void *pointer, const char *name, const char *source, size_t length) {
    SurfQuickJs *engine = pointer;
    for (SurfModule *p = engine->modules; p; p = p->next) if (!strcmp(p->name, name)) return 0;
    SurfModule *entry = calloc(1, sizeof(*entry)); if (!entry) return -1;
    entry->name = surf_copy(name, strlen(name)); entry->source = surf_copy(source, length); entry->length = length;
    if (!entry->name || !entry->source) { free(entry->name); free(entry->source); free(entry); return -1; }
    entry->next = engine->modules; engine->modules = entry; return 0;
}
int surf_quickjs_load_module(void *pointer, const char *name) {
    SurfQuickJs *engine = pointer; JS_UpdateStackTop(engine->runtime);
    JSValue promise = JS_LoadModule(engine->context, name, name);
    int status = JS_IsException(promise) ? -1 : 0;
    JS_FreeValue(engine->context, promise); return status;
}
int surf_quickjs_module_dependencies(void *pointer, const char *source, size_t length, const char *origin,
                                    void (*item)(void *, const char *, size_t), void *opaque) {
    SurfQuickJs *engine = pointer; JSContext *ctx = engine->context;
    JS_UpdateStackTop(engine->runtime);
    JSValue names = JS_SurfModuleRequests(ctx, source, length, origin);
    if (JS_IsException(names)) return -1;
    JSValue length_value = JS_GetPropertyStr(ctx, names, "length"); uint32_t count = 0;
    JS_ToUint32(ctx, &count, length_value); JS_FreeValue(ctx, length_value);
    for (uint32_t i = 0; i < count; i++) {
        JSValue value = JS_GetPropertyUint32(ctx, names, i); size_t size;
        const char *text = JS_ToCStringLen(ctx, &size, value);
        if (!text) { JS_FreeValue(ctx, value); JS_FreeValue(ctx, names); return -1; }
        item(opaque, text, size); JS_FreeCString(ctx, text); JS_FreeValue(ctx, value);
    }
    JS_FreeValue(ctx, names); return 0;
}
int surf_quickjs_import_pop(void *pointer, uint64_t *id, char *base, char *name) {
    SurfQuickJs *engine = pointer;
    for (SurfImport *entry = engine->imports; entry; entry = entry->next) if (!entry->delivered) {
        *id = entry->id; memcpy(base, entry->base, strlen(entry->base) + 1); memcpy(name, entry->name, strlen(entry->name) + 1);
        entry->delivered = 1; return 1;
    }
    return 0;
}
int surf_quickjs_import_complete(void *pointer, uint64_t id, const char *error) {
    SurfQuickJs *engine = pointer; JSContext *ctx = engine->context;
    JS_UpdateStackTop(engine->runtime);
    SurfImport **link = &engine->imports; while (*link && (*link)->id != id) link = &(*link)->next;
    if (!*link) { JS_ThrowReferenceError(ctx, "module import request expired"); return -1; }
    SurfImport *entry = *link; *link = entry->next;
    JSValue value;
    if (error) { JS_ThrowReferenceError(ctx, "%s", error); value = JS_GetException(ctx); }
    else value = JS_LoadModule(ctx, entry->base, entry->name);
    int reject = error != NULL || JS_IsException(value);
    if (JS_IsException(value)) value = JS_GetException(ctx);
    JSValue result = JS_Call(ctx, reject ? entry->reject : entry->resolve, JS_UNDEFINED, 1, (JSValueConst *)&value);
    JS_FreeValue(ctx, value); JS_FreeValue(ctx, entry->resolve); JS_FreeValue(ctx, entry->reject);
    free(entry->base); free(entry->name); free(entry);
    int status = JS_IsException(result) ? -1 : 0; JS_FreeValue(ctx, result); return status;
}

int surf_quickjs_eval(void *pointer, const char *source, size_t length,
                      const char *origin, int module) {
    SurfQuickJs *engine = pointer;
    JS_UpdateStackTop(engine->runtime);
    JSValue value = JS_Eval(engine->context, source, length, origin,
                           module ? JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY : JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(value)) return -1;
    if (module) {
        JSValue meta = JS_GetImportMeta(engine->context, JS_VALUE_GET_PTR(value));
        if (JS_IsException(meta) || JS_DefinePropertyValueStr(engine->context, meta, "url",
                JS_NewString(engine->context, origin), JS_PROP_C_W_E) < 0) {
            JS_FreeValue(engine->context, meta); JS_FreeValue(engine->context, value); return -1;
        }
        JS_FreeValue(engine->context, meta);
        value = JS_EvalFunction(engine->context, value);
        if (JS_IsException(value)) return -1;
    }
    // Discard the completion value without invoking user-defined coercion.
    JS_FreeValue(engine->context, value);
    return 0;
}

int surf_quickjs_eval_json(void *pointer, const char *source, size_t length,
                           const char *origin, char **output, size_t *output_length) {
    SurfQuickJs *engine = pointer;
    *output = NULL;
    *output_length = 0;
    JS_UpdateStackTop(engine->runtime);
    JSValue value = JS_Eval(engine->context, source, length, origin, JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(value)) return -1;
    JSValue json = JS_JSONStringify(engine->context, value, JS_UNDEFINED, JS_UNDEFINED);
    JS_FreeValue(engine->context, value);
    if (JS_IsException(json)) return -1;
    if (JS_IsUndefined(json)) {
        static const char null_json[] = "null";
        *output = malloc(sizeof(null_json));
        if (!*output) { JS_FreeValue(engine->context, json); return -2; }
        memcpy(*output, null_json, sizeof(null_json));
        *output_length = sizeof(null_json) - 1;
        JS_FreeValue(engine->context, json);
        return 0;
    }
    size_t json_length = 0;
    const char *json_text = JS_ToCStringLen(engine->context, &json_length, json);
    JS_FreeValue(engine->context, json);
    if (!json_text || json_length > 1048576) {
        int status = json_text ? -2 : -1;
        if (json_text) JS_FreeCString(engine->context, json_text);
        return status;
    }
    char *result = malloc(json_length + 1);
    if (!result) { JS_FreeCString(engine->context, json_text); return -2; }
    memcpy(result, json_text, json_length);
    result[json_length] = 0;
    JS_FreeCString(engine->context, json_text);
    *output = result;
    *output_length = json_length;
    return 0;
}

void surf_quickjs_free_json(char *value) {
    free(value);
}

int surf_quickjs_bind_message_handler(void *pointer, const char *global_name) {
    SurfQuickJs *engine = pointer;
    JSContext *context = engine->context;
    JS_UpdateStackTop(engine->runtime);
    JSValue global = JS_GetGlobalObject(context);
    JSValue receiver = JS_GetPropertyStr(context, global, global_name);
    if (JS_IsException(receiver)) { JS_FreeValue(context, global); return -1; }
    if (!JS_IsFunction(context, receiver)) {
        JS_FreeValue(context, receiver);
        JS_FreeValue(context, global);
        JS_ThrowTypeError(context, "message handler must be a function");
        return -1;
    }
    JSAtom atom = JS_NewAtom(context, global_name);
    if (atom == JS_ATOM_NULL) {
        JS_FreeValue(context, receiver);
        JS_FreeValue(context, global);
        return -1;
    }
    int deleted = JS_DeleteProperty(context, global, atom, JS_PROP_THROW);
    JS_FreeAtom(context, atom);
    JS_FreeValue(context, global);
    if (deleted <= 0) {
        JS_FreeValue(context, receiver);
        if (!deleted) JS_ThrowTypeError(context, "message handler global could not be removed");
        return -1;
    }
    // Commit only after validation and global removal; a failed rebind leaves
    // the previous pinned transport intact.
    JS_FreeValue(context, engine->receiver);
    engine->receiver = receiver;
    return 0;
}

int surf_quickjs_dispatch_json(void *pointer, const char *json, size_t length) {
    SurfQuickJs *engine = pointer;
    JSContext *context = engine->context;
    JS_UpdateStackTop(engine->runtime);
    if (JS_IsUndefined(engine->receiver)) {
        JS_ThrowTypeError(context, "message handler is not bound");
        return -1;
    }
    // Parse data directly through the native JSON parser, never as source code.
    JSValue message = JS_ParseJSON(context, json, length, "<host-message>");
    if (JS_IsException(message)) return -1;
    JSValue result = JS_Call(context, engine->receiver, JS_UNDEFINED, 1, &message);
    JS_FreeValue(context, message);
    if (JS_IsException(result)) return -1;
    JS_FreeValue(context, result);
    return 0;
}

int surf_quickjs_pending_job(void *pointer) {
    SurfQuickJs *engine = pointer;
    JSContext *context = engine->context;
    JS_UpdateStackTop(engine->runtime);
    int status = JS_ExecutePendingJob(engine->runtime, &context);
    if (status < 0 && context != engine->context) {
        JSValue exception = JS_GetException(context);
        JS_Throw(engine->context, exception);
    }
    return status;
}

int surf_quickjs_has_pending_jobs(const void *pointer) {
    const SurfQuickJs *engine = pointer;
    return JS_IsJobPending(engine->runtime);
}

void surf_quickjs_discard_exception(void *pointer) {
    SurfQuickJs *engine = pointer;
    JSValue exception = JS_GetException(engine->context);
    JS_FreeValue(engine->context, exception);
}

static void append_text(SurfQuickJs *engine, JSValueConst value) {
    JSContext *context = engine->context;
    size_t length;
    const char *text = JS_ToCStringLen(context, &length, value);
    if (!text) {
        JSValue nested = JS_GetException(context);
        JS_FreeValue(context, nested);
        return;
    }
    size_t used = strlen(engine->error);
    size_t remaining = sizeof(engine->error) - used - 1;
    if (length > remaining) length = remaining;
    memcpy(engine->error + used, text, length);
    engine->error[used + length] = 0;
    JS_FreeCString(context, text);
}

const char *surf_quickjs_exception(void *pointer) {
    SurfQuickJs *engine = pointer;
    JSContext *context = engine->context;
    JS_UpdateStackTop(engine->runtime);
    engine->error[0] = 0;
    JSValue exception = JS_GetException(context);
    append_text(engine, exception);
    if (JS_IsObject(exception)) {
        JSValue stack = JS_GetPropertyStr(context, exception, "stack");
        if (JS_IsException(stack)) {
            JSValue nested = JS_GetException(context);
            JS_FreeValue(context, nested);
        } else if (!JS_IsUndefined(stack)) {
            size_t used = strlen(engine->error);
            if (used < sizeof(engine->error) - 1) {
                engine->error[used] = '\n'; engine->error[used + 1] = 0;
            }
            append_text(engine, stack);
        }
        JS_FreeValue(context, stack);
    }
    JS_FreeValue(context, exception);
    if (!engine->error[0]) {
        static const char fallback[] = "JavaScript exception (message unavailable)";
        // Include the terminator and use the existing TRUEOS memcpy binding.
        memcpy(engine->error, fallback, sizeof(fallback));
    }
    return engine->error;
}
"#;

const FORMATTER: &str = r#"
#include <stdarg.h>
#include <stddef.h>
#include <limits.h>
#define STB_SPRINTF_IMPLEMENTATION
#define STB_SPRINTF_STATIC
#include "stb_sprintf.h"
int surf_quickjs_vsnprintf(char *buffer, size_t count, const char *format, va_list arguments) {
    if (count > INT_MAX || !format || (!buffer && count)) return -1;
    if (!count) buffer = NULL;
    return stbsp_vsnprintf(buffer, (int)count, format, arguments);
}
int surf_quickjs_snprintf(char *buffer, size_t count, const char *format, ...) {
    va_list arguments; va_start(arguments, format);
    int result = surf_quickjs_vsnprintf(buffer, count, format, arguments);
    va_end(arguments); return result;
}
"#;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(target_os, values(\"trueos\"))");
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let source = manifest.join("vendor/quickjs");
    let adapter = out.join("surf_quickjs_adapter.c");
    fs::write(&adapter, ADAPTER).expect("write QuickJS opaque adapter");
    let mut build = cc::Build::new();
    let native_strings = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("trueos")
        || env::var_os("CARGO_FEATURE_NATIVE_STRING_TEST").is_some();
    build
        .include(&source)
        .file(&adapter)
        // Use the same full-pointer representation in host fixtures and TRUEOS.
        // The upstream 47-bit NaN box destroys canonical high-half heap pointers.
        .define("SURF_QUICKJS_FULL_POINTERS", None)
        .define(
            "CONFIG_VERSION",
            Some("\"2833510432045f72915919cef680ba59e5153b16\""),
        )
        .flag_if_supported("-fno-stack-protector")
        .flag_if_supported("-U_FORTIFY_SOURCE")
        .define("_FORTIFY_SOURCE", Some("0"))
        .warnings(false);
    for name in [
        "quickjs.c",
        "libregexp.c",
        "libunicode.c",
        "cutils.c",
        "dtoa.c",
    ] {
        build.file(source.join(name));
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("trueos")
        || env::var_os("CARGO_FEATURE_NATIVE_ALLOCATOR_TEST").is_some()
    {
        // Every engine translation unit and the opaque adapter share one owned
        // allocation format. No pointer enters the kernel's C allocation map.
        build
            .define("SURF_QUICKJS_NATIVE_ALLOC", None)
            .define("malloc", Some("surf_quickjs_native_alloc"))
            .define("calloc", Some("surf_quickjs_native_calloc"))
            .define("realloc", Some("surf_quickjs_native_realloc"))
            .define("free", Some("surf_quickjs_native_free"))
            .define("malloc_usable_size", Some("surf_quickjs_native_alloc_size"));
    }
    if native_strings {
        build.flag("-include").flag(manifest.join("native/strings.h").to_str().unwrap());
        for name in ["memchr", "strchr", "strrchr", "strcmp"] {
            // Do not let C loop/builtin optimization introduce hosted calls
            // after the explicit engine references have been bound locally.
            build.flag_if_supported(format!("-fno-builtin-{name}"));
        }
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("trueos") {
        let formatter = out.join("surf_quickjs_formatter.c");
        fs::write(&formatter, FORMATTER).expect("write private QuickJS formatter");
        build
            .define("SURF_QUICKJS_NATIVE_WAIT", None)
            .define("SURF_QUICKJS_NATIVE_CLOCK", None)
            .include(manifest.join("vendor/stb"))
            .file(formatter)
            .define("snprintf", Some("surf_quickjs_snprintf"))
            .define("vsnprintf", Some("surf_quickjs_vsnprintf"));
        build.flag_if_supported("-mno-red-zone");
    }
    build.compile("surf_quickjs");
    if native_strings {
        let mut strings = cc::Build::new();
        strings.file(manifest.join("native/strings.c"))
            .flag_if_supported("-ffreestanding")
            .flag_if_supported("-fno-builtin")
            .flag_if_supported("-fno-stack-protector");
        if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("trueos") {
            strings.flag_if_supported("-mno-red-zone");
        }
        strings.compile("surf_quickjs_strings");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor/quickjs");
    println!("cargo:rerun-if-changed=vendor/stb");
    println!("cargo:rerun-if-changed=native/strings.c");
    println!("cargo:rerun-if-changed=native/strings.h");
}
