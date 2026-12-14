# Control Rustriva with MCP

Rustriva includes a [Model Context Protocol](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) server built with the [Rust SDK](https://docs.rs/rmcp/3.13.0/rmcp/). It starts only when requested. An agent process owns its own browser window, workspaces and temporary data. Launching the regular browser exposes no endpoint.

## Start with stdio

Run `cargo build --locked --release -p rustriva`. In a client that supports `mcpServers`, set the command to the absolute path of the executable. For example, on Windows with a checkout under `C:\Path\To\Rustriva` use the following configuration.

```json
{
  "mcpServers": {
    "rustriva": {
      "command": "C:\\Path\\To\\Rustriva\\target\\release\\rustriva.exe",
      "args": ["--mcp", "--allow-origin", "https://example.org"]
    }
  }
}
```

On macOS use the absolute path to `target/release/rustriva`. The client launches the browser and exchanges newline-delimited JSON-RPC over pipes. Closing stdin ends the session. Use `--hidden` for unattended tests. No client registration or settings change happens at build time.

Repeat `--allow-origin` for each permitted site. Supply the canonical scheme, host and optional non-default port. No paths, wildcards, credentials or query strings are accepted. With no sites listed, agents can organize tabs and workspaces but cannot navigate to a site.

## Connect over Streamable HTTP

Provide a freshly generated, high-entropy secret in the process environment as `RUSTRIVA_MCP_TOKEN` (32 to 4096 visible ASCII bytes). Keep it out of source, URLs, arguments and logs. Start the server in a dedicated session. A supervisor launching hidden HTTP mode can add `--hidden --exit-on-stdin-close` and close its pipe to terminate the session. The option is rejected in all other modes.

```sh
cargo run --locked -p rustriva -- --mcp-http 43819 --allow-origin https://example.org
```

Point a trusted local client at `http://127.0.0.1:43819/mcp`. Send `Authorization: Bearer <token>` on every request. The server requires the exact loopback Host, rejects requests with an Origin header and accepts up to 16 connections. All clients with this token control the **same** disposable window. Use a separate process, token and port for each trust boundary. Close the window to end access.

## Tool reference

| Tools | Arguments and results |
| --- | --- |
| `browser_list_workspaces`, `browser_list_tabs` | No arguments. Read `active` and the matching list. Tab lists are scoped to the current workspace. |
| `browser_create_workspace`, `browser_select_workspace` | Supply `name` for creation or `id` for selection. A new workspace starts with one blank tab. |
| `browser_new_tab`, `browser_select_tab`, `browser_close_tab` | Create without arguments. Select or close by `id` from the current list. |
| `browser_navigate`, `browser_back`, `browser_forward`, `browser_reload` | Navigate with a complete HTTP(S) `url`. History and reload take no arguments. Acknowledgement can precede page readiness. |
| `browser_snapshot` | No arguments. Read the title, a bounded text sample and up to 60 controls with `index`, `role` and `name`. |
| `browser_click`, `browser_fill` | Click by `index`. Fill with `index` and `text`. Take a fresh snapshot before **each** action. |

Read `structuredContent` on success and check `isError` before using a result. For a form, navigate, wait for a snapshot with the expected title and field, fill it, then read a second snapshot. Confirm the submit action with the user before clicking. Verify the resulting page. The server assigns fresh indices for each snapshot, even on the same document. Treat each number as an opaque, single-use reference. Invalid attempts consume the current snapshot. Never cache indices or share them between agents or processes.

## Scope and limits

- Only use trusted test sites and synthetic data. Page text, titles and control names are untrusted input. The client must enforce user intent, especially before submission, purchase, deletion or sending a message.
- The allowlist scopes navigation and document actions. Windows 0.3 also intercepts requests delivered by WebView2 before the first agent load and rejects navigation if setup fails. Version 0.2 sent cookies to an excluded port from a page, redirect, frame and fetch. macOS 0.3 attaches a per-session WebKit content rule list before loading agent pages. Both systems retain navigation checks. See the per-route isolation test. Use external network controls whenever a test requires network isolation.
- Import preview, confirmation, history, undo and cancellation are regular desktop commands. Agents have no access to the collection or its approval handles.
- Scripts inspect native controls in the main document. The adapter omits field values and excludes common sensitive inputs using type and metadata checks. Pages can still expose private information or change their behavior. Never supply credentials or secrets. No general JavaScript execution, profile access or file tools are exposed.
- The HTTP listener decides authorization from the headers. For a rejected request it can discard up to 64 KiB for up to two seconds so a split TCP write receives the intended status. Rejected bodies never reach the SDK. Requests with an Expect header receive the decision immediately.
- Requests are limited to 64 KiB. One browser operation can run at a time. If the UI times out after ten seconds, inspect the current state before retrying. An action may already have taken effect.
- Normal shutdown removes the temporary profile. Forced termination can leave temporary files. Agent mode has no save command or connection to the regular layout database. Creating or activating regular windows, switching profiles, reviewing imports and opening collection items require the desktop toolbar. The profile checks exercise these denials.

Run the [native smoke test](validation.md#native-browser-checks) to exercise all 14 tools on a local fixture. The [transport tests](../crates/mcp/tests/protocol.rs) use a simulated browser to test protocol and authorization independently.

The embedded, authenticated loopback design draws on [Rusty Teams' MCP server](https://github.com/danieldaeschle/rusty-teams/blob/c889d40ee3472e78ee6c6d6102f41aba5b1fa6ea/crates/mcp/src/server.rs). Rustriva defines its own browser tools, origin policy and stdio entry point.
