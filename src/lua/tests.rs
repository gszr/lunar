use super::*;
use crate::protocol::Api;
use std::fs;
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<String>)>,
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            set_var(k, v.as_deref());
        }
    }
}

fn isolate(vars: &[(&str, &str)]) -> EnvGuard {
    let lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
    const KEYS: &[&str] = &["LUNAR_HOME", "XAI_API_KEY"];
    let saved = KEYS
        .iter()
        .map(|k| ((*k).to_string(), std::env::var(k).ok()))
        .collect();
    for k in KEYS {
        set_var(k, None);
    }
    for (k, v) in vars {
        set_var(k, Some(v));
    }
    EnvGuard { _lock: lock, saved }
}

fn set_var(key: &str, val: Option<&str>) {
    unsafe {
        match val {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
}

fn scratch() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lunar-lua-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_init(dir: &Path, src: &str) -> std::path::PathBuf {
    let path = dir.join("init.lua");
    fs::write(&path, src).unwrap();
    path
}

const SAMPLE: &str = r#"
return {
  models = {
  grok46 = { id = "grok-4.6", window = 500000, api = "completions" },
},
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = {
      "grok46",
      { id = "grok-4.5", api = "completions" },
    },
  },
},
  defaults = {
  provider = "xai",
  model = "grok46",
},
}
"#;

#[test]
fn project_config_overrides_user_config_by_key() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let user_dir = scratch();
    let project_dir = scratch();
    let user = write_init(
        &user_dir,
        r#"return {
  models = {
    shared = { id = "global-model" },
    global_only = { id = "global-only" },
  },
  providers = {
    global = {
      base_url = "https://global.example/v1",
      key_name = "XAI_API_KEY",
      models = { "global_only" },
    },
    shared = {
      base_url = "https://old.example/v1",
      key_name = "XAI_API_KEY",
      models = { "shared" },
    },
  },
  defaults = { provider = "global", model = "global_only" },
}"#,
    );
    let project = write_init(
        &project_dir,
        r#"return {
  models = { shared = { id = "project-model", api = "responses" } },
  providers = {
    shared = {
      base_url = "https://project.example/v1",
      key_name = "XAI_API_KEY",
      models = { "shared" },
    },
  },
  defaults = { provider = "shared", model = "shared" },
}"#,
    );

    let loaded = load_paths(&user, &project, &user_dir).unwrap();
    let config = loaded.config.unwrap();
    assert_eq!(config.model, "project-model");
    assert_eq!(config.base_url, "https://project.example/v1");
    assert_eq!(config.api, Api::Responses);
    assert_eq!(loaded.models.len(), 2);
    assert!(
        loaded
            .models
            .iter()
            .any(|choice| choice.provider == "global")
    );
}

#[test]
fn parent_config_fallback_merges_user_stack_and_resolves_parent_paths() {
    let dir = scratch();
    let control = dir.join("control");
    let parent = dir.join("stack");
    let project = parent.join("backend");
    fs::create_dir_all(&control).unwrap();
    fs::create_dir_all(parent.join(".lunar")).unwrap();
    fs::create_dir_all(&project).unwrap();
    let user = write_init(
        &control,
        "return { stack = { components = { shared = { location = 'shared' }, backend = { location = 'old' } } } }",
    );
    write_init(
        &parent.join(".lunar"),
        "return { stack = { components = { backend = { location = 'backend' }, frontend = { location = 'frontend' } } } }",
    );
    let loaded = load_paths(&user, &project.join(".lunar/init.lua"), &control).unwrap();
    for (name, path) in [
        ("backend", project),
        ("frontend", parent.join("frontend")),
        ("shared", control.join("shared")),
    ] {
        assert!(
            loaded
                .stack
                .contains(&format!("{name}: `{}`", path.display()))
        );
    }
    assert!(
        !loaded
            .stack
            .contains(&format!("backend: `{}`", control.join("old").display()))
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn local_config_prevents_parent_fallback_even_when_empty_or_invalid() {
    let dir = scratch();
    let project = dir.join("project");
    fs::create_dir_all(dir.join(".lunar")).unwrap();
    fs::create_dir_all(project.join(".lunar")).unwrap();
    write_init(&dir.join(".lunar"), "error('parent must not run')");
    let local = write_init(&project.join(".lunar"), "return {}");
    let user = dir.join("missing.lua");
    let loaded = load_paths(&user, &local, &dir).unwrap();
    assert!(loaded.config.is_none());
    assert!(loaded.stack.is_empty());

    write_init(&dir.join(".lunar"), "return {}");
    write_init(&project.join(".lunar"), "error('local failure')");
    let error = load_paths(&user, &local, &dir).err().unwrap();
    assert!(error.contains("local failure"));
    assert!(error.contains(&local.display().to_string()));

    fs::remove_file(&local).unwrap();
    fs::create_dir(&local).unwrap();
    assert!(load_paths(&user, &local, &dir).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn config_fallback_stops_after_immediate_parent() {
    let dir = scratch();
    let project = dir.join("parent/project");
    fs::create_dir_all(dir.join(".lunar")).unwrap();
    fs::create_dir_all(&project).unwrap();
    write_init(&dir.join(".lunar"), "error('grandparent must not run')");
    let loaded = load_paths(
        &dir.join("missing.lua"),
        &project.join(".lunar/init.lua"),
        &dir,
    )
    .unwrap();
    assert!(loaded.config.is_none());
    assert!(loaded.models.is_empty());
    assert!(loaded.stack.is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn project_without_defaults_inherits_user_defaults() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let user_dir = scratch();
    let project_dir = scratch();
    let user = write_init(&user_dir, SAMPLE);
    let project = write_init(
        &project_dir,
        r#"return { models = { extra = { id = "extra" } } }"#,
    );

    let loaded = load_paths(&user, &project, &user_dir).unwrap();
    assert_eq!(loaded.config.unwrap().model, "grok-4.6");
}

#[test]
fn project_defaults_can_override_user_thinking_default() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let user_dir = scratch();
    let user = write_init(
        &user_dir,
        r#"return {
  models = {
    grok = {
      id = "grok",
      thinking = { "low", "high", default = "low" },
    },
  },
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      models = { "grok" },
    },
  },
  defaults = { provider = "xai", model = "grok", thinking = "low" },
}"#,
    );
    let project = write_init(
        &scratch(),
        r#"return {
  defaults = { provider = "xai", model = "grok", thinking = "high" },
}"#,
    );

    let loaded = load_paths(&user, &project, &user_dir).unwrap();
    assert_eq!(loaded.config.unwrap().thinking, "high");
}

