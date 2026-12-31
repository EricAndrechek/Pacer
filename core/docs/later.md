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
- **Logins that nobody names** are told apart by when their windows reset (`limits/logins.rs`).
  A session that changed to another one, and whose last answer is older than about a tenth of
  the window, is judged by what it was linked to. When a provider gives everybody their limits
  back before the time, the sessions of such a login that are idle stay on the old level until
  they ask again.
- **A clock that was wrong** (`pacer-domain`, `clock.rs`). One that was set back to before the
  running window began, and is right again: what was told meanwhile keeps its early date, so
  something older can count until the limit is told again. And what waited in the inbox when it
  was set back looks like written by a clock that was ahead. One that was ahead, when no Pacer ran
  between its being put right and the time that it had shown: those dates look like any other.
  What was seen of the machine and of folders keeps its date. A request does too, and is
  whoever's is linked at that time: one that a wrong clock dated can be the wrong one's.
  And an answer in the very minute that a wrong clock gave to an earlier one of the same limit is
  taken for a copy of that, as the minute is in a reading's key: the limit is right again with
  the next answer.
- **A fall that was told once,** within ten minutes of a higher level by a longer request, is
  believed when it is told again.
- **A reset that moves a little within one window,** with the percentage as it was, is taken for a
  repeat up to half the window's length (`says_the_same`), so the old reset stays until the percentage
  moves. No server is known to do that: seen with invented readings only. Told apart by the minute it
  could store each answer anew where two sources round one reset differently.
- **Who is logged in** the API takes from links, or from who was heard of last. The gate
  also asks an account switcher, and with several logins and no word on it judges all
  (W1). claude-swap's switches are links now; another switcher's are not.

## Claude Desktop

