//! Model turn streaming, persistence, and tool orchestration.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};

use crate::app::{App, Btw, Message, Role};
use crate::protocol::{self, StreamEvent, ToolCall, ToolResult};
use crate::transcript::jump_to_tail;
use crate::{mission, prompt, tools};

const MAX_ROUNDS: u32 = 100;

fn format_headers(headers: &[(String, String)]) -> String {
    if headers.is_empty() {
        return "(no response headers)".into();
    }
    headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_usage(usage: protocol::Usage) -> String {
    let input = usage.prompt();
    let mut input_line = format!("input: {}", grouped(input));
    if usage.cache_read > 0 || usage.cache_write > 0 {
        let mut split = vec![format!("uncached: {}", grouped(usage.input))];
        if usage.cache_read > 0 {
            split.push(format!("cache read: {}", grouped(usage.cache_read)));
        }
        if usage.cache_write > 0 {
            split.push(format!("cache write: {}", grouped(usage.cache_write)));
        }
        input_line.push_str(&format!(" ({})", split.join(", ")));
    }
    format!(
        "{input_line}\noutput: {}\ntotal: {}",
        grouped(usage.output),
        grouped(input.saturating_add(usage.output))
    )
}

fn grouped(value: u32) -> String {
    let raw = value.to_string();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (index, byte) in raw.bytes().enumerate() {
        if index > 0 && (raw.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(byte));
    }
    out
}

pub(crate) fn drain_stream(app: &mut App) {
    let Some(rx) = app.stream_rx.as_ref() else {
        return;
    };
    let mut end: Option<StreamEvent> = None;
    loop {
        match rx.try_recv() {
            Ok(StreamEvent::Delta(text)) => {
                if let Some(compacting) = &mut app.compacting {
                    compacting.text.push_str(&text);
                } else if let Some(message) = app
                    .active_assistant
                    .and_then(|index| app.messages.get_mut(index))
                {
                    if message.text.is_empty() {
                        app.turn_phase_started = Some(std::time::Instant::now());
                    }
                    message.text.push_str(&text);
                }
            }
            Ok(StreamEvent::Think(text)) => {
                if app.compacting.is_none()
                    && let Some(message) = app
                        .active_assistant
                        .and_then(|index| app.messages.get_mut(index))
                {
                    message.thinking.push_str(&text);
                }
            }
            Ok(StreamEvent::ThinkSignature(signature)) => {
                if app.compacting.is_none()
                    && let Some(message) = app
                        .active_assistant
                        .and_then(|index| app.messages.get_mut(index))
                {
                    message.thinking_signature.push_str(&signature);
                }
            }
            Ok(StreamEvent::Model(model)) => {
                if app.compacting.is_none()
                    && let Some(message) = app
                        .active_assistant
                        .and_then(|index| app.messages.get_mut(index))
                {
                    message.response_model = Some(model);
                }
            }
            Ok(StreamEvent::Usage(usage)) => {
                if let Some(compacting) = &mut app.compacting {
                    compacting.usage.add(usage);
                } else {
                    app.usage.add(usage);
                    app.last_prompt = usage.prompt();
                    if let Some(m) = &app.mission
                        && let Err(err) = mission::append(m, &mission::usage_line(usage))
                    {
                        app.notice = Some(format!("mission: {err}"));
                    }
                }
                if app.debug_headers {
                    let index = app.active_assistant.unwrap_or(app.messages.len());
                    app.messages
                        .insert(index, Message::debug("usage".into(), format_usage(usage)));
                    if let Some(active) = &mut app.active_assistant {
                        *active += 1;
                    }
                    if let Some(btw) = &mut app.btw
                        && btw.assistant >= index
                    {
                        btw.assistant += 1;
                    }
                }
            }
            Ok(StreamEvent::ResponseHeaders { title, headers }) => {
                let index = app.active_assistant.unwrap_or(app.messages.len());
                app.messages
                    .insert(index, Message::debug(title, format_headers(&headers)));
                if let Some(active) = &mut app.active_assistant {
                    *active += 1;
                }
                if let Some(btw) = &mut app.btw
                    && btw.assistant >= index
                {
                    btw.assistant += 1;
                }
            }
            Ok(other) => {
                end = Some(other);
                break;
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                end = Some(StreamEvent::Failed("stream ended".into()));
                break;
            }
        }
    }
    if let Some(end) = end {
        finish_stream(app, end);
    }
}

pub(crate) fn abort_btw(app: &mut App) {
    let Some(btw) = app.btw.take() else {
        return;
    };
    btw.cancel.store(true, Ordering::Relaxed);
    if let Some(message) = app.messages.get_mut(btw.assistant)
        && message.text.is_empty()
    {
        message.text = "btw: aborted".into();
    }
    let response = app
        .messages
        .get(btw.assistant)
        .map(|message| (message.text.clone(), message.response_model.clone()));
    if let Some((text, model)) = response {
        persist_value(app, &mission::btw_assistant_line(&text, model.as_deref()));
    }
    app.notice = Some("btw: aborted".into());
}

pub(crate) fn drain_btw(app: &mut App) {
    let Some(btw) = app.btw.as_mut() else {
        return;
    };
    let mut end = None;
    loop {
        match btw.rx.try_recv() {
            Ok(StreamEvent::Delta(text)) => {
                if let Some(message) = app.messages.get_mut(btw.assistant) {
                    message.text.push_str(&text);
                }
            }
            Ok(StreamEvent::Think(text)) => {
                if let Some(message) = app.messages.get_mut(btw.assistant) {
                    message.thinking.push_str(&text);
                }
            }
            Ok(StreamEvent::ThinkSignature(_)) => {}
            Ok(StreamEvent::Model(model)) => {
                if let Some(message) = app.messages.get_mut(btw.assistant) {
                    message.response_model = Some(model);
                }
            }
            Ok(StreamEvent::Usage(usage)) => {
                app.usage.add(usage);
                if let Some(mission) = &app.mission
                    && let Err(err) = mission::append(mission, &mission::btw_usage_line(usage))
                {
                    app.notice = Some(format!("mission: {err}"));
                }
                if app.debug_headers {
                    app.messages.insert(
                        btw.assistant,
                        Message::debug("usage".into(), format_usage(usage)),
                    );
                    btw.assistant += 1;
                }
            }
            Ok(StreamEvent::ResponseHeaders { title, headers }) => {
                let index = btw.assistant;
                app.messages
                    .insert(index, Message::debug(title, format_headers(&headers)));
                btw.assistant += 1;
            }
            Ok(StreamEvent::Done) => {
                end = Some(None);
                break;
            }
            Ok(StreamEvent::Failed(err)) => {
                end = Some(Some(err));
                break;
            }
            Ok(
                StreamEvent::Tools { .. }
                | StreamEvent::ToolResults(_)
                | StreamEvent::CompactDone
                | StreamEvent::PromptExpanded(_),
            ) => {
                end = Some(Some("/btw cannot use tools".into()));
                break;
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                end = Some(Some("btw stream ended".into()));
                break;
            }
        }
    }
    if let Some(error) = end {
        let assistant = app.btw.as_ref().map(|btw| btw.assistant);
        app.btw = None;
        if let Some(error) = error {
            if let Some(message) = assistant.and_then(|index| app.messages.get_mut(index))
                && message.text.is_empty()
            {
                message.text = format!("btw: {error}");
            }
            app.notice = Some(format!("btw: {error}"));
        }
        if let Some((text, model)) = assistant
            .and_then(|index| app.messages.get(index))
            .map(|message| (message.text.clone(), message.response_model.clone()))
            .filter(|(text, _)| !text.is_empty())
        {
            persist_value(app, &mission::btw_assistant_line(&text, model.as_deref()));
        }
    }
}

pub(crate) fn finish_stream(app: &mut App, end: StreamEvent) {
    match end {
        StreamEvent::Tools { calls, truncated } => begin_tools(app, calls, truncated),
        StreamEvent::ToolResults(results) => apply_tool_results(app, results),
        StreamEvent::PromptExpanded(line) => {
            app.stream_rx = None;
            persist_prompt(app, line);
        }
        StreamEvent::CompactDone => {
            crate::commands::finish_compaction(app);
            crate::limits::refresh(app);
        }
        StreamEvent::Done => {
            persist_active_assistant(app);
            app.stream_rx = None;
            app.cancel = None;
            remove_empty_active_assistant(app);
            app.active_assistant = None;
            app.turn_context = None;
            app.turn_phase_started = None;
            crate::limits::refresh(app);
        }
        StreamEvent::Failed(err) => {
            if app.compacting.take().is_some() {
                app.stream_rx = None;
                app.cancel = None;
                app.notice = Some(format!("compaction: {err}"));
                return;
            }
            finish_failed(app, &err);
            app.stream_rx = None;
            app.cancel = None;
            remove_empty_active_assistant(app);
            app.active_assistant = None;
            app.turn_context = None;
            app.turn_phase_started = None;
            app.notice = Some(err);
        }
        StreamEvent::Delta(_)
        | StreamEvent::Think(_)
        | StreamEvent::ThinkSignature(_)
        | StreamEvent::Model(_)
        | StreamEvent::Usage(_)
        | StreamEvent::ResponseHeaders { .. } => {}
    }
}

pub(crate) fn abort_turn(app: &mut App) {
    if let Some(flag) = &app.cancel {
        flag.store(true, Ordering::Relaxed);
    }
    if app.compacting.take().is_some() {
        app.stream_rx = None;
        app.cancel = None;
        app.active_assistant = None;
        app.turn_context = None;
        app.turn_phase_started = None;
        app.notice = Some("aborted".into());
        return;
    }
    finish_failed(app, "aborted");
    app.stream_rx = None;
    app.cancel = None;
    remove_empty_active_assistant(app);
    app.active_assistant = None;
    app.turn_context = None;
    app.turn_phase_started = None;
    app.notice = Some("aborted".into());
}

fn finish_failed(app: &mut App, reason: &str) {
    let calls = app
        .active_assistant
        .and_then(|index| app.messages.get(index))
        .filter(|message| matches!(message.role, Role::Assistant))
        .map(|message| message.tool_calls.clone())
        .unwrap_or_default();
    if calls.is_empty() {
        persist_active_assistant(app);
    }
    for call in calls {
        persist_value(app, &mission::tool_line(&call.id, &call.name, reason));
        app.messages
            .push(Message::tool(call.id, call.name, reason.to_string()));
    }
}

fn remove_empty_active_assistant(app: &mut App) {
    let Some(index) = app.active_assistant else {
        return;
    };
    if matches!(
        app.messages.get(index),
        Some(Message {
            role: Role::Assistant,
            text,
            thinking,
            tool_calls,
            ..
        }) if text.is_empty() && thinking.is_empty() && tool_calls.is_empty()
    ) {
        app.messages.remove(index);
        if let Some(btw) = &mut app.btw
            && btw.assistant > index
        {
            btw.assistant -= 1;
        }
    }
}

pub(crate) fn begin_tools(app: &mut App, calls: Vec<ToolCall>, truncated: bool) {
    if let Some(last) = app
        .active_assistant
        .and_then(|index| app.messages.get_mut(index))
    {
        last.tool_calls = calls.clone();
    }
    persist_active_assistant(app);
    if truncated {
        apply_tool_results(app, skipped_truncated(&calls));
        return;
    }
    app.turn_phase_started = Some(std::time::Instant::now());
    let Some(cancel) = app.cancel.clone() else {
        return;
    };
    let (tx, rx) = mpsc::channel();
    app.stream_rx = Some(rx);
    std::thread::spawn(move || {
        let results = run_tools_parallel(&calls, &cancel);
        if cancel.load(Ordering::Relaxed) {
            let _ = tx.send(StreamEvent::Failed("aborted".into()));
            return;
        }
        let _ = tx.send(StreamEvent::ToolResults(results));
    });
}

pub(crate) fn skipped_truncated(calls: &[ToolCall]) -> Vec<ToolResult> {
    calls
        .iter()
        .map(|call| ToolResult {
            id: call.id.clone(),
            title: call.name.clone(),
            content: "not executed: hit the output token limit; arguments may be truncated. Re-issue the call.".into(),
        })
        .collect()
}

pub(crate) fn run_tools_parallel(calls: &[ToolCall], cancel: &AtomicBool) -> Vec<ToolResult> {
    std::thread::scope(|s| {
        let handles: Vec<_> = calls
            .iter()
            .map(|call| {
                s.spawn(move || {
                    if cancel.load(Ordering::Relaxed) {
                        return ToolResult {
                            id: call.id.clone(),
                            title: call.name.clone(),
                            content: "aborted".into(),
                        };
                    }
                    let out = tools::run(&call.name, &call.arguments, cancel);
                    ToolResult {
                        id: call.id.clone(),
                        title: out.title,
                        content: out.content,
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| ToolResult {
                    id: String::new(),
                    title: "tool".into(),
                    content: "tool panicked".into(),
                })
            })
            .collect()
    })
}

pub(crate) fn apply_tool_results(app: &mut App, results: Vec<ToolResult>) {
    if app
        .cancel
        .as_ref()
        .is_some_and(|c| c.load(Ordering::Relaxed))
    {
        app.stream_rx = None;
        app.cancel = None;
        return;
    }
    for result in results {
        persist_value(
            app,
            &mission::tool_line(&result.id, &result.title, &result.content),
        );
        app.messages
            .push(Message::tool(result.id, result.title, result.content));
    }
    app.rounds += 1;
    if app.rounds >= MAX_ROUNDS {
        app.stream_rx = None;
        app.cancel = None;
        app.active_assistant = None;
        app.turn_context = None;
        app.turn_phase_started = None;
        app.notice = Some(format!(
            "tool-round limit reached ({MAX_ROUNDS}); submit \"continue\" to proceed"
        ));
        return;
    }
    continue_turn(app);
}

pub(crate) fn persist_value(app: &mut App, value: &serde_json::Value) {
    let mut created = false;
    if app.mission.is_none() {
        let name = value
            .get("text")
            .and_then(serde_json::Value::as_str)
            .map(mission::semantic_name)
            .unwrap_or_else(|| "Untitled Mission".into());
        match mission::create(&name) {
            Ok(m) => {
                app.mission = Some(m);
                created = true;
            }
            Err(err) => {
                app.notice = Some(format!("mission: {err}"));
                return;
            }
        }
    }
    if let Some(m) = &app.mission {
        if created
            && value.get("type").and_then(serde_json::Value::as_str) != Some("thinking")
            && let Some(level) = app.thinking_override.as_deref()
            && let Err(err) = mission::append(m, &mission::thinking_line(level))
        {
            app.notice = Some(format!("mission: {err}"));
            return;
        }
        if created
            && let Some(window) = app.window_override
            && let Err(err) = mission::append(m, &mission::window_line(Some(window)))
        {
            app.notice = Some(format!("mission: {err}"));
            return;
        }
        if let Err(err) = mission::append(m, value) {
            app.notice = Some(format!("mission: {err}"));
        }
    }
}

pub(crate) fn persist_active_assistant(app: &mut App) {
    let Some(last) = app
        .active_assistant
        .and_then(|index| app.messages.get(index))
    else {
        return;
    };
    if !matches!(last.role, Role::Assistant) {
        return;
    }
    if last.text.is_empty() && last.tool_calls.is_empty() {
        return;
    }
    persist_value(
        app,
        &mission::assistant_line(&last.text, &last.tool_calls, last.response_model.as_deref()),
    );
}

pub(crate) fn send_prompt(app: &mut App, line: String) {
    if app.config.is_none() {
        app.notice = Some("no model configured".into());
        return;
    }
    if let Some(window) = app.context_window()
        && app.last_prompt >= window
    {
        app.notice = Some("context window full".into());
        return;
    }
    app.notice = None;
    app.rounds = 0;
    app.preamble = prompt::preamble(
        &app.stack,
        app.config.as_ref().map(|cfg| cfg.model.as_str()),
    );
    app.turn_context = Some(crate::context::history(
        app.preamble.as_deref(),
        app.compaction
            .as_ref()
            .map(|compact| (compact.summary.as_str(), compact.first_kept)),
        &app.messages,
    ));
    let cancel = Arc::new(AtomicBool::new(false));
    app.cancel = Some(cancel.clone());
    app.turn_phase_started = Some(std::time::Instant::now());
    if crate::shell_prompt::contains_commands(&line) {
        let (tx, rx) = mpsc::channel();
        app.stream_rx = Some(rx);
        std::thread::spawn(move || {
            if let Some(expanded) = crate::shell_prompt::expand(&line, &cancel) {
                let _ = tx.send(StreamEvent::PromptExpanded(expanded));
            }
        });
    } else {
        persist_prompt(app, line);
    }
}

fn persist_prompt(app: &mut App, line: String) {
    persist_value(app, &mission::user_line(&line));
    app.messages.push(Message::user(line));
    jump_to_tail(app);
    continue_turn(app);
}

pub(crate) fn btw_snapshot(app: &App) -> String {
    let active = app
        .active_assistant
        .and_then(|index| app.messages.get(index));
    let tools = active
        .filter(|message| !message.tool_calls.is_empty())
        .map(|message| message.tool_calls.as_slice())
        .unwrap_or_default();
    let phase = if !tools.is_empty() {
        "running tools"
    } else if active.is_some_and(|message| !message.text.is_empty()) {
        "streaming answer"
    } else {
        "thinking/reasoning"
    };
    let elapsed = app
        .turn_phase_started
        .map(|started| started.elapsed().as_secs())
        .unwrap_or_default();
    let mut snapshot = format!(
        "Harness status snapshot taken when this aside was submitted:\n- Main turn phase: {phase}\n- Time in this phase: {elapsed}s\n- Completed tool rounds: {}",
        app.rounds
    );
    if !tools.is_empty() {
        snapshot.push_str(&format!("\n- Tools currently running: {}", tools.len()));
        for call in tools {
            snapshot.push_str(&format!(
                "\n  - {} with arguments: {}",
                call.name, call.arguments
            ));
        }
    }
    if let Some(message) = active {
        if !message.thinking.is_empty() {
            snapshot.push_str("\n- Reasoning so far:\n");
            snapshot.push_str(&message.thinking);
        }
        if !message.text.is_empty() {
            snapshot.push_str("\n- Answer so far:\n");
            snapshot.push_str(&message.text);
        }
    }
    snapshot
}

pub(crate) fn send_btw(app: &mut App, prompt: &str) {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        app.notice = Some("usage: /btw <prompt>".into());
        return;
    }
    if app.cancel.is_none() {
        app.notice = Some("/btw is only available during a turn".into());
        return;
    }
    if app.btw.is_some() {
        app.notice = Some("a /btw prompt is already running".into());
        return;
    }
    let Some(cfg) = app.config.clone() else {
        app.notice = Some("no model configured".into());
        return;
    };
    let Some(mut history) = app.turn_context.clone() else {
        app.notice = Some("no active turn context".into());
        return;
    };
    history.push(crate::protocol::ChatMessage::User(format!(
        "{}\n\n{}\n\nAside question: {prompt}",
        btw_snapshot(app),
        "Use this status only to answer the aside. It is a point-in-time snapshot, not a request to continue or alter the main turn."
    )));
    app.messages
        .push(Message::aside_user(format!("btw: {prompt}")));
    persist_value(app, &mission::btw_user_line(&format!("btw: {prompt}")));
    app.messages.push(Message::aside_assistant());
    let assistant = app.messages.len() - 1;
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    app.btw = Some(Btw {
        rx,
        cancel: cancel.clone(),
        assistant,
    });
    jump_to_tail(app);
    app.notice = None;
    let debug_headers = app.debug_headers;
    std::thread::spawn(move || {
        protocol::stream(cfg, history, cancel, tx, None, false, debug_headers)
    });
}

pub(crate) fn continue_turn(app: &mut App) {
    let Some(cfg) = app.config.clone() else {
        return;
    };
    let Some(cancel) = app.cancel.clone() else {
        return;
    };
    app.messages.push(Message::assistant());
    app.active_assistant = Some(app.messages.len() - 1);
    app.turn_phase_started = Some(std::time::Instant::now());
    let history = crate::context::history(
        app.preamble.as_deref(),
        app.compaction
            .as_ref()
            .map(|compact| (compact.summary.as_str(), compact.first_kept)),
        &app.messages,
    );
    let (tx, rx) = mpsc::channel();
    app.stream_rx = Some(rx);
    let cache_key = app.mission.as_ref().map(|m| m.id.clone());
    let debug_headers = app.debug_headers;
    std::thread::spawn(move || {
        protocol::stream(cfg, history, cancel, tx, cache_key, true, debug_headers)
    });
}