#[test]
fn missing_file_is_unconfigured() {
    let _e = isolate(&[]);
    let loaded = load_path(&scratch().join("init.lua")).unwrap();
    assert!(loaded.config.is_none());
    assert!(loaded.models.is_empty());
    assert_eq!(loaded.notice, None);
}

#[test]
fn user_control_modules_can_be_required() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let user_dir = scratch();
    fs::write(
        user_dir.join("models.lua"),
        "return { grok = { id = 'from-file' } }\n",
    )
    .unwrap();
    fs::create_dir(user_dir.join("providers")).unwrap();
    fs::write(
        user_dir.join("providers/init.lua"),
        r#"return {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = { "grok" },
  },
}"#,
    )
    .unwrap();
    let path = write_init(
        &user_dir,
        r#"return {
  models = require("models"),
  providers = require("providers"),
  defaults = { provider = "xai", model = "grok" },
}"#,
    );

    let loaded = load_path(&path).unwrap();

    assert_eq!(loaded.config.unwrap().model, "from-file");
}

#[test]
fn project_init_requires_from_user_control() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let user_dir = scratch();
    fs::write(
        user_dir.join("models.lua"),
        "return { grok = { id = 'from-control' } }\n",
    )
    .unwrap();
    let project = write_init(
        &scratch(),
        r#"return {
  models = require("models"),
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      models = { "grok" },
    },
  },
  defaults = { provider = "xai", model = "grok" },
}"#,
    );

    let loaded = load_paths(&user_dir.join("init.lua"), &project, &user_dir).unwrap();

    assert_eq!(loaded.config.unwrap().model, "from-control");
}

#[test]
fn require_does_not_search_project_or_cwd() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let user_dir = scratch();
    let project_dir = scratch();
    fs::write(
        project_dir.join("models.lua"),
        "return { grok = { id = 'from-project' } }\n",
    )
    .unwrap();
    let project = write_init(
        &project_dir,
        r#"return {
  models = require("models"),
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      models = { "grok" },
    },
  },
  defaults = { provider = "xai", model = "grok" },
}"#,
    );

    let error = load_paths(&user_dir.join("init.lua"), &project, &user_dir)
        .err()
        .unwrap();
    assert!(error.contains("module"), "{error}");
}

#[test]
fn syntax_error_cannot_send() {
    let _e = isolate(&[]);
    let path = write_init(&scratch(), "this is not lua {");
    let error = load_path(&path).err().unwrap();
    assert!(error.contains("init.lua"), "{error}");
}

#[test]
fn no_defaults_has_catalog_but_cannot_send() {
    let _e = isolate(&[]);
    let path = write_init(
        &scratch(),
        r#"return {
  models = { grok46 = { id = "grok-4.6" } },
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      models = { "grok46" },
    },
  },
}"#,
    );
    let loaded = load_path(&path).unwrap();
    assert!(loaded.config.is_none());
    assert_eq!(loaded.models.len(), 1);
}

#[test]
fn window_override_follows_the_mission_and_reset_uses_lua_defaults() {
    use crate::commands::{dispatch, mission::load_mission};
    let home = scratch();
    let _env = isolate(&[
        ("LUNAR_HOME", home.to_str().unwrap()),
        ("XAI_API_KEY", "key"),
    ]);
    let path = write_init(
        &home,
        &SAMPLE.replace("defaults = {", "defaults = { window = 256000,"),
    );
    let mut app = crate::app::App::new(load_path(&path).unwrap());
    dispatch(&mut app, "/window");
    assert_eq!(
        app.notice.as_deref(),
        Some("context window: 256000 (model: 500000)")
    );
    dispatch(&mut app, "/window 1m");
    assert_eq!(app.context_window(), Some(1_000_000));
    assert!(app.mission.is_none());
    crate::turn::persist_value(&mut app, &crate::mission::user_line("hello"));
    let path = app.mission.as_ref().unwrap().path.clone();
    dispatch(&mut app, "/new");
    assert_eq!(app.context_window(), Some(256_000));
    load_mission(&mut app, &path);
    assert_eq!(app.context_window(), Some(1_000_000));
    dispatch(&mut app, "/window reset");
    load_mission(&mut app, &path);
    assert_eq!(app.context_window(), Some(256_000));
    dispatch(&mut app, "/window 123456");
    assert_eq!(app.context_window(), Some(123_456));
    let model = app.models[1].clone();
    crate::commands::model::select_model(&mut app, model, true);
    assert_eq!(app.context_window(), Some(256_000));
    load_mission(&mut app, &path);
    assert_eq!(app.context_window(), Some(256_000));
}

