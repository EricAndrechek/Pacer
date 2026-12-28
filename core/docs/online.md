# What the daemon asks servers for

Two things are known only to a server: how full the limits of a login are that nobody works
with here, and new prices. The daemon asks for both. **No command does** (but `pacer
update`), so without a daemon limits are what sessions say and prices what Pacer came with.

What it tells us of its own accord (crashes, and how Pacer is used) is something else, with
switches of its own: [reports](reports.md).

`pacer online` says how things stand, and `pacer online limits off` or `prices off` turns one
off, also while the daemon runs (`online.limits`, `online.prices`: settings of this
computer). On a Mac there are two more: `keychain`, which is on until it is turned off
([below](#the-keychain-of-a-mac)), and `desktop`, which is off until it is turned on
([below](#claude-desktop)). A build without the feature `online` has no network code at all;
the feature adds what the [build sizes](#sizes) below say.

## Logins

Read from files, a Mac's keychain and Claude Desktop, or added by hand, and **never renewed,
changed or shown**. Renewing one would sign Claude Code out. Pacer keeps a copy of each token
that it asks with, where only you can read it ([below](#the-tokens-pacer-keeps)), and of no
token that renews a login. In memory a token is in a type that cannot be printed, copied or
serialized (`Secret`), whose bytes are overwritten with zeros as it goes (`zeroize`), and it
goes to `api.anthropic.com` and nowhere else: no redirect is followed with it. So are the text
of the tokens Pacer keeps as it is read and written, Claude Desktop's decrypted logins and the
key made for them, and the body that brought one to `POST /v1/tokens`. Not the copies that a
library makes on the way (TLS, HTTP, reading JSON).

| Where | Read |
| --- | --- |
| `.credentials.json` in Claude Code's folder (`CLAUDE_CONFIG_DIR`, else `~/.config/claude` and `~/.claude`) | yes |
| claude-swap's copies for its other accounts (`$XDG_DATA_HOME/claude-swap`, `~/.claude-swap-backup`) | yes, with its list, its log of switches and what it heard itself |
| Claude Code's item in a Mac's keychain | unless `pacer online keychain off`. It counts, and not the file, unless there is none |
| Claude Desktop's logins on a Mac | with `pacer online desktop on`, which brings up a dialog of the keychain ([below](#claude-desktop)) |
| a token that somebody added (`pacer tokens add`) | yes, while it works |
| a token that Pacer kept | yes, while it works: an earlier login of Claude Code's or claude-swap's, until it ends |
| `.credentials.json.sealed`, a keyring | no. Said once in the log |
| a token in `CLAUDE_CODE_OAUTH_TOKEN`, or a login for requests only | never asked with: the server refuses it. `pacer tokens add` says so and keeps none |

Only the logins that sessions use say **whose work is whose** (below). A token that Pacer kept,
that somebody added or that Claude Desktop has is one turn more for its account, and says of
nobody's work whose it is.

**What came of the last question** with each login is in `limits-asked.json` as one word of a
closed list (`answered`, `no_network`, `refused`, `too_often`, `signed_out`, `not_understood`)
and when. `pacer online` says it, and `pacer doctor` where nothing came of it. Never what a
server said or an address: a proxy's can have a password in it, and doctor's text is pasted
into issues. With `no_network` both say that a proxy has to be set where `pacer setup` runs.

One that ended, or that the server does not accept any more, is left alone until its file
changes. Files are looked at every five seconds.

**With `limits off` Claude Code's logins are not read,** by the daemon or by a command.
claude-swap's list and log are, as they say when it switched.

**Whose a login is** the answer says (`anthropic-organization-id`), or claude-swap's list.
It is stored as a link from a moment on, with the plan and the organization's name, so what a
session used before a switch stays with the account of then.

**Work is never counted as somebody's who may not have done it.** Who signed in can be heard
late or never: the server refuses, there is no network, limits are off, no daemon runs. So
what was seen at the last look is kept in `limits-asked.json`: a piece of the hash of the
token, until when the sign-in lasts (`refreshTokenExpiresAt`), one of the plan and scopes, and
when that was. It is written down when something changes, and every five minutes. Then:

| What a look finds | Whose the work is |
| --- | --- |
| the same token, or one with the same end, plan and scopes: renewed | the same one's, also for the time nobody looked |
| any other login | nobody's from the last look until its file came, then its own. Its name goes there when it is heard, or never |
| no login | nobody's from the last look on |
| limits are off | nobody's from the last look on. When they are on again, as in the other lines |
| claude-swap's log says when it was put there | as the log has it. The login is the one of the log when claude-swap's copy of it is the same. Its copy can be in a keychain item of its own, which Pacer does not read: then it is when the login came within the five seconds before that line, claude-swap still has that account for the one in use, and nothing names another |

The gate uses the same marks to tell whether a run that was resumed has another login than the
session had before ([gate](gate.md#where-the-core-differs)).

A file's date counts where it can be right: after the last look and not after now. Else it is
now that the login came. Where now is earlier than the last look was, either clock can be the
wrong one, and a new login gets no name until the server's answer shows the same time
(`Date`), or that time has come.

### The keychain of a Mac

**On until somebody turns it off** (`pacer online keychain off`, `online.keychain`). Reading it
brings up no dialog (below), and nothing else here asks the server with that token: the Mac app
asks the daemon. Until 0.10 the Mac app asked the server itself, and the server refuses for half an
hour a token that is asked with more than once in about five minutes, so this was off then. On
another system nothing is said of it. **While it is off,** what Pacer kept of that item's
logins is not asked with either. It stays kept, as Desktop's does.

- **Through `/usr/bin/security` only,** as the Mac app did (`KeychainOAuth.swift` says why): Claude
  Code writes its item with that program, so the keychain gives it to that program without asking.
  The system's own interface would bring up a dialog about us, also where somebody said "always"
  before.
  It gets five seconds, and no argument of it is secret.
- **Read when it is another.** Every five seconds the daemon looks at the date of
  `login.keychain-db`, which starts no program. If that is another, it asks for the item's date
  (`mdat`), and only if that is another too for what is in it (`-w`). The date is that of the login.
  It has no parts of a second, so an item that was read in the very second in which it was written is
  read once more.
- **Not again after a no** (status 51 or 128), until the daemon starts again.
- **Again when it was too slow,** as on a computer that has no time for it. But a dialog that nobody
  answers looks the same from here. To ask for the date brings up none, so that is done again every
  minute until there is one. What is in the item is read once more after ten minutes, and if that
  gives nothing either, not before the item has another date. So one login brings up two dialogs at
  most. It is the same with every failure that is no answer.
- One that is locked without anybody to ask (status 36) is tried again when the file changes.
- **Until the keychain answers** nobody is asked for limits with that login. Each reason is once in
  the log, and `pacer online` and `pacer doctor` have the last one. The login file does not stand in
  for the item: it can be an old one of somebody else's. Claude Code may have another login meanwhile,
  so the work is nobody's, until it turns out to be the same.
- **Only the daemon reads it.** What it found is in `limits-asked.json` without the token, and
  `pacer online` and `pacer doctor` go by that. The gate asks for the item's date, and only where the
  daemon was given the login, so no command can bring up a dialog.
- **Only of whoever runs it.** The keychain is the account's whatever HOME says, so it is not read
  where HOME is another folder than the account has, as in a test.
- With `CLAUDE_CONFIG_DIR` Claude Code has an item for each text of it, with eight digits of its
  SHA-256 in the name ([`docs/multi-account.md`](../../docs/multi-account.md)). That one is read then,
  if the text has none but ASCII characters.

Tests have a program of their own in the place of `security`: `PACER_TEST_KEYCHAIN`, which a release
does not know.

### Claude Desktop

Claude Desktop keeps its logins in `config.json` of its folder (`~/Library/Application
Support/Claude`, any other `Claude…` there, and those that `desktop.folders` names), each entry
`oauth:tokenCache…` encrypted as Electron does it, with a key in the item `Claude Safe Storage`
of the login keychain. **Off until somebody turns it on** (`pacer online desktop on`,
`online.desktop`). The import turns it on where the Mac app read them
([import](import-mac.md)).

The item is Claude Desktop's, so **the keychain asks you each time** that another program reads
it: "Always Allow" did not stay allowed for the Mac app (#96). So the daemon asks for the key
only when both hold:

- one of Desktop's folders has other logins than when the key was read last. That is told from a
  hash of the encrypted entries, which takes no key and asks nobody. It is in `limits-asked.json`,
  for each folder by a piece of the hash of its path.
- no token that Pacer kept from that folder works any more. What it opened is kept
  ([below](#the-tokens-pacer-keeps)), so a restart brings up no dialog, and Desktop's tokens last
  for months.

Somebody who turns `online.desktop` on (also where it is on) is asked once more where that second
condition holds, even though Desktop's logins are the same, whatever came of the last question.

**The Mac app's copy of the key comes first.** Until 0.10 the app kept one in an item of its own
(`com.ericandrechek.pacer.desktop.safestorage.key`). The first time that the daemon would ask,
after each start, it reads that item instead, in the same way as the app's tokens
([below](#the-tokens-pacer-keeps)): only where the keychain gives it without asking anybody, and
never while `online.desktop` is off or a no stands. What it opens is kept as if the key had been
read, and the copy is let go of at once: it is not kept, written or read again while the daemon
runs. A folder that it does not open (Desktop has another key since) is left to the question below.

Else one question for all of its folders, and the daemon waits 90 seconds for an answer, through
`/usr/bin/security` as for Claude Code's item.

- **A no** (status 51 or 128) stands until somebody turns `online.desktop` on again. It is written
  down, so a restart does not ask again either.
- **No answer in time** is not asked again until Desktop has other logins, or `online.desktop` is
  turned on again.
- **A locked keychain** asks nobody, and is tried again in ten minutes.
- **The key is never kept,** nor the app's copy of it, only the tokens they opened. With it the daemon takes PBKDF2-HMAC-SHA1
  of it (salt `saltysalt`, 1003 rounds, 16 bytes), and opens each entry with AES-128-CBC (an IV of
  16 spaces, PKCS#7) after its `v10`: the RustCrypto crates `pbkdf2`, `sha1`, `aes` and `cbc`.
- Only logins with the scope `user:profile` are kept: the others are for requests only.
- **While it is off,** what Pacer kept of Desktop's is not asked with. It stays kept, so turning
  it on again asks for the key only once those stop working, and listed without a next question,
  so that it can be taken away.

On Linux and Windows nothing of Desktop's is read yet ([later](later.md)).

### When a login ends

A login of Claude Code's lasts as long as its sign-in, about a month: `refreshTokenExpiresAt`,
which no renewal changes (claude-swap calls it `loginExpiresAt`). Only signing in again renews it.
After its end the account's sessions go on until the last token that the login gave ends, and
then it is signed out here. With several accounts one of them falls due about every week. So of
each account the daemon says (`/v1/accounts`, [api](api.md#v1accounts)):

- **when its freshest login ends:** the latest end of its logins that Pacer reads, Claude Code's
  (file or keychain), claude-swap's and the copies that Pacer kept of them. Not Claude Desktop's,
  which renews its own for as long as it is signed in, nor a token that somebody added or that
  the Mac app kept: they say nothing of a sign-in.
- **how it is renewed:** with claude-swap, by its number for the account (`cswap login 2`), where
  claude-swap has one: the login was one of its own, or claude-swap lists the account. Else in
  Claude Code (`/login`).
- **whether it is signed out:** every login of it was refused (401), or its end passed and no
  token of it is still good. Claude Desktop answering for the same account does not count: Claude
  Code's sessions stop all the same. An account that somebody switched away from is not signed
  out: its login can come back.

What was seen is kept in `limits-asked.json`, each account's end and claude-swap's number, so that
it is known also once no token of that login is read any more: claude-swap keeps the logins of the
accounts that are not in use in a Mac's keychain, which is not read here, and a copy that Pacer
kept goes when its token ends. It is forgotten a month after its end. **With limits off** no
login is read, nothing of this is said and nothing is written down.

**What claude-swap knows.** A login that somebody renewed with `cswap login 2` while another
account is in use is in that keychain, so claude-swap itself is asked: `cswap list --json` says
when each of its logins ends, those that it parked included. It is run only when that can change
an answer:

- while one of its accounts is shown as ending (within three days) or signed out, at most once an
  hour;
- ten seconds after its commands wrote its list of accounts (`sequence.json`) or its folder of
  logins, as `cswap login`, `add` and `switch` do, at most once a minute; and
- once while the daemon runs where it has an account whose end nobody here knows yet.

Only on a Mac, and only while Pacer may read the keychain itself ([above](#the-keychain-of-a-mac)):
claude-swap reads its logins there to list them. Elsewhere they are files, which are read here.
Never otherwise, so that whoever has nothing near its end never pays for it (it takes about a
seventh of a second). Of what it prints only each row's `number` and `loginExpiresAt` are read:
nothing else is logged, kept or passed on, as the rows name people and their organizations too. A
later end than the one that was known takes its place, which takes back the warning or the "signed
out"; claude-swap says it to the second, and one second is one end. It is looked for on `PATH`,
then at `~/.local/bin/cswap`, and started with `HOME`, `CLAUDE_CONFIG_DIR` and `XDG_DATA_HOME` (where
they are set) and nothing else of the daemon's, a `PATH` of its own folder and the system's,
nothing to read, at a lower priority, for at most two seconds and 256 KiB of answer. Where it is
not there, fails, takes longer or says something else, what was known stays, and nothing is said.
When it asks Anthropic for limits as it lists them is claude-swap's own matter (its plan of when
to ask); what it hears lands in its cache, which Pacer reads anyway.

An [alert](settings.md#alerts) says it once three days before a login ends, once a day before, and
once when an account is signed out, of every account whose end is known (`alert.login`).

## The tokens Pacer keeps

A copy of each token that can ask for limits: Claude Code's (its file and its item in a
keychain), claude-swap's, Claude Desktop's, and those that somebody added. So a login of Claude
Code's that a newer one took the place of gives readings until it ends, Claude Desktop's key is
not asked for again after a restart, and an account with several tokens is read more often
([below](#how-often)). Only the token that asks (`accessToken`) is kept, never the one that renews
a login: Pacer renews none.

| Where | What |
| --- | --- |
| a Mac | an item of the daemon's own in the login keychain: `Pacer tokens`, with the account's name. Only for a daemon whose data folder is the usual one, as no variable moves it: there is one item, so one folder has it. A test, or a second daemon with `PACER_DATA_DIR` or `XDG_DATA_HOME`, keeps them in the file below |
| Linux | `tokens.json` in the data folder, for its owner alone (0600), written whole or not at all |
| Windows | nowhere yet: one that somebody adds is asked with until the daemon stops |

**Never in the folder of settings:** people keep that in a repository.

**On a Mac the item brings up no dialog.** The keychain gives an item to the program that made
it without asking, by its signature: its identifier and the team that signed it, not the team
alone. The daemon of a release, and the next release signed with the same identifier by the
same team, read it without a word. A daemon signed otherwise (built here, with another
certificate, or under another identifier) would make the keychain ask. It never does: the daemon
has the keychain answer no instead of asking (`SecKeychainSetUserInteractionAllowed`), and where
that cannot be set it does not touch the keychain at all. It says once in the log that it cannot
read them, and what to do where that stays so (delete the item in Keychain Access, and add again
what was added by hand). It keeps what it holds in memory without writing over the item, so the
first one's are not lost, and tries again every ten minutes. Only the daemon reads the item: a
command would be another program to the keychain.

**They go with Pacer:** `pacer setup --remove` deletes the item, or `tokens.json`. When each was
asked with stays in `limits-asked.json`, as history does. Where the keychain would have to ask,
the item is left, and setup says where it is.

**The Mac app's from before 0.10** are in its own items (`com.ericandrechek.pacer.oauth.pool`
and `….oauth.held`). The daemon reads them once, while it keeps nothing itself, in the same way:
where the keychain would have to ask, they are left where they are. Of each it takes the token,
when it ends and the plan; its Desktop tokens are asked with while `online.desktop` is on, and
count for every folder of Desktop's, as nobody knows which they came from. One that does not
say where it came from (a copy of an earlier login, `held`, or the one alone in `….oauth.held`)
is `imported`: Claude Code's item in the keychain or Claude Desktop's, nobody can say, and where
nobody knows privacy wins. It is asked with only while `online.keychain` is on, the stricter of
the two as the app kept them.

**A kept token goes** when it ends, when the server does not accept it any more (401, without a
word in the log, as an earlier login of Claude Code's ends so; one line for a token that somebody
added, with its fingerprint), or when somebody takes it away (`pacer tokens remove`, written at
once, also while limits are off). Claude Code's own and
claude-swap's are not taken away by Pacer: a copy goes when it is over.

**A removal stands while the token could still be good,** in `limits-asked.json` by its
fingerprint, so that it does not come back from where it was found: until the token ends and a
day more, as clocks differ; for a year and a month where it does not say when (one from `claude
setup-token` lasts a year); and for good for one of Claude Desktop's, which renews its logins
without end and is read again whenever they change. The rest of that file forgets a token a
month after it was last asked with, which let Desktop's come back. `pacer tokens add` takes it
back.

**What is shown** (`pacer tokens`, `/v1/tokens`) is each token by its fingerprint, twelve hex
digits of its SHA-256, as `limits-asked.json` names it, with the account it answered for, its
plan, where it is from, what came of the last question with it and when it is asked with next.
Never the token itself. Each that Pacer keeps is there, also one that is not asked with now,
without a next question: while limits are off, while its place may not be read
(`online.desktop`, `online.keychain`), or one of a later version's. Listing them and taking one
away open what Pacer keeps whatever limits say, and never ask anybody: neither Anthropic nor
the keychain for Desktop's key.

**What a later version keeps** is written again as it was: an entry from a place that this
version does not know (listed as `unknown`, never asked with, and taken away like any other),
and whatever a later version wrote beside what this one knows. Going back a version and on
again loses no token.

**Adding one** (`pacer tokens add`, or `POST /v1/tokens` at the socket) asks the server once
with it, at once. It is kept only if that answered for an account. One from `claude setup-token`
is for requests only: the server refuses it the limits (403, the scope `user:profile`), so it
cannot give readings, and nothing is kept. One token is asked with once in five minutes at most
here too, however often it is added, and also after a restart or once it was taken away: the
daemon goes by `limits-asked.json` as well. The token comes from the input and never from the
command line, which every program on this computer can see and the shell keeps. Typed at a
terminal it is not shown (its echo is off until the end of the line).

### Known limits

- **A new login of Claude Desktop's shares a turn until it answers.** A token that has not
  answered for any account yet takes turns with those from the same place, as Desktop keeps two
  tokens of each login: with the account that Desktop's others answered for. Where Desktop is
  signed in to another account too (another of its folders, or after signing in anew), that
  account's token shares the first one's turns until it answers once, so its first reading can
  come a few minutes later than on its own. The answer says whose it is: no reading is put to
  the wrong account, and from then on it takes turns with its own.

## How often

The rules are the Mac's ([`docs/oauth-usage-endpoint.md`](../../docs/oauth-usage-endpoint.md)):
each token once in five minutes at most, also across restarts (`limits-asked.json` in the
data folder); after a refusal five minutes, then twice as long each time, up to an hour, and
up to six where an organization forbids it. claude-swap's own questions count like ours. A
time in that file, or in claude-swap's, that lies ahead is from a clock that was wrong: it is
set to now once, and kept, so nobody waits longer than the rule says.

**Several tokens of one account take turns,** evenly: with four, the account is asked every
75 seconds, each token every five minutes. The account's questions are kept that far apart
whatever each token would allow, so tokens that came due together (after a restart, or a
refusal that ended for all of them) are spread out from the next question on. The Mac's
lanes once came due together, seven or eight readings within a minute and then none for
five (#350). A token that has not answered for any account yet takes turns with those from the
same place (Claude Desktop keeps two of each login, the Mac app's list several of each account):
with the account that one of them answered for, else with each other. On its own, each would
be asked at once, a few seconds after the last.

**As often while nobody works here.** Somebody may work on another computer, or wait for a
limit to be reset, and is to hear of that at once. Asking every ten minutes when nobody had
worked for a quarter of an hour, as the Mac did and the core did at first, showed a reset ten
minutes late.

Different from the Mac:

- With no connection it tries again after five minutes each time. Nobody was bothered, and a
  laptop is back any minute.
- A token that another program asks with all the time and without any answer gets its turn
  after twenty minutes. On the Mac it can wait for ever.

## Prices

`https://pacer.andrechek.com/price-history.json`, or the same file on GitHub when the site
does not answer, every six hours, and every hour while something used in the last two days has no
price, as on the day that a model comes out. It takes the place of the last one (`prices.json` in the
data folder) when it is newer, knows every model that had a price, is not dated ahead and can
be read. It counts from the next time something is stored, and only requests to models whose
prices changed are counted again. What is asked says `Pacer/<version>` and nothing else of
this computer: none of the Mac app's `X-Pacer-…` headers, by which the site counts Macs.

That nobody answered is in `prices-trouble.json` until somebody does, and `pacer online` says it.
`pacer usage` says how old the prices are when that can matter: a model has none, or the days
shown are more than a month after the list was checked.

## Sizes

On a Mac with Apple silicon. The program for Linux is 0.3 to 0.4 MB larger:

| Build | Size | Network code |
| --- | --- | --- |
| `--no-default-features` | 6.2 MB | none |
| as it comes (`online`) | 9.1 MB | limits and prices. Nearly all of the 2.9 MB are TLS |
| our releases (`online` and `self-update`) | 9.2 MB | and updates |

`cargo xtask check` proves the column on the right, from what each build is made of.
