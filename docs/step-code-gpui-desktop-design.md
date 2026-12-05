# 基于 Step Code CLI 的 GPUI 桌面端设计

- 日期：2026-12-05
- 状态：架构草案 + Rust ACP Bridge MVP
- 目标平台：Windows / macOS / Linux，首发平台待定
- 结论：**可行，推荐采用「GPUI 原生桌面壳 + Rust ACP Bridge + Step Code RPC 子进程」**

## 1. 结论摘要

可以基于 Step Code CLI 实现 GPUI 桌面端，但应把桌面端定位为 **Agent 的图形客户端**，而不是重新实现 Agent 循环。

推荐方案：

1. 使用 Rust + GPUI 构建窗口、对话、工具调用、Diff、审批和会话界面。
2. GPUI 作为 ACP Client，通过 stdio 连接 Rust 实现的 `step-acp-bridge`。
3. Bridge 为每个 ACP 会话启动持久化的 `step --mode rpc` 子进程。
4. 复用 Step Code 已有的模型、工具、权限、会话、MCP、Skills 和插件能力。
5. 通过 ACP 隔离桌面端与 Step Code RPC，后续可以替换或增加其他 Agent。

不推荐：

- 解析或录制 TUI 的 ANSI 输出。
- 每条消息都执行一次 `step -p`。
- 把 GPUI 界面直接嵌入官方 Electron 壳。
- 在桌面端复制一套与 CLI 不一致的 Agent 执行逻辑。

主要风险不在“能否通信”，而在：

- GPUI 仍是 pre-1.0，API 和生态成熟度需要控制。
- Step Code RPC 协议会随 CLI 演进，需要版本固定和契约测试。
- 权限默认值和平台行为必须显式验证，不能依赖 CLI 的隐式配置。
- Windows 版 Step Code 仍处于 beta，官方更推荐 WSL；首发平台需要提前决策。
- Markdown、Diff、虚拟列表、输入法、无障碍和安装升级需要额外建设。

**适用建议：** 如果团队熟悉 Rust，并且目标是长期维护、低内存、原生渲染的桌面产品，GPUI 值得投入。如果目标是最快验证交互或最大化复用现有 Web UI，Tauri/Electron 的风险更低。

## 2. 已确认的事实

### 2.1 Step Code 提供嵌入式 RPC 模式

Step Code 官方文档定义了 `step --mode rpc`：

- 命令通过 stdin 发送，一行一个 JSON 对象。
- 响应和事件通过 stdout 返回，一行一个 JSON 对象。
- 记录分隔符只能是 LF；可以兼容行尾 CR，但不能按 Unicode 行分隔符切分。
- 命令支持 `id`，响应会回传相同 `id`。
- `prompt` 响应只表示消息被接受、排队或处理，不代表本轮完成。
- `agent_settled` 才表示自动重试、压缩重试和排队续跑都已结束。
- `message_update` 和 `tool_execution_update` 需要 `--include-live-events`。
- `message_end.message` 是权威快照；流式 delta 需要客户端自行组装。
- 扩展 UI 通过 `extension_ui_request` / `extension_ui_response` 交互。

本次评估使用本机 `step 1.0.2` 做了最小冒烟验证：

```text
step --mode rpc --no-session --no-tools --approval-mode confirm --include-live-events
```

发送 `get_state` 后成功返回会话状态，权限状态显示 `Mode: Ask`。同时确认：

- 命令响应之前会先出现 `entry_appended` 和 `extension_ui_request` 事件。
- 客户端不能假设 stdout 的第一行就是命令响应。
- 未知或新增事件类型必须能够被安全忽略或降级处理。

### 2.2 GPUI 支持三大桌面平台

GPUI 官方 README 明确说明：

- macOS 使用 Metal，文字栅格化需要 `font-kit`。
- Linux 至少启用 `wayland` 或 `x11` 之一。
- Windows 使用 Win32 和 DirectWrite，不需要额外 feature。
- GPUI 仍处于 active development 和 pre-1.0 阶段，版本间可能出现破坏性变化。
- GPUI 是 UI 框架，不等于完整的组件库、安装器、升级器或应用平台。

GPUI 的 `gpui` crate 标注为 Apache-2.0，Step Code 主项目为 MIT，许可证层面可以组合使用；打包时仍需保留第三方依赖的 NOTICE 和许可证。

### 2.3 已有可参考实现

本次评估时，工作区旁已有 `step-code-ui`：

- React Web UI 通过 ACP over WebSocket 连接本地桥接。
- 桥接层把 ACP 调用映射为 `step --mode rpc` 命令。
- 已处理流式消息、工具调用、Diff、审批、模型、会话和队列。
- `desktop-mount` 文档记录官方桌面壳使用 Electron，并定义了 server entry 契约。