#[test]
fn invalid_default_window_is_a_config_error() {
    for value in ["0", "-1", "1.5", "4294967296", "'128k'"] {
        let src = SAMPLE.replace("defaults = {", &format!("defaults = {{ window = {value},"));
        let error = load_path(&write_init(&scratch(), &src)).err().unwrap();
        assert!(error.contains("defaults.window"), "{error}");
    }
}

#[test]
fn defaults_resolve_from_lua() {
    let _e = isolate(&[("XAI_API_KEY", "lua-key")]);
    let path = write_init(&scratch(), SAMPLE);
    let loaded = load_path(&path).unwrap();
    let cfg = loaded.config.expect("resolved");
    assert_eq!(cfg.model, "grok-4.6");
    assert_eq!(cfg.api_key, "lua-key");
    assert_eq!(cfg.base_url, "https://api.x.ai/v1");
    assert_eq!(cfg.provider(), "xai");
    assert_eq!(cfg.window, Some(500_000));
    assert_eq!(loaded.notice, None);
}

#[test]
fn model_matches_wire_id() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = { { id = "grok-4.5", api = "completions" } },
  },
},
  defaults = { provider = "xai", model = "grok-4.5" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    let cfg = loaded.config.unwrap();
    assert_eq!(cfg.model, "grok-4.5");
    assert_eq!(cfg.window, Some(500_000));
}

#[test]
fn model_thinking_lists_allowed_levels_and_default() {
    let _env = isolate(&[("XAI_API_KEY", "key")]);
    let dir = scratch();
    let path = write_init(
        &dir,
        r#"
return {
  models = {
  grok = {
    id = "grok",
    thinking = { "low", "high", "max", default = "high" },
  },
},
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = { "grok", { id = "other" } },
  },
},
  defaults = { provider = "xai", model = "grok" },
}
"#,
    );
    let loaded = load_path(&path).unwrap();
    let config = loaded.config.unwrap();
    assert_eq!(config.thinking, "high");
    assert_eq!(config.thinking_levels, ["low", "high", "max"]);
    let other = loaded.models.iter().find(|m| m.id == "other").unwrap();
    let other = other.config.as_ref().unwrap();
    assert_eq!(other.thinking, "off");
    assert_eq!(other.thinking_levels, ["off"]);
}

#[test]
fn defaults_thinking_takes_priority_when_the_model_supports_it() {
    let _env = isolate(&[("XAI_API_KEY", "key")]);
    let src = r#"
return {
  models = {
    grok = {
      id = "grok",
      thinking = { "low", "high", "max", default = "low" },
    },
  },
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      models = { "grok" },
    },
  },
  defaults = { provider = "xai", model = "grok", thinking = "high" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    assert_eq!(loaded.config.unwrap().thinking, "high");
    assert_eq!(loaded.models[0].config.as_ref().unwrap().thinking, "high");
}

#[test]
fn unsupported_defaults_thinking_falls_back_to_the_model_default() {
    let _env = isolate(&[("XAI_API_KEY", "key")]);
    let src = r#"
return {
  models = {
    supported = {
      id = "supported",
      thinking = { "low", "high", default = "low" },
    },
    unsupported = {
      id = "unsupported",
      thinking = { "off", default = "off" },
    },
  },
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      models = { "supported", "unsupported" },
    },
  },
  defaults = { provider = "xai", model = "unsupported", thinking = "high" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    assert_eq!(loaded.config.unwrap().thinking, "off");
    assert_eq!(loaded.models[0].config.as_ref().unwrap().thinking, "high");
    assert_eq!(loaded.models[1].config.as_ref().unwrap().thinking, "off");
    assert_eq!(loaded.notice, None);
}

#[test]
fn provider_thinking_is_rejected() {
    let _env = isolate(&[("XAI_API_KEY", "key")]);
    let src = r#"
return {
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      thinking = "high",
      models = { { id = "grok" } },
    },
  },
  defaults = { provider = "xai", model = "grok" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(
        error.contains("provider xai thinking is not supported"),
        "{error}"
    );
}

#[test]
fn invalid_model_thinking_is_fatal() {
    let _env = isolate(&[("XAI_API_KEY", "key")]);
    let src = r#"
return {
  models = {
    scalar = { id = "scalar", thinking = "high" },
    bad_default = {
      id = "bad-default",
      thinking = { "low", "high", default = "max" },
    },
  },
  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      key_name = "XAI_API_KEY",
      models = { "scalar", "bad_default", { id = "ok" } },
    },
  },
  defaults = { provider = "xai", model = "ok" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(
        error.contains("model scalar thinking is not a table of strings"),
        "{error}"
    );
    assert!(
        error.contains("model bad_default thinking default is not listed: max"),
        "{error}"
    );
}

