mod agent;

use agent::{AgentCommand, AgentEvent, AgentHandle};
use agent_client_protocol::v1::schema::{
    PermissionOptionKind, SessionId, ToolCall, ToolCallUpdate,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Bounds, ClickEvent, Context, Entity, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowBounds, WindowOptions, div, px,
    size, *,
};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MessageRole {
    User,
    Assistant,
    Thought,
}

struct Message {
    id: u64,
    role: MessageRole,
    text: String,
}

struct PermissionRequest {
    request_id: String,
    title: String,
    options: Vec<agent_client_protocol::v1::schema::PermissionOption>,
}

struct DesktopApp {
    agent: Arc<AgentHandle>,
    workspace_input: Entity<InputState>,
    session_input: Entity<InputState>,
    composer: Entity<TextareaState>,
    session_id: Option<SessionId>,
    connection: String,
    status: String,
    busy: bool,
    messages: Vec<Message>,
    tools: Vec<ToolCall>,
    permission: Option<PermissionRequest>,
    next_message_id: u64,
    _composer_subscription: Subscription,
    _workspace_subscription: Subscription,
    _session_subscription: Subscription,
}

struct Cli {
    bridge: PathBuf,
    step_bin: String,
    workspace: PathBuf,
}

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "step_desktop=info".into()),
        )
        .init();

    let cli = parse_cli();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);

            let bounds = Bounds::centered(None, size(px(1180.0), px(760.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui_kit::TitlebarOptions {
                    title: Some("Step Code Desktop".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };

            let bridge = cli.bridge.clone();
            let step_bin = cli.step_bin.clone();
            let workspace = cli.workspace.clone();
            let _ = gpui_kit::open_window(options, cx, |window, cx| {
                let agent = Arc::new(AgentHandle::spawn(bridge, step_bin));
                cx.new(|cx| DesktopApp::new(window, cx, agent, workspace))
            });
            cx.activate(true);
        });
}

impl DesktopApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        agent: Arc<AgentHandle>,
        workspace: PathBuf,
    ) -> Self {
        let workspace_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Workspace path")
                .default_value(workspace.to_string_lossy().to_string())
        });
        let session_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Session ID to resume"));
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Ask Step Code to do something...")
                .auto_grow(1, 6)
        });

        let composer_subscription =
            cx.subscribe_in(&composer, window, |this, _, event, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false
                    }
                ) {
                    this.send_message(window, cx);
                }
            });
        let workspace_subscription =
            cx.subscribe_in(&workspace_input, window, |this, _, event, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false
                    }
                ) {
                    this.start_session(window, cx);
                }
            });
        let session_subscription =
            cx.subscribe_in(&session_input, window, |this, _, event, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false
                    }
                ) {
                    this.load_session(window, cx);
                }
            });

        let event_agent = agent.clone();
        cx.spawn(async move |this, cx| {
            while let Some(event) = event_agent.next_event().await {
                if this
                    .update(cx, |this, cx| {
                        this.handle_agent_event(event);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        window.focus(&composer.read(cx).focus_handle(cx), cx);

        Self {
            agent,
            workspace_input,
            session_input,
            composer,
            session_id: None,
            connection: "Disconnected".into(),
            status: "Ready".into(),
            busy: false,
            messages: Vec::new(),
            tools: Vec::new(),
            permission: None,
            next_message_id: 1,
            _composer_subscription: composer_subscription,
            _workspace_subscription: workspace_subscription,
            _session_subscription: session_subscription,
        }
    }

    fn start_session(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.workspace_input.read(cx).value().to_string();
        if cwd.trim().is_empty() {
            self.status = "Workspace path is required".into();
            cx.notify();
            return;
        }

        self.session_id = None;
        self.messages.clear();
        self.tools.clear();
        self.permission = None;
        self.busy = false;
        self.connection = "Connecting".into();
        self.status = "Starting Step Code...".into();
        if let Err(error) = self.agent.send(AgentCommand::NewSession {
            cwd: PathBuf::from(cwd),
        }) {
            self.status = format!("Failed to start: {error}");
            self.connection = "Disconnected".into();
        }
        cx.notify();
    }

    fn load_session(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.workspace_input.read(cx).value().to_string();
        let session_id = self.session_input.read(cx).value().to_string();
        if cwd.trim().is_empty() || session_id.trim().is_empty() {
            self.status = "Workspace and session ID are required".into();
            cx.notify();
            return;
        }

        self.session_id = None;
        self.messages.clear();
        self.tools.clear();
        self.permission = None;
        self.busy = false;
        self.connection = "Connecting".into();
        self.status = "Restoring Step Code session...".into();
        if let Err(error) = self.agent.send(AgentCommand::LoadSession {
            cwd: PathBuf::from(cwd),
            session_id: SessionId::new(session_id),
        }) {
            self.status = format!("Failed to restore: {error}");
            self.connection = "Disconnected".into();
        }
        cx.notify();
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() || self.session_id.is_none() {
            return;
        }

        self.messages.push(Message {
            id: self.next_message_id,
            role: MessageRole::User,
            text: text.clone(),
        });
        self.next_message_id += 1;
        self.busy = true;
        self.status = "Step Code is working...".into();
        if let Err(error) = self.agent.send(AgentCommand::Prompt { text }) {
            self.status = format!("Failed to send: {error}");
            self.busy = false;
        }

        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            let _ = self.agent.send(AgentCommand::Cancel);
            self.status = "Stopping...".into();
            cx.notify();
        }
    }

    fn close_session(&mut self, cx: &mut Context<Self>) {
        let _ = self.agent.send(AgentCommand::CloseSession);
        self.session_id = None;
        self.busy = false;
        self.permission = None;
        self.connection = "Connected".into();
        self.status = "Session closed".into();
        cx.notify();
    }

    fn respond_permission(
        &mut self,
        request_id: String,
        option_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let _ = self.agent.send(AgentCommand::RespondPermission {
            request_id,
            option_id,
        });
        self.permission = None;
        cx.notify();
    }

    fn handle_agent_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::Connected => self.connection = "Connected".into(),
            AgentEvent::SessionCreated(session_id) => {
                self.session_id = Some(session_id);
                self.connection = "Ready".into();
                self.status = "Ready".into();
            }
            AgentEvent::SessionClosed => {
                self.session_id = None;
                self.connection = "Connected".into();
                self.status = "Session closed".into();
            }
            AgentEvent::AssistantDelta(text) => self.append_delta(MessageRole::Assistant, text),
            AgentEvent::ThoughtDelta(text) => self.append_delta(MessageRole::Thought, text),
            AgentEvent::ToolCall(call) => self.upsert_tool(call),
            AgentEvent::ToolCallUpdate(update) => self.upsert_tool_update(update),
            AgentEvent::PermissionRequested {
                request_id,
                title,
                options,
            } => {
                self.permission = Some(PermissionRequest {
                    request_id,
                    title,
                    options,
                });
            }
            AgentEvent::PromptFinished(reason) => {
                self.busy = false;
                self.status = format!("Finished: {reason:?}");
            }
            AgentEvent::Status(status) => self.status = status,
            AgentEvent::Error(error) => {
                self.busy = false;
                self.status = format!("Error: {error}");
            }
            AgentEvent::Disconnected => {
                self.busy = false;
                self.connection = "Disconnected".into();
            }
        }
    }

    fn append_delta(&mut self, role: MessageRole, text: String) {
        if let Some(last) = self.messages.last_mut()
            && last.role == role
        {
            last.text.push_str(&text);
            return;
        }
        self.messages.push(Message {
            id: self.next_message_id,
            role,
            text,
        });
        self.next_message_id += 1;
    }

    fn upsert_tool(&mut self, call: ToolCall) {
        if let Some(existing) = self
            .tools
            .iter_mut()
            .find(|existing| existing.tool_call_id == call.tool_call_id)
        {
            *existing = call;
        } else {
            self.tools.push(call);
        }
    }

    fn upsert_tool_update(&mut self, update: ToolCallUpdate) {
        if let Some(existing) = self
            .tools
            .iter_mut()
            .find(|existing| existing.tool_call_id == update.tool_call_id)
        {
            existing.update(update.fields.clone());
        } else if let Ok(call) = ToolCall::try_from(update) {
            self.tools.push(call);
        }
    }

    fn on_send_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.send_message(window, cx);
    }

    fn on_start_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.start_session(window, cx);
    }

    fn on_load_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.load_session(window, cx);
    }

    fn on_stop_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
    }

    fn on_close_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_session(cx);
    }
}

