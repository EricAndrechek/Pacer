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
  "all_understood": true,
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
- **`up_to_date`**: whether everything that agents wrote was read, up to the moment the
  command was started. With a daemon, to within a second: it hears of a change from the
  system, which can be later than the command. On Linux that is seldom. On a Mac a line
  written right before the command is often not in the answer yet, and for about 0.3 s when
  another came shortly before it.
- **`all_understood`**: whether this Pacer knew all of what it read about the days asked
  about. `false` when an agent has begun to say what it uses in another way: more was used
  then than is shown, and an update may be able to read it. It is the same with a daemon
  and without, and remains so after the agent deletes the transcript.
- **`notes`**: `{ "code", "text" }`, usually empty. They say why one of the two is `false`,
  and what else there is to know. The text is for people and can change; the codes stay:

| Code | `false` is | Means |
| --- | --- | --- |
| `another_command` | `up_to_date` | Another command was reading what is new, for longer than this one waits. |
| `daemon` | `up_to_date` | The daemon was, as when it reads a long history for the first time. |
| `not_stored` | `up_to_date` | What is new could not be stored, as on a full disk or in a folder that is read-only. |
| `nothing_to_read` | `up_to_date` | An agent left nothing on this computer to read. |
| `not_read` | `up_to_date` | An agent's files could not be read. |
| `not_opened` | `up_to_date` | Files or folders of an agent are there and could not be opened. Tried again each time. |
| `not_understood` | `all_understood` | Lines of an agent look like requests and do not say what was used, as far as this Pacer knows. The text says so when nearly all of them are. |
| `uncounted` | `all_understood` | An agent reports tokens that this Pacer does not count, such as a new kind. The request is counted without them. A new number that is by its name no token, such as a time, is in `pacer doctor` and not here: nothing is missing. |
| `older_than_plugin` | | Pacer's plugin for an agent is newer than Pacer. What it says of the limits waits for a newer Pacer, for 30 days. |
| `prices` | | The downloaded price list cannot be used. Costs follow the one this Pacer came with. |
| `old_prices` | | Prices may have changed since the list this Pacer counts by was checked, or a model is newer than the list. |
| `folders` | | Some folders were not looked at yet, so a project may show up as two. |

A line that is no JSON is in neither: a crash or a full disk cut it off, what it said is lost,
and it says nothing about any other. `pacer doctor` counts those. The last line of a file
without its end is one of them an hour after the file was last written to; until then it is
being written.