这些代码可以作为 **协议语义和状态机参考**，但不应成为 GPUI 桌面端的运行依赖。尤其是 `desktop-mount` 依赖 Electron 壳和 Web 静态资源，不代表 GPUI 方案。

### 2.4 官方 Rust ACP SDK 与已落地 Bridge

ACP 官方提供 Rust SDK `agent-client-protocol`，当前评估版本为 5.6.1：

- Apache-2.0 许可证。
- 要求 Rust 1.88 或更高版本。
- 提供 Agent、Client、Proxy、stdio、进程和 HTTP/WebSocket 等能力。
- 稳定协议版本为 ACP v1；v2 仍是 draft/unstable。

本仓库已新增最小 Rust Bridge：`crates/step-acp-bridge`。它：

- 使用官方 Rust SDK 提供 ACP v1 stdio Agent。
- 为每个 ACP 会话启动一个持久 `step --mode rpc` 子进程。
- 支持 `initialize`、`session/new`、`session/load`、`session/prompt`、`session/cancel`、`session/close`。
- 映射流式文本、推理、工具调用和工具结果。
- 将 `confirm` / `select` 扩展 UI 请求映射为 ACP 权限请求。
- 默认使用 `confirm`，无 UI 时使用 `deny`。

验证结果：`cargo fmt --check`、`cargo test --workspace`（3 个测试）和 `cargo build --workspace` 均通过；真实 `step 1.0.2` 的 ACP `initialize`、`session/new`、`session/close` 冒烟成功。

### 2.5 GPUI 桌面端已落地

本仓库已新增 `crates/step-desktop`：

- 使用 `gpui-kit 0.12` 构建 GPUI 窗口和组件。
- 通过官方 ACP Rust SDK 连接 `step-acp-bridge`。
- 支持工作区输入、新建会话和按会话 ID 恢复。
- 支持流式文本、推理、工具调用卡片和权限审批。
- 支持停止生成、关闭会话和重新创建会话。
- 桌面端与 ACP 服务通过命令/事件 channel 解耦。

验证结果：`cargo check`、`cargo build`、`cargo test`、`cargo clippy -- -D warnings` 均通过；真实 ACP 会话冒烟通过；Windows 窗口已启动并完成截图检查。

## 3. 目标与非目标

### 3.1 MVP 目标

- 选择或切换工作区。
- 检测 Step Code CLI 安装与认证状态。
- 新建、恢复和切换会话。
- 流式展示助手文本、推理过程和工具调用。
- 展示工具参数、输出、错误和文件位置。
- 支持工具审批、拒绝和取消。
- 支持停止生成、排队消息和继续对话。
- 支持模型与推理强度切换。
- 展示上下文用量、费用和运行状态。
- 默认安全权限模式，完整记录关键错误。
- 至少在一个目标平台完成可安装包。

### 3.2 非目标

MVP 明确不做：

- 完整 IDE、代码编辑器、调试器和 Git 客户端。
- 内置浏览器或完整终端模拟器。
- 远程多人协作、服务端多租户或 Web 版。
- 自研模型 Provider 或替代 Step Code 的 Agent 循环。
- 完整插件市场。
- 与 CLI 会话文件竞争写入的第二套会话存储。
- 在 MVP 中支持所有平台的所有高级能力。

## 4. 方案对比

| 方案 | 优点 | 缺点 | 结论 |
| --- | --- | --- | --- |
| GPUI + Rust ACP Bridge + Step RPC | 原生 Rust；无 Node/HTTP；ACP 标准化；可替换 Agent；协议边界清晰 | 需要维护 ACP→Step RPC 适配 | **推荐** |
| GPUI + 直接 Step RPC | 路径最短；无需 ACP 转换 | 桌面端与 Step Code 强耦合；后续扩展其他 Agent 成本高 | 作为底层备选 |
| GPUI + 现有 TypeScript ACP Bridge | 复用现有 Web UI 桥接；最快做出功能原型 | 依赖 Node、WebSocket、令牌和额外进程 | 仅适合临时验证 |
| GPUI + 解析 TUI 输出 | 看似接入快 | ANSI、重绘、终端尺寸、交互命令脆弱；无法稳定获取结构化事件 | 不推荐 |
| Electron/Tauri + Web UI | 开发生态成熟；可大量复用现有 React 代码 | 不符合纯 GPUI 方向；Tauri 仍有 WebView 平台差异 | 作为备选产品方案 |

推荐采用 **B 路线**：GPUI 作为 ACP Client，连接本仓库的 Rust `step-acp-bridge`，再由 Bridge 驱动 Step Code RPC。这样既保留原生 Rust 交付，又获得 ACP 的标准化和可扩展性。

