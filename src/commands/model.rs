use crate::app::{App, Mode};
use crate::turn::persist_value;
use crate::{lua, mission};

pub(crate) fn open_model(app: &mut App) {
    if app.models.is_empty() && app.subscription.models.is_empty() {
        app.notice = Some("no configured models".into());
        return;
    }
    let cursor = app
        .config
        .as_ref()
        .and_then(|cfg| {
            app.models
                .iter()
                .chain(&app.subscription.models)
                .position(|m| m.provider == cfg.provider && m.id == cfg.model)
        })
        .unwrap_or(0);
    app.mode = Mode::Model {
        items: app
            .models
            .iter()
            .chain(&app.subscription.models)
            .cloned()
            .collect(),
        cursor,
        page_size: 0,
        query: None,
    };
}

pub(crate) fn apply(app: &mut App, raw: &str) {
    if app.cancel.is_some() {
        app.notice = Some("cannot change model during a turn".into());
        return;
    }
    let id = raw.trim();
    if id.is_empty() {
        app.notice = Some("usage: /model <id>".into());
        return;
    }
    let Some(config) = app.config.as_mut() else {
        app.notice = Some("no model configured; choose a provider with /model first".into());
        return;
    };
    app.window_override = None;
    config.model = id.into();
    let provider = config.provider.clone();
    let thinking = config.thinking.clone();
    app.notice = Some(format!("model: {provider} / {id}"));
    persist_value(app, &mission::model_line(&provider, id));
    persist_value(app, &mission::thinking_line(&thinking));
}

pub(crate) fn refresh_models(app: &mut App) {
    app.notice = Some("refreshing models; choose with /model when loaded".into());
    crate::subscription::refresh(app);
    crate::provider_catalog::refresh(app);
}

pub(crate) fn matches_query(item: &lua::ModelChoice, query: &str) -> bool {
    let query = query.to_lowercase();
    query.is_empty()
        || item.provider.to_lowercase().contains(&query)
        || item.id.to_lowercase().contains(&query)
        || item
            .alias
            .as_deref()
            .is_some_and(|alias| alias.to_lowercase().contains(&query))
}

pub(crate) fn select_model(app: &mut App, item: lua::ModelChoice, persist: bool) {
    let Some(mut config) = item.config else {
        app.notice = Some(item.error.unwrap_or_else(|| "model is unavailable".into()));
        return;
    };
    if let Err(err) = super::format::override_config(app.format_override, &mut config) {
        app.notice = Some(err);
        return;
    }
    app.thinking_override = None;
    app.window_override = None;
    let default_thinking = config.thinking.clone();
    app.limits = None;
    app.limits_rx = None;
    app.config = Some(config);
    crate::limits::refresh(app);
    app.notice = Some(format!("model: {} / {}", item.provider, item.id));
    if persist {
        persist_value(app, &mission::model_line(&item.provider, &item.id));
        persist_value(app, &mission::thinking_line(&default_thinking));
    }
}

pub(crate) fn restore_model(app: &mut App, provider: &str, id: &str) -> bool {
    let choice = app
        .models
        .iter()
        .chain(&app.subscription.models)
        .find(|m| m.provider == provider && m.id == id)
        .cloned();
    if let Some(item) = choice.filter(|m| m.config.is_some()) {
        select_model(app, item, false);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::matches_query;
    use crate::lua::ModelChoice;

    fn choice() -> ModelChoice {
        ModelChoice {
            provider: "xAI".into(),
            alias: Some("grok46".into()),
            id: "grok-4.6".into(),
            config: None,
            error: None,
        }
    }

    #[test]
    fn model_search_matches_provider_alias_and_id_case_insensitively() {
        let item = choice();
        assert!(matches_query(&item, "XAI"));
        assert!(matches_query(&item, "GROK46"));
        assert!(matches_query(&item, "4.6"));
        assert!(!matches_query(&item, "openai"));
    }
}
