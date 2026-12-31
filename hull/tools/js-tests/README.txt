Host fixtures compile Hull's production script extractor and JavaScript actor,
using a minimal trueos facade over the repository's Tokio and the native
hull-quickjs engine, minimal DOM gateway and shared selector matcher. They do not
include a network client, the qjs-web-lab copy, or kernel UI services. Input adapter fixtures
use the actual Winit TRUEOS/core record types; they never create a window.

URL fixtures run production URL/URLSearchParams globals over Hull's existing Rust
parser, including console-only realms, live query updates, Unicode/IDNA, invalid
inputs, callbacks/iterators and dynamic modules using import.meta.url. 153 cases
execute the pinned original core-js URL fallback as a comparison oracle:
  node tools/url_oracle.mjs
Run it from this directory; --write regenerates after reviewed changes. No npm
install or live request is involved. Rust consumes the recorded expectations.

Actor startup and replace_page remain inactive. begin_page admits the parsed
document's scripts with one 250 ms active execution allowance and a 250 ms
initial wall window. Resource-enabled pages exclude bounded resource waiting
from that window (up to 5 seconds total). Initialization fixtures check real rp5 mutations, frozen
render snapshots, faults, navigation reset, infinite sources and microtask
chains. Other fixtures call Runtime::run explicitly to isolate execution paths.

document.currentScript is the actual rp5 script wrapper during synchronous classic
script evaluation. It is null in modules, Promise jobs and pasted code, and is
cleared on exceptions/syntax failures. Fixtures cover parent/identity, calling a
function defined by another script, and detaching the currently running script.

Fixtures cover explicit script/Promise ordering, per-poll work admission,
navigation isolation, native syntax errors, metadata-only JSON/data skips,
external-source metadata without downloads, missing host capabilities, and a
bounded infinite-script interrupt followed by continued engine use.

Run outside the repository's Blueprint Cargo configuration:
  cd /tmp
  CARGO_TARGET_DIR=/home/t4ce/Repositories/TRUEOS/tgt/hull-js-tests cargo test --manifest-path /home/t4ce/Repositories/TRUEOS-Buildins/hull/tools/js-tests/Cargo.toml

Input fixtures exercise production Winit-to-JSON adaptation and the actor's
bounded data queue. They cover native pointer identities/button chords, Unicode
keyboard data/modifiers/raw bytes, loss/reset ordering, IME byte ranges, no
duplicate standard pointer delivery, immutable payloads/snapshots, callback
ordering and Promise jobs, listener errors/once/removal, inactive input discard,
navigation epoch isolation, oversized-input rejection, and queue overflow reset.
Input-only fixtures use inert staging without a DOM. Initialization fixtures
connect the actual minimal DOM, but never create a window or trigger a redraw.

Resource fixtures explicitly enable the production loader against deterministic
in-memory tickets. They cover esm.sh/jsDelivr fallback, failed primary dependency
graphs, computed/nested import(), cycles/live bindings/top-level await, import
maps, external ordering, one fetch with per-element classic execution, shared
module execution, delayed downloads, navigation cancellation, error diagnostics,
late imports without redraw and URL/count/byte limits. No sockets are opened.

Console fixtures cover explicit pasted execution without requesting collected
scripts, shared page globals, Promise ordering, callback logs, navigation reset,
paste queue/byte limits, console overflow and error recovery. Base64 fixtures
check byte-string round trips, whitespace/padding, coercion and invalid input.
Native engine integration tests additionally cover bounded UTF-8 console text,
basic formatting/assertions, interrupted conversions and monotonic time reads.
Native host/budget fixtures check cumulative time across sources/jobs/callbacks,
idle exclusion, bounded JSON transport, host errors and exhausted-budget refusal.

Window fixtures use the production Viewport and native engine/DOM gateway to
check global identity, content dimensions with chrome subtraction, live resize
updates, replaceable attributes, navigation isolation and the absence of guessed
DPI/focus/browser services. DOM-only staging without a window producer stays
without window globals. Host fixtures do not create a kernel-backed Winit window.