- **Where it is looked for** (`transcript/desktop.rs`): what it keeps by a name that begins with
  `Claude`, in the one folder where programs on a Mac keep things, and in the folders that the
  setting [`desktop.folders`](settings.md#claude-desktop) names. One that was started with another
  folder (`--user-data-dir`) is not found by itself: the old Mac app saw that from the programs that
  ran. One with a `CLAUDE_CONFIG_DIR` of its own keeps the transcripts of its Code tab there, and
  nothing here can name a second such folder without taking away the usual ones.
- **On Linux and Windows** nobody has seen yet where it keeps its sessions, so it is only looked
  for where somebody says. `Places::apps` is all that it takes.
- **A record that comes late.** A session that Desktop runs is nobody's until its record says
  which it is. That is asked again with the next line of its transcript, else when the daemon looks
  at everything, half an hour later at most. One whose lines do not say that Desktop ran it (an
  older version's, or begun in a terminal) is asked after only when it is first read, and then
  again at the first line that does.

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
- **A line without `requestId` whose event has a `request_id`** would be counted twice: the line is
  known by its message (`msg_…`) and the event by its request, and an `api_request` event never names
  the message. With Anthropic's own service both have the same id in everything that was recorded
  (`anthropic.provider` is `firstParty` and `anthropic.custom_base_url` is false in all of it), so this
  is about Bedrock, Vertex, Foundry and gateways, of which nothing was recorded. What would settle it:
  one answer's line and its events from each of them. If the pair exists, the `assistant_response`
  event may join the two: it has the `request_id`, and a `message.uuid` that may be the `uuid` of the
  line. Until then, whoever works that way and sees twice the use can turn the events off
  (`pacer setup --no-background-requests`).
- **A token that an event had and nobody knew** stays missing after a version came that knows it: the
  event is not kept. What was used in that time is said to be incomplete for as long as it is shown.

## Logins and prices

- **On a Mac** Claude Code's login is in the keychain, which is read unless somebody turned that
  off ([online](online.md#the-keychain-of-a-mac)). What is not done:
  - **claude-swap's copies** for its other accounts are in the keychain too (service `claude-swap`),
    and are not read. So on a Mac only the account in use is asked about. When their logins end
    claude-swap is asked instead ([online](online.md#when-a-login-ends)).
  - **A `CLAUDE_CONFIG_DIR` with more than ASCII characters, or with several folders.** Claude Code
    makes the item's name of its text in Unicode's form C, for which the core has no tables. Pacer
    says that nobody can tell which item it is, and reads none.
  - **Another keychain than `login.keychain-db`.** `security` looks in all of them. Only changes of
    that one are seen, so a login in another is read when the daemon starts and not again.
- **Claude Code's encrypted file and a desktop's keyring** on Linux are said once, and not opened.
- **Claude Desktop's logins on Linux and Windows** are not read. Electron keeps its key in the
  desktop's keyring there (libsecret), and on Windows with DPAPI, and nobody has seen how Desktop's
  entries look on either ([online](online.md#claude-desktop)). Nor are the tokens Pacer keeps put
  anywhere on Windows: a file for its owner alone takes an ACL there, which `files` cannot make yet.
- **A second account in Claude Desktop** is read only once the tokens kept of the first stop
  working, also after `pacer online desktop on`: the key is not kept, and to ask for it brings up a
  dialog. The Mac app kept the key, and its copy is used once after each start; keeping one too
  would read any account at once, at the cost of a key to Desktop's other secrets in Pacer's item.
- **One limit of one model under two names.** The plugin hears its number and the endpoint
  its name. They are shown as one when the plugin has also seen which model was used
  (`limits/windows.rs`, `is_one`), and as two until then.
- **Which of two sessions goes on with the old login** after a switch is not known. On Linux
  Claude Code reads the file again when it changes, so all are taken along.
- **Work from before the login was first seen** has no account. Claude Code writes its file
  anew every few hours, so after an installation that is nearly all of it. With one account
  it was probably that one's, but nothing says so.
- **Whose work it is while nobody looks.** With no daemon the last one who was known stays it,
  until a daemon looks and puts it right. With claude-swap's log that is so with limits off
  too: somebody who signs in by hand between two of its switches is not seen. Nor is, while
  nobody looks, somebody who was there between one login and the same one again, as after a
  copy of the file was put back. When `limits-asked.json` is lost, so is the last look.
- **A switch by a wrong clock.** claude-swap's log is believed as it is dated, so what it wrote by
  a clock that was wrong can give the work of that time, and of the hours that the clock was off
  by, to somebody who did not do it.
- **A session with a login of its own**, from `CLAUDE_CODE_OAUTH_TOKEN` or with an API key, is
  counted as the ordinary login's unless the plugin hears whose it is. And one token cannot be told
  from another: a `claude -p --resume` with another token than before waits for the login of before,
  and says so (`gate.md`). A piece of the token's hash, told by the plugin, would tell them apart.
- **A session that is not heard any more** (`unheard`, as behind another base URL): its
  limits are nobody's then, and its requests stay with the last account that it named.
- **An account that only the file knows.** Claude Code's login says the plan and not whose it
  is. Its account is known after the first answer, or from claude-swap's list: with limits
  turned off and no switcher, its plan is not shown.
- **Prices are not signed.** They come over TLS from our site or GitHub, and a list that
  loses a model, is dated ahead or has impossible rates is refused. A wrong one inside those
  bounds would count until the next.

## Alerts

- **What needs a forecast** (`crates/alerts`): that a limit is about to be hit, and that it is used
  faster than it lasts. They come with the forecasts. `alert.limit` can have a field for them then.
- **Two computers** that read one account both say that its limit fills, as each has its own memory
  of what it said. So with a login that ends, where each reads it.
- **A login that is signed out by a token's end** is told of within a quarter of an hour of that,
  when the alerts look next: nothing in the store changes then.
- **A permission that changes** is seen the next time that the daemon looks, after a write or within
  a quarter of an hour. Until then `pacer doctor` says what was so.

## Updates

- **Two builds with one version number and different rules**, such as two working copies,
  still count a store again in turns: versions decide who gives way (`rederive.rs`).
- **A daemon that a newer one should replace, from another place.** One that was installed
  twice, by the script and by Homebrew, has two programs. The older daemon then goes on and
  says that it stores nothing, and the newer one says that a daemon runs already.
- **`pacer daemon` in a terminal** ends when it or its store was replaced and is not started again.
