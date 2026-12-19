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
  question about limits. Until a daemon keeps the store up to date, `--model auto` counts
  every window. The plugin knows the model of each answer; a reading that kept it would do.
- **Two logins that only a statusline tells of** are one login here: nothing says whose the
  limits are (`limits/owners.rs`).
- **On a full disk** the gate judges by what it stored before, and says so on stderr. The
  newer readings wait in the inbox.
- `sessions`, `mode`, `feedback` and `plugin` are the Mac app's commands only. `PACER_PACING`
  and the files of `pacer mode` are obeyed.
