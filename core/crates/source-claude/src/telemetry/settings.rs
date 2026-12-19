//! What has to be in Claude Code's settings for it to tell Pacer.

use pacer_ports::Secret;

const ENABLE: &str = "CLAUDE_CODE_ENABLE_TELEMETRY";

/// The variables to add under `env` in the person's `settings.json`, for a Pacer that listens
/// at `port` and takes only what comes with `token`. The file holds that token afterwards, so
/// nobody else may be able to read it.
///
/// Those that name logs, and not the general ones, so that a person's own metrics and traces
/// go where they went. What a general one of theirs would change for the logs is said again.
pub fn settings(port: u16, token: &Secret) -> [(&'static str, String); 9] {
    [
        (ENABLE, "1".to_owned()),
        ("OTEL_LOGS_EXPORTER", "otlp".to_owned()),
        // Telemetry wakes this one too, if it lies unused in somebody's shell.
        ("OTEL_METRICS_EXPORTER", "none".to_owned()),
        ("OTEL_EXPORTER_OTLP_LOGS_PROTOCOL", "http/json".to_owned()),
        (
            "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
            format!("http://127.0.0.1:{port}/v1/logs"),
        ),
        (
            "OTEL_EXPORTER_OTLP_LOGS_HEADERS",
            format!("Authorization=Bearer {}", token.expose()),
        ),
        ("OTEL_EXPORTER_OTLP_LOGS_COMPRESSION", "none".to_owned()),
        // `claude -p` waits this long at its end for a Pacer that hangs. Its own 2 seconds
        // would be felt; one that is not there costs nothing either way.
        ("OTEL_EXPORTER_OTLP_LOGS_TIMEOUT", "250".to_owned()),
        ("OTEL_LOGS_EXPORT_INTERVAL", "1000".to_owned()),
    ]
}

/// Which of the variables called `names` say that somebody has set telemetry up, or turned it
/// off. `names` are those in the managed settings, in the person's own without what Pacer put
/// there, and in their shell. With any of them Pacer leaves telemetry alone: what it adds
/// could send the event log to a collector that only asked for metrics.
pub fn already_set<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let names = names.into_iter();
    names
        .filter(|name| *name == ENABLE || name.starts_with("OTEL_"))
        .collect()
}
