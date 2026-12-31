//! What a verdict is made by, after what was said and what is on file.

use pacer_domain::gate::{Bar, Model};

use super::Env;
use super::file::Entry;
use super::known::Session;
use super::options::{CapText, Options, Points};
use super::words::human;

/// What a verdict is made by: what was asked, and for a `wait` or a `status` that
/// gates again, what the gate before them was asked.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub cap: CapText,
    pub margin: i64,
    pub eta: i64,
    pub window: String,
    pub headroom: Points,
    pub account: String,
    /// `auto` until it is looked up. Empty or `all` is every model.
    pub model: String,
    /// The model was looked up.
    pub auto: bool,
    /// No request told it yet: it is the one that the session was last seen on, or not known. It is
    /// looked up again at each look until one does.
    pub is_untold: bool,
    /// How that went, for the user.
    pub model_note: String,
}

pub const EVERY_LOGIN: &str = "all";
/// Stands in a verdict for one of several models that run at once.
const UNCLEAR: &str = "__ambiguous__";

impl Settings {
    pub fn of(asked: &Options) -> Self {
        Self {
            cap: asked.cap.clone().unwrap_or_default(),
            margin: asked.margin.unwrap_or(0),
            eta: asked.eta.unwrap_or(0),
            window: asked.window.clone().unwrap_or_else(|| "all".to_owned()),
            headroom: asked.headroom.unwrap_or_default(),
            account: asked.account.clone(),
            model: asked.model.clone().unwrap_or_default(),
            auto: false,
            is_untold: false,
            model_note: String::new(),
        }
    }

    /// In a session, what it runs decides unless the caller says more (W4).
    pub fn default_model(&mut self, asked: &Options, env: &Env) {
        if asked.model.is_none() && env.get("CLAUDE_CODE_SESSION_ID").is_some() {
            self.model = "auto".to_owned();
        }
    }

    pub fn bar(&self) -> Bar {
        Bar {
            cap: self.cap.value(),
            margin: self.margin,
        }
    }

    pub fn model(&self) -> Model {
        match self.model.as_str() {
            "" | "all" => Model::Any,
            UNCLEAR if self.auto => Model::Unclear,
            model => Model::Named(model.to_owned()),
        }
    }

    /// Puts what the session runs in place of `auto`.
    pub fn find_model(&mut self, session: &Session) {
        if self.model == "auto" {
            self.go_by(&session.models, &session.last_models);
        }
    }

    /// At a later look, while no request told what the session runs: one may have by now.
    pub fn find_model_again(&mut self, session: &Session) {
        let (runs, last) = (&session.models, &session.last_models);
        if self.is_untold && !(runs.is_empty() && last.is_empty()) {
            self.go_by(runs, last);
        }
    }

    fn go_by(&mut self, runs: &[String], last: &[String]) {
        self.auto = true;
        self.is_untold = runs.is_empty();
        (self.model, self.model_note) = match (runs, last) {
            ([], []) => (
                String::new(),
                "model not known, so every limit counts".to_owned(),
            ),
            ([], [model]) => (
                model.clone(),
                format!("model {model}, the last one this session was seen on"),
            ),
            ([model], _) => (
                model.clone(),
                format!("model {model}, found from the session"),
            ),
            // A parent and its subagents at once, and nothing here says which one asks.
            ([], several) => (
                UNCLEAR.to_owned(),
                format!(
                    "several models were running when this session was last seen ({}), so only \
                     limits that cover every model count; pass --model to name yours",
                    several.join(", ")
                ),
            ),
            (several, _) => (
                UNCLEAR.to_owned(),
                format!(
                    "several models are running ({}), so only limits that cover every model \
                     count; pass --model to name yours",
                    several.join(", ")
                ),
            ),
        };
    }

    /// Whether the model is the one that the session was last seen on, and no request of now told
    /// it. That can be wrong for a moment: somebody chose another since.
    pub fn goes_by_the_last(&self) -> bool {
        self.is_untold && !self.model.is_empty()
    }

    /// Takes over what the gate before was asked, but for what `asked` says itself.
    /// Returns what that comes to, in the words of a command line.
    pub fn inherit(&mut self, from: &Entry, asked: Option<&Options>) -> Vec<String> {
        let mut taken = vec![];
        let open = |said: fn(&Options) -> bool| !asked.is_some_and(said);
        if open(|asked| asked.cap.is_some())
            && let Some(cap) = CapText::read(&from.cap())
        {
            if let CapText::At(text, _) = &cap {
                taken.push(format!("--cap {text}"));
            }
            self.cap = cap;
        }
        if open(|asked| asked.margin.is_some())
            && let Some(points) = from.number("margin")
        {
            self.margin = points;
            if points > 0 {
                taken.push(format!("--margin {points}"));
            }
        }
        if open(|asked| asked.headroom.is_some())
            && let Some(points) = from.headroom()
        {
            self.headroom = points;
            if let Some(points) = points.fixed() {
                taken.push(format!("--resume-headroom {points}"));
            }
        }
        if open(|asked| asked.eta.is_some())
            && let Some(seconds) = from.number("eta")
        {
            self.eta = seconds;
            if seconds > 0 {
                taken.push(format!("--eta {}", human(seconds)));
            }
        }
        if open(|asked| asked.model.is_some()) {
            let model = from.text("model");
            if from.is_auto() {
                // Looked up again: what a session runs changes while it waits.
                self.ask_for_model("auto");
                taken.push("--model auto".to_owned());
            } else if asked.is_none() || !model.is_empty() {
                self.ask_for_model(model);
                if !model.is_empty() {
                    taken.push(format!("--model {model}"));
                }
            }
        }
        let window = from.text("window");
        if open(|asked| asked.window.is_some()) && !window.is_empty() {
            self.window = window.to_owned();
            if window != "all" {
                taken.push(format!("--window {window}"));
            }
        }
        // Without it a bare wait would judge this session's login, and take the
        // difference for a switch.
        let account = from.text("accountFlag");
        if self.account.is_empty() && !account.is_empty() {
            self.account = account.to_owned();
            taken.push(format!("--account {account}"));
        }
        taken
    }

    fn ask_for_model(&mut self, model: &str) {
        self.model = model.to_owned();
        (self.auto, self.is_untold) = (false, false);
        self.model_note.clear();
    }
}
