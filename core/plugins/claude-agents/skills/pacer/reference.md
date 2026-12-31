# Pacer reference: what each number and option means

The detail behind SKILL.md. **None of it is for planning** unless informed
pacing is on ([planning.md](planning.md)). It is for the user's questions about
usage, and for a verdict that looks wrong. `pacer <command> --help` lists the
options of each command.

## `report`: the limits of this session's login

```
$ pacer report
5h               14% used · +13%/h now · resets in 2h 49m  (Sat 10:30 PM)
7d               81% used · +7%/h now · read 6m ago · resets in 3d 16h  (Wed 11:59 AM)
Fable            99% used · resets in 3d 16h  (Wed 11:59 AM)  — only for Fable
other logins: 1 with room (5h 0%, 7d 4%), 1 near its limit, 2 full until Sat 6:00 PM
```

- **The percentage** is what Anthropic said last, in whole points. Pacer hears it
  with the answers of sessions, and from the usage endpoint where that is on
  (`pacer online`). `read 6m ago` is there when it is not new.
- **`+13%/h now`** is how fast it grew over the last half hour, of all sessions of
  the login together. When it grew less than two points in that time, it is measured
  over a longer one. `(+134 last 10m)` is there when the last ten minutes were
  faster. Nothing is said when there are too few readings to tell.
- **5h** and **7d** are of the whole login and count for every model. Any other
  row is of one model, and stops only work with that one. `— only for …` marks one
  that does not stop this session's work. Some plans have no 5h.
- **Pacer does not forecast.** It says neither when a limit will be full nor what
  will be used at the reset.

`--account all` has the limits of every login, and `--account` the start of an id
those of one. `pacer json` has the same for programs.

**The line about other logins.** `with room` is room to move to: each limit of the
whole login is `--resume-headroom` points or more under where work stops. `near its
limit` is less than that, and `full` is at it. Where an account switcher runs, only
logins that it would move to count as `with room`; others are `with room outside the
rotation`, which a person can switch to by hand. Then there is also a line
`rotation: on`, with what the switcher does when this login is full.

## Whose limits

Those of the login that this session uses. Pacer knows it from what the session was
told, by `CLAUDE_CODE_SESSION_ID`, then from the folder in `CLAUDE_CONFIG_DIR`,
then it is the login that is signed in now. When it cannot tell, the line says so,
and whose numbers these are. `--account` names one, or `all`.

After a `/login` in another session, the ones that already ran may still use the
login of before. Such a session is judged on both, and the fuller one decides.

## `accounts`, `sessions` and `usage`

```
$ pacer accounts
2 accounts

  a1b2c3d4   Max 20× · active login
    2 sessions worked in the last 15 minutes
    5h 55%  7d 89%  Fable 100%
    near its limit

  e5f6a7b8   Max
    0 sessions worked in the last 15 minutes
    5h 0%  7d 39%  Fable 57%
    has room · rotation target

$ pacer sessions
active  a1b2c3d4  acme-api (main)                    claude-opus-5-5    /home/alice/acme-api
recent  a1b2c3d4  globex-web (feat/login)            claude-opus-5-5    /home/alice/globex-web  ← https://git.example/globex/web
```

`active` is within the last five minutes, `recent` within the hour. The branch is
the one that is checked out there now. `pacer usage` has tokens and cost, by day,
month, model, project and more; `pacer usage --help` has its options.

## Where a gate stops: the safe limit

`gate` says pause when a limit that counts for this work is at its safe limit. That
is 100% less what can be added before anybody looks again: the speed (the faster of
the last half hour and the last ten minutes) × the age of the reading and the time to
the next one, at least one point, plus what a rounded reading can hide. With no speed
to go by it is 98%, and it is never under 50%. `pacer safecap` prints it for each limit.

- `--cap N` stops at N percent instead. `--margin N` (`PACE_MARGIN`) stops N points
  under the safe limit. With both, the lower one counts. **Only when the user, or
  the task, wants some of a limit kept.**
- `--model NAME|auto|all` (`PACE_MODEL`): which limits count. A name may be short:
  `opus` is `claude-opus-5-5`. `auto`, what holds in a session, is the model that its
  main thread asked last. What subagents run does not count, so a subagent names its
  own. Where Pacer cannot tell them apart, and several models are at work, only limits
  of the whole login count, and the line says so. After a quiet spell a gate goes by
  the model that the session was last seen on, and says so. Where a limit of one model
  is full, it first looks up to 6 s for your latest request, and such a go is for one
  minute. A `wait` takes over the model that the gate before it was given, and keeps it. If
  that named none, it goes by the one that your main thread asked last, however long ago,
  and asks again at each `--interval`: after `/model` and your next request, a pause for
  the old model's own limit ends (`the session runs another model now. Resume.`), and one
  for the new model's begins. `gate --hold` goes by a request of the last minutes, a
  subagent's if there is no other, and without any it counts every limit.
  `all` is every limit.
