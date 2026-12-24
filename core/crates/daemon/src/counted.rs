//! How many requests came since the daemon started, by door and route: who asks what, and how
//! often. Said at `/` as `requests`.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use pacer_api::{Requests, SETTING};

use crate::door::Rules;
use crate::http::Request;
use crate::intake::LOGS;
use crate::server::endpoints;

/// What a request is counted as that is for no route of its door. Whatever is asked, the
/// counts stay as many as the routes.
const OTHER: &str = "other";

/// Each door's routes, each with its count. One that ends in `/` is all paths that begin with it.
struct Counted(Vec<(&'static str, Vec<(&'static str, AtomicU64)>)>);

impl Counted {
    fn new(doors: &[(&'static str, &[&'static str])]) -> Self {
        let doors = doors.iter().map(|(door, routes)| {
            let routes = routes.iter().chain([&OTHER]);
            (
                *door,
                routes.map(|route| (*route, AtomicU64::new(0))).collect(),
            )
        });
        Self(doors.collect())
    }

    /// One request for `target`, with or without its question, at `door`.
    fn count(&self, door: &str, target: &str) {
        let Some((_, routes)) = self.0.iter().find(|(name, _)| *name == door) else {
            return;
        };
        let path = target.split_once('?').map_or(target, |(path, _)| path);
        let is_of = |route: &str| match route.strip_suffix('/') {
            Some(start) if !start.is_empty() => path.starts_with(route),
            _ => path == route,
        };
        let count = routes.iter().find(|(route, _)| is_of(route));
        let count = count.or_else(|| routes.last());
        if let Some((_, count)) = count {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Those that were asked for at least once.
    fn so_far(&self) -> Requests {
        let doors = self.0.iter().map(|(door, routes)| {
            let routes = routes
                .iter()
                .map(|(route, count)| ((*route).to_owned(), count.load(Ordering::Relaxed)));
            let asked = routes.filter(|(_, count)| *count > 0);
            ((*door).to_owned(), asked.collect::<BTreeMap<_, _>>())
        });
        doors.filter(|(_, routes)| !routes.is_empty()).collect()
    }
}

/// Of this process: a daemon has one hub, and its doors come and go.
fn all() -> &'static Counted {
    static ALL: OnceLock<Counted> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut api = vec!["/"];
        api.extend(endpoints());
        api.push(SETTING);
        Counted::new(&[
            (Rules::SOCKET, &api),
            (Rules::PORT, &api),
            (Rules::TELEMETRY, &[LOGS]),
        ])
    })
}

/// Counts `request`, which was read whole at a door with these rules, and gives it back.
pub fn request(rules: &Rules, request: Request) -> Request {
    all().count(rules.name(), &request.target);
    request
}

pub fn so_far() -> Requests {
    all().so_far()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_counted_by_its_door_and_route_and_nothing_else_is_kept() {
        let counted = Counted::new(&[
            ("socket", &["/", "/v1/limits", "/v1/settings/"]),
            ("telemetry", &["/v1/logs"]),
        ]);
        for target in [
            "/",
            "/?fresh",
            "/v1/limits",
            "/v1/limits?account=acme",
            "/v1/settings/api.port",
            "/v1/limits/",
            "/v1/settings",
            "/nope",
        ] {
            counted.count("socket", target);
        }
        counted.count("telemetry", "/v1/logs");
        counted.count("telemetry", "/v1/metrics");
        // A door that it does not know.
        counted.count("elsewhere", "/");
        let so_far = counted.so_far();
        let socket = BTreeMap::from([
            ("/".to_owned(), 2),
            ("/v1/limits".to_owned(), 2),
            ("/v1/settings/".to_owned(), 1),
            ("other".to_owned(), 3),
        ]);
        assert_eq!(so_far["socket"], socket);
        let telemetry = BTreeMap::from([("/v1/logs".to_owned(), 1), ("other".to_owned(), 1)]);
        assert_eq!(so_far["telemetry"], telemetry);
        assert_eq!(so_far.len(), 2);
    }

    #[test]
    fn a_door_that_nobody_came_to_is_not_there() {
        let counted = Counted::new(&[("socket", &["/"]), ("port", &["/"])]);
        counted.count("socket", "/healthz");
        assert_eq!(counted.so_far().keys().collect::<Vec<_>>(), ["socket"]);
    }
}
