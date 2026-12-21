//! Application state.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use ratatui::text::Line;

use crate::protocol::{Api, Config, StreamEvent, ToolCall, Usage};
use crate::{lua, mission};

pub(crate) struct App {
    pub(crate) input: String,
    pub(crate) cursor: usize,
    pub(crate) notice: Option<String>,
    pub(crate) debug_headers: bool,
    pub(crate) request_dump: Option<crate::protocol::request::Scope>,
    pub(crate) request_curl: Option<String>,
    pub(crate) markdown: bool,
    pub(crate) messages: Vec<Message>,
    pub(crate) config: Option<Config>,
    pub(crate) startup_config: Option<Config>,
    pub(crate) format_override: Option<Api>,
    pub(crate) thinking_override: Option<String>,
    pub(crate) default_window: Option<u32>,
    pub(crate) window_override: Option<u32>,
    pub(crate) models: Vec<lua::ModelChoice>,
    pub(crate) subscription: crate::subscription::Subscription,
    pub(crate) discovery: crate::provider_catalog::Discovery,
    pub(crate) stack: String,
    pub(crate) stream_rx: Option<Receiver<StreamEvent>>,
    pub(crate) cancel: Option<Arc<AtomicBool>>,
    pub(crate) active_assistant: Option<usize>,
    pub(crate) turn_context: Option<Vec<crate::protocol::ChatMessage>>,
    pub(crate) turn_phase_started: Option<Instant>,
    pub(crate) btw: Option<Btw>,
    pub(crate) rounds: u32,
    pub(crate) usage: Usage,
    pub(crate) last_prompt: u32,
    pub(crate) preamble: Option<String>,
    pub(crate) compaction: Option<Compaction>,
    pub(crate) compacting: Option<PendingCompaction>,
    pub(crate) mission: Option<mission::Mission>,
    pub(crate) mode: Mode,
    pub(crate) complete_sel: usize,
    pub(crate) files_closed: bool,
    pub(crate) quit: bool,
    pub(crate) scroll: usize,
    pub(crate) follow: bool,
    pub(crate) transcript_w: u16,
    pub(crate) transcript_h: u16,
    pub(crate) paint_width: usize,
    pub(crate) paint_frozen: Vec<Line<'static>>,
    pub(crate) paint_upto: usize,
    pub(crate) paint_prev_tool: bool,
    pub(crate) history: Vec<String>,
    pub(crate) history_cursor: Option<usize>,
    pub(crate) history_draft: String,
    pub(crate) search: Option<HistorySearch>,
    pub(crate) auth_rx: Option<Receiver<AuthEvent>>,
    pub(crate) auth_cancel: Option<Arc<AtomicBool>>,
    pub(crate) auth_prompt: Option<AuthPrompt>,
    pub(crate) auth_brand: Option<&'static str>,
    pub(crate) anthropic_verifier: Option<String>,
    pub(crate) limits: Option<crate::limits::Limits>,
    pub(crate) limits_rx: Option<Receiver<crate::limits::Limits>>,
}

pub(crate) struct Btw {
    pub(crate) rx: Receiver<StreamEvent>,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) assistant: usize,
}

pub(crate) struct Compaction {
    pub(crate) summary: String,
    pub(crate) first_kept: usize,
}

pub(crate) struct PendingCompaction {
    pub(crate) first_kept: usize,
    pub(crate) tokens_before: u32,
    pub(crate) text: String,
    pub(crate) usage: Usage,
}

pub(crate) struct HistorySearch {
    pub(crate) draft: String,
    pub(crate) draft_cursor: usize,
    pub(crate) query: String,
    pub(crate) matched: Option<usize>,
}

pub(crate) enum AuthEvent {
    DeviceCode {
        url: String,
        code: String,
        browser_opened: bool,
    },
    Done,
    Failed(String),
}

pub(crate) struct AuthPrompt {
    pub(crate) url: String,
    pub(crate) code: String,
    pub(crate) browser_opened: bool,
}

