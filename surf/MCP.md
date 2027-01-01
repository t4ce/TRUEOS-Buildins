# Per-instance browser MCP

Every browser-capable Surf instance serves an ordinary MCP Streamable HTTP
endpoint at `http://127.0.0.1:<port>/mcp`. The port is assigned by the kernel as
`43000 + VM ID`. The Matrix slot and lifetime identify the public browser
instance; the VM ID selects its private transport endpoint. A replacement VM
that reuses an ID loses the old authority when the old launch lifetime ends.

The endpoint is not a global browser service and does not accept an instance
selector from a client. One MCP service is bound to one Surf realm. The
kernel permits only:

- the Surf buildin to listen on its assigned instance port;
- Codex to connect to ports in the Surf range on loopback; and
- a connection from Codex to Surf when both processes have the same launch
  principal and the target port names the Surf VM that owns the connection.
  A signed-in principal includes its account; the default unauthenticated
  desktop path matches other anonymous launches in that desktop session.

`vFile:surf-mcp/list` is readable only by a Codex process of the same principal. It
reports active Surf instances as `{name,url,matrix_slot,lifetime,vm_slot}`.
Codex checks this list when refreshing its runtime for a turn. A newly opened
Surf therefore becomes an MCP server on the next turn; closing it removes the
server and closes the old connection.

## Tools

- `browser_state` reads URL, loading state, render generation, Matrix slot, and
  VM slot.
- `browser_snapshot` returns bounded elements, stable selectors, attributes,
  live text, and truncation state.
- `browser_text` reads the body or one selected element.
- `browser_navigate` starts an HTTPS navigation through Surf's existing fetch
  path.
- `browser_eval` evaluates one synchronous expression in the page's existing
  QuickJS realm and returns its JSON value.
- `browser_fill` sets an input/textarea/select value attribute and dispatches
  real `input` and `change` events.
- `browser_click` dispatches a real bubbling click and handles Surf's basic
  anchor and submit-button defaults.
- `browser_submit` reads a form's resolved action, method, enctype, and fields,
  then runs a basic `GET` submission.

Native calls are JSON data. Selectors, values, and JavaScript expressions do
not get interpolated as host syntax. Page JavaScript and MCP expressions share
the same live DOM and realm, so script handlers can observe MCP changes and
MCP evaluation can observe script state. MCP remains available after page
JavaScript exhausts its allowance.

DOM changes stay in the live JavaScript document. They do not automatically
request another native layout or repaint the published Surf frame. `submit`
currently supports HTML `GET` forms; `POST` is reported as unsupported rather
than approximated as a GET request. Additional form encodings and HTML form
history behavior need explicit transport and navigation semantics first.