#[test]
fn omitted_api_is_completions_and_can_send() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = { { id = "grok-4.5" } },
  },
},
  defaults = { provider = "xai", model = "grok-4.5" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    let cfg = loaded.config.unwrap();
    assert_eq!(cfg.model, "grok-4.5");
    assert_eq!(cfg.api, Api::Completions);
    assert_eq!(loaded.notice, None);
    assert!(loaded.models[0].config.is_some());
}

#[test]
fn unknown_api_is_fatal() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  models = {
  grok46 = { id = "grok-4.6", api = "chat" },
},
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = { "grok46", { id = "grok-4.5", api = "completions" } },
  },
},
  defaults = { provider = "xai", model = "grok46" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(
        error.contains("model grok46 has unknown api: chat"),
        "{error}"
    );
}

#[test]
fn responses_default_resolves() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  models = {
  gpt = { id = "gpt-5", api = "responses" },
  grok46 = { id = "grok-4.6", api = "completions" },
},
  providers = {
  openai = {
    base_url = "https://api.openai.com/v1",
    key_name = "XAI_API_KEY",
    models = { "gpt", "grok46" },
  },
},
  defaults = { provider = "openai", model = "gpt" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    let cfg = loaded.config.unwrap();
    assert_eq!(cfg.model, "gpt-5");
    assert_eq!(cfg.api, Api::Responses);
    assert_eq!(loaded.models.len(), 2);
    assert!(loaded.models.iter().all(|m| m.config.is_some()));
}

#[test]
fn messages_api_resolves() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  anthropic = {
    base_url = "https://api.anthropic.com",
    key_name = "XAI_API_KEY",
    models = { { id = "claude-opus-4", api = "messages" } },
  },
},
  defaults = { provider = "anthropic", model = "claude-opus-4" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    let cfg = loaded.config.unwrap();
    assert_eq!(cfg.model, "claude-opus-4");
    assert_eq!(cfg.api, Api::Messages);
    assert_eq!(cfg.base_url, "https://api.anthropic.com");
    assert_eq!(loaded.notice, None);
}

#[test]
fn string_ref_inherits_catalog_api() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  models = {
  grok46 = { id = "grok-4.6", api = "completions" },
},
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = { "grok46" },
  },
},
  defaults = { provider = "xai", model = "grok46" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    assert_eq!(loaded.config.unwrap().model, "grok-4.6");
    assert_eq!(loaded.notice, None);
}

#[test]
fn local_def_can_differ_from_catalog() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  models = {
  gpt = { id = "gpt-5", api = "responses" },
},
  providers = {
  openai = {
    base_url = "https://api.openai.com/v1",
    key_name = "XAI_API_KEY",
    models = { "gpt" },
  },
  proxy = {
    base_url = "https://proxy.example/v1",
    key_name = "XAI_API_KEY",
    models = { { id = "gpt-5", api = "completions" } },
  },
},
  defaults = { provider = "proxy", model = "gpt-5" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    let cfg = loaded.config.unwrap();
    assert_eq!(cfg.model, "gpt-5");
    assert_eq!(cfg.provider(), "proxy");
    assert_eq!(cfg.api, Api::Completions);
    assert_eq!(loaded.models.len(), 2);
    let openai = loaded
        .models
        .iter()
        .find(|m| m.provider == "openai")
        .unwrap();
    assert_eq!(openai.config.as_ref().unwrap().api, Api::Responses);
}

#[test]
fn partial_defaults_cannot_send() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = { base_url = "https://api.x.ai/v1", key_name = "XAI_API_KEY", models = { { id = "grok-4.6", api = "completions" } } },
},
  defaults = { provider = "xai" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(
        error.contains("defaults needs provider and model"),
        "{error}"
    );
}

#[test]
fn unknown_provider() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  defaults = { provider = "nope", model = "grok-4.6" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("unknown provider: nope"), "{error}");
}

#[test]
fn unknown_model() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = { base_url = "https://api.x.ai/v1", key_name = "XAI_API_KEY", models = { { id = "grok-4.6", api = "completions" } } },
},
  defaults = { provider = "xai", model = "missing" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("unknown model: missing"), "{error}");
}

#[test]
fn missing_base_url() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = { key_name = "XAI_API_KEY", models = { { id = "grok-4.6", api = "completions" } } },
},
  defaults = { provider = "xai", model = "grok-4.6" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("has no base_url"), "{error}");
}

#[test]
fn base_url_cmd_supplies_base_url_and_wins() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = {
    base_url = "https://ignored.example",
    base_url_cmd = "printf 'https://api.x.ai/v1\\n'",
    key_name = "XAI_API_KEY",
    models = { { id = "grok-4.6", api = "completions" } },
  },
},
  defaults = { provider = "xai", model = "grok-4.6" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    let config = loaded.config.unwrap();
    assert_eq!(config.base_url, "https://api.x.ai/v1");
    assert_eq!(loaded.notice, None);
}

#[test]
fn failing_base_url_cmd_cannot_send() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    base_url_cmd = "exit 9",
    key_name = "XAI_API_KEY",
    models = { { id = "grok-4.6", api = "completions" } },
  },
},
  defaults = { provider = "xai", model = "grok-4.6" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("base_url_cmd"), "{error}");
}