## 5. 推荐架构

```text
┌──────────────────────────────────────────────────────────────┐
│ GPUI Desktop Application                                      │
│                                                              │
│  ┌────────────────────┐  ┌─────────────────────────────────┐  │
│  │ Workspace / Session│  │ Conversation / Tools / Diff     │  │
│  │ Navigation         │  │ Inspector / Permission Dialog   │  │
│  └─────────┬──────────┘  └────────────────┬────────────────┘  │
│            │ GPUI Entity / Action         │                   │
│            └──────────────┬───────────────┘                   │
│                           ▼                                   │
│                  ┌─────────────────┐                          │
│                  │ Application State│                         │
│                  │ Reducer / Store  │                         │
│                  └─────────┬───────┘                          │
│                            │ ACP Client                       │
└────────────────────────────┼─────────────────────────────────┘
                             │ ACP v1 JSON-RPC over stdio
                    ┌────────▼─────────┐
                    │ step-acp-bridge  │
                    │ Rust ACP Agent   │
                    └────────┬─────────┘
                             │ Step JSONL RPC over stdio
                    ┌────────▼─────────┐
                    │ step --mode rpc │
                    │ persistent child│
                    └────────┬─────────┘
                             │
          ┌──────────────────┼───────────────────┐
          ▼                  ▼                   ▼
     Models / LLM      Tools / Shell      Sessions / MCP /
     Providers         Permissions        Skills / Plugins
```

### 5.1 进程模型

- GPUI 启动一个 `step-acp-bridge` 进程，并通过 ACP stdio 通信。
- Bridge 为每个 ACP 会话启动一个持久 `step --mode rpc` 子进程。
- MVP 先串行化同一工作区的会话切换，避免并发写文件。
- 每个 Step RPC 进程只绑定一个 `cwd`，会话文件仍由 Step Code 管理。
- Bridge 的 UI I/O 和 Step RPC I/O 均放在独立异步任务中。
- 通过有界 channel 转发事件，避免流式输出撑爆内存。
- `session/close` 会发送 abort、终止子进程并清理会话映射。
- 进程退出时拒绝所有 pending 请求，并把界面切换到可恢复的错误状态。

Rust Bridge 不依赖 Node.js；StepPage、部分 MCP 和插件仍可能要求单独安装 Node.js 及其依赖。

### 5.2 `AgentPort` 抽象

桌面端只依赖 ACP 或统一 `AgentPort`，不直接依赖 Step RPC 字段：

```rust
trait AgentPort {
    async fn start(&mut self, config: AgentConfig) -> Result<()>;
    async fn prompt(&mut self, input: PromptInput) -> Result<RequestId>;
    async fn abort(&mut self) -> Result<()>;
    async fn new_session(&mut self) -> Result<()>;
    async fn switch_session(&mut self, path: PathBuf) -> Result<()>;
    async fn set_model(&mut self, model: ModelId) -> Result<()>;
    async fn set_thinking(&mut self, level: ThinkingLevel) -> Result<()>;
    async fn respond_permission(&mut self, response: PermissionResponse) -> Result<()>;
    async fn events(&mut self) -> &mut EventStream;
}
```

实现：

- `AcpBridgeBackend`：启动 `step-acp-bridge`，作为 ACP Client 通信。
- `DirectAcpBackend`：连接任何原生支持 ACP 的 Agent。
- `FakeBackend`：用于 UI 和状态机测试。
- `StepRpcBackend`：仅作为底层备选，不再推荐给桌面端直接使用。

### 5.3 事件模型

桌面端接收 ACP `session/update`，Bridge 在内部把 Step RPC 事件转换为 ACP 更新：

```text
Step RPC event
  → step-acp-bridge
  → ACP session/update
  → AcpClient
  → AgentEvent
  → SessionReducer
  → GPUI Entity
  → View
```

建议的领域事件：

- `ConnectionStarted` / `ConnectionLost`
- `SessionLoaded` / `SessionSwitched`
- `MessageStarted` / `MessageDelta` / `MessageCompleted`
- `ToolStarted` / `ToolProgress` / `ToolCompleted`
- `PermissionRequested`
- `QueueChanged`
- `CompactionStarted` / `CompactionCompleted`
- `RetryScheduled` / `RetryFinished`
- `AgentSettled`
- `ExtensionStatusChanged`

协议层必须保留原始 `type` 和必要元数据，便于排查新版本事件，但不能把原始 payload 无上限写入日志。

## 6. 目录与模块设计

建议从 Cargo workspace 开始，避免把所有逻辑塞进 GPUI 视图：

