use crate::app::App;
use crate::mission;
use crate::turn::persist_value;

pub(crate) fn run(app: &mut App, argument: Option<&str>) {
    let Some(config) = &app.config else {
        app.notice = Some("no model configured".into());
        return;
    };
    match argument.map(str::trim) {
        None => {}
        Some("reset") => app.window_override = None,
        Some(size) => {
            let Some(tokens) = parse(size) else {
                app.notice = Some("usage: /window <tokens>|128k|1m|reset".into());
                return;
            };
            app.window_override = Some(tokens);
        }
    }
    let tokens = |window: Option<u32>| window.map_or_else(|| "unknown".into(), |n| n.to_string());
    app.notice = Some(format!(
        "context window: {} (model: {})",
        tokens(app.context_window()),
        tokens(config.context_window())
    ));
    if argument.is_some() && app.mission.is_some() {
        persist_value(app, &mission::window_line(app.window_override));
    }
}

fn parse(size: &str) -> Option<u32> {
    let (digits, multiplier) = if let Some(n) = size.strip_suffix(['k', 'K']) {
        (n, 1_000)
    } else if let Some(n) = size.strip_suffix(['m', 'M']) {
        (n, 1_000_000)
    } else {
        (size, 1)
    };
    let tokens = digits.parse::<u32>().ok()?.checked_mul(multiplier)?;
    (tokens > 0).then_some(tokens)
}