#[test]
fn key_cmd_supplies_secret() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_cmd = "printf 'command-key\\n'",
    models = { { id = "grok-4.6", api = "completions" } },
  },
},
  defaults = { provider = "xai", model = "grok-4.6" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    assert_eq!(loaded.config.unwrap().api_key, "command-key");
    assert_eq!(loaded.notice, None);
}

#[test]
fn provider_commands_run_once_for_all_models() {
    let _e = isolate(&[]);
    let dir = scratch();
    let count = dir.join("count");
    let src = format!(
        r#"
return {{
  providers = {{
    xai = {{
      base_url = "https://api.x.ai/v1",
      key_cmd = "printf x >> '{}'; printf command-key",
      models = {{ {{ id = "one" }}, {{ id = "two" }}, {{ id = "three" }} }},
    }},
  }},
  defaults = {{ provider = "xai", model = "one" }},
}}
"#,
        count.display()
    );

    let loaded = load_path(&write_init(&dir, &src)).unwrap();

    assert!(loaded.config.is_some());
    assert_eq!(loaded.models.len(), 3);
    assert_eq!(fs::read_to_string(count).unwrap(), "x");
}

#[test]
fn failing_key_cmd_cannot_send() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_cmd = "exit 7",
    models = { { id = "grok-4.6", api = "completions" } },
  },
},
  defaults = { provider = "xai", model = "grok-4.6" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    assert!(loaded.config.is_none());
    assert!(
        loaded
            .notice
            .unwrap()
            .ends_with("xai key_cmd failed with exit status: 7")
    );
}

#[test]
fn missing_secret() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
  xai = { base_url = "https://api.x.ai/v1", key_name = "XAI_API_KEY", models = { { id = "grok-4.6", api = "completions" } } },
},
  defaults = { provider = "xai", model = "grok-4.6" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    assert!(loaded.config.is_none());
    assert!(loaded.notice.unwrap().ends_with("missing XAI_API_KEY"));
}

#[test]
fn key_in_must_be_known() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    key_in = "file",
    models = { { id = "grok-4.6", api = "completions" } },
  },
},
  defaults = { provider = "xai", model = "grok-4.6" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(
        error.contains("key_in is not env, auth, or none"),
        "{error}"
    );
}

#[test]
fn key_in_none_allows_http_without_a_secret() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
    ollama = {
      base_url = "http://localhost:11434/v1",
      key_in = "none",
      models = { { id = "qwen3", api = "completions" } },
    },
  },
  defaults = { provider = "ollama", model = "qwen3" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    let config = loaded.config.unwrap();
    assert_eq!(config.base_url, "http://localhost:11434/v1");
    assert_eq!(config.api_key, "");
    assert_eq!(config.auth_provider, None);
    assert_eq!(loaded.notice, None);
}

#[test]
fn key_in_none_requires_explicit_base_url() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
    ollama = {
      key_in = "none",
      models = { { id = "qwen3", api = "completions" } },
    },
  },
  defaults = { provider = "ollama", model = "qwen3" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("has no base_url"), "{error}");
}

#[test]
fn auth_provider_must_be_builtin() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
  typo = {
    key_in = "auth",
    auth_provider = "opneai",
    models = { { id = "gpt-5.4", api = "responses" } },
  },
},
  defaults = { provider = "typo", model = "gpt-5.4" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("auth_provider"), "{error}");
}

#[test]
fn missing_alias_is_fatal() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  models = {
  grok46 = { id = "grok-4.6", api = "completions" },
},
  providers = {
  xai = {
    base_url = "https://api.x.ai/v1",
    key_name = "XAI_API_KEY",
    models = { "nope", "grok46" },
  },
},
  defaults = { provider = "xai", model = "grok46" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("unknown alias: nope"), "{error}");
}

#[test]
fn duplicate_table_keys_use_the_last_value() {
    let _e = isolate(&[("XAI_API_KEY", "k")]);
    let src = r#"
return {
  models = { grok46 = { id = "grok-4.6", api = "completions" } },
  models = { grok45 = { id = "grok-4.5", api = "completions" } },
  providers = {
  xai = { base_url = "https://api.x.ai/v1", key_name = "XAI_API_KEY", models = { "grok45" } },
},
  defaults = { provider = "xai", model = "grok46" },
  defaults = { provider = "xai", model = "grok45" },
}
"#;
    let loaded = load_path(&write_init(&scratch(), src)).unwrap();
    assert_eq!(loaded.config.unwrap().model, "grok-4.5");
}

#[test]
fn auth_provider_fills_omitted_base_url() {
    assert_eq!(
        resolve::default_auth_base(Some("openai")),
        Some("https://chatgpt.com/backend-api")
    );
    assert_eq!(
        resolve::default_auth_base(Some("xai")),
        Some("https://api.x.ai/v1")
    );
    assert_eq!(
        resolve::default_auth_base(Some("anthropic")),
        Some("https://api.anthropic.com")
    );
    assert_eq!(resolve::default_auth_base(Some("other")), None);
    assert_eq!(resolve::default_auth_base(None), None);
}

#[test]
fn anthropic_auth_completions_cannot_send() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
  anthropic = {
    key_in = "auth",
    auth_provider = "anthropic",
    models = { { id = "claude-opus-4", api = "completions" } },
  },
},
  defaults = { provider = "anthropic", model = "claude-opus-4" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(
        error.contains("Anthropic subscription auth requires messages"),
        "{error}"
    );
}

