# Informed pacing: planning with the numbers

**Read this only when informed pacing is on**: the line of a GO says so, or
`pacer mode` prints `informed`. The user turned it on because they want agents to
weigh usage when they plan. Without it the rule of SKILL.md holds: usage only
stops work.

With it, everything in SKILL.md still holds too, and the numbers are something to
weigh and not an order. What the user said about models and scope comes first.

## Count all logins, not one

Each limit belongs to a whole login: every session on that login uses the same
one. A computer with several logins, and an account switcher that changes between
them, has the room of all of them.

- `pacer report` prints this session's login, then how the others stand:
  `other logins: 1 with room (7d 11%), 1 near its limit, 1 full until 11:59 PM`.
  With a switcher there is a line `rotation: on` with what it does.
- **"With room" is room to move to**: every limit of the whole login is some points
  under where work stops (`--resume-headroom`; by itself 20 minutes of the faster of
  both logins' use, and at least 5 points). One with less is "near its limit": a
  move to it would be over in minutes.
- `pacer accounts` has the same for each login, with `rotation target` where a
  running switcher would move to it.

So before you call room short, count the logins that have some. A login at its
weekly limit beside another at 11% is a switch, and no shortage.

## What the numbers are good for

- **How fast it goes.** `report` says `+13%/h now`. That is every session of the
  login together: four sessions that use 20 points an hour between them show 20,
  not 80. `pacer sessions` says where they work.
- **The plan is what a percentage is of.** 20% of a Max 20× limit is four times
  20% of a Max 5× one. `pacer accounts` names the plan where Pacer knows it.
- **Put the work in order, and do not make it smaller.** When the user says that
  usage matters, it mostly helps to do first what must land before a reset, and
  not to do less or with a weaker model.

Pacer does not forecast yet. Whoever divides what is left by the speed of now
should say that, as the speed seldom stays.

## Keeping some of a limit free

`--cap N` stops at N percent instead of at the safe limit, and `--margin N` stops
N points below each limit's safe one, which moves with the speed. Use them only
when the user decides to keep some of a limit for something else. How much to use
is for them to say.
