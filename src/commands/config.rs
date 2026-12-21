use crate::app::App;
use crate::view::draw;
use crate::{lua, terminal};

pub(crate) fn reload_config(app: &mut App) {
    crate::subscription::refresh(app);
    let loaded = match lua::load() {
        Ok(loaded) => loaded,
        Err(error) => {
            app.notice = Some(error);
            return;
        }
    };
    let mut config = app
        .config
        .as_ref()
        .filter(|config| crate::subscription::is_subscription(config))
        .cloned()
        .or_else(|| loaded.config.clone());
    if let (Some(config), Some(level)) = (&mut config, app.thinking_override.as_deref()) {
        if config.allows_thinking(level) {
            config.thinking = level.to_string();
        } else {
            app.thinking_override = None;
        }
    }
    let format_error = config
        .as_mut()
        .and_then(|config| super::format::override_config(app.format_override, config).err());
    if let Some(err) = format_error {
        config = None;
        app.notice = Some(err);
    }
    if app
        .config
        .as_ref()
        .zip(config.as_ref())
        .is_none_or(|(old, new)| old.provider != new.provider || old.model != new.model)
    {
        app.window_override = None;
    }
    app.default_window = loaded.default_window;
    app.config = config;
    app.startup_config = loaded.config;
    app.models = loaded.models;
    app.discovery = loaded.discovery;
    crate::provider_catalog::refresh(app);
    app.stack = loaded.stack;
    if let Some(notice) = loaded.notice {
        app.notice = Some(notice);
    }
}

pub(crate) fn edit_config(app: &mut App) {
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|value| !value.trim().is_empty())
        });
    let Some(editor) = editor else {
        app.notice = Some("set VISUAL or EDITOR to edit init.lua".into());
        return;
    };

    let path = crate::storage::control("init.lua");
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        app.notice = Some(format!("config: {err}"));
        return;
    }
    if !path.exists()
        && let Err(err) = std::fs::File::create(&path)
    {
        app.notice = Some(format!("config: {err}"));
        return;
    }

    terminal::suspend();
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg("exec $0 \"$@\"")
        .arg(editor)
        .arg(&path)
        .status();
    let mut terminal = terminal::resume();

    match status {
        Ok(_) => {
            app.notice = Some("config reloaded".into());
            reload_config(app);
        }
        Err(err) => app.notice = Some(format!("editor: {err}")),
    }
    let _ = terminal.clear();
    let _ = terminal.draw(|frame| draw(frame, app));
}
