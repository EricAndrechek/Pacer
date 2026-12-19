//! The text that Prometheus reads (its text format, version 0.0.4).

use std::fmt::Write;

/// How this is sent.
pub const PROMETHEUS: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Numbers with names, each of them a level that can go up and down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metrics(Vec<Family>);

/// All numbers of one name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Family {
    name: &'static str,
    help: &'static str,
    lines: String,
}

impl Metrics {
    /// One more number. `help` counts with the first of each name.
    pub fn add(
        &mut self,
        name: &'static str,
        help: &'static str,
        labels: &[(&str, &str)],
        value: f64,
    ) {
        let place = self.0.iter().position(|family| family.name == name);
        let place = place.unwrap_or_else(|| {
            let lines = String::new();
            self.0.push(Family { name, help, lines });
            self.0.len() - 1
        });
        let lines = &mut self.0[place].lines;
        let labels: Vec<_> = labels
            .iter()
            .map(|(name, value)| format!("{name}=\"{}\"", escaped(value)))
            .collect();
        // Cannot fail, like everything that writes to memory. A whole number has no `.0`.
        let _ = match labels.is_empty() {
            true => writeln!(lines, "{name} {value}"),
            false => writeln!(lines, "{name}{{{}}} {value}", labels.join(",")),
        };
    }

    pub fn text(&self) -> String {
        let mut text = String::new();
        for Family { name, help, lines } in &self.0 {
            let _ = write!(text, "# HELP {name} {help}\n# TYPE {name} gauge\n{lines}");
        }
        text
    }
}

fn escaped(value: &str) -> String {
    let value = value.replace('\\', "\\\\").replace('"', "\\\"");
    value.replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn those_of_one_name_are_together_with_what_it_means_once() {
        let mut metrics = Metrics::default();
        metrics.add("level", "How high.", &[("of", "a"), ("in", "b")], 0.25);
        metrics.add("up", "Always 1.", &[], 1.0);
        metrics.add("level", "How high.", &[("of", "c \"d\"\\\n")], 7200.0);
        let expected = r#"# HELP level How high.
# TYPE level gauge
level{of="a",in="b"} 0.25
level{of="c \"d\"\\\n"} 7200
# HELP up Always 1.
# TYPE up gauge
up 1
"#;
        assert_eq!(metrics.text(), expected);
    }
}
