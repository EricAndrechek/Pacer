# Known and left for later

Found by a review of the foundation (#683). None of it is stored: each is worked out
from the facts, so it can change at any time and correct what came before.

- **Totals that overlap.** A total for a session and one for the day it was in are both
  counted when Pacer has no request of either. Only requests keep a total out
  (`UsageTotal::covers`).
- **A total with a cost and no number of requests.** Its `ReportedCost` is stored and not
  counted, and `unpriced` does not show that something is missing, because it counts
  requests (`Usage::of_total`).
- **A guess over better evidence.** The latest link decides whose a request was
  (`AccountLinks`). One made from a matching reset time can so replace what the provider
  said a minute earlier; `Evidence` only decides between two links of the same moment.

## The gate

- **The pause before a limit that is coming** (`--eta`, informed pacing's forecast) needs
  the forecasts of stage 4. The commands take the option and say that it is off.
- **Which models a session runs** is in the transcripts, which no command reads for a
  question about limits. With a daemon they are in the store. Without one, `--model auto`
  counts every window. The plugin knows the model of each answer; a reading that kept it
  would do.
- **Two logins that only a statusline tells of** are one login here: nothing says whose the
  limits are (`limits/owners.rs`).
- **Who is logged in** the API takes from links, or from who was heard of last. The gate
  also asks an account switcher, and with several logins and no word on it judges all
  (W1). A switcher that writes links would make that one answer too.
- `sessions`, `mode`, `feedback` and `plugin` are the Mac app's commands only. `PACER_PACING`
  and the files of `pacer mode` are obeyed.

## Telemetry

- **Requests that no transcript has are of no known project.** `usage --by project` shows them
  in a row of their own. Their session usually has a folder, so they could be given the project
  that it was in at that time.
- **Pacer in front of somebody's own collector** (`docs/core-design.md`, "OpenTelemetry setup").
  It needs a client for HTTPS, and a place for what their collector does not take at once.
- **The organization.** With a full login each event names it (from the documentation; a setup
  token does not). That would say whose a session is where no plugin runs.
- **A refusal of a request no transcript has**: status 429 is a limit or only too fast, and what
  tells them apart is in the words, which are not read.

## Updates

- **Two builds with one version number and different rules**, such as two working copies,
  still count a store again in turns: versions decide who gives way (`rederive.rs`).
- **A daemon that a newer one should replace, from another place.** One that was installed
  twice, by the script and by Homebrew, has two programs. The older daemon then goes on and
  says that it stores nothing, and the newer one says that a daemon runs already.
- **`pacer daemon` in a terminal** ends when it was replaced and is not started again.