pub(crate) enum Mode {
    Chat,
    LoginProvider {
        cursor: usize,
    },
    LoginMethod {
        cursor: usize,
    },
    LoginCode,
    ApiKey,
    Context {
        text: String,
        scroll: usize,
    },
    Resume {
        items: Vec<mission::Meta>,
        cursor: usize,
        title: String,
        query: Option<String>,
    },
    Model {
        items: Vec<lua::ModelChoice>,
        cursor: usize,
        page_size: usize,
        query: Option<String>,
    },
    Thinking {
        cursor: usize,
    },
}

#[derive(Clone)]
pub(crate) struct Message {
    pub(crate) role: Role,
    pub(crate) text: String,
    pub(crate) thinking: String,
    pub(crate) thinking_signature: String,
    pub(crate) response_model: Option<String>,
    pub(crate) tool_calls: Vec<ToolCall>,
    pub(crate) tool_id: String,
    pub(crate) tool_title: String,
    pub(crate) aside: bool,
    pub(crate) debug: bool,
}

#[derive(Clone)]
pub(crate) enum Role {
    User,
    Assistant,
    Tool,
}

impl App {
    pub(crate) fn context_window(&self) -> Option<u32> {
        let config = self.config.as_ref()?;
        self.window_override
            .or(self.default_window)
            .or(config.context_window())
    }

    pub(crate) fn new(loaded: crate::lua::Loaded) -> Self {
        let startup_config = loaded.config.clone();
        Self {
            input: String::new(),
            cursor: 0,
            notice: loaded.notice,
            debug_headers: false,
            request_dump: None,
            request_curl: None,
            markdown: true,
            messages: Vec::new(),
            config: loaded.config,
            startup_config,
            format_override: None,
            thinking_override: None,
            default_window: loaded.default_window,
            window_override: None,
            models: loaded.models,
            subscription: Default::default(),
            discovery: loaded.discovery,
            stack: loaded.stack,
            stream_rx: None,
            cancel: None,
            active_assistant: None,
            turn_context: None,
            turn_phase_started: None,
            btw: None,
            rounds: 0,
            usage: Usage::default(),
            last_prompt: 0,
            preamble: None,
            compaction: None,
            compacting: None,
            mission: None,
            mode: Mode::Chat,
            complete_sel: 0,
            files_closed: false,
            quit: false,
            scroll: 0,
            follow: true,
            transcript_w: 0,
            transcript_h: 0,
            paint_width: 0,
            paint_frozen: Vec::new(),
            paint_upto: 0,
            paint_prev_tool: false,
            history: crate::history::load().unwrap_or_default(),
            history_cursor: None,
            history_draft: String::new(),
            search: None,
            auth_rx: None,
            auth_cancel: None,
            auth_prompt: None,
            auth_brand: None,
            anthropic_verifier: None,
            limits: None,
            limits_rx: None,
        }
    }
}

impl Message {
    pub(crate) fn user(text: String) -> Self {
        Self {
            role: Role::User,
            text,
            thinking: String::new(),
            thinking_signature: String::new(),
            response_model: None,
            tool_calls: Vec::new(),
            tool_id: String::new(),
            tool_title: String::new(),
            aside: false,
            debug: false,
        }
    }

    pub(crate) fn aside_user(text: String) -> Self {
        let mut message = Self::user(text);
        message.aside = true;
        message
    }

    pub(crate) fn assistant() -> Self {
        Self {
            role: Role::Assistant,
            text: String::new(),
            thinking: String::new(),
            thinking_signature: String::new(),
            response_model: None,
            tool_calls: Vec::new(),
            tool_id: String::new(),
            tool_title: String::new(),
            aside: false,
            debug: false,
        }
    }

    pub(crate) fn aside_assistant() -> Self {
        let mut message = Self::assistant();
        message.aside = true;
        message
    }

    pub(crate) fn debug(title: String, content: String) -> Self {
        Self {
            role: Role::Tool,
            text: content,
            thinking: String::new(),
            thinking_signature: String::new(),
            response_model: None,
            tool_calls: Vec::new(),
            tool_id: String::new(),
            tool_title: title,
            aside: false,
            debug: true,
        }
    }

    pub(crate) fn tool(id: String, title: String, content: String) -> Self {
        Self {
            role: Role::Tool,
            text: content,
            thinking: String::new(),
            thinking_signature: String::new(),
            response_model: None,
            tool_calls: Vec::new(),
            tool_id: id,
            tool_title: title,
            aside: false,
            debug: false,
        }
    }
}
