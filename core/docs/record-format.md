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
  fields, so a reader checks it, and a service that only drops repeats needs nothing else.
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
{"v":1,"t":"request","key":"request/claude-code/req_1/msg_1","provider":"claude-code","writer":"w1","at":1766000000000,"request":"req_1","message":"msg_1","session":"s1","model":"model-a","folder":"/w/acme","client":"2.1.352","done":true,"in":3,"out":289,"cache_read":1200,"cache_5m":0,"cache_1h":40,"thinking":120,"cost":{"amount":0.0042,"unit":"usd"},"claude-code.ttft_ms":812}
{"v":1,"t":"limit","key":"limit/claude-code/account/anthropic%2Facme/week/account//plugin/29433333","provider":"claude-code","writer":"w1","at":1766000000000,"source":"plugin","account":"anthropic/acme","window":"week","window_kind":"fixed","length_ms":604800000,"scope":"account","fraction":0.46,"step":0.01,"low_by":0.01,"resets":1766300000000,"at_end":["budget","blocked"]}
{"v":1,"t":"limit","key":"limit/other-agent/session/s7/day/model/model-b/poll/29433333","provider":"other-agent","writer":"w1","at":1766000000000,"source":"poll","session":"s7","window":"day","window_kind":"calendar","scope":"model","scope_of":"model-b","used":34.0,"total":100.0,"unit":"prompts"}
{"v":1,"t":"session","key":"session/claude-code/s1/named/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"session":"s1","event":"named","name":"Fix the build"}
{"v":1,"t":"folder","key":"folder/w1/%2Fw%2Facme-fix%2Fapi/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"folder":"/w/acme-fix/api","state":"repository","repo":{"main":"/w/acme","top":"/w/acme-fix","subpath":"api","remotes":[{"name":"origin","address":"git.example/acme/app"}],"first_commits":["4b825dc"]}}
{"v":1,"t":"account","key":"account/claude-code/w1/session/s1/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"account":"anthropic/acme","session":"s1","evidence":"response"}
{"v":1,"t":"total","key":"total/claude-code/account/anthropic%2Facme///1765929600000/1766016000000/","provider":"claude-code","writer":"w1","at":1766000000000,"from":1765929600000,"to":1766016000000,"account":"anthropic/acme","requests":12,"out":900,"in_mixed":52000}
{"v":1,"t":"error","key":"error/claude-code/w1/s1/req_2/1766000000000","provider":"claude-code","writer":"w1","at":1766000000000,"error":"limit_reached","status":429,"session":"s1","request":"req_2"}
{"v":1,"t":"machine","key":"machine/w1/1766000000000","provider":"pacer","writer":"w1","at":1766000000000,"name":"acme-laptop","os":"macos 26","arch":"arm64","zone":"Europe/London"}
{"v":1,"t":"setting","key":"setting/gate.safe_percent/everywhere/","name":"gate.safe_percent","scope":"everywhere","value":90,"at":1766000000000,"writer":"w1"}
{"v":1,"t":"setting","key":"setting/gate.safe_percent/account/anthropic%2Facme","name":"gate.safe_percent","scope":"account","scope_of":"anthropic/acme","value":null,"at":1766000000000,"writer":"w1"}
```

- **request**: only the agent's transcript sets `message`. Telemetry that names no
  `request` is dropped, not given a `local` id: the transcript has it too. The token kinds
  `in`, `out`, `cache_read`, `cache_5m`, `cache_1h` and `in_mixed` (input whose cached
  part is unknown) never overlap. `thinking` is inside `out`. `part` marks every model
  call but the last of an answer that took several. `local` replaces `request` when the
  provider gave no id; such a record (`request-local/…`) is never sent to another machine.
- **limit**: `fraction` (1 is all of it), or `used`, `left`, `total` and `unit`. `step` is
  the source's smallest difference, `low_by` how much higher the truth may be. The key
  names whose limit it is, its `window`, `scope`, `scope_of`, `source` and the minute.
  Whose: the `account`, else the `writer` and its `login`, else the `session`, else the
  `writer`.
- **account**: from `at` on, a session, or else a login (`login`; absent for the machine's
  ordinary one), belonged to `account`.
- **machine**: what it was like from `at` on, written when that changes. The name is
  personal: it is for this person's own screens, and nothing sends it by itself.
- **total**: work known only as a sum. It covers what matches every one of `session`,
  `turn`, `from`/`to`, `account` and `model` that is set.

## Two records with one key

The same one is kept on every machine, whatever order they arrive in, and it gets the
writers of both (a setting does not):

| Kind | Kept |
| --- | --- |
| request | the finished one, else the larger `out`, else the earliest |
| limit, total | the latest, then (limit) the higher share |
| account | the better evidence: person, response, login_file, switcher, reset_time |
| setting | the latest, then the larger `writer` |
| any, still tied | write each one's fields, without `v`, `t`, `key` and the writers, as JSON sorted by name: the one that sorts first as bytes (setting: last) |

A request with no `message` and one with it are both kept. Only the one with it is
counted, completed with what the other knows; of several, the first finished one by key
takes that (`settle` in `request.rs`). Readings kept under a session or a login are put
together when their account is known (`settle_limits` in `limit.rs`).

## Batches

A file of records that never changes once written: one series per writer, each naming
the batch before it. Compressed with zstd by whoever stores it. Of requests it holds only
those that are `done` and have the provider's id.

```
{"v":1,"t":"batch","writer":"w1","seq":12,"prev":"<sha256 of batch 11>","at":1766000000000}
…records…
{"v":1,"t":"end","count":4096,"sha256":"<of every byte before this line>"}
```

Without its last line a batch is incomplete and none of it is used. Reading one
twice, or in any order, changes nothing.