- `--window TEXT`: only the limits with this in their name, such as `5h`. One that
  matches nothing is a wrong option (exit 1), as it would say go forever.
- `--account ID|all` (`PACE_ACCOUNT`): whose limits.

## The verdict on file

In a session it is `~/.claude/pace/state-session-<first 8 of its id>.json`, with
`PACE_RUN=<name>` `state-<name>.json`, and in a terminal `state.json`. `--state FILE`
and `PACE_STATE` name another.

- `status` looks again by itself when the verdict is older than `--max-age` (900
  seconds), when its go has run out (`go (until 22:41Z)`: by then the limit could be
  reached), when its limit was to reset, and when the login changed. One reader looks,
  and the others wait up to three seconds for it. `--no-refresh` only reads the file.
- It answers `unknown` (exit 3) for another model, margin, cap or login than the
  verdict is for. Gate once for each model that a wave uses.

## `wait`

It judges by the gate's options; its own win. It looks every `--interval` (15
seconds). Where Pacer's plugin runs, you need none: the plugin waits for you,
inside Claude Code where Pacer's daemon keeps the file that it waits on, and with a
`wait` of its own where it does not.

- `--max-wait` (21600 seconds, six hours): the furthest reset that it waits for. For
  one further off it ends with exit 20. If another limit is full too and resets within
  that time, it waits for that first, as the login may be switched by then. With
  `--until-pause` it is how long it watches.
- `--through-next-pause`: silent until a pause begins, and then through it.
- `--until-pause`: silent until a pause begins, then exit 10 with the line of the gate.
  The two cannot be one command: run two.
- `--resume-headroom N` (`PACE_RESUME_HEADROOM`): how many points under the limit
  another login must be before work goes on there. By itself 20 minutes of the faster of
  both logins' use, and at least 5, but any room will do where that limit resets in more
  than six hours or nobody knows when. 0 takes any room.
- `--switch-grace` (600 seconds): how long it waits for a switcher that has a login
  with room, when the reset is too far off.
- `--end-with-parent`: ends with the program that started it (exit 30).
- When Pacer does not answer, it goes on waiting until the reset that it knows.

## Account switchers

What ends a pause is in the line, and in the file as `switch`:

- **expected**: a switcher runs and has a login with room. `wait` ends with the switch.
- **later**: a switcher runs and has none now, but knows when it will, before this
  limit resets. `wait` waits for that, at most a week.
- **pending**: a switcher runs and is still on this login, but has not answered the
  limit yet: Pacer read it first. `wait` gives it ten minutes to switch or to name its
  next room.
- **possible**: no switcher runs, and another login has room. Tell the user, who decides.
- **none**: wait for the reset.

Pacer sees a switcher only if that says so. It writes a file each time that it looks,
`~/.claude/pace/rotation.json` (or the one in `PACE_ROTATION`):

```json
{"v": 1, "updatedAt": "2026-11-17T15:06:33Z", "active": "a1b2c3d4",
 "holding": false, "targets": ["e5f6a7b8"],
 "nextRoomAt": "2026-11-18T05:00:00Z"}
```

`targets` are the logins that it would move to now, by id or its first eight letters.
`holding` is that this login counts as full for it and it has none to move to.
`nextRoomAt` is when it expects room on another login, or `null`; it counts only while
`holding`. A file older than three minutes is of a switcher that stopped. While it is
fresh it counts more than what Pacer thinks of the other logins.

`wait` waits for a `nextRoomAt` until ten minutes after it, and follows it if it
moves. It ends with exit 20 when that passes without a switch, when the switcher stops,
or when it has said for three minutes that there will be no such room.

With `"spare": true` it says that another login still has a real reserve. The user can name
folders whose work runs only then (`pacer config set spare.folders 'folders=["~/work/acme"]'`).
In those, anything else is a pause: `false`, no word of it, an old file, or one whose `active`
is another login than Pacer has this computer on. `gate`, `status` and `wait` say `work in this
folder waits until there is spare capacity on another login`, and no reset or switch ends that.
`"nextSpareAt"` is when it expects some, and is only shown.

## Environment

`PACE_MODEL`, `PACE_ACCOUNT`, `PACE_MARGIN`, `PACE_RESUME_HEADROOM`, `PACE_RUN`,
`PACE_STATE`, `PACER_PACING`, `PACE_ROTATION`, and `PACER_FEEDBACK=local`, which keeps
every `pacer feedback` on this computer. `PACER_DATA_DIR` names another folder for
Pacer's own data.

## For programs

Pacer answers on a socket in its data folder, and at a port of this computer where
the user turned that on (`pacer config set api.port on`). `GET /v1/limits/history`
has every reading of every limit, to see how it grew. What there is and what it means:
https://github.com/EricAndrechek/Pacer/blob/main/core/docs/api.md
