# `pacer usage --json`

One JSON object on stdout, the same question as the table without `--json`, with every
line. Errors go to stderr; stdout is then empty.

| Exit code | Means |
| --- | --- |
| 0 | Answered, also when nothing was used or something is missing (`notes`). |
| 1 | The command makes no sense, or a name in a filter matches nothing. Stderr lists names there are. |
| 2 | No answer: the store cannot be opened or read. |

A field never changes its name or its meaning. New ones can appear, so skip what you do
not know. `schema` goes up only if that ever has to be broken.

```json
{
  "schema": 1,
  "from": "2026-12-12",
  "to": "2026-12-18",
  "by": ["day", "project"],
  "only": { "model": ["claude-opus-4-5-20251101"] },
  "rows": [
    {
      "day": "2026-12-18",
      "project": "git.example/acme/app",
      "project_name": "acme/app",
      "requests": 12,
      "input_tokens": 340,
      "output_tokens": 5120,
      "cache_read_tokens": 910000,
      "cache_write_5m_tokens": 0,
      "cache_write_1h_tokens": 41000,
      "thinking_tokens": null,
      "cost_usd": 0.9947,
      "unpriced_requests": 0
    }
  ],
  "total": { "requests": 12, "…": "the same fields as a row's" },
  "unpriced_models": [{ "model": "model-x", "requests": 3 }],
  "up_to_date": true,
  "notes": []
}
```

- **`from`, `to`**: first and last day, both included, in the local time zone. Both
  `null` for all there is.
- **`by`**: what a row is about, as asked: `day`, `month`, `model`, `project`,
  `session`, `account`, `provider`. Each row has a field for each.
  - `day` is `2026-12-18`, `month` is `2026-12`, in the local time zone.
  - The others are ids that stay the same, or `null` when it is not known. Compare these.
  - `project_name`, `session_name` and `provider_name` are what people call it, and can
    change. `null` when it has no other name than its id.
- **`rows`**: by time, the oldest first; within one time, the most expensive first. A
  day without usage has no row.
- **`only`**: what the filters turned out to mean, as ids. `--model opus` can name
  several.
- **Tokens**: `null` means that nothing reported them, which is not 0.
  `input_tokens` are those neither read from a cache nor written to one.
  `thinking_tokens` are part of `output_tokens`. `input_mixed_tokens`, only there when
  a provider reports it, is input of which nobody said whether it came from a cache.
- **`cost_usd`**: what the tokens cost at the prices in effect at the time of each
  request, for whoever pays by the token. Requests without a known price are not in it:
  `unpriced_requests` counts them, and `cost_usd` is `null` when no request has one.
  Never 0 for "not known".
- **`unpriced_models`**: the models of those requests. `model` is `null` for requests
  that name none.
- **`up_to_date`**: `false` when requests may be missing. `notes` says why.
- **`notes`**: `{ "code", "text" }`, usually empty. The text is for people and can
  change; the codes stay:

| Code | Up to date | Means |
| --- | --- | --- |
| `another_command` | no | Another command was reading what is new, for longer than this one waits. |
| `daemon` | no | The daemon was, as when it reads a long history for the first time. |
| `not_stored` | no | What is new could not be stored, as in a folder that is read-only. |
| `nothing_to_read` | no | An agent left nothing on this computer to read. |
| `not_read` | no | An agent's files could not be read. |
| `not_understood` | no | Lines of an agent could not be read. Said as long as they are there: a newer Pacer may read them. |
| `not_opened` | no | Files or folders of an agent are there and could not be opened. Tried again each time. |
| `uncounted` | yes | An agent reports something about what was used that this Pacer does not count, such as a new kind of token. It is stored with the request. |
| `older_than_plugin` | yes | Pacer's plugin for an agent is newer than Pacer. What it says of the limits waits for a newer Pacer, for 30 days. |
| `prices` | yes | The downloaded price list cannot be used. Costs follow the one this Pacer came with. |
| `old_prices` | yes | Prices may have changed since the list this Pacer counts by was checked, or a model is newer than the list. |
| `folders` | yes | Some folders were not looked at yet, so a project may show up as two. |
