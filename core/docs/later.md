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