impl Render for DesktopApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut content = div()
            .id("conversation")
            .flex_1()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_4();

        if self.messages.is_empty() && self.tools.is_empty() {
            content = content.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child("Start a session, then ask Step Code to work on your project."),
            );
        }

        for message in &self.messages {
            let (background, foreground) = match message.role {
                MessageRole::User => (theme.accent, theme.accent_foreground),
                MessageRole::Assistant => (theme.background, theme.foreground),
                MessageRole::Thought => (theme.background, theme.muted_foreground),
            };
            content = content.child(
                div()
                    .id(format!("message-{}", message.id))
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.border)
                    .bg(background)
                    .text_color(foreground)
                    .child(message.text.clone()),
            );
        }

        for call in &self.tools {
            let mut card = div()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_1()
                .child(format!("{} · {:?}", call.title, call.status));
            if let Some(input) = &call.raw_input {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(truncate(&input.to_string(), 600)),
                );
            }
            if let Some(output) = &call.raw_output {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(truncate(&output.to_string(), 600)),
                );
            }
            content = content.child(card);
        }

        if let Some(permission) = &self.permission {
            let request_id = permission.request_id.clone();
            let options = permission
                .options
                .iter()
                .map(|option| {
                    let request_id = request_id.clone();
                    let option_id = option.option_id.0.to_string();
                    let label = option.name.clone();
                    let allow = matches!(
                        option.kind,
                        PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways
                    );
                    let button = if allow {
                        Button::new(format!("allow-{option_id}")).primary()
                    } else {
                        Button::new(format!("deny-{option_id}")).danger()
                    };
                    button
                        .label(label)
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.respond_permission(
                                request_id.clone(),
                                Some(option_id.clone()),
                                cx,
                            );
                        }))
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            content = content.child(
                div()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.accent)
                    .bg(theme.background)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(permission.title.clone())
                    .children(options),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                div()
                    .h(px(64.0))
                    .px_6()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Label::new("Step Code Desktop").text_xl())
                    .child(format!(
                        "{} · {}",
                        self.connection,
                        self.session_id
                            .as_ref()
                            .map(|id| id.to_string())
                            .unwrap_or_else(|| "no session".into())
                    )),
            )
            .child(
                div()
                    .px_6()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Input::new(&self.workspace_input).flex_1())
                    .child(Input::new(&self.session_input).w(px(220.0)))
                    .child(
                        Button::new("load-session")
                            .ghost()
                            .label("Load")
                            .on_click(cx.listener(Self::on_load_click)),
                    )
                    .child(
                        Button::new("new-session")
                            .primary()
                            .label("New Session")
                            .on_click(cx.listener(Self::on_start_click)),
                    )
                    .when(self.busy, |this| {
                        this.child(
                            Button::new("stop")
                                .warning()
                                .label("Stop")
                                .on_click(cx.listener(Self::on_stop_click)),
                        )
                    })
                    .when(self.session_id.is_some(), |this| {
                        this.child(
                            Button::new("close")
                                .ghost()
                                .label("Close")
                                .on_click(cx.listener(Self::on_close_click)),
                        )
                    }),
            )
            .child(content)
            .child(
                div()
                    .px_6()
                    .py_4()
                    .border_t_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.status.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_3()
                            .child(Textarea::new(&self.composer).h(px(110.0)).w_full())
                            .child(
                                Button::new("send")
                                    .primary()
                                    .label("Send")
                                    .loading(self.busy)
                                    .on_click(cx.listener(Self::on_send_click)),
                            ),
                    ),
            )
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(max_chars).collect::<String>())
    }
}

fn parse_cli() -> Cli {
    let mut bridge = default_bridge_path();
    let mut step_bin = std::env::var("STEP_BIN").unwrap_or_else(|_| "step".into());
    let mut workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bridge" => bridge = PathBuf::from(args.next().expect("--bridge requires a path")),
            "--step-bin" => step_bin = args.next().expect("--step-bin requires a path"),
            "--workspace" => {
                workspace = PathBuf::from(args.next().expect("--workspace requires a path"))
            }
            _ => {}
        }
    }
    Cli {
        bridge,
        step_bin,
        workspace,
    }
}

fn default_bridge_path() -> PathBuf {
    let name = if cfg!(windows) {
        "step-acp-bridge.exe"
    } else {
        "step-acp-bridge"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let candidate = parent.join(name);
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from("target/debug").join(name)
}