DOM-backed realms also install the admitted native rjqry subset as $/jQuery.
Node/Document wrappers implement EventTarget with Event/CustomEvent, capture,
target/bubble dispatch, cancellation, once/passive and listener objects. The
actor fires readystatechange/DOMContentLoaded after source/job completion; ready
callbacks and their jobs precede the first frozen render snapshot. Native Winit
resize/focus/blur records also dispatch on the window. Raw keyboard/pointer
records retain hullInput while the parallel DOM bridge translates pointer,
focus, keyboard and wheel records into trusted events.
AbortSignal options, HTML on* attributes, automatic window load/complete and
specialized keyboard/pointer event interfaces are not claimed by this admission.
jquery_tests execute the production JS binding and Rust adapter against the same
rp5 arena. They cover identity and mutable collection indices, stacks/traversal,
native text/attribute/class changes, guest callbacks, tagged param values,
prototype toJSON isolation, shared DOM quotas, noConflict and fresh realms.
jquery_event_bridge_tests additionally exercise direct on/off/one, mousemove and
keypress aliases, per-handler data, snapshot/reentrant removal, false returns,
DOM ready and actual Winit window lifecycle forwarding. Callback dispatch uses
the existing DOM EventTarget; it is not a second native EventHub dispatcher.
dom_tag_collection_tests check Document/Element getElementsByTagName backed by
rp5, live HTMLCollection updates, HTML/foreign case rules, indexed/named access,
argument conversion and resource limits. Tag names are not parsed as CSS syntax.
dom_mutation_tests cover real detached node creation and link reflection, page
URL/base resolution, moving/inserting/removing nodes and fragments, rejected
cycles/document hierarchy without partial edits, and shared allocation quotas.
The sandbox additionally checks that a JS-created stylesheet changes the first
SVG snapshot, without fabricating a link load event.
Ready/HTML creation/seeded selectors and the rest of jQuery remain unadmitted;
rjqry/README.md describes the exact surface and cooperative native batch limits.

Input throughput regressions admit at most 32 messages per worker step and verify a
97-message FIFO burst spans at least four worker batches, with Promise jobs between
callbacks. Separate fixtures cover two initialization-time queue overflows
without losing accumulated reset counts, a page overriding Object.isFrozen,
and native keyboard records preceding translated modifier-state callbacks.

Timer fixtures cover actor-owned setTimeout/clearTimeout deadlines, callback
arguments/context, cancellation, Promise checkpoints, navigation isolation,
future timers leaving the frozen snapshot untouched, queue quotas and interrupts.
The native engine alone and direct DOM-only fixtures do not install timers;
the production page actor supplies the scheduling state.

Video fixtures execute the production one-slot URL handoff over a mocked native
ABI. They cover relative video/source URLs, coalescing multiple elements, play
promises waiting for first-frame confirmation, failure/supersession, navigation
isolation and no native close when Hull is dropped. No media is downloaded.

Inline CSS fixtures use Lightning CSS and the production style attribute. They
check last-write-wins field updates, camel-case aliases, shorthands, custom
properties, cssText/attribute/jQuery replacements, invalid values/priorities,
quota rejection and navigation reset. Sandbox fixtures
check that the accepted style reaches the first diagnostic SVG.

Window geometry fixtures query computed style, layout-aware innerText,
target-specific scroll extents and post-initial document publication. Fetch
fixtures use the asynchronous network-ticket facade to check same-origin GET,
JSON POST, response consumption, origin rejection and ticket teardown.

Both timeout and interval pairs share native actor deadlines, IDs and cancellation.
Interval fixtures verify automatic repeat/rearm, callback arguments/context,
Promise checkpoints, cross-kind clears and recovery after a callback exception.
Queue fixtures verify bounded pending slots and no rearm after cancellation.
Native-worker fixtures verify progress without UI polling and cooperative exit.
UI report drains may contain several worker steps; tests await results and use
delayed resource tickets where deterministic queue pressure is required.
