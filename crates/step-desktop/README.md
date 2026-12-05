# step-desktop

GPUI desktop client for Step Code. The desktop app speaks ACP v1 to `step-acp-bridge`, which drives the Step Code RPC runtime.

```text
step-desktop → ACP stdio → step-acp-bridge → Step RPC stdio → step --mode rpc
```

## Build

```bash
cargo build -p step-acp-bridge -p step-desktop
```

## Run

```bash
target/debug/step-desktop.exe --workspace .
```

Arguments:

- `--workspace <path>`: Initial workspace path.
- `--bridge <path>`: Path to `step-acp-bridge`.
- `--step-bin <path>`: Step Code executable, defaults to `step` or `STEP_BIN`.

The app looks for `step-acp-bridge` next to its own executable first, then falls back to `target/debug`.

## Implemented

- GPUI window with dark theme and responsive three-area layout.
- Workspace path input and new session creation.
- Session restore by session ID.
- Streaming assistant text and thought chunks.
- Tool call cards with status, input and output.
- ACP permission requests with allow/deny actions.
- Stop generation and close session.
- ACP connection status and session status.

## Validation

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo build --workspace
```

Real Bridge smoke test:

```bash
cargo test -p step-desktop real_bridge_session_smoke -- --ignored --nocapture
```

## Current limitations

- No Markdown rendering or syntax-highlighted Diff view yet.
- No model or thinking-level selector.
- No session history replay on restore.
- No ACP terminal or filesystem methods.
- No automatic reconnect after the Bridge process exits.
- No installer or auto-updater yet.