```text
Cargo.toml
Cargo.lock
crates/
  step-desktop/        # GPUI 桌面端、ACP 客户端服务、会话与消息 UI
  app/                 # 启动、窗口、菜单、托盘、升级、生命周期
  domain/              # Session、Message、ToolCall、Permission 等领域模型
  step-acp-bridge/     # ACP v1 Agent、Step RPC 子进程、事件与权限映射
  agent-contract/      # AgentPort、AgentEvent、后端通用类型
  state/               # 纯 reducer、状态机、持久化缓存
  ui/                  # GPUI 视图、组件、主题、快捷键
  platform/            # 文件对话框、通知、剪贴板、单实例、打包辅助
  fixtures/            # 协议样例与假后端
tests/
  rpc_contract/        # 真实 CLI 契约测试
  app_e2e/             # 桌面端端到端测试
assets/
  icons/
  fonts/
```

依赖方向：

```text
app → ui → state → agent-contract
app → step-acp-bridge（独立进程）
```

`domain` 和 `state` 不依赖 GPUI，才能使用普通 Rust 测试。`step-acp-bridge` 不依赖 UI，才能独立做 ACP/Step RPC 契约测试。

### 6.1 GPUI 组件策略

GPUI 提供渲染、布局、实体、动作、焦点和异步执行器，但不提供成熟的聊天产品组件。建议：

- 基础布局、导航、消息气泡、工具卡片自行实现，保持产品一致性。
- 输入框、按钮、弹层、列表等通用组件评估 `gpui-component` / `gpui-kit`。
- Markdown、代码高亮和 Diff 先做最小可用版本，不一开始追求完整 IDE 体验。
- 长会话使用虚拟列表，只渲染可见消息。
- 固定 GPUI 版本或提交，不使用浮动版本作为发布基线。

## 7. 核心流程设计

### 7.1 启动与 CLI 发现

启动顺序：

1. 读取用户配置中的 Step Code 路径。
2. 检查 PATH。
3. 检查默认安装位置 `~/.stepcode/bin/step` 或 `step.exe`。
4. 如果产品选择捆绑 CLI，则使用应用资源目录中的版本。
5. 执行 `step --version` 和 `step --help`，记录能力信息。
6. 检查认证状态；不在 UI 或日志中输出密钥。
7. 启动 `step-acp-bridge --step-bin <path>`，通过 ACP `initialize` 等待就绪。

Bridge 内部使用以下参数启动 Step RPC：

```text
step --mode rpc
  --cwd <workspace>
  --approval-mode confirm
  --non-interactive-approval deny
  --include-live-events
  [--session <id-or-path>]
  [--model <provider/model>]
  [--thinking <level>]
  [--plan-review-surface]
```

注意：

- API Key 不放在命令行参数中，优先继承环境或使用 CLI 已完成登录的凭据。
- 不读取、复制或打印 `~/.stepcode/auth.json`。
- 如果 UI 无法显示审批，必须使用 `deny`，不能自动降级为 `allow`。
- `--plan-review-surface` 只在桌面端确实实现计划审批界面时启用。

### 7.2 Bridge JSONL 协议层

`step-acp-bridge` 内部需要实现：

- UTF-8 流式解码，正确处理跨 chunk 的多字节字符。
- 只按 LF 切分记录，兼容行尾 CR。
- 每行解析为 `serde_json::Value`，再按 `type` 分发。
- 为每个命令生成唯一 `id`，维护 pending map。
- 命令超时只结束客户端等待，不必然意味着远端操作失败。
- stdout 只承载协议；stderr 单独收集并脱敏。
- 未知事件类型保留计数和原始类型名，不导致进程崩溃。
- 单条消息设置大小上限；超限时进入截断或错误恢复流程。

不能把命令响应和事件混为一个“第一行返回值”。本机冒烟测试已经证明启动事件会先于响应到达。

### 7.3 发送消息与流式渲染

1. UI 创建本地用户消息并立即显示。
2. 调用 `prompt`，携带文本和可选图片。
3. 收到 `prompt` 成功响应后标记为“已接受”。
4. 监听 `agent_start`、`turn_start`、`message_start`。
5. 根据 `message_update.assistantMessageEvent` 按 `contentIndex` 组装文本、推理和工具调用。
6. 收到 `message_end.message` 时用权威快照替换临时状态。
7. 收到 `agent_settled` 后结束忙碌状态。
8. 如果 `agent_settled.failure` 存在，展示失败卡片，不把空回答当成功。

流式显示需要节流重绘，例如每 16–33 ms 合并一次 delta，避免每个 token 触发整棵视图更新。

### 7.4 工具调用与 Diff

