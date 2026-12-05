# oh-my-step

Step Code 的 GPUI 原生桌面端与 Rust ACP Bridge。

## 架构

```text
step-desktop
  │ ACP v1 over stdio
  ▼
step-acp-bridge
  │ Step Code JSONL RPC over stdio
  ▼
step --mode rpc
```

- `crates/step-desktop`：GPUI 桌面客户端，负责窗口、会话、流式消息、工具卡片和权限交互。
- `crates/step-acp-bridge`：Rust ACP Agent，把标准 ACP 请求映射为 Step Code RPC，并管理子进程生命周期。
- `docs/step-code-gpui-desktop-design.md`：完整可行性分析、架构和安全设计。

## 构建

要求：

- Rust 1.88 或更高版本。
- 已安装并可认证的 Step Code CLI。
- Windows 需要 MSVC 构建工具；macOS 需要 Xcode；Linux 需要对应 GPU/窗口系统依赖。

```bash
cargo build --workspace
```

## 运行

```bash
target/debug/step-desktop.exe --workspace .
```

 macOS / Linux：

```bash
target/debug/step-desktop --workspace .
```

可选参数：

- `--bridge <path>`：指定 `step-acp-bridge` 路径。
- `--step-bin <path>`：指定 Step Code 可执行文件。
- `--workspace <path>`：设置初始工作区。

## 当前能力

- 新建和恢复 Step Code 会话。
- 流式显示助手文本和推理过程。
- 展示工具调用状态、输入和输出。
- 批准或拒绝工具权限请求。
- 停止生成和关闭会话。
- 显示 ACP 连接状态和当前会话。

## 验证

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo build --workspace
```

真实 Bridge 冒烟：

```bash
cargo test -p step-desktop real_bridge_session_smoke -- --ignored --nocapture
```

## 路线

MVP 之后计划补齐：

- Markdown 与 Diff 渲染。
- 模型和推理强度选择。
- 会话历史回放。
- 自动重连。
- 安装包、签名和自动升级。
- 更多 ACP 能力与高级 Step Code 功能。

## 许可证

MIT。