#[test]
fn openai_auth_completions_cannot_send() {
    let _e = isolate(&[]);
    let src = r#"
return {
  providers = {
  openai = {
    base_url = "https://chatgpt.com/backend-api",
    key_in = "auth",
    auth_provider = "openai",
    models = { { id = "gpt-5.4", api = "completions" } },
  },
},
  defaults = { provider = "openai", model = "gpt-5.4" },
}
"#;
    let error = load_path(&write_init(&scratch(), src)).err().unwrap();
    assert!(error.contains("not implemented"), "{error}");
}

#[test]
fn non_table_return_cannot_send() {
    let _e = isolate(&[]);
    let error = load_path(&write_init(&scratch(), "return nil\n"))
        .err()
        .unwrap();
    assert!(error.contains("init.lua must return a table"), "{error}");
}

#[test]
fn registrar_form_is_not_supported() {
    let _e = isolate(&[]);
    let error = load_path(&write_init(
        &scratch(),
        "lunar.models { grok = { id = 'grok' } }\n",
    ))
    .err()
    .unwrap();
    assert!(error.contains("lunar"), "{error}");
}

#[test]
fn runtime_error_cannot_send() {
    let _e = isolate(&[]);
    let path = write_init(&scratch(), "error('boom')\n");
    let error = load_path(&path).err().unwrap();
    assert!(error.contains("init.lua"), "{error}");
}