- 使用 `toolCallId` 关联 start、update、end。
- `tool_execution_start` 提供工具名和参数。
- `tool_execution_update.partialResult` 是累计结果，可直接替换展示。
- `tool_execution_end.result` 是最终结果，`isError` 决定错误样式。
- Diff 从工具结果或扩展元数据中提取；无法识别时降级为原始输出。
- 文件位置必须经过工作区路径校验，防止路径穿越和符号链接逃逸。
- 大输出使用截断、折叠和“打开完整文件”，不要无限增长元素/Entity 树。

### 7.5 权限与扩展 UI

收到 `extension_ui_request` 后：

- `select` / `confirm` / `input` / `editor`：展示模态或非模态对话框，并等待用户响应。
- `notify`：展示通知，不需要响应。
- `setStatus` / `setWidget` / `setTitle`：更新状态区或窗口标题。
- `set_editor_text`：更新输入框草稿。

响应必须携带匹配的 `id`：

```json
{"type":"extension_ui_response","id":"...","confirmed":true}
```

安全要求：

- 默认 `confirm` / Ask。
- 危险命令显示完整命令、工作区和可能影响的路径。
- “始终允许”必须按工具、命令模式和路径范围限定，不能默认全局放行。
- 对话框超时由 CLI 自动处理；客户端退出时主动拒绝未完成请求。
- UI 断开或进程异常时，未决审批按拒绝处理。

### 7.6 停止、排队与继续

停止流程：

1. 发送 `clear_queue`。
2. 把返回的 steering / followUp 文本恢复到输入框或队列区。
3. 发送 `abort`。
4. 等待 `agent_settled` 或连接状态变化。

忙碌时的新消息：

- 需要明确选择 `steer` 或 `followUp`。
- 不把“已发送”误显示为“已完成”。
- 队列变化通过 `queue_update` 展示，允许单独移除。

### 7.7 会话、模型与压缩

- 新会话：`new_session`。
- 恢复会话：启动时使用 `--session`，或运行时 `switch_session`。
- 历史消息：`get_messages`；需要完整树时使用 `get_tree` / `get_entries`。
- 模型：`get_available_models` + `set_model`。
- 推理强度：`get_available_thinking_levels` + `set_thinking_level`。
- 上下文和费用：`get_session_stats`。
- 压缩：展示 `compaction_start` / `compaction_end`，不要把压缩当成普通消息。
- 重试：展示 `auto_retry_start` / `auto_retry_end`，允许用户取消重试。

## 8. 状态模型与持久化

### 8.1 核心状态

```text
AppState
├── ConnectionState
├── WorkspaceState
├── SessionState
│   ├── messages
│   ├── activeTurn
│   ├── toolCalls
│   ├── queue
│   ├── permissionRequest
│   └── stats
├── SettingsState
└── NotificationState
```

关键状态机：

```text
Disconnected → Connecting → Ready → Streaming → Ready
                         │          │
                         │          ├→ WaitingPermission → Streaming
                         │          ├→ Compacting → Streaming
                         │          ├→ Retrying → Streaming
                         │          └→ Settled → Ready
                         └→ Failed
```

约束：

- reducer 保持纯函数，事件可重放。
- 同一事件重复到达时通过消息 ID、工具调用 ID 和状态版本去重。
- `agent_end` 不等于整个任务结束，只有 `agent_settled` 才清除最终忙碌状态。
- 断线后先恢复 UI 状态，再决定重连、恢复会话或提示用户。
- 不把流式 delta 直接写入磁盘；只在消息结束或周期性快照时更新缓存。

### 8.2 数据来源

- **权威会话数据**：Step Code 会话文件。
- **权威配置和凭据**：Step Code 配置与系统凭据机制。
- **桌面端缓存**：窗口布局、最近工作区、主题、字体、会话列表索引。
- **桌面端自有数据**：崩溃日志、升级状态、UI 偏好。

桌面端可以缓存会话以便快速展示，但重启后必须通过 CLI 重新校验，不能把缓存当成权威状态。

### 8.3 并发策略

MVP 建议：

- 同一工作区同时只允许一个活跃 RPC 会话。
- 不同工作区可以各自运行一个 RPC 进程。
- 会话切换前停止或明确提示当前任务。
- 不承诺跨会话文件锁或事务隔离；Step Code 本身不提供完整并发写保护。

后续如果支持并发会话，需要额外设计：

- 工作区文件变更冲突提示。
- 每个会话独立进程和资源限额。
- 全局权限策略与审计日志。
- 崩溃后孤儿进程清理。

## 9. UI / UX 设计

### 9.1 布局

推荐三栏工作台：

