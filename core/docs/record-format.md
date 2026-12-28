# Record format, version 1

One record is one line of JSON. It is how Pacer exports, backs up and (later)
syncs what it knows. The code is `crates/domain/src/record.rs` and
`batch_file.rs`; a test reads every example on this page.

## Every record

- `v`: the format version. It is raised only when an older reader would misunderstand a
  line. A reader refuses a line with a higher one.
- `t`: the kind of record. A reader does not store a kind it does not know, so it keeps
  the batch file and reads it again once it knows every kind in it.
- `key`: the record's identity, the same on every machine. It is made from the other
  fields, so a reader checks it, and a service in between tells the copies of one record
  by it without knowing any other field.
  Parts are joined with `/`; `%` and `/` inside one are written `%25` and `%2F`.
- `at`: UTC, milliseconds since 1970. `provider`: the agent it is about (`a-z`, `0-9`, `-`).
- `writer`: the random id of the store that wrote it. When several did, the smallest, and
  `other_writers` has the rest, sorted.
- **A missing field means "not known".** It is never zero, and never written as null
  (except a setting's removed `value`).
- **Fields and words a reader does not know are kept** and written back, also inside
  `repo`, a remote and `cost`. A provider's own fields have its name and a dot in front
  (`claude-code.ttft_ms`); a name without a dot belongs to a later Pacer. Whole numbers
  beyond 64 bits must be text.

## Kinds

```json
{"v":1,"t":"request","key":"request/claude-code/transcript/req_1/msg_1","provider":"claude-code","writer":"w1","source":"transcript","reader":2,"at":1766000000000,"request":"req_1","message":"msg_1","session":"s1","other_sessions":["s0"],"model":"model-a","folder":"/w/acme","client":"2.1.352","done":true,"in":3,"out":289,"cache_read":1200,"cache_5m":0,"cache_1h":40,"thinking":120,"cost":{"amount":0.0042,"unit":"usd"},"claude-code.effort":"high"}
{"v":1,"t":"request","key":"request/claude-code/transcript//msg_7","provider":"claude-code","writer":"w1","source":"transcript","reader":2,"at":1766000000000,"known_as":"msg_7","session":"s1","model":"model-a","done":false,"in":3,"cache_read":1200,"claude-code.usage":{"cache_read_input_tokens":1200,"input_tokens":3,"output_tokens":"289"}}
{"v":1,"t":"limit","key":"limit/claude-code/account/anthropic%2Facme/week/account//plugin/29433333","provider":"claude-code","writer":"w1","at":1766000000000,"source":"plugin","account":"anthropic/acme","window":"week","window_kind":"fixed","length_ms":604800000,"scope":"account","fraction":0.46,"step":0.01,"low_by":0.01,"resets":1766300000000,"at_end":["budget","blocked"]}
{"v":1,"t":"limit","key":"limit/other-agent/session/s7/day/model/model-b/poll/29433333","provider":"other-agent","writer":"w1","at":1766000000000,"source":"poll","session":"s7","window":"day","window_kind":"calendar","scope":"model","scope_of":"model-b","used":34.0,"total":100.0,"unit":"prompts"}
{"v":1,"t":"session","key":"session/claude-code/s1/named/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"session":"s1","event":"named","name":"Fix the build"}
{"v":1,"t":"folder","key":"folder/w1/%2Fw%2Facme-fix%2Fapi/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"folder":"/w/acme-fix/api","state":"repository","repo":{"main":"/w/acme","top":"/w/acme-fix","subpath":"api","made":1765000000000,"remotes":[{"name":"origin","address":"git.example/acme/app"}],"first_commits":["4b825dc"]}}
{"v":1,"t":"account","key":"account/claude-code/w1/session/s1/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"account":"anthropic/acme","session":"s1","evidence":"response"}
{"v":1,"t":"account","key":"account/claude-code/w1/login/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"account":"anthropic/acme","evidence":"login_file","plan":"Team","name":"Acme"}
{"v":1,"t":"total","key":"total/other-agent/bill/account/other%2Facme///1765929600000/1766016000000/","provider":"other-agent","writer":"w1","source":"bill","reader":1,"at":1766000000000,"from":1765929600000,"to":1766016000000,"account":"other/acme","requests":12,"out":900,"in_mixed":52000}
{"v":1,"t":"total","key":"total/claude-code/transcript/writer/w1/s1//1765990000000//model-a","provider":"claude-code","writer":"w1","source":"transcript","reader":2,"at":1766000000000,"session":"s1","from":1765990000000,"model":"model-a","in":210,"out":4100,"cost":{"amount":0.31,"unit":"usd"},"counted":false}
{"v":1,"t":"error","key":"error/claude-code/w1/s1/req_2/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"error":"limit_reached","status":429,"session":"s1","request":"req_2"}
{"v":1,"t":"machine","key":"machine/w1/1766000000000","provider":"pacer","writer":"w1","at":1766000000000,"name":"acme-laptop","os":"macos 26","arch":"arm64","kind":"mac","pacer":"1.0.0","zone":"Europe/London","store":{"made":1765000000000,"inode":4711}}
{"v":1,"t":"setting","key":"setting/gate.safe_percent/everywhere/","name":"gate.safe_percent","scope":"everywhere","value":90,"at":1766000000000,"writer":"w1"}
{"v":1,"t":"setting","key":"setting/gate.safe_percent/account/anthropic%2Facme","name":"gate.safe_percent","scope":"account","scope_of":"anthropic/acme","value":null,"at":1766000000000,"writer":"w1"}
```

- **request**: `source` says who read it (`transcript`, the agent's own record, `telemetry`,
  or `mac-store`, the [Mac app's old store](import-mac.md)), and `reader` which version of
  that source's reader. Only a transcript, or a store that was filled from one (`mac-store`),
  sets `message`: what another source takes for its id may not be the same one. Telemetry that
  names no `request` is dropped: the transcript has it too.
  `known_as` replaces `request` when the provider gave no id, and is made of nothing but
  the record that was read, so that every machine with that record makes the same one. The
  token kinds `in`, `out`, `cache_read`, `cache_5m`, `cache_1h` and `in_mixed` (input whose
  cached part is unknown) never overlap. `thinking` is inside `out`. `part` marks every
  model call but the last of an answer that took several. `other_sessions` and
  `other_folders`: where else copies of it were written down, sorted, without its own.
  A number about what was used that the reader had no field for, such as a new kind of
  token, is under its name: `<provider>.usage.<name>`, with a dot for what is inside
  something and `iterations.0.` for one of several model calls. When a kind of token it
  knows was there in another form, that kind is absent and `<provider>.usage` has what was
  there. Both are bounded, and hold no text longer than a name.
- **limit**: `fraction` (1 is all of it), or `used`, `left`, `total` and `unit`. `step` is
  the source's smallest difference, `low_by` how much higher the truth may be. The key
  names whose limit it is, its `window`, `scope`, `scope_of`, `source` and the minute.
  Whose: the `account`, else the `writer` and its `login`, else the `session`, else the
  `writer`. Three marks are there only when they are true. `scope_is_number`: `scope_of` is
  the provider's number and not a name. `undated`: `at` is when it was heard, and it may be
  older; its key ends with that word and the session. `unheard`: the source does not hear
  whose the session's answers are any more, so what linked the session before says nothing
  about this reading and those after it.
  `binding` and `severity` are from a source that lists all limits of an account at once:
  whether this is the one of them that holds it back now, and the provider's own word for how
  full it is. Readings from before these two were known have what was not false, and not
  `normal`, in their extras.
  What a source says of an account and of none of its limits, such as how much was paid for
  beyond the plan, is in the extras of the first reading from each time it was said.
  A reading, a link or a folder with `mac-store.reader` is from the Mac app's old store; the
  number is the version of what read it.
- **account**: from `at` on, a session, or else a login (`login`; absent for the machine's
  ordinary one), belonged to `account`. A session's first link counts for what it did before,
  too: all of it when a record of the session or a person says so. Otherwise for an hour, as
  the first answer comes after the first request, and before that only where nobody knows who
  was logged in: the session may be older than this Pacer, and have changed its login with
  everybody since. `plan` is what people call the plan it was on then,
  and `name` what the account is called, such as its organization's name; each only where
  something said it. The provider's own words for the plan are extras. **Without `account`
  nobody is known from `at` on:** another one may have signed in. That is no name and no
  account of its own. What was used from there on is nobody's until the next link, and a
  name that is heard later takes the same key. A session's account is written again, though it is
  the same, where the computer left that login since: at the session's first answer after that, at
  each in the next 15 minutes that refused it, at the first one after those, and at the first one
  after each later change of the computer's login. When it still had
  that login is what tells whether it stayed there (W2 of [the gate](gate.md)). `evidence` says how it became known, best
  first: `person`, `response`, `session_record`, `login_file`, `switcher`, `reset_time`, and
  `imported` for what the Mac app had worked out and nobody saw.
- **folder**: `made` is when git made the repository there. A rename does not change it, a
  new clone does.
- **error**: without `source` it is from the agent's own record. Another source's has it, and
  has it at the end of its key too, as both can name the same millisecond. Who asks for
  errors gets each once: an error of another source is the agent's own about the same
  request, or without an id the one within a second of it (`settle_errors` in `error.rs`).
- **machine**: what it was like from `at` on, written with a store's first facts and when
  something changed. `store` tells the store's file from a copy of it: a store that was
  copied keeps its id, and what each of the two wrote since shows by this. No hardware is
  named, not even hashed. The name is personal: it is for this person's own screens, and
  nothing sends it by itself.
- **total**: work known only as a sum. It covers what matches every one of `session`,
  `turn`, `from`/`to`, `account` and `model` that is set, and is counted only while no
  request is known that it covers. With `"counted":false` it is never counted: an agent's
  own account of a session, kept to be held against the requests.

## Two records with one key

The same one is kept on every machine, whatever order they arrive in, and it gets the
writers of both (a setting does not):

| Kind | Kept |
| --- | --- |
| request | one with tokens before one with nothing but zeros, then the finished one, else the higher `reader`, else the larger `out`, else the earliest |
| limit | the latest, then the higher share |
| total | the latest, then the higher `reader`, then the larger `out` |
| account | the one with an `account`, then the better evidence: person, response, session_record, login_file, switcher, reset_time, any other |
| setting | the latest, then the larger `writer` |
| any, still tied | write each one's fields, without `v`, `t`, `key` and the writers, as JSON sorted by name: the one that sorts first as bytes (setting: last) |

A request also keeps the sessions and folders of both, in the same way as the writers.

**Copies of one request from two sources** are never made one record. They have different
keys, because `source` is in the key, and both are stored whole. There are two reasons.
Which source to believe is a judgement that may turn out wrong, and what was merged cannot
be taken apart again. And the versions of two readers cannot be compared, so a rule over
both, such as "finished, then the newer reader of the same source, then the larger output",
can go round in a circle, and the order of arrival would decide.

What they come to together is worked out when they are counted (`settle` in
`request/settle.rs`), and can be changed at any time:

1. The transcript's copy counts, else that of the first source by name. It is completed
   with what it does not say and the others do: how long the answer took, what it cost. Of
   its tokens `out` and `thinking` are, and the kinds of input only where it says none of
   them, as with a line whose `usage` nobody could read. Then all of them are the other's:
   two sources may cut input up differently, and one kind beside another could be the same
   tokens twice.
2. While it is unfinished and another copy has more output, the numbers are the other
   copy's. A copy with nothing but zeros is as good as unfinished, whatever it says, and of
   two with a `message` the other one is completed: a session that was forked begins with
   such copies of answers, and the answer itself may be in no transcript any more.
3. Only what came from a transcript knows the message. A copy that names none, as telemetry's,
   has all of the request or less. It belongs to the first finished message. Where none of
   several is finished, as none from the old store of the Mac's app ever is, its numbers
   count for all of them when it has more output than they have together, and not at all
   otherwise. So what is counted is never more than the one says that says more.

**A newer reader corrects an older one.** A reader that makes something else of the same
line has a higher version. The program then reads every transcript that is still there
again, once, and its copies replace the old ones, also where they count less. An unfinished
copy never replaces a finished one, whoever read it: it is from a transcript that was cut
short. Nor does one with nothing but zeros replace one with tokens. A request that an older
reader made and a newer one does not make at all stays.

Readings kept under a session or a login are put
together when their account is known (`settle_limits` in `limit.rs`).

## Batches

A file of records that never changes once written: one series per writer, each naming
the batch before it. Compressed with zstd by whoever stores it. Nothing is left out: a
fifth of a real history are answers that nobody saw the end of. When the end comes, the
request is in a later batch again, and replaces the first by the rules above. So a service
in between keeps every batch, or of each key the copy that these rules keep, never just the
first.

```
{"v":1,"t":"batch","writer":"w1","seq":12,"prev":"<sha256 of batch 11>","at":1766000000000}
…records…
{"v":1,"t":"end","count":4096,"sha256":"<of every byte before this line>"}
```

Without its last line a batch is incomplete and none of it is used. Reading one
twice, or in any order, changes nothing.
