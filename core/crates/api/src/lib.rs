//! Version 1 of the local API, as types. The Mac app has served it since before there
//! was a core, and a Stream Deck plugin, the `pacer` skill and people's scripts read
//! it, so names, units and what is left out are those of the app, field for field:
//! `core/docs/api.md` lists them, and `core/testdata/api` has answers the app gave.
//!
//! Only shapes are here. What goes into them is worked out where the store is.
//!
//! The API has names of its own for two of one provider's windows. They are data
//! ([`WindowNames`]) and come from whoever knows that provider.

mod about;
mod accounts;
mod asked;
mod history;
mod json;
mod limits;
mod metrics;
mod moment;
mod sessions;
mod set_up;
mod snapshot;
mod store;
mod stream;
mod tokens;
mod trouble;
mod understood;
mod usage;
mod widgets;
mod window;

pub use about::{About, FRESH, LOOK, Port, RUN, Requests, SOCKET, Telemetry, source_name};
pub use accounts::{
    Account, AccountLimits, AccountUsage, Accounts, Client, RenewWith, UNATTRIBUTED, public_id,
};
pub use asked::{
    Asked, Each, LimitReadings, ProjectIs, ReadingRow, SessionIs, SubfolderIs, UsedRow, When,
    WindowIs, write,
};
pub use history::{LimitHistory, Point, Series};
pub use json::{percent, to_json, usd};
pub use limits::{
    AllLimits, CyclesOfOne, ForecastOfOne, LimitCycles, LimitForecastCompared, LimitForecasts,
    LimitsOfOne, RuleCompared, tenth,
};
pub use metrics::{Metrics, PROMETHEUS};
pub use moment::{Moment, seconds_between};
pub use sessions::{Activity, Session, SessionRow, Sessions};
pub use set_up::{
    AllProjects, ApiToken, Budget, CARRIED, Carried, Collection, Collections, FileProblem,
    MaybeOne, OneSetting, Pair, Project, SETTING, Setting, Settings, SettingsFile, TOKEN,
    setting_path,
};
pub use snapshot::{Cost, DataSource, Limits, Live, Pace, Running, Snapshot, TodayTokens, Window};
pub use store::{Import, LeftOut, Reading, STORE, StoreNow, Transcripts};
pub use stream::{AccountChange, Changed, Changes, KEEPALIVE, frame, short_frame};
pub use tokens::{HeldToken, TOKENS, TokenAdded, TokenRemoved, Tokens};
pub use trouble::{Trouble, Why};
pub use understood::{NotUnderstood, Understood};
pub use usage::{
    Compared, DailyUsage, DayRow, ModelRow, ModelUsage, MonthSpendForecast, SpendForecast,
    TodayCompared, YesterdayCompared, cents,
};
pub use widgets::{
    WIDGET_POINTS, WIDGETS_VERSION, WidgetAccount, WidgetDay, WidgetPoint, WidgetProject,
    WidgetSession, WidgetWindow, Widgets,
};
pub use window::{WindowName, WindowNames};

/// Bumped by a change that would break a reader. A new field is none.
pub const SCHEMA_VERSION: u32 = 1;