```text
┌────────────┬──────────────────────────────┬──────────────────┐
│ Workspaces │ Conversation                 │ Inspector        │
│ Sessions   │ ┌──────────────────────────┐ │ Model / Thinking │
│            │ │ User message             │ │ Context usage   │
│            │ ├──────────────────────────┤ │ Tool details    │
│            │ │ Assistant + tools        │ │ Diff            │
│            │ ├──────────────────────────┤ │ Permission      │
│            │ │ Permission card          │ │ Activity        │
│            │ └──────────────────────────┘ │                  │
│            │ Composer / queue            │                  │
└────────────┴──────────────────────────────┴──────────────────┘
```

窄窗口下 Inspector 改为抽屉或标签页。

### 9.2 必备状态反馈

- 未安装 CLI、未登录、版本不兼容。
- 正在连接、正在恢复会话。
- 正在生成、正在执行工具、等待审批。
- 正在压缩、正在重试。
- 已停止、失败原因、是否可恢复。
- 当前权限模式和工作区路径必须始终可见。

### 9.3 交互与可访问性

- 支持中文 IME、组合输入、粘贴图片和拖拽文件。
- Enter 发送，Shift+Enter 换行；忙碌时明确显示 steer/followUp 选项。
- 快捷键：新建会话、搜索会话、聚焦输入框、停止、打开 Inspector。
- 所有关键操作有焦点顺序和 AccessKit role/name。
- 不只依靠颜色表达错误、审批和运行状态。
- Markdown 链接点击、代码复制、Diff 展开和长输出折叠。
- 长会话虚拟化，避免渲染几千条消息后输入延迟。

## 10. 安全设计

### 10.1 权限边界

Step Code 的权限模式不是系统沙盒。桌面端必须明确告诉用户：

- Agent 继承当前用户权限。
- 文件修改和 Shell 命令可能影响工作区外的数据。
- 不受信任项目应在容器或虚拟机中运行。
- 插件、MCP 和 Skills 是受信任代码，安装前需要用户确认。

桌面端默认策略：

- `--approval-mode confirm`。
- `--non-interactive-approval deny`。
- 首次打开工作区时展示路径和权限模式。
- 不提供“一键全局绕过”作为默认按钮。
- Full Access 需要二次确认和持续状态提示。

### 10.2 凭据与日志

- 不读取、不复制、不打印 CLI 凭据文件。
- 不把 API Key 放入 argv、URL、崩溃报告或应用日志。
- 子进程环境只传必要变量，避免把整个环境无差别写入诊断文件。
- 日志默认记录事件类型、耗时、退出码和错误类别，不记录完整提示词、文件内容或推理内容。
- 用户主动导出诊断包前展示预览和脱敏结果。

### 10.3 文件与进程安全

- 工作区路径规范化，拒绝路径穿越。
- 处理符号链接和 Windows junction，避免逃逸出工作区。
- UI 只读取完成任务明确返回的文件；写操作优先交给 Agent 工具。
- 退出时先停止接收新任务，再发送 abort/clear_queue，最后终止进程。
- Windows 使用 Job Object 或等价机制清理子进程树；Unix 使用进程组。
- 不通过 shell 拼接不可信参数。

## 11. 平台与打包

### 11.1 平台矩阵

| 项目 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| GPUI 窗口 | Win32 | AppKit / Cocoa | X11 / Wayland |
| GPUI 文本 | DirectWrite | Core Text / font-kit | 由启用的后端提供 |
| GPUI 渲染 | 需实机验证 GPU / 驱动组合 | Metal | 需验证目标发行版与驱动 |
| Step Code | PowerShell 支持 beta，官方推荐 WSL | 官方支持 | 官方支持 |
| 首发建议 | 先做原生 Windows 与 WSL 对照验证 | Apple Silicon 优先 | Ubuntu LTS 优先 |
| 签名 | Authenticode | Developer ID + Notarization | 视发行渠道而定 |

### 11.2 Windows 专项

Windows 是本机评估环境，但 Step Code Windows 仍处于 beta。必须验证：

- RPC 长进程是否稳定，中文路径是否正常。
- `powershell` 工具与 Git Bash 的差异。
- 进程树终止、控制台窗口隐藏和 Job Object。
- 安装包、自动升级、文件关联和单实例锁。
- 高 DPI、多显示器、输入法和剪贴板。

如果选择 WSL 模式，需要额外处理：

- Windows 路径与 WSL 路径转换。
- 工作区根目录映射。
- 文件监控和打开文件行为。
- WSL 未启动或发行版缺失时的错误提示。

### 11.3 macOS 专项