#[test]
fn stack_merges_components_and_resolves_locations_without_reading_repos() {
    let dir = scratch();
    let control = dir.join("control");
    let project = dir.join("project");
    fs::create_dir_all(&control).unwrap();
    fs::create_dir_all(project.join(".lunar")).unwrap();
    fs::create_dir_all(project.join("frontend")).unwrap();
    fs::write(
        project.join("frontend/CONTEXT.md"),
        "DO NOT INCLUDE REPO CONTENTS",
    )
    .unwrap();
    let user = write_init(
        &control,
        r#"return {
        stack = { components = {
            backend = { location = "old", notes = "Old backend" },
            shared = { location = "missing", notes = "Shared library" },
        } },
    }"#,
    );
    let local = write_init(
        &project.join(".lunar"),
        r#"return {
        stack = { components = {
            backend = { location = ".", notes = "Admin API and Runtime" },
            frontend = { location = "frontend", notes = "Web UI" },
            collector = { location = "~/Code/collector" },
        } },
    }"#,
    );
    let loaded = load_paths(&user, &local, &control).unwrap();
    assert!(loaded.notice.is_none(), "{:?}", loaded.notice);
    assert!(loaded.config.is_none());
    assert!(loaded.stack.contains(&format!(
        "backend: `{}` — Admin API and Runtime",
        project.display()
    )));
    assert!(loaded.stack.contains(&format!(
        "frontend: `{}` — Web UI",
        project.join("frontend").display()
    )));
    assert!(loaded.stack.contains(&format!(
        "shared: `{}` — Shared library",
        control.join("missing").display()
    )));
    let home = std::env::var_os("HOME").unwrap();
    let collector = std::path::PathBuf::from(home).join("Code/collector");
    assert!(
        loaded
            .stack
            .contains(&format!("collector: `{}`", collector.display()))
    );
    assert!(!loaded.stack.contains("Old backend"));
    assert!(!loaded.stack.contains("DO NOT INCLUDE REPO CONTENTS"));
    let preamble = crate::prompt::preamble(&loaded.stack, None).unwrap();
    assert!(preamble.contains(&loaded.stack));
    let summary = crate::context::summary(&[], None, &loaded.stack, None);
    let raw = crate::context::raw(&[], None, &loaded.stack, None);
    assert!(summary.contains(&loaded.stack));
    assert!(raw.contains(&loaded.stack));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_stack_is_fatal() {
    let dir = scratch();
    for (stack, expected) in [
        ("false", "stack is not a table"),
        ("{ components = false }", "stack.components is not a table"),
        (
            "{ components = { backend = false } }",
            "named component tables",
        ),
        (
            "{ components = { backend = {} } }",
            "location must be a string",
        ),
        (
            "{ components = { backend = { location = ' ' } } }",
            "location is empty",
        ),
        (
            "{ components = { backend = { location = '.', notes = false } } }",
            "notes must be a string",
        ),
    ] {
        let path = write_init(&dir, &format!("return {{ stack = {stack} }}"));
        let error = load_path(&path).err().unwrap();
        assert!(error.contains(expected), "{error}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn omitted_project_stack_preserves_user_components() {
    let dir = scratch();
    let control = dir.join("control");
    let project = dir.join("project/.lunar");
    fs::create_dir_all(&control).unwrap();
    fs::create_dir_all(&project).unwrap();
    let user = write_init(
        &control,
        "return { stack = { components = { backend = { location = '/repos/backend' } } } }",
    );
    let local = write_init(&project, "return {}");
    let loaded = load_paths(&user, &local, &control).unwrap();
    assert!(loaded.stack.contains("backend: `/repos/backend`"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_config_names_its_source_even_without_defaults() {
    let dir = scratch();
    for src in [
        "return { models = { bad = {} } }",
        "return { models = { bad = { id = 'bad', window = 'large' } } }",
        "return { providers = { bad = { key_in = false } } }",
        "return { providers = { bad = { models = { [2] = 'missing' } } } }",
        "return { providers = { bad = { models = { 'missing' } } } }",
        "return { defaults = { provider = 'missing', model = 'missing' } }",
        "return { defaults = { provider = 'missing', model = 'missing', thinking = false } }",
    ] {
        let path = write_init(&dir, src);
        let err = load_path(&path).err().unwrap();
        assert!(err.contains(&format!("File: {}", path.display())), "{err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn merged_references_use_the_source_of_the_invalid_field() {
    let dir = scratch();
    let control = dir.join("control");
    let project = dir.join("project/.lunar");
    fs::create_dir_all(&control).unwrap();
    fs::create_dir_all(&project).unwrap();
    let user = write_init(
        &control,
        "return { providers = { p = { key_in = 'none', base_url = 'http://localhost', models = { 'local_model' } } } }",
    );
    let local = write_init(
        &project,
        "return { models = { local_model = { id = 'm' } }, defaults = { provider = 'p', model = 'm' } }",
    );
    assert!(
        load_paths(&user, &local, &control)
            .unwrap()
            .config
            .is_some()
    );
    fs::write(&local, "return { models = { local_model = { id = 'm' } }, defaults = { provider = 'p', model = 'typo' } }").unwrap();
    let err = load_paths(&user, &local, &control).err().unwrap();
    assert!(err.contains(&format!("File: {}", local.display())), "{err}");
    fs::write(&local, "return {}").unwrap();
    let err = load_paths(&user, &local, &control).err().unwrap();
    assert!(err.contains(&format!("File: {}", user.display())), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

fn openai_access(account: &str) -> String {
    let payload = match account {
        "first" => {
            "eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOiB7ImNoYXRncHRfYWNjb3VudF9pZCI6ICJmaXJzdCJ9fQ"
        }
        "second" => {
            "eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOiB7ImNoYXRncHRfYWNjb3VudF9pZCI6ICJzZWNvbmQifX0"
        }
        "third" => {
            "eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOiB7ImNoYXRncHRfYWNjb3VudF9pZCI6ICJ0aGlyZCJ9fQ"
        }
        _ => unreachable!(),
    };
    format!("header.{payload}.signature")
}

fn oauth(access: &str) -> crate::auth::Credential {
    crate::auth::Credential::OAuth {
        access: access.into(),
        refresh: "refresh".into(),
        expires: u64::MAX,
    }
}

#[test]
fn a_subscription_name_in_defaults_provider_names_the_right_field() {
    let _env = isolate(&[]);
    let path = write_init(
        &scratch(),
        r#"return { defaults = { provider = "openai-subscription-1", model = "gpt-6.1-astra" } }"#,
    );
    let Err(error) = load_path(&path) else {
        panic!("expected a configuration error");
    };
    assert!(error.contains("defaults.provider"), "{error}");
    assert!(
        error.contains("defaults.subscription = \"openai-subscription-1\""),
        "{error}"
    );
}

#[test]
fn legacy_openai_credentials_migrate_keeping_profile_numbers_and_caches() {
    let home = scratch();
    let _env = isolate(&[("LUNAR_HOME", home.to_str().unwrap())]);
    fs::create_dir_all(home.join("recorder")).unwrap();
    let access = openai_access("second");
    fs::write(
        home.join("recorder/auth.json"),
        serde_json::json!({"openai-2": {"type": "oauth", "access": access, "refresh": "r", "expires": u64::MAX}})
            .to_string(),
    )
    .unwrap();
    fs::write(
        home.join("recorder/subscription-profiles.json"),
        serde_json::json!({"second": "openai-2"}).to_string(),
    )
    .unwrap();
    fs::write(home.join("recorder/openai-2-models.json"), "{}").unwrap();
    assert_eq!(
        crate::auth::subscription_profiles().unwrap(),
        vec![("openai-subscription-2".into(), "second".into())]
    );
    assert!(
        home.join("recorder/openai-subscription-2-models.json")
            .exists()
    );
    assert!(!home.join("recorder/openai-2-models.json").exists());
    // A later login for a new account must not reuse the migrated number.
    crate::auth::save_oauth("openai", oauth(&openai_access("first"))).unwrap();
    let profiles = crate::auth::subscription_profiles().unwrap();
    assert_eq!(profiles.len(), 2);
    assert!(
        profiles
            .iter()
            .any(|(name, _)| name == "openai-subscription-3")
    );
}

#[test]
fn subscription_profiles_reuse_accounts_keep_names_and_resolve_defaults() {
    let home = scratch();
    let _env = isolate(&[("LUNAR_HOME", home.to_str().unwrap())]);
    let credential = |account: &str| oauth(&openai_access(account));
    crate::auth::save_oauth("openai", credential("first")).unwrap();
    crate::auth::save_oauth("openai", credential("second")).unwrap();
    crate::auth::save_oauth("openai", credential("first")).unwrap();
    assert_eq!(
        crate::auth::subscription_profiles().unwrap(),
        vec![
            ("openai-subscription-1".into(), "first".into()),
            ("openai-subscription-2".into(), "second".into())
        ]
    );
    assert_ne!(
        crate::auth::resolve_profile("openai", Some("openai-subscription-1")).unwrap(),
        crate::auth::resolve_profile("openai", Some("openai-subscription-2")).unwrap()
    );
    crate::auth::logout("openai-subscription-1").unwrap();
    crate::auth::save_oauth("openai", credential("third")).unwrap();
    crate::auth::save_oauth("openai", credential("first")).unwrap();
    assert_eq!(crate::auth::subscription_profiles().unwrap().len(), 3);
    let cache = serde_json::json!({"account": "second", "catalog": {"models": [{"slug": "test-model", "visibility": "list", "supported_reasoning_levels": [{"effort": "low"}, {"effort": "high"}], "default_reasoning_level": "low"}]}});
    fs::write(
        home.join("recorder/openai-subscription-2-models.json"),
        cache.to_string(),
    )
    .unwrap();
    let path = write_init(
        &scratch(),
        r#"return { defaults = { subscription = "openai-subscription-2", model = "test-model", thinking = "high" } }"#,
    );
    let cfg = load_path(&path).unwrap().config.unwrap();
    assert_eq!(cfg.provider, "openai-subscription-2");
    assert_eq!(cfg.thinking, "high");
    assert_eq!(cfg.auth_profile.as_deref(), Some("openai-subscription-2"));
    // Subscription configs deliberately have no token until send/export time.
    assert!(cfg.api_key.is_empty());
    let auth_path = home.join("recorder/auth.json");
    let auth_before = fs::read(&auth_path).unwrap();
    let mut app = crate::app::App::new(load_path(&path).unwrap());
    app.request_dump = Some(crate::protocol::request::Scope::Prompt);
    crate::protocol::request::export(&mut app, "subscription export regression");
    assert!(app.request_dump.is_none(), "{:?}", app.notice);
    let script = &app.messages.last().unwrap().text;
    assert!(crate::context::history(None, None, &app.messages).is_empty());
    assert!(!home.join("recorder/requests").exists());
    assert!(script.contains(&format!("Bearer {}", openai_access("second"))));
    assert!(script.contains("chatgpt-account-id: second"));
    assert!(script.contains("/codex/responses"));
    assert!(!script.contains(&openai_access("first")));
    assert_eq!(fs::read(&auth_path).unwrap(), auth_before);
    assert!(app.mission.is_none());

    // Display/catalog names must not determine which account sends a request.
    let mut renamed = cfg.clone();
    renamed.provider = "unrelated display name".into();
    assert_eq!(
        crate::auth::resolve_profile(
            renamed.auth_provider.as_deref().unwrap(),
            renamed.auth_profile.as_deref()
        )
        .unwrap(),
        crate::auth::resolve_profile("openai", Some("openai-subscription-2")).unwrap()
    );
    fs::write(&path, r#"return { defaults = { subscription = "openai-subscription-2", provider = "x", model = "test-model" } }"#).unwrap();
    assert!(load_path(&path).is_err());
    fs::write(
        &path,
        r#"return { defaults = { subscription = "openai-subscription-99", model = "missing" } }"#,
    )
    .unwrap();
    let loaded = load_path(&path).unwrap();
    assert!(loaded.config.is_none());
    assert!(loaded.notice.unwrap().contains("unavailable"));
}

#[test]
fn every_subscription_integration_resolves_profiles_and_defaults_equally() {
    let home = scratch();
    let _env = isolate(&[("LUNAR_HOME", home.to_str().unwrap())]);
    fs::create_dir_all(home.join("recorder")).unwrap();
    let mut credentials = serde_json::Map::new();
    let mut identities = serde_json::Map::new();
    for integration in ["openai", "anthropic", "xai"] {
        let profile = format!("{integration}-subscription-1");
        credentials.insert(profile.clone(), serde_json::json!({"type": "oauth", "access": openai_access("first"), "refresh": "r", "expires": u64::MAX}));
        identities.insert(format!("{integration}:test"), profile.clone().into());
        let catalog = if integration == "openai" {
            serde_json::json!({"models": [{"slug": "test-model", "visibility": "list"}]})
        } else {
            serde_json::json!({"data": [{"id": "test-model"}]})
        };
        fs::write(
            home.join(format!("recorder/{profile}-models.json")),
            serde_json::json!({"account": format!("{integration}:test"), "catalog": catalog})
                .to_string(),
        )
        .unwrap();
    }
    fs::write(
        home.join("recorder/auth.json"),
        serde_json::to_string(&credentials).unwrap(),
    )
    .unwrap();
    fs::write(
        home.join("recorder/subscription-profiles.json"),
        serde_json::to_string(&identities).unwrap(),
    )
    .unwrap();
    for integration in ["openai", "anthropic", "xai"] {
        let profile = format!("{integration}-subscription-1");
        let path = write_init(
            &scratch(),
            &format!(
                r#"return {{ defaults = {{ subscription = "{profile}", model = "test-model" }} }}"#
            ),
        );
        let config = load_path(&path).unwrap().config.unwrap();
        assert_eq!(config.auth_provider.as_deref(), Some(integration));
        assert_eq!(config.auth_profile.as_deref(), Some(profile.as_str()));
        assert!(crate::auth::logout(integration).unwrap());
        assert!(
            !crate::auth::subscription_profiles()
                .unwrap()
                .iter()
                .any(|(name, _)| name == &profile)
        );
    }
}

mod auto;
