mod app;
mod auth;
mod cli;
mod commands;
mod compact;
mod context;
mod debug;
mod event;
mod files;
mod history;
mod input;
mod keys;
mod limits;
mod lua;
mod mission;
mod prompt;
mod protocol;
mod provider_catalog;
mod render;
mod shell_prompt;
mod splash;
mod stack;
mod storage;
mod subscription;
mod subscription_catalog;
mod terminal;
mod tool_output;
mod tools;
mod transcript;
mod turn;
mod view;

pub(crate) const USER_AGENT: &str = concat!("lunar-cli/", env!("CARGO_PKG_VERSION"));

use std::io;

use app::App;
use commands::mission::load_mission;

fn main() -> io::Result<()> {
    let open = match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli::Action::Open(options)) => options,
        Ok(cli::Action::Help) => {
            print!("{}", cli::HELP);
            return Ok(());
        }
        Err(message) => {
            eprintln!("lunar: {message}\n\nTry 'lunar --help' for more information.");
            std::process::exit(2);
        }
    };
    let migration_errors = storage::migrate();
    tool_output::cleanup();
    let loaded = match lua::load() {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("{error}\n\nFix this file and restart Lunar.");
            std::process::exit(1);
        }
    };
    let mut terminal = terminal::Terminal::init();
    let mut app = App::new(loaded);
    subscription::refresh(&mut app);
    provider_catalog::refresh(&mut app);
    if app.notice.is_none() && !migration_errors.is_empty() {
        app.notice = Some(format!(
            "storage migration: {}",
            migration_errors.join("; ")
        ));
    }
    if open.debug
        && let Err(err) = debug::enable()
    {
        app.notice = Some(format!("debug log: {err}"));
    }
    match open.open {
        cli::Open::New => {}
        cli::Open::Continue => match mission::list()?.into_iter().next() {
            Some(meta) => load_mission(&mut app, &meta.path),
            None => app.notice = Some("no missions in this directory".into()),
        },
        cli::Open::Mission(selector) => {
            let all = mission::list()?;
            let selection = selector
                .as_deref()
                .map(|selector| mission::select(&all, selector))
                .unwrap_or_else(|| mission::Selection::Log(all));
            match selection {
                mission::Selection::Mission(meta) => load_mission(&mut app, &meta.path),
                mission::Selection::Log(items) => {
                    app.mode = app::Mode::Resume {
                        items,
                        cursor: 0,
                        title: selector
                            .filter(|selector| {
                                selector.len() == 10
                                    && selector.as_bytes().get(4) == Some(&b'-')
                                    && selector.as_bytes().get(7) == Some(&b'-')
                            })
                            .map(|selector| format!("missions · {selector}"))
                            .unwrap_or_else(|| "missions".into()),
                        query: None,
                    };
                }
            }
        }
    }
    if app.notice.is_none() {
        app.notice = prompt::budget_warning(
            &app.stack,
            app.config.as_ref().map(|cfg| cfg.model.as_str()),
        );
    }
    limits::refresh(&mut app);
    event::run(terminal.get_mut(), &mut app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Message, Mode};
    use crate::event::{interrupt_resumed_turn, on_key, on_paste, resumed_during_turn};
    use crate::protocol::{Api, Config, ToolCall, Usage};
    use crate::transcript::painted_lines;
    use crate::transcript::{jump_to_tail, on_mouse};
    use crate::turn::{abort_turn, btw_snapshot, run_tools_parallel, skipped_truncated};
    use crate::view::{char_wrap, cursor_xy, stats_line, working_text};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::crossterm::event::{MouseEvent, MouseEventKind};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, SystemTime};

    fn test_app() -> App {
        App {
            input: String::new(),
            cursor: 0,
            notice: None,
            debug_headers: false,
            request_dump: None,
            request_curl: None,
            markdown: true,
            messages: Vec::new(),
            config: None,
            startup_config: None,
            format_override: None,
            thinking_override: None,
            default_window: None,
            window_override: None,
            models: Vec::new(),
            subscription: Default::default(),
            discovery: Default::default(),
            stack: String::new(),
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
            history: Vec::new(),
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

    fn configured_app() -> App {
        let mut app = test_app();
        let config = Config {
            api_key: "k".into(),
            base_url: "https://api.x.ai/v1".into(),
            model: "grok".into(),
            provider: "xai".into(),
            window: None,
            api: Api::Completions,
            auth_provider: None,
            auth_profile: None,
            thinking: "off".into(),
            thinking_levels: vec!["off".into(), "low".into(), "medium".into(), "high".into()],
        };
        app.config = Some(config.clone());
        app.startup_config = Some(config);
        app
    }

    fn key(modifiers: KeyModifiers, code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn splash_notice_uses_the_full_pane_width() {
        let mut app = test_app();
        app.notice = Some("openai-subscription-1 models loaded; choose with /model".into());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 30)).unwrap();
        terminal
            .draw(|frame| crate::view::draw_splash(frame, frame.area(), &app))
            .unwrap();
        let painted: Vec<String> = terminal
            .backend()
            .buffer()
            .content()
            .chunks(80)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect();
        assert!(
            painted
                .iter()
                .any(|row| row.contains("models loaded; choose with /model")),
            "notice was clipped: {painted:#?}"
        );
    }

    #[test]
    fn subscription_models_are_separate_and_selectable_without_lua() {
        let mut app = test_app();
        let mut config = configured_app().config.unwrap();
        config.provider = "OpenAI subscription".into();
        config.auth_provider = Some("openai".into());
        config.api = Api::Responses;
        let choice = crate::lua::ModelChoice {
            provider: config.provider.clone(),
            alias: None,
            id: config.model.clone(),
            config: Some(config),
            error: None,
        };
        app.subscription.models.push(choice.clone());
        crate::commands::model::open_model(&mut app);
        assert!(matches!(&app.mode, Mode::Model { items, .. } if items.len() == 1));
        assert!(app.models.is_empty());
        // Avoid a real limits request from model selection in this test.
        let mut choice = choice;
        choice.config.as_mut().unwrap().auth_provider = None;
        crate::commands::model::select_model(&mut app, choice, false);
        assert_eq!(app.config.as_ref().unwrap().provider, "OpenAI subscription");
    }

    #[test]
    fn unchanged_catalog_refresh_is_quiet_but_new_models_are_announced() {
        let catalog = |slug: &str| {
            serde_json::json!({"models": [{"slug": slug, "visibility": "list",
                "default_reasoning_level": "low",
                "supported_reasoning_levels": [{"effort": "low"}]}]})
        };
        let mut app = test_app();
        app.subscription.profile = "openai-subscription-1".into();
        unsafe { std::env::set_var("LUNAR_HOME", std::env::temp_dir().join("lunar-quiet")) };
        for (sent, expected) in [
            (
                catalog("gpt-test"),
                Some("openai-subscription-1 models loaded; choose with /model"),
            ),
            (catalog("gpt-test"), None),
            (
                catalog("gpt-next"),
                Some("openai-subscription-1 models loaded; choose with /model"),
            ),
        ] {
            let (tx, rx) = std::sync::mpsc::channel();
            app.subscription.rx = Some(rx);
            tx.send(Ok(sent)).unwrap();
            app.notice = None;
            crate::subscription::drain(&mut app);
            assert_eq!(app.notice.as_deref(), expected);
        }
    }

    #[test]
    fn subscription_refresh_failure_keeps_models_and_current_selection() {
        let mut app = configured_app();
        let config = app.config.clone().unwrap();
        app.subscription.models.push(crate::lua::ModelChoice {
            provider: "OpenAI subscription".into(),
            alias: None,
            id: "cached-model".into(),
            config: Some(config),
            error: None,
        });
        let (tx, rx) = std::sync::mpsc::channel();
        app.subscription.rx = Some(rx);
        tx.send(Err("catalog HTTP 503".into())).unwrap();
        crate::subscription::drain(&mut app);
        assert_eq!(app.subscription.models[0].id, "cached-model");
        assert!(app.config.is_some());
        assert!(app.subscription.rx.is_none());
        assert!(
            app.notice
                .as_deref()
                .unwrap()
                .contains("showing cached models")
        );
    }

    #[test]
    fn command_dispatch_leaves_prompts_and_handles_unknown_commands() {
        let mut app = test_app();
        assert!(!crate::commands::dispatch(&mut app, "hello"));
        assert!(app.notice.is_none());
        assert!(crate::commands::dispatch(&mut app, "/unknown"));
        assert_eq!(app.notice.as_deref(), Some("unknown command: /unknown"));
    }

    #[test]
    fn command_dispatch_preserves_quit_alias_and_exact_matching() {
        for command in ["/quit", "/q"] {
            let mut app = test_app();
            assert!(crate::commands::dispatch(&mut app, command));
            assert!(app.quit);
        }
        let mut app = test_app();
        assert!(crate::commands::dispatch(&mut app, "/quit extra"));
        assert!(!app.quit);
        assert_eq!(app.notice.as_deref(), Some("unknown command: /quit extra"));
    }

    #[test]
    fn model_id_is_verbatim_and_preserves_the_current_provider_settings() {
        let mut app = configured_app();
        let config = app.config.as_mut().unwrap();
        config.api = Api::Responses;
        config.window = Some(123_456);
        config.thinking = "high".into();
        app.format_override = Some(Api::Responses);
        app.thinking_override = Some("high".into());
        let before = app.config.as_ref().unwrap().clone();
        app.models.push(lua::ModelChoice {
            provider: "other".into(),
            alias: Some("Exact/Model-ID".into()),
            id: "do-not-resolve-this-alias".into(),
            config: None,
            error: None,
        });
        let path = std::env::temp_dir().join(format!(
            "lunar-model-id-{}-{}.jsonl",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        app.mission = Some(mission::Mission {
            path: path.clone(),
            id: "model-id".into(),
            name: None,
        });

        assert!(crate::commands::dispatch(&mut app, "/model Exact/Model-ID"));

        let config = app.config.as_ref().unwrap();
        assert_eq!(config.model, "Exact/Model-ID");
        assert_eq!(config.provider, before.provider);
        assert_eq!(config.api_key, before.api_key);
        assert_eq!(config.base_url, before.base_url);
        assert_eq!(config.api, before.api);
        assert_eq!(config.window, before.window);
        assert_eq!(config.auth_provider, before.auth_provider);
        assert_eq!(config.auth_profile, before.auth_profile);
        assert_eq!(config.thinking, before.thinking);
        assert_eq!(config.thinking_levels, before.thinking_levels);
        assert_eq!(app.format_override, Some(Api::Responses));
        assert_eq!(app.thinking_override.as_deref(), Some("high"));
        assert!(matches!(app.mode, Mode::Chat));
        assert_eq!(app.notice.as_deref(), Some("model: xai / Exact/Model-ID"));
        let records: Vec<serde_json::Value> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            records,
            vec![
                mission::model_line("xai", "Exact/Model-ID"),
                mission::thinking_line("high"),
            ]
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn model_id_requires_a_live_config_and_nonempty_id() {
        let mut app = test_app();
        assert!(crate::commands::dispatch(&mut app, "/model unlisted"));
        assert!(app.config.is_none());
        assert!(app.notice.as_deref().unwrap().contains("choose a provider"));
        assert!(app.mission.is_none());

        let mut app = configured_app();
        assert!(crate::commands::dispatch(&mut app, "/model "));
        assert_eq!(app.notice.as_deref(), Some("usage: /model <id>"));
        assert_eq!(app.config.as_ref().unwrap().model, "grok");
        assert!(app.mission.is_none());
    }

    #[test]
    fn model_id_cannot_change_during_a_turn() {
        let mut app = configured_app();
        app.cancel = Some(Arc::new(AtomicBool::new(false)));
        assert!(crate::commands::dispatch(&mut app, "/model unlisted"));
        assert_eq!(app.config.as_ref().unwrap().model, "grok");
        assert_eq!(
            app.notice.as_deref(),
            Some("cannot change model during a turn")
        );
        assert!(app.mission.is_none());
    }

    #[test]
    fn models_refresh_requires_the_exact_subcommand() {
        for command in ["/models", "/models reload", "/models refresh extra"] {
            let mut app = test_app();
            assert!(crate::commands::dispatch(&mut app, command));
            assert_eq!(app.notice.as_deref(), Some("usage: /models refresh"));
            assert!(app.discovery.rx.is_none());
        }
    }

    #[test]
    fn format_override_lasts_until_harness_exit() {
        for (name, api) in [
            ("response", Api::Responses),
            ("chat_completions", Api::Completions),
            ("messages", Api::Messages),
        ] {
            let mut app = configured_app();
            assert!(crate::commands::dispatch(
                &mut app,
                &format!("/format {name}")
            ));
            assert_eq!(app.config.as_ref().unwrap().api, api);
            assert_eq!(app.format_override, Some(api));
            assert_eq!(
                app.notice.as_deref(),
                Some(format!("format: {name}").as_str())
            );

            crate::commands::mission::new_mission(&mut app);
            assert_eq!(app.config.as_ref().unwrap().api, api);
        }
    }

    #[test]
    fn format_preserves_subscription_auth_restrictions() {
        for (provider, initial, accepted, rejected) in [
            (
                "openai",
                Api::Responses,
                "response",
                ["messages", "chat_completions"],
            ),
            (
                "anthropic",
                Api::Messages,
                "messages",
                ["response", "chat_completions"],
            ),
        ] {
            let mut app = configured_app();
            let config = app.config.as_mut().unwrap();
            config.auth_provider = Some(provider.into());
            config.api = initial;
            assert!(crate::commands::dispatch(
                &mut app,
                &format!("/format {accepted}")
            ));
            assert_eq!(app.format_override, Some(initial));
            for name in rejected {
                assert!(crate::commands::dispatch(
                    &mut app,
                    &format!("/format {name}")
                ));
                assert_eq!(app.config.as_ref().unwrap().api, initial);
                assert_eq!(app.format_override, Some(initial));
                assert!(
                    app.notice
                        .as_deref()
                        .unwrap()
                        .contains("subscription auth requires")
                );
            }
        }
    }

    #[test]
    fn format_messages_cannot_change_during_a_turn() {
        let mut app = configured_app();
        app.cancel = Some(Arc::new(AtomicBool::new(false)));
        assert!(crate::commands::dispatch(&mut app, "/format messages"));
        assert_eq!(app.config.as_ref().unwrap().api, Api::Completions);
        assert_eq!(app.format_override, None);
        assert_eq!(
            app.notice.as_deref(),
            Some("cannot change format during a turn")
        );
    }

    #[test]
    fn format_accepts_only_public_format_names() {
        let mut app = configured_app();
        assert!(crate::commands::dispatch(&mut app, "/format responses"));
        assert_eq!(app.config.as_ref().unwrap().api, Api::Completions);
        assert_eq!(
            app.notice.as_deref(),
            Some("usage: /format response|chat_completions|messages")
        );
    }

    #[test]
    fn markdown_toggle_repaints_without_changing_messages() {
        let mut app = test_app();
        let mut message = Message::assistant();
        message.text = "# Heading\n\n  **literal**".into();
        app.messages.push(message);
        let formatted = painted_lines(&mut app, 40);
        assert_eq!(app.paint_upto, 1);
        app.follow = false;

        assert!(crate::commands::dispatch(&mut app, "/markdown"));
        assert!(!app.markdown);
        assert!(app.paint_frozen.is_empty());
        assert!(!app.follow);
        app.notice = None;
        let plain = painted_lines(&mut app, 40);
        assert_eq!(plain[0].to_string(), "# Heading");
        assert_eq!(plain[2].to_string(), "  **literal**");
        assert_eq!(app.messages.len(), 1);
        assert_eq!(app.messages[0].text, "# Heading\n\n  **literal**");

        // The streaming tail uses the same setting as cached messages.
        app.cancel = Some(Arc::new(AtomicBool::new(false)));
        app.messages.push(Message::aside_assistant());
        app.messages[1].text = "`streaming`".into();
        assert_eq!(
            painted_lines(&mut app, 40).last().unwrap().to_string(),
            "`streaming`"
        );
        app.cancel = None;
        app.messages.pop();
        assert!(crate::commands::dispatch(&mut app, "/md"));
        assert!(app.markdown);
        app.notice = None;
        assert_eq!(painted_lines(&mut app, 40), formatted);

        crate::commands::dispatch(&mut app, "/markdown");
        crate::commands::mission::new_mission(&mut app);
        assert!(!app.markdown);
    }

    #[test]
    fn debug_toggles_response_headers() {
        let mut app = test_app();
        assert!(crate::commands::dispatch(&mut app, "/debug"));
        assert!(app.debug_headers);
        assert_eq!(app.notice.as_deref(), Some("debug: on"));
        assert!(crate::commands::dispatch(&mut app, "/debug"));
        assert!(!app.debug_headers);
        assert_eq!(app.notice.as_deref(), Some("debug: off"));
    }

    #[test]
    fn armed_request_warning_is_persistent_red_and_wraps() {
        use ratatui::{Terminal, backend::TestBackend, style::Color};
        let mut app = configured_app();
        for command in ["/request", "/request full", "/request slim"] {
            crate::commands::dispatch(&mut app, command);
            app.notice = Some("unrelated notice".into());
            app.input = "draft".into();
            for width in [45, 120] {
                let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
                terminal
                    .draw(|frame| crate::view::draw(frame, &mut app))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let red: String = buffer
                    .content
                    .iter()
                    .filter(|cell| cell.fg == Color::Red)
                    .map(|cell| cell.symbol())
                    .collect();
                assert!(red.contains("Request export armed"));
                assert!(red.contains("OAuth token"));
                assert!(red.contains("Do not share the output."));
            }
            crate::commands::dispatch(&mut app, command);
            let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
            terminal
                .draw(|frame| crate::view::draw(frame, &mut app))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(!text.contains("Request export armed"));
        }
    }

    #[test]
    fn request_scope_controls_context_and_repeating_cancels() {
        let mut app = configured_app();
        app.messages
            .push(Message::user("unique previous prompt".into()));
        app.stack = "unique stack reference".into();
        for (command, full) in [("/request", false), ("/request full", true)] {
            crate::commands::dispatch(&mut app, command);
            assert_eq!(
                app.request_dump,
                Some(if full {
                    crate::protocol::request::Scope::Full
                } else {
                    crate::protocol::request::Scope::Prompt
                })
            );
            crate::commands::dispatch(&mut app, "/request invalid");
            assert_eq!(
                app.request_dump,
                Some(if full {
                    crate::protocol::request::Scope::Full
                } else {
                    crate::protocol::request::Scope::Prompt
                })
            );
            crate::protocol::request::export(&mut app, "unique current prompt");
            let preview = &app.messages.last().unwrap().text;
            assert!(preview.contains("unique current prompt"));
            assert_eq!(preview.contains("unique previous prompt"), full);
            assert_eq!(preview.contains("unique stack reference"), full);
            assert_eq!(preview.contains("# Runtime"), full);
            assert!(app.request_dump.is_none());
        }
        crate::commands::dispatch(&mut app, "/request slim");
        assert_eq!(
            app.request_dump,
            Some(crate::protocol::request::Scope::Slim)
        );
        crate::protocol::request::export(&mut app, "slim prompt");
        let preview = &app.messages.last().unwrap().text;
        assert!(preview.contains("slim prompt"));
        assert!(!preview.contains("unique previous prompt"));
        assert!(!preview.contains("# Runtime"));
        assert!(!preview.contains("\"tools\""));
        crate::commands::dispatch(&mut app, "/request slim");
        crate::commands::dispatch(&mut app, "/request slim");
        assert!(app.request_dump.is_none());
        crate::commands::dispatch(&mut app, "/request");
        crate::commands::dispatch(&mut app, "/request full");
        assert_eq!(
            app.request_dump,
            Some(crate::protocol::request::Scope::Full)
        );
        crate::commands::dispatch(&mut app, "/request full");
        assert!(app.request_dump.is_none());
        crate::commands::dispatch(&mut app, "/request");
        crate::commands::dispatch(&mut app, "/request");
        assert!(app.request_dump.is_none());
    }

    #[test]
    fn request_copy_aliases_preserve_the_armed_scope() {
        let mut app = configured_app();
        for armed in ["/request", "/request full", "/request slim"] {
            crate::commands::dispatch(&mut app, armed);
            let scope = app.request_dump;
            for command in ["/request copy", "/request full copy", "/request slim copy"] {
                assert!(crate::commands::dispatch(&mut app, command));
                assert!(
                    app.notice
                        .as_deref()
                        .unwrap()
                        .contains("no request preview")
                );
                assert_eq!(app.request_dump, scope);
            }
            for command in ["/request copy slim", "/request slim copy extra"] {
                crate::commands::dispatch(&mut app, command);
                assert!(app.notice.as_deref().unwrap().starts_with("usage:"));
                assert_eq!(app.request_dump, scope);
            }
        }
    }

    #[test]
    fn failed_request_export_keeps_the_draft_and_armed_mode() {
        let mut app = configured_app();
        for command in ["/request", "/request full", "/request slim"] {
            crate::commands::dispatch(&mut app, command);
            let scope = app.request_dump;
            app.input = "! echo should-not-run".into();
            app.cursor = 5;
            crate::event::submit(&mut app);
            assert_eq!(app.input, "! echo should-not-run");
            assert_eq!(app.cursor, 5);
            assert_eq!(app.request_dump, scope);
            assert!(app.messages.is_empty());
            assert!(app.request_curl.is_none());
        }
    }

    #[test]
    fn request_export_clears_draft_without_persisting_the_prompt() {
        let mut app = configured_app();
        assert!(crate::commands::dispatch(&mut app, "/request"));
        app.input = "preview only".into();
        app.cursor = 5;
        let before = app.history.len();
        crate::event::submit(&mut app);
        assert!(app.request_dump.is_none());
        assert!(app.input.is_empty());
        assert_eq!(app.cursor, 0);
        assert_eq!(app.history.len(), before);
        assert_eq!(app.messages.len(), 1);
        assert!(app.mission.is_none());
        assert!(app.cancel.is_none());
        assert!(app.stream_rx.is_none());
        let script = app.request_curl.clone().unwrap();
        assert!(script.starts_with("curl "));
        assert!(!script.lines().any(|line| line.starts_with('#')));
        assert!(!script.contains("```"));
        let message = &app.messages[0];
        assert!(message.debug);
        assert!(matches!(message.role, crate::app::Role::Assistant));
        assert_eq!(message.text, format!("```sh\n{script}```"));
        assert!(crate::context::history(None, None, &app.messages).is_empty());
        let (lines, _) = crate::transcript::paint_slice(&app.messages, 80, false, false, true);
        assert!(lines.len() > 8);
        assert_eq!(app.request_curl.as_deref(), Some(script.as_str()));
        crate::commands::dispatch(&mut app, "/new");
        assert!(app.messages.is_empty());
        assert!(app.request_curl.is_none());
        crate::commands::dispatch(&mut app, "/request slim");
        crate::commands::dispatch(&mut app, "/request copy");
        assert!(
            app.notice
                .as_deref()
                .unwrap()
                .contains("no request preview")
        );
        assert_eq!(
            app.request_dump,
            Some(crate::protocol::request::Scope::Slim)
        );
    }

    #[test]
    fn context_previews_show_the_selected_wire_model() {
        let mut app = configured_app();
        let config = app.config.as_mut().unwrap();
        config.api_key = "private-test-key".into();
        config.auth_profile = Some("private-test-profile".into());
        for model in ["grok-4.6", "gpt-5.4"] {
            app.config.as_mut().unwrap().model = model.into();
            for command in ["/context", "/context raw"] {
                assert!(crate::commands::dispatch(&mut app, command));
                let Mode::Context { text, .. } = &app.mode else {
                    panic!("context pager did not open");
                };
                assert!(text.contains(&format!(
                    "# Runtime\nHarness: Lunar\nSelected model: {model}"
                )));
                assert!(!text.contains("private-test-key"));
                assert!(!text.contains("private-test-profile"));
                app.mode = Mode::Chat;
            }
        }
        assert!(app.messages.is_empty());
    }

    #[test]
    fn context_pager_closes_with_escape_or_q() {
        for code in [KeyCode::Esc, KeyCode::Char('q')] {
            let mut app = test_app();
            app.mode = Mode::Context {
                text: "context".into(),
                scroll: 0,
            };
            on_key(&mut app, key(KeyModifiers::NONE, code));
            assert!(matches!(app.mode, Mode::Chat));
        }
    }

    #[test]
    fn thinking_without_value_uses_the_model_levels() {
        let mut app = configured_app();
        let config = app.config.as_mut().unwrap();
        config.thinking = "high".into();
        config.thinking_levels = vec!["low".into(), "high".into(), "max".into()];
        app.input = "/thinking".into();
        app.cursor = app.input.len();
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
        assert!(matches!(app.mode, Mode::Thinking { cursor: 1 }));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Right));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
        assert!(matches!(app.mode, Mode::Chat));
        assert_eq!(app.config.unwrap().thinking, "max");
        assert_eq!(app.thinking_override, Some("max".into()));
    }

    #[test]
    fn thinking_rejects_values_outside_the_model_levels() {
        let mut app = configured_app();
        app.config.as_mut().unwrap().thinking_levels =
            vec!["low".into(), "high".into(), "max".into()];
        app.input = "/thinking medium".into();
        app.cursor = app.input.len();

        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));

        assert_eq!(app.config.unwrap().thinking, "off");
        assert_eq!(app.thinking_override, None);
        assert_eq!(app.notice.as_deref(), Some("usage: /thinking low|high|max"));
    }

    #[test]
    fn reopening_mission_restores_thinking() {
        let mut app = configured_app();
        let dir = std::env::temp_dir().join(format!(
            "lunar-thinking-resume-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("2026-08-19-1.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"type\":\"header\",\"id\":\"2026-08-19-1\",\"name\":\"Thinking\"}\n",
                "{\"type\":\"thinking\",\"level\":\"high\"}\n"
            ),
        )
        .unwrap();
        crate::commands::mission::load_mission(&mut app, &path);
        assert_eq!(app.thinking_override, Some("high".into()));
        assert_eq!(app.config.unwrap().thinking, "high");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reopening_mission_ignores_a_thinking_level_the_model_no_longer_allows() {
        let mut app = configured_app();
        let dir = std::env::temp_dir().join(format!(
            "lunar-thinking-resume-invalid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("2026-08-19-1.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"type\":\"header\",\"id\":\"2026-08-19-1\",\"name\":\"Thinking\"}\n",
                "{\"type\":\"thinking\",\"level\":\"max\"}\n"
            ),
        )
        .unwrap();

        crate::commands::mission::load_mission(&mut app, &path);

        assert_eq!(app.thinking_override, None);
        assert_eq!(app.config.as_ref().unwrap().thinking, "off");
        assert_eq!(
            app.notice.as_deref(),
            Some("saved thinking level is not supported by grok: max")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reopening_mission_keeps_the_missing_model_notice() {
        let mut app = configured_app();
        let dir = std::env::temp_dir().join(format!(
            "lunar-thinking-resume-missing-model-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("2026-08-19-1.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"type\":\"header\",\"id\":\"2026-08-19-1\",\"name\":\"Thinking\"}\n",
                "{\"type\":\"model\",\"provider\":\"openai\",\"id\":\"gpt-5\"}\n",
                "{\"type\":\"thinking\",\"level\":\"max\"}\n"
            ),
        )
        .unwrap();

        crate::commands::mission::load_mission(&mut app, &path);

        assert_eq!(app.thinking_override, None);
        assert_eq!(app.config.as_ref().unwrap().thinking, "off");
        assert_eq!(
            app.notice.as_deref(),
            Some("saved model openai / gpt-5 is no longer configured; using startup default")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reopening_mission_restores_usage() {
        let mut app = configured_app();
        let dir = std::env::temp_dir().join(format!(
            "lunar-usage-resume-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("2026-08-19-1.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"type\":\"header\",\"id\":\"2026-08-19-1\",\"name\":\"Usage\"}\n",
                "{\"type\":\"usage\",\"input\":100,\"output\":20,\"cache_read\":80,\"cache_write\":5}\n",
                "{\"type\":\"usage\",\"input\":30,\"output\":10,\"cache_read\":20,\"cache_write\":2}\n"
            ),
        )
        .unwrap();
        crate::commands::mission::load_mission(&mut app, &path);
        assert_eq!(app.usage.input, 130);
        assert_eq!(app.usage.output, 30);
        assert_eq!(app.usage.cache_read, 100);
        assert_eq!(app.usage.cache_write, 7);
        assert_eq!(app.last_prompt, 52);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stats_show_total_input_split_and_current_context() {
        let mut app = configured_app();
        app.config.as_mut().unwrap().window = Some(1_000_000);
        app.usage = Usage {
            input: 30_000,
            output: 8_500,
            cache_read: 2_000_000,
            cache_write: 100_000,
        };
        app.last_prompt = 150_000;

        assert_eq!(
            stats_line(&app),
            "↑2.1M (U30k R2.0M W100k) ↓8.5k ctx 150k/1.0M (15.0%)"
        );
    }

    #[test]
    fn window_controls_both_stats_and_the_full_context_check() {
        let mut app = configured_app();
        app.config.as_mut().unwrap().window = Some(272_000);
        commands::dispatch(&mut app, "/window 128k");
        assert_eq!(stats_line(&app), "ctx —/128k");
        for invalid in ["0", "-1", "1.5k", "5000m", "42k extra"] {
            commands::dispatch(&mut app, &format!("/window {invalid}"));
            assert_eq!(app.context_window(), Some(128_000));
        }
        app.last_prompt = 128_000;
        crate::turn::send_prompt(&mut app, "not sent".into());
        assert_eq!(app.notice.as_deref(), Some("context window full"));
        commands::dispatch(&mut app, "/window reset");
        assert_eq!(app.context_window(), Some(272_000));
    }

    #[test]
    fn stats_show_context_window_before_usage() {
        let mut app = configured_app();
        app.config.as_mut().unwrap().window = Some(272_000);

        assert_eq!(stats_line(&app), "ctx —/272k");
    }

    #[test]
    fn stats_show_context_count_without_window() {
        let mut app = configured_app();
        app.last_prompt = 42_000;

        for window in [None, Some(0)] {
            app.config.as_mut().unwrap().window = window;
            assert_eq!(stats_line(&app), "ctx 42k");
        }
        app.config = None;
        assert_eq!(stats_line(&app), "ctx 42k");
    }

    #[test]
    fn stats_omit_context_when_count_and_window_are_unknown() {
        let mut app = configured_app();

        for window in [None, Some(0)] {
            app.config.as_mut().unwrap().window = window;
            assert_eq!(stats_line(&app), "");
        }
        assert_eq!(stats_line(&test_app()), "");
    }

    #[test]
    fn stats_omit_unreported_cache_components() {
        let mut app = configured_app();
        app.usage = Usage {
            input: 30_000,
            output: 0,
            cache_read: 2_000_000,
            cache_write: 0,
        };

        assert_eq!(stats_line(&app), "↑2.0M (U30k R2.0M)");
    }

    #[test]
    fn thinking_override_does_not_carry_to_new_mission() {
        let mut app = configured_app();
        app.input = "/thinking high".into();
        app.cursor = app.input.len();
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
        assert_eq!(app.thinking_override, Some("high".into()));
        crate::commands::mission::new_mission(&mut app);
        assert_eq!(app.thinking_override, None);
        assert_eq!(app.config.unwrap().thinking, "off");
    }

    #[test]
    fn multiline_paste_inserts_without_sending() {
        let mut app = test_app();
        app.input = "ab".into();
        app.cursor = 1;
        on_paste(&mut app, "one\r\ntwo\rthree");
        assert_eq!(app.input, "aone\ntwo\nthreeb");
        assert_eq!(app.cursor, 14);
        assert!(app.messages.is_empty());
        assert_eq!(app.notice, None);
    }

    #[test]
    fn shift_enter_inserts_newline() {
        let mut app = test_app();
        app.input = "ab".into();
        app.cursor = 1;
        on_key(&mut app, key(KeyModifiers::SHIFT, KeyCode::Enter));
        assert_eq!(app.input, "a\nb");
        assert_eq!(app.cursor, 2);
        assert!(app.messages.is_empty());
    }

    #[test]
    fn ctrl_j_inserts_newline() {
        let mut app = test_app();
        app.input = "hi".into();
        app.cursor = 2;
        on_key(&mut app, key(KeyModifiers::CONTROL, KeyCode::Char('j')));
        assert_eq!(app.input, "hi\n");
        assert_eq!(app.cursor, 3);
    }

    #[test]
    fn enter_still_sends() {
        let mut app = test_app();
        app.input = "hi".into();
        app.cursor = 2;
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
        assert_eq!(app.input, "");
        assert_eq!(app.notice.as_deref(), Some("no model configured"));
    }

    #[test]
    fn shift_enter_does_not_accept_completion() {
        let mut app = test_app();
        app.input = "/he".into();
        app.cursor = 3;
        on_key(&mut app, key(KeyModifiers::SHIFT, KeyCode::Enter));
        assert_eq!(app.input, "/he\n");
        assert_eq!(app.notice, None);
    }

    #[test]
    fn arrows_walk_history_and_restore_draft() {
        let mut app = test_app();
        app.history = vec!["one".into(), "two".into()];
        app.input = "draft".into();
        app.cursor = 5;
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Up));
        assert_eq!(app.input, "two");
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Up));
        assert_eq!(app.input, "one");
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Down));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Down));
        assert_eq!(app.input, "draft");
    }

    #[test]
    fn multiline_arrows_move_cursor_in_buffer() {
        let mut app = test_app();
        app.history = vec!["previous prompt".into()];
        app.input = "first\nxy\nthird".into();
        app.cursor = 8;

        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Up));
        assert_eq!(app.input, "first\nxy\nthird");
        assert_eq!(app.cursor, 2);

        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Down));
        assert_eq!(app.cursor, 8);
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Down));
        assert_eq!(app.cursor, 11);
    }

    #[test]
    fn wrapped_arrows_move_cursor_in_buffer() {
        let mut app = test_app();
        app.history = vec!["previous prompt".into()];
        app.input = "abcdefghijkl".into();
        app.cursor = app.input.len();

        crate::event::on_key_with_width(&mut app, key(KeyModifiers::NONE, KeyCode::Up), 4);
        assert_eq!(app.input, "abcdefghijkl");
        assert_eq!(app.cursor, 8);
        crate::event::on_key_with_width(&mut app, key(KeyModifiers::NONE, KeyCode::Up), 4);
        assert_eq!(app.cursor, 4);
        crate::event::on_key_with_width(&mut app, key(KeyModifiers::NONE, KeyCode::Up), 4);
        assert_eq!(app.cursor, 0);

        crate::event::on_key_with_width(&mut app, key(KeyModifiers::NONE, KeyCode::Down), 4);
        assert_eq!(app.cursor, 4);
    }

    #[test]
    fn up_from_typed_command_walks_history() {
        let mut app = test_app();
        app.history = vec!["previous prompt".into()];
        app.input = "/help".into();
        app.cursor = 5;
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Up));
        assert_eq!(app.input, "previous prompt");
    }

    #[test]
    fn at_completes_a_path_and_escape_leaves_it() {
        let mut app = test_app();
        app.history = vec!["previous prompt".into()];
        for c in "@Cargo.toml".chars() {
            on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char(c)));
        }
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Up));
        assert_eq!(app.input, "@Cargo.toml");
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
        assert_eq!(app.input, "Cargo.toml ");
        assert!(app.messages.is_empty());

        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('@')));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Esc));
        assert!(app.input.ends_with('@'));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Esc));
        assert!(app.input.is_empty());
    }

    #[test]
    fn up_cycles_completion_when_several_commands_match() {
        let mut app = test_app();
        app.history = vec!["previous prompt".into()];
        app.input = "/".into();
        app.cursor = 1;
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Up));
        assert_eq!(app.input, "/");
        assert_eq!(app.complete_sel, crate::commands::COMMANDS.len() - 1);
    }

    #[test]
    fn reverse_search_cycles_and_escape_restores_draft() {
        let mut app = test_app();
        app.history = vec!["cargo test".into(), "git status".into(), "cargo fmt".into()];
        app.input = "draft".into();
        app.cursor = 5;
        on_key(&mut app, key(KeyModifiers::CONTROL, KeyCode::Char('r')));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('c')));
        assert_eq!(app.search.as_ref().unwrap().matched, Some(2));
        on_key(&mut app, key(KeyModifiers::CONTROL, KeyCode::Char('r')));
        assert_eq!(app.search.as_ref().unwrap().matched, Some(0));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Esc));
        assert_eq!(app.input, "draft");
    }

    #[test]
    fn reverse_search_enter_accepts_without_submitting() {
        let mut app = test_app();
        app.history = vec!["cargo test".into()];
        on_key(&mut app, key(KeyModifiers::CONTROL, KeyCode::Char('r')));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('t')));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
        assert_eq!(app.input, "cargo test");
        assert!(app.messages.is_empty());
    }

    #[test]
    fn char_wrap_keeps_hard_newlines() {
        assert_eq!(char_wrap("ab\ncd", 10), vec!["ab", "cd"]);
        assert_eq!(char_wrap("hello\n", 10), vec!["hello", ""]);
        assert_eq!(char_wrap("abcd", 2), vec!["ab", "cd"]);
        assert_eq!(char_wrap("ab\ncdef", 2), vec!["ab", "cd", "ef"]);
    }

    #[test]
    fn cursor_follows_hard_newline() {
        assert_eq!(cursor_xy("ab\ncd", 3, 10), (1, 0));
        assert_eq!(cursor_xy("ab\ncd", 5, 10), (1, 2));
        assert_eq!(cursor_xy("hello", 5, 5), (1, 0));
    }

    #[test]
    fn tools_in_a_round_keep_call_order() {
        let cancel = AtomicBool::new(false);
        let calls = vec![
            ToolCall {
                id: "1".into(),
                name: "read".into(),
                arguments: r#"{"path":"Cargo.toml"}"#.into(),
            },
            ToolCall {
                id: "2".into(),
                name: "read".into(),
                arguments: r#"{"path":"LICENSE"}"#.into(),
            },
        ];
        let results = run_tools_parallel(&calls, &cancel);
        assert_eq!(results[0].id, "1");
        assert_eq!(results[1].id, "2");
        assert!(results[0].content.contains("lunar"));
        assert!(results[1].content.contains("MIT"));
    }

    #[test]
    fn paint_cache_freezes_finished_messages() {
        let mut app = test_app();
        app.messages.push(Message::user("hello".into()));
        let first = painted_lines(&mut app, 40).len();
        assert_eq!(app.paint_upto, 1);
        let frozen = app.paint_frozen.len();
        app.messages.push(Message::user("again".into()));
        let second = painted_lines(&mut app, 40).len();
        assert_eq!(app.paint_upto, 2);
        assert_eq!(app.paint_frozen.len(), frozen + second - first);
    }

    #[test]
    fn truncated_calls_are_not_executed() {
        let calls = vec![ToolCall {
            id: "1".into(),
            name: "bash".into(),
            arguments: r#"{"command":"echo should-not-run"}"#.into(),
        }];
        let results = skipped_truncated(&calls);
        assert_eq!(results[0].id, "1");
        assert!(results[0].content.contains("token limit"));
        assert!(!results[0].content.contains("should-not-run"));
    }

    #[test]
    fn debug_usage_card_shows_per_response_token_split() {
        let mut app = test_app();
        app.debug_headers = true;
        app.messages.push(Message::assistant());
        app.active_assistant = Some(0);
        let (tx, rx) = mpsc::channel();
        tx.send(crate::protocol::StreamEvent::Usage(Usage {
            input: 8_000,
            output: 620,
            cache_read: 4_340,
            cache_write: 0,
        }))
        .unwrap();
        app.stream_rx = Some(rx);

        crate::turn::drain_stream(&mut app);

        assert!(app.messages[0].debug);
        assert_eq!(app.messages[0].tool_title, "usage");
        assert_eq!(
            app.messages[0].text,
            "input: 12,340 (uncached: 8,000, cache read: 4,340)\noutput: 620\ntotal: 12,960"
        );
        assert_eq!(app.active_assistant, Some(1));
    }

    #[test]
    fn working_text_is_thinking_until_tools() {
        let mut app = test_app();
        app.messages.push(Message::assistant());
        assert_eq!(working_text(&app), " Thinking...");
        app.messages.last_mut().unwrap().tool_calls.push(ToolCall {
            id: "1".into(),
            name: "bash".into(),
            arguments: "{}".into(),
        });
        assert_eq!(working_text(&app), " Running tools...");
    }

    #[test]
    fn btw_snapshot_describes_running_tools() {
        let mut app = test_app();
        app.rounds = 2;
        let mut assistant = Message::assistant();
        assistant.text = "I will inspect it.".into();
        assistant.thinking = "Need the source.".into();
        assistant.tool_calls.push(ToolCall {
            id: "1".into(),
            name: "bash".into(),
            arguments: r#"{"command":"sleep 60"}"#.into(),
        });
        app.messages.push(assistant);
        app.active_assistant = Some(0);
        app.turn_phase_started = Some(std::time::Instant::now());

        let snapshot = btw_snapshot(&app);

        assert!(snapshot.contains("Main turn phase: running tools"));
        assert!(snapshot.contains("Completed tool rounds: 2"));
        assert!(snapshot.contains("bash with arguments: {\"command\":\"sleep 60\"}"));
        assert!(snapshot.contains("Reasoning so far:\nNeed the source."));
        assert!(snapshot.contains("Answer so far:\nI will inspect it."));
    }

    #[test]
    fn btw_snapshot_describes_thinking_and_streaming() {
        let mut app = test_app();
        app.messages.push(Message::assistant());
        app.active_assistant = Some(0);
        assert!(btw_snapshot(&app).contains("Main turn phase: thinking/reasoning"));

        app.messages[0].text = "partial".into();
        assert!(btw_snapshot(&app).contains("Main turn phase: streaming answer"));
    }

    #[test]
    fn long_clock_gap_only_interrupts_an_active_turn() {
        let before = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let after = before + Duration::from_secs(31);
        assert!(resumed_during_turn(true, before, after));
        assert!(!resumed_during_turn(false, before, after));
        assert!(!resumed_during_turn(
            true,
            before,
            before + Duration::from_secs(30)
        ));
        assert!(!resumed_during_turn(true, after, before));
    }

    #[test]
    fn resume_interrupt_preserves_partial_output() {
        let mut app = test_app();
        app.cancel = Some(Arc::new(AtomicBool::new(false)));
        let (_tx, rx) = mpsc::channel();
        app.stream_rx = Some(rx);
        let mut assistant = Message::assistant();
        assistant.text = "partial answer".into();
        app.messages.push(assistant);
        app.active_assistant = Some(0);

        interrupt_resumed_turn(&mut app);

        assert!(app.cancel.is_none());
        assert!(app.stream_rx.is_none());
        assert_eq!(app.messages.last().unwrap().text, "partial answer");
        assert_eq!(
            app.notice.as_deref(),
            Some("computer resumed; interrupted model stream")
        );
    }

    #[test]
    fn esc_aborts_a_turn_immediately() {
        let mut app = test_app();
        app.cancel = Some(Arc::new(AtomicBool::new(false)));
        let (_tx, rx) = mpsc::channel();
        app.stream_rx = Some(rx);
        app.messages.push(Message::assistant());
        app.active_assistant = Some(0);
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Esc));
        assert!(app.cancel.is_none());
        assert!(app.stream_rx.is_none());
        assert!(app.messages.is_empty());
        assert_eq!(app.notice.as_deref(), Some("aborted"));
    }

    #[test]
    fn abort_after_tool_calls_adds_matching_outputs_without_duplicate_assistant() {
        let mut app = test_app();
        let dir = std::env::temp_dir().join(format!("lunar-abort-tools-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.mission = Some(crate::mission::Mission {
            path: dir.join("mission.jsonl"),
            id: "mission".into(),
            name: None,
        });
        app.cancel = Some(Arc::new(AtomicBool::new(false)));
        let (_tx, rx) = mpsc::channel();
        app.stream_rx = Some(rx);
        let mut assistant = Message::assistant();
        assistant.text = "calling".into();
        assistant.tool_calls = vec![
            ToolCall {
                id: "call_1".into(),
                name: "read".into(),
                arguments: "{}".into(),
            },
            ToolCall {
                id: "call_2".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            },
        ];
        app.messages.push(assistant);
        app.active_assistant = Some(0);
        crate::mission::append(
            app.mission.as_ref().unwrap(),
            &crate::mission::assistant_line(
                "calling",
                &app.messages.last().unwrap().tool_calls,
                None,
            ),
        )
        .unwrap();

        abort_turn(&mut app);

        assert_eq!(app.messages.len(), 3);
        assert!(matches!(app.messages[0].role, crate::app::Role::Assistant));
        assert!(matches!(app.messages[1].role, crate::app::Role::Tool));
        assert!(matches!(app.messages[2].role, crate::app::Role::Tool));
        assert_eq!(app.messages[1].tool_id, "call_1");
        assert_eq!(app.messages[2].tool_id, "call_2");
        assert_eq!(app.messages[1].text, "aborted");
        assert_eq!(app.messages[2].text, "aborted");
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(dir.join("mission.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["type"], "assistant");
        assert_eq!(lines[1]["id"], "call_1");
        assert_eq!(lines[2]["id"], "call_2");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn tall_app() -> App {
        let mut app = test_app();
        app.transcript_w = 40;
        app.transcript_h = 8;
        for i in 0..12 {
            app.messages.push(Message::user(format!("line {i}")));
        }
        let max = painted_lines(&mut app, 40).len().saturating_sub(8);
        app.scroll = max;
        app.follow = true;
        app
    }

    #[test]
    fn model_picker_shows_a_cursor_only_while_searching() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = configured_app();
        app.input = "saved draft".into();
        app.cursor = app.input.len();
        app.mode = Mode::Model {
            items: Vec::new(),
            cursor: 0,
            page_size: 0,
            query: None,
        };
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        for (key_code, searching) in [
            (None, false),
            (Some(KeyCode::Char('/')), true),
            (Some(KeyCode::Char('界')), true),
            (Some(KeyCode::Esc), false),
        ] {
            if let Some(code) = key_code {
                on_key(&mut app, key(KeyModifiers::NONE, code));
            }
            terminal
                .draw(|frame| crate::view::draw_editor(frame, frame.area(), &mut app))
                .unwrap();
            let backend = terminal.backend();
            assert_eq!(backend.cursor_visible(), searching);
            let buffer = backend.buffer();
            let text = buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(!text.contains("saved draft"));
            if searching {
                let position = backend.cursor_position();
                assert_eq!(position.y, 1);
                let row: String = (0..position.x)
                    .map(|x| buffer[(x, position.y)].symbol())
                    .collect();
                let Mode::Model {
                    query: Some(query), ..
                } = &app.mode
                else {
                    unreachable!()
                };
                assert_eq!(row.trim_end(), format!("/{query}"));
            }
            assert_eq!(app.input, "saved draft");
        }
    }

    #[test]
    fn model_search_finds_and_selects_models_outside_the_current_page() {
        use ratatui::{Terminal, backend::TestBackend};

        for target in ["model-01", "model-30"] {
            let mut app = configured_app();
            let config = app.config.clone().unwrap();
            app.mode = Mode::Model {
                items: (1..=30)
                    .map(|i| {
                        let id = format!("model-{i:02}");
                        let mut config = config.clone();
                        config.model = id.clone();
                        crate::lua::ModelChoice {
                            provider: config.provider.clone(),
                            alias: None,
                            id,
                            config: Some(config),
                            error: None,
                        }
                    })
                    .collect(),
                cursor: 15,
                page_size: 0,
                query: None,
            };
            let mut terminal = Terminal::new(TestBackend::new(100, 8)).unwrap();
            terminal
                .draw(|frame| crate::view::draw_editor(frame, frame.area(), &mut app))
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(
                !text.contains(target),
                "target must start outside the visible page"
            );

            on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('/')));
            for c in target.chars() {
                on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char(c)));
            }
            terminal
                .draw(|frame| crate::view::draw_editor(frame, frame.area(), &mut app))
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(text.contains("page 1/1 · models 1–1 of 1"), "{text}");
            assert!(text.contains(&format!(" / {target}")), "{text}");
            on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
            assert_eq!(app.config.as_ref().unwrap().model, target);
        }
    }

    #[test]
    fn model_page_arrows_use_visible_rows_and_stop_at_page_boundaries() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = configured_app();
        app.mode = Mode::Model {
            items: (0..11)
                .map(|i| crate::lua::ModelChoice {
                    provider: "custom".into(),
                    alias: None,
                    id: format!("model-{i}"),
                    config: None,
                    error: None,
                })
                .collect(),
            cursor: 2,
            page_size: 0,
            query: None,
        };
        let mut terminal = Terminal::new(TestBackend::new(100, 8)).unwrap();
        terminal
            .draw(|frame| crate::view::draw_editor(frame, frame.area(), &mut app))
            .unwrap();
        for (code, expected) in [
            (KeyCode::Left, 2),
            (KeyCode::Right, 6),
            (KeyCode::Right, 10),
            (KeyCode::Right, 10),
            (KeyCode::Left, 6),
            (KeyCode::Left, 2),
            (KeyCode::Down, 3),
            (KeyCode::Right, 7),
            (KeyCode::Right, 10),
            (KeyCode::Left, 6),
            (KeyCode::Left, 2),
        ] {
            on_key(&mut app, key(KeyModifiers::NONE, code));
            assert!(
                matches!(app.mode, Mode::Model { cursor, page_size: 4, .. } if cursor == expected)
            );
        }
        // A taller picker repages the same selection and changes the jump size.
        let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
        terminal
            .draw(|frame| crate::view::draw_editor(frame, frame.area(), &mut app))
            .unwrap();
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Right));
        assert!(matches!(
            app.mode,
            Mode::Model {
                cursor: 8,
                page_size: 6,
                ..
            }
        ));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Right));
        assert!(matches!(app.mode, Mode::Model { cursor: 8, .. }));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Left));
        assert!(matches!(app.mode, Mode::Model { cursor: 2, .. }));

        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('/')));
        for c in "model-".chars() {
            on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char(c)));
        }
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Right));
        assert!(matches!(app.mode, Mode::Model { cursor: 6, .. }));
        // Filtering to two matches leaves no second page.
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('1')));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Right));
        assert!(matches!(app.mode, Mode::Model { cursor: 0, .. }));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('x')));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Right));
        assert!(matches!(app.mode, Mode::Model { cursor: 0, .. }));
        let mut terminal = Terminal::new(TestBackend::new(100, 2)).unwrap();
        terminal
            .draw(|frame| crate::view::draw_editor(frame, frame.area(), &mut app))
            .unwrap();
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Left));
        assert!(matches!(
            app.mode,
            Mode::Model {
                cursor: 0,
                page_size: 0,
                ..
            }
        ));
    }

    #[test]
    fn model_search_filters_navigation_and_escape_clears_first() {
        let mut app = configured_app();
        let grok = app.config.clone().unwrap();
        let mut gpt = grok.clone();
        gpt.provider = "openai".into();
        gpt.model = "gpt-5".into();
        app.mode = Mode::Model {
            items: vec![
                crate::lua::ModelChoice {
                    provider: "xai".into(),
                    alias: Some("grok".into()),
                    id: "grok".into(),
                    config: Some(grok),
                    error: None,
                },
                crate::lua::ModelChoice {
                    provider: "openai".into(),
                    alias: Some("gpt5".into()),
                    id: "gpt-5".into(),
                    config: Some(gpt),
                    error: None,
                },
            ],
            cursor: 0,
            page_size: 0,
            query: None,
        };

        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('/')));
        for c in "OPEN".chars() {
            on_key(&mut app, key(KeyModifiers::SHIFT, KeyCode::Char(c)));
        }
        assert!(matches!(
            &app.mode,
            Mode::Model {
                query: Some(query),
                ..
            } if query == "OPEN"
        ));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Esc));
        assert!(matches!(app.mode, Mode::Model { query: None, .. }));

        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char('/')));
        for c in "open".chars() {
            on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Char(c)));
        }
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::Enter));
        assert_eq!(app.config.as_ref().unwrap().provider, "openai");
        assert!(matches!(app.mode, Mode::Chat));
    }

    #[test]
    fn page_up_leaves_follow() {
        let mut app = tall_app();
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::PageUp));
        assert!(!app.follow);
        assert!(app.scroll < painted_lines(&mut app, 40).len().saturating_sub(8));
    }

    #[test]
    fn page_down_to_end_follows_again() {
        let mut app = tall_app();
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::PageUp));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::PageDown));
        on_key(&mut app, key(KeyModifiers::NONE, KeyCode::PageDown));
        assert!(app.follow);
    }

    #[test]
    fn ctrl_home_goes_to_top() {
        let mut app = tall_app();
        on_key(&mut app, key(KeyModifiers::CONTROL, KeyCode::Home));
        assert_eq!(app.scroll, 0);
        assert!(!app.follow);
    }

    #[test]
    fn wheel_does_nothing_in_resume() {
        let mut app = tall_app();
        app.mode = Mode::Resume {
            items: Vec::new(),
            cursor: 0,
            title: "resume".into(),
            query: None,
        };
        let before = app.scroll;
        on_mouse(
            &mut app,
            MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(app.scroll, before);
        assert!(app.follow);
    }

    #[test]
    fn submit_jumps_to_tail() {
        let mut app = tall_app();
        app.follow = false;
        app.scroll = 0;
        jump_to_tail(&mut app);
        assert!(app.follow);
    }
}