- 配置 Metal 和 `font-kit`。
- 尽早完成 Developer ID、Notarization 和 Gatekeeper 验证。
- 验证 Apple Silicon，明确是否支持 Intel。
- 处理钥匙串、文件访问授权和系统通知权限。
- 生成 DMG 或 ZIP，并设计崩溃日志路径。

### 11.4 Linux 专项

- 至少启用 `wayland`、`x11` 中的一个，建议两者都启用。
- 在 Ubuntu LTS 上验证 X11 和 Wayland 会话。
- 处理剪贴板、文件对话框、托盘和通知的平台差异。
- 选择 AppImage、deb 或 Flatpak 作为首发格式，不要同时承诺所有格式。

### 11.5 安装与升级

GPUI 不提供完整应用分发方案，需要自行建设：

- 平台安装包和校验和。
- 版本号、更新清单和增量或全量下载。
- 签名验证与安装前提示。
- 失败回滚和旧版本数据兼容。
- CLI 版本与桌面端版本的兼容矩阵。

MVP 可以先只做“检查更新并打开下载页”，自动升级放到后续阶段。

## 12. 兼容性与测试策略

### 12.1 版本固定

- `Cargo.lock` 必须提交。
- GPUI 固定到已验证的提交或版本，不使用 `*` 作为发布基线。
- Step Code 固定最低支持版本，并维护已验证版本列表。
- 启动时检测 CLI 版本；过旧或过新时给出明确提示。
- 不静默切换到无人值守的自动批准模式。

### 12.2 测试分层

| 层级 | 内容 |
| --- | --- |
| 协议单测 | JSONL 切分、UTF-8、CRLF、请求 ID、超时、未知事件 |
| 契约测试 | 固定 Step CLI 版本，验证命令和事件 schema |
| 状态机测试 | 流式组装、停止、排队、审批、压缩、重试、断线 |
| UI 测试 | GPUI headless 渲染、焦点、快捷键、对话框、虚拟列表 |
| 平台测试 | Windows/macOS/Linux 安装、签名、路径、输入法、剪贴板 |
| 真机 E2E | 新建会话、发送消息、工具审批、修改文件、恢复会话 |

### 12.3 必备夹具

- 启动事件先于命令响应。
- `message_update` 分片和乱序/重复。
- `message_end` 权威快照覆盖临时 delta。
- 工具输出超过 live update 上限。
- 审批请求超时、取消和客户端断线。
- `agent_end` 后仍有重试或排队续跑。
- `agent_settled.failure` 无可见回答。
- 会话切换被扩展取消。
- RPC 进程意外退出和 stdout 非 JSON 内容。

### 12.4 验收指标

建议目标：

- 冷启动到可输入：本地 RPC 进程 3 秒以内进入 Ready，或展示明确加载状态。
- 流式首 token 到界面：本地处理开销低于 100 ms。
- 1,000 条消息会话仍能流畅滚动和输入。
- 审批拒绝率、误放行率和权限模式必须 100% 可审计。
- 日志中不出现 API Key、令牌和完整凭据。
- 崩溃后不遗留 RPC 子进程。
- 安装包在干净系统上完成安装、升级和卸载。

## 13. 风险与缓解

| 风险 | 影响 | 缓解措施 |
| --- | --- | --- |
| GPUI pre-1.0，API 破坏性变化 | 升级成本高 | 固定提交、隔离 UI、提交 lockfile、建立升级分支 |
| GPUI 组件生态不成熟 | 输入框、Markdown、Diff 开发量大 | MVP 收窄范围；评估 gpui-component / gpui-kit；自建核心聊天组件 |
| Step RPC 协议漂移 | 新 CLI 版本行为不一致 | 版本探测、契约测试、未知事件降级、明确支持矩阵 |
| 权限默认值变化 | 误放行危险操作 | 显式传 confirm/deny；状态可见；安全测试；不静默降级 |
| Windows Step Code beta | 原生 Windows 不稳定 | 先做 Windows 原生与 WSL 对照；首发平台后置决定 |
| 长进程和子进程清理 | 退出后仍占用文件或执行命令 | abort + 超时终止；Windows Job Object；Unix 进程组 |
| 会话并发写冲突 | 文件互相覆盖 | MVP 同工作区串行；后续增加冲突检测和提示 |
| 流式事件量过大 | 内存和 UI 卡顿 | 有界 channel、节流重绘、虚拟列表、输出截断 |
| 安装签名和升级复杂 | 无法顺利分发 | M0 就做最小安装包；签名和升级纳入发布门槛 |
| 第三方许可证/NOTICE 遗漏 | 合规风险 | 维护依赖清单和 NOTICE；发布前扫描 |

## 14. 实施路线

### M0：技术 spike（约 1 周）

目标：证明 GPUI 能稳定驱动真实 Step Code。

