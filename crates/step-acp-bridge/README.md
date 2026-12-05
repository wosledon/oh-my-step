# step-acp-bridge

Rust implementation of an Agent Client Protocol (ACP) v1 agent for the Step Code RPC runtime.

```text
GPUI / ACP Client
  │ ACP v1 JSON-RPC over stdio
  ▼
step-acp-bridge
  │ Step Code JSONL RPC over stdio
  ▼
step --mode rpc
```

## Build

```bash
cargo build --workspace
```

The binary is written to `target/debug/step-acp-bridge` (`step-acp-bridge.exe` on Windows).

## Run

```bash
target/debug/step-acp-bridge --step-bin step
```

Optional arguments:

- `--step-bin <path>`: Step Code executable path.
- `--step-arg <arg>`: Extra argument forwarded to every `step --mode rpc` process. Can be repeated.

The bridge speaks ACP on stdin/stdout. Diagnostics go to stderr and must not be forwarded into the ACP stream.

## Supported ACP methods

- `initialize`
- `session/new`
- `session/load`
- `session/prompt`
- `session/cancel`
- `session/close`

## Mapped behavior

- Assistant text deltas → `agent_message_chunk`
- Thinking deltas → `agent_thought_chunk`
- Tool lifecycle → `tool_call` / `tool_call_update`
- `confirm` and `select` extension UI requests → `session/request_permission`
- `input` and `editor` extension UI requests → cancelled in the MVP
- `agent_settled` → ACP prompt response

Each ACP session owns a persistent Step Code RPC child process. Closing the session aborts and terminates that child.

## Security defaults

The bridge always starts Step Code with:

```text
--approval-mode confirm
--non-interactive-approval deny
--include-live-events
```

It does not read or print Step Code credentials. API keys should not be passed through `--step-arg`.

## Validation

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo build --workspace
```

A real ACP smoke test was also completed against `step 1.0.2` covering `initialize`, `session/new`, and `session/close`.

## Current limitations

- No ACP terminal methods.
- No ACP filesystem methods.
- No `session/list`.
- No model or thinking-level configuration options yet.
- No full session history replay on `session/load`.
- No ACP v2 support; v1 is the current stable ACP protocol version.