- GPUI Hello World 在首发平台运行。
- Rust 启动 `step --mode rpc`。
- 完成 `get_state`、`prompt`、流式文本、`abort`。
- 完成一次工具审批和拒绝。
- 生成未签名安装包。
- 验证中文输入、窗口关闭和子进程清理。

退出条件：真实 CLI 端到端跑通，且没有阻塞性平台问题。

### M1：可用 MVP（约 2–3 周）

- 工作区选择与 CLI 检测。
- 新建、恢复、切换会话。
- 流式对话、推理过程、工具调用和错误展示。
- 审批、停止、排队和继续。
- 模型与推理强度切换。
- 基础设置、主题和日志。

退出条件：用户可以完成一个真实编码任务，并能清楚控制权限和停止操作。

### M2：可发布版本（约 2–4 周）

- Markdown、代码高亮、Diff 和长输出处理。
- 会话搜索和历史恢复。
- 虚拟列表和性能优化。
- 安装包、签名、崩溃日志和更新检查。
- Windows/macOS/Linux 目标平台验证。

退出条件：干净系统安装可用，核心流程通过 E2E，签名或明确的未签名限制已披露。

### M3：产品化

- 自动升级与回滚。
- MCP、Skills、插件状态展示。
- 计划审批、Goal、Cron、Workflow 等高级能力。
- 无障碍、多语言、主题和字号完善。
- 并发会话与冲突处理。

## 15. MVP 验收清单

- [ ] 能检测 Step Code CLI 安装、版本和认证状态。
- [ ] 能选择工作区并显示规范化路径。
- [ ] 默认以 Ask/confirm 启动，UI 不可用时拒绝审批。
- [ ] 能新建会话、发送消息并流式显示回答。
- [ ] 能展示工具参数、输出、错误和文件位置。
- [ ] 能批准、拒绝和取消工具调用。
- [ ] 能停止生成并恢复排队消息。
- [ ] 能切换模型和推理强度。
- [ ] 能恢复历史会话并展示上下文用量。
- [ ] 能处理压缩、重试、断线和 RPC 进程退出。
- [ ] 日志和诊断包不泄露密钥。
- [ ] 关闭应用后不遗留 RPC 子进程。
- [ ] 至少一个目标平台可安装运行。

## 16. 待决策问题

1. **首发平台是什么？** Windows 原生、WSL、macOS Apple Silicon，还是 Linux？
2. **CLI 由用户安装还是随应用捆绑？** 捆绑体验更统一，但会增加包体和签名复杂度。
3. **是否接受短期 Node sidecar？** 如果接受，可先复用 ACP Bridge；否则直接实现 Rust RPC。
4. **MVP 是否支持并发会话？** 建议不支持，先保证单工作区稳定。
5. **采用哪个 GPUI 组件基线？** 自建、gpui-component，还是 gpui-kit？
6. **自动升级是否属于首发硬要求？** 建议首发至少支持更新检查和下载页。
7. **是否需要计划审批、Goal、Cron 和 Workflow 界面？** 这些会显著扩大 MVP 范围。

## 17. 最终建议

**可以做，而且 B 路线已经具备可运行的 Rust Bridge 基础。** 推荐采用：

```text
GPUI → ACP Client → step-acp-bridge → step --mode rpc
```

下一步应把 `crates/step-acp-bridge` 接入 GPUI 的 `AgentPort`，先完成流式对话、工具调用、权限、停止和会话恢复，再逐步补齐模型配置、历史回放、计划审批和高级 Agent 功能。

在 GPUI 目标平台 spike 通过之前，不建议三平台同时大规模投入。先验证输入法、渲染、进程生命周期和打包，再产品化。

## 18. 参考资料

- Step Code GitHub：https://github.com/stepfun-ai/Step-Code
- Step Code RPC 文档：https://github.com/stepfun-ai/Step-Code/blob/main/packages/coding-agent/docs/rpc.md
- Step Code CLI 参考：https://platform.stepfun.com/docs/zh/step-code/reference/cli
- Step Code 快速开始：https://platform.stepfun.com/docs/zh/step-code/quickstart
- GPUI README：https://github.com/zed-industries/zed/blob/main/crates/gpui/README.md
- GPUI Cargo 配置：https://github.com/zed-industries/zed/blob/main/crates/gpui/Cargo.toml
- GPUI Kit：https://github.com/longbridge/gpui-kit
- Agent Client Protocol：https://agentclientprotocol.com/
- ACP Rust SDK：https://github.com/agentclientprotocol/rust-sdk
- ACP Rust crate：https://docs.rs/agent-client-protocol
- 社区桌面端 prior art：https://github.com/7oMB2006/desktop-for-step-code
