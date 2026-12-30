// Pauses work before a usage limit and starts it again when there is room.
//
// With a person at the prompt: the agent is told to commit and stop, and a new turn starts
// when there is room. In `claude -p` and the Agent SDK, where nobody can start a turn, the
// next request waits. No tool is ever refused.
//
// Rules: Pacer absent, old, silent or hanging makes no difference to a session; a pause is what
// its exit code says, also where it could write nothing down; a wait always has an end; while
// nobody works, nothing runs. Where Pacer's daemon keeps its file of paused sessions, a wait is
// no process at all, and only `pacer gate` ends it.
//
// Somebody can name folders whose work runs only while another login has spare capacity
// (`spare.folders`). A session in one is paused for want of it as for a limit, for as long as
// Pacer says so: nobody knows an end to it, and no time that passes is one.
//
// Works from Claude Code 2.1.300 on. It reads the source before it loads it: `$` may only
// go to functions at the top of a file, and only be used as `$.noun.call(...)`.

import { LEAVE_ALONE_MS, ROOM, ask, begins, heartbeatOf, knowsOfSpare } from './pacer.js'
import * as words from './words.js'

const MINUTE_MS = 60_000
const HOUR_MS = 60 * MINUTE_MS

// What Pacer said is good for a minute. A look takes about 40 ms, and only work asks for one.
const GOOD_FOR_MS = MINUTE_MS
// Before it is said that work is paused, or a request is kept back for it, Pacer is asked again:
// the pause may be over, and the wait that ends it here goes on for up to a minute more. A look
// this recent is what Pacer says now: tool results that come together share one.
const FRESH_MS = 5_000
// `pacer wait` ends at the reset. One that does not is ended this much later.
const LATE_MS = 5 * MINUTE_MS
// The longest a run with nobody at it waits: Pacer's own default, and more than the
// longest of the short limits.
const RUN_WAITS_MS = 6 * HOUR_MS
// A session waits out any limit: that costs nothing, and the user can end it.
const SESSION_WAITS_MS = 8 * 24 * HOUR_MS
// How long the user's word to go on without spare capacity holds, at the most.
const LIFTED_MS = 24 * HOUR_MS
// Every session of a login sees room at the same moment, and `pacer wait` does not spread
// them. Each goes on at some point in this time, if there is still room then.
const SPREAD_S = 60
// How long one of the commands runs that keep a request back.
const STEP_MS = 4 * MINUTE_MS
// Claude Code kills the commands it runs half a second before it ends. A request that went
// on at once, because its wait is gone, would still be sent and paid for.
const ENDING_MS = 2_000
// How often a wait may find the room gone again on one login. More than that is no limit, but a
// fault.
const ROUNDS = 3
// A session waits with no process of its own, on the file in which Pacer says which limits work
// waits for (`core/docs/gate.md`, "A wait with no process"). It looks at it this often, at some
// point in the last quarter, so that the sessions that the same news frees ask one after the other.
// A reading is in the file some 4 s after it came: with this and the spread, room is heard of
// within 15 s.
const LOOK_EVERY_MS = 8_000
// And then each asks `pacer gate` at some point in this time.
const NEWS_SPREAD_MS = 2_000
// Pacer writes the file within a second or two of what it is about. Until it holds a new pause,
// the file is looked at again this often, so many times.
const AGREE_MS = 2_000
const AGREE_TRIES = 3
// The file is written again as a limit resets. Where it is not, Pacer is asked this much later.
const AFTER_RESET_MS = 30_000
// Every response says a reset a little differently.
const SAME_RESET_MS = MINUTE_MS
// The daemon's socket is looked for this often, and missing at two looks in a row, it is gone:
// longer than a new one takes to start.
const DAEMON_LOOK_MS = 30_000
const DAEMON_AWAY = 2
// The daemon touches the file every five minutes while it holds a window. One that nobody keeps
// any more says nothing new for good: one that a daemon left that ended without a word, or whose
// keeping failed. With no change for this long the pause goes to `pacer wait`, which looks for
// itself, at some point in this much more or less.
const QUIET_MS = 15 * MINUTE_MS
const QUIET_SPREAD_MS = 2 * MINUTE_MS
// What a switcher of logins last said of spare capacity is looked at as that file is. It says it
// anew each minute, and what is older than this says nothing (R3).
const BEAT_LASTS_MS = 3 * MINUTE_MS
// Pacer is asked all the same this often, as somebody may take the folder off the list, or put it
// there; and by a session that is held on another login than the computer's, for as long after the
// last switch every minute.
const ASK_AGAIN_MS = 5 * MINUTE_MS
// A paused session says this often, where its next process finds it, that it is still there.
const SIGN_MS = 5 * MINUTE_MS
// A process that is back this soon after the last one is the same session going on: Claude Code
// starts one again in seconds, and a computer that restarts takes minutes. Somebody who opens it
// later may only want to read, and finds nothing at work because of a pause that is over.
const SOON_MS = 15 * MINUTE_MS
// Where the store refuses, or `ps` says nothing, it is asked again each minute, this often in all.
const TRIES = 5

const MAIN = 'main'
// How a wait ends where the work waits for something else now: a limit, or spare capacity.
const TURNED = 'turned'
// What Pacer is asked while a pause stands: whether that pause is over as its wait would judge it.
const HELD = Object.freeze({ isHeld: true })
// Prompts that nobody wrote, or another agent did. Any other is a person's.
const MACHINES = [
  'auto-continuation',
  'coordinator',
  'observer',
  'peer',
  'peer-send-message',
  'plugin',
  'projects-relay',
  'scheduled-trigger',
  'task-notification',
]

// Whether a person is at the prompt, so that the agent can be told and woken.
let attended = false
// Watches a pause for the session, not for the request or tool that met it: those can be
// stopped, and what they started stops with them.
let watch
// The model of each loop's last request. A loop is the main conversation or a subagent.
const models = new Map()
// Models can have limits of their own, so each has its own looks and its own pause.
const looks = new Map()
// A pause is `on` until there is room (`over`), the user goes on anyway (`lifted`), it ends
// too far off to wait for (`far`), or Pacer cannot say any more (`lost`). Only `on` stops
// anything. `lifted` and `far` stand until the reset, so that the same pause does not come
// back. `lost` says nothing of the limit, only of Pacer: it is asked again before long.
const pauses = new Map()
// Whether this session has sent a request. Its first answer tells which login it is on.
let hasBegun = false
// The pauses, as Claude Code keeps them for as long as its process runs, also over a `/clear`: a
// reload of this plugin starts it with none of the above, and no timer of before goes off again. A
// pause that was waited for is waited for again, and wakes the session as it would have.
const KEPT = { plugin: 'pacer-agents', key: 'pauses' }
// What the session is owed a wake from is in the plugin's store too, which outlives the process:
// under this and the session's id, for as long as the pause lasts.
const OWED = 'pause/'
// How the process that this runs in is told from any other, also one that has its number later,
// what came of that, and how often it was asked.
const OWN = ['sh', '-c', 'ps -o pid=,lstart= -p $PPID']
let own
let ownAsked = 0
// The place in the store that is this process's, and what it wrote there last. Nothing while the
// session is owed nothing.
let mine
// `write` and `forget`, for the session as `watch` is, and what is done there one after the other.
// Before the session has begun there is nothing to keep.
let keep = () => {}
let letGo = () => {}
let turn = Promise.resolve()
let hasSwept = false
// The pauses that an earlier process of this session left there, until it is known what became of
// them, and whether they are still looked for.
let before = []
let isFinding = false
// Whether a pause of an earlier process was over when this one began, and nothing was started.
let isPassed = false

// Where no reset is known, only a new reading ends a wait, and a session that waits makes none.
// For spare capacity a run waits as long as a session, from the last time that Pacer said there is
// none: going on is what its folder was named against.
const longestWait = pause => (pause.waitsFor || (attended && pause.until) ? SESSION_WAITS_MS : RUN_WAITS_MS)

function inForce(model) {
  const pause = pauses.get(model)
  return pause?.state === 'on' ? pause : undefined
}

/** `model` as a request names it. `/model` shows some with more to their name, as `[1m]`. */
const asRequested = model => model.replace(/\[[^\]]*\]$/, '')

/**
 * The model of the last request of `loop`. After a load of this plugin nobody knows it until the
 * next one: that of the main conversation is the session's then, so that a pause that was kept is
 * found before that.
 */
async function modelOf($, loop) {
  if (models.has(loop) || loop !== MAIN) return models.get(loop)
  return asRequested(await $.session.model())
}

/**
 * Whether what became of `pause` still holds. Not before it began: then the clock was set back.
 * What the user went past for want of spare capacity ends where Pacer says that there is some
 * (`isPast`). A session that is idle meanwhile asks nothing, and nobody knows then whether this is
 * still the same want: so it is over after a day.
 */
function stands(pause, now) {
  const alone = pause.spareFile ? MINUTE_MS : LEAVE_ALONE_MS
  if (pause.state === 'lost') return now >= pause.lostAt && now < pause.lostAt + alone
  if (pause.waitsFor && pause.state === 'lifted') {
    const liftedAt = pause.liftedAt ?? pause.at
    return now >= liftedAt && now < liftedAt + LIFTED_MS
  }
  const unknown = pause.waitsFor ? SESSION_WAITS_MS : RUN_WAITS_MS
  return now >= pause.at && now < (pause.until ?? pause.at + unknown) + LATE_MS
}

/** Whether the user, or a run, went past `pause`. */
const wasPassed = ({ state }) => state === 'lifted' || state === 'far'

/**
 * Whether Pacer is asked on at `now` although somebody went past `pause`: work that needs spare
 * capacity can be stopped for want of it or by a limit, and who went past the one has not gone
 * past the other. Any other work can come to need some, as its folder is named: it is asked for
 * more seldom, and nothing else comes of that.
 */
function isAskedOn(pause, now) {
  if (!wasPassed(pause)) return false
  const since = now - (looks.get(pause.model)?.at ?? pause.at)
  return !!pause.spareFile || since < 0 || since >= ASK_AGAIN_MS
}

/** Whether Pacer says no more now than what was gone past, or nothing. Room ends a hold. */
function isPast(pause, said) {
  if (said === ROOM) return !pause.waitsFor
  return !said || said.waitsFor === pause.waitsFor
}

/** The pause `model` is in, if any, whatever became of it. */
async function pauseOf($, model, isFresh = false) {
  if (inForce(model)) return inForce(model)
  const now = await $.clock.now()
  const known = pauses.get(model)
  if (!isFresh) {
    const isKnown = known && stands(known, now)
    if (isKnown && !isAskedOn(known, now)) return known
    if (!isKnown) pauses.delete(model)
    const last = looks.get(model)
    if (last && now >= last.at && now - last.at < GOOD_FOR_MS) return last.answer
  }
  const look = { at: now, answer: newPause($, model, isFresh) }
  looks.set(model, look)
  return look.answer
}

/**
 * `pause`, if it is in force and Pacer still says so, as Pacer says it now. Else nothing: Pacer
 * says now that there is room, and the pause is over. A look that fails says nothing of the
 * limit: the pause holds, and the wait that watches it ends it, as `lost` if Pacer stays silent.
 */
async function stillOn($, pause) {
  if (pause?.state !== 'on') return undefined
  const now = await $.clock.now()
  if (now >= pause.at && now - pause.at < FRESH_MS) return pause
  pause.looking ??= ask($, pause.model, HELD).finally(() => void (pause.looking = undefined))
  const said = await pause.looking
  if (pause.state !== 'on') return undefined
  if (said === ROOM) return void settle($, pause, 'over')
  if (!said) return pause
  retake($, pause, said)
  return pause
}

/**
 * Takes on what Pacer says of a pause that stands: full again, by this limit or another. The work
 * was stopped when it was. The same limit of the same login, in the same cycle, stays held at the
 * level it paused at, never a higher one: a limit that rises because everyone stopped is no room
 * (T2). It can turn into one for want of spare capacity, and back: the limit it was at is kept.
 */
function retake($, pause, said) {
  const { account, window, until, under } = pause
  const was = pause.waitsFor ? pause.beneath : { account, window, until, under }
  const isSame = said.account === was?.account && said.window === was?.window && Math.abs(said.until - was?.until) <= SAME_RESET_MS
  const isHeld = isSame && Number.isFinite(was.under) && !(said.under < was.under)
  const beneath = said.waitsFor ? was : undefined
  Object.assign(pause, { ...said, since: pause.since, under: isHeld ? was.under : said.under, beneath })
  show($)
}

/** The pause that the main conversation is in, as Pacer says it now. */
async function pauseOfMain($) {
  return stillOn($, inForce(await modelOf($, MAIN)))
}

async function newPause($, model, isFresh) {
  const said = await ask($, model)
  const known = isFresh ? undefined : pauses.get(model)
  if (known && wasPassed(known)) {
    if (isPast(known, said)) return known
    pauses.delete(model)
  }
  if (!said || said === ROOM || inForce(model)) return inForce(model)
  // The limit of the login that Pacer knows. People start anew on another one when theirs is
  // full, and would wait for the old one. One request says which it is.
  if (said.isNew && !hasBegun) return void looks.delete(model)
  const pause = { ...said, model, state: 'on', told: new Set(), children: new Set() }
  pauses.set(model, pause)
  return pause
}

/** The line under the prompt, and the pauses where a reload finds them. */
function show($) {
  const pause = [...pauses.values()].find(it => it.state === 'on')
  const line = pause && (attended ? words.line(pause) : words.runWaits(pause))
  $.ui.status(line ?? (isPassed ? words.passed : undefined))
  // What the conversation met itself wakes it, and not once more what was left of it.
  before = before.filter(({ model }) => !pauses.get(model)?.mustWake)
  const isWritten = keep()
  try {
    return $.state.set(KEPT, [...pauses.values()].map(kept)).catch(() => {}).then(() => isWritten)
  } catch {
    // A Claude Code without it loses them at a reload.
    return isWritten
  }
}

/** What a reload needs of a pause, as plain data: no children, no look under way. */
function kept({ children, looking, isWatched, told, ...pause }) {
  return JSON.parse(JSON.stringify({ ...pause, told: [...told], isWatched: !!isWatched }))
}

/**
 * The pauses of before this load of the plugin: those that were waited for are again, all of them.
 * The session was told that a message starts it again, and the wait of now finds out what became
 * of the pause. Of the rest only those that still stand.
 *
 * What is kept here is of this very process, and gone with it. Of a session that was killed, and is
 * resumed, `claim` finds the pause. One that somebody ended has none of before, and nothing wakes
 * it by itself: once somebody writes to it, the result of its first tool tells it of a pause, and
 * that one is waited for.
 */
async function rearm($) {
  const { value } = await $.state.get(KEPT)
  const now = await $.clock.now()
  for (const { told, isWatched, ...was } of Array.isArray(value) ? value : []) {
    if (typeof was?.model !== 'string' || pauses.has(was.model)) continue
    // As a plugin kept it that knew only limits, and nothing of what says that there is some.
    if (was.window === 'spare') {
      const spareFile = was.spareFile ?? (await heartbeatOf($))
      Object.assign(was, { waitsFor: 'spare', spareFile, until: undefined, when: undefined })
    }
    if (was.spareFile) knowsOfSpare()
    const pause = { ...was, told: new Set(told), children: new Set() }
    // It ended its turn, and what starts the next one may not be heard of here: it is told again.
    pause.told.delete(MAIN)
    const isWaitedFor = pause.state === 'on' && isWatched
    if (!isWaitedFor && !stands(pause, now)) continue
    pauses.set(pause.model, pause)
    if (isWaitedFor) void watch(pause)
  }
  show($)
}

/**
 * Does `work` in the store once all that was begun there before is done. Where that fails it is
 * done again each minute, a few times: this ends with the first.
 */
function insist($, work, tries = TRIES) {
  const again = () => void (tries > 1 && $.clock.after(MINUTE_MS, () => void insist($, work, tries - 1)))
  return (turn = turn.then(work).catch(again))
}

/** What another process needs of the pauses that the session was stopped for and is to be woken from. */
function owed() {
  const isOwed = pause => attended && pause.state === 'on' && pause.mustWake
  const brief = ({ model, since, until, waitsFor }) => ({ model, since, until, waitsFor })
  return [...pauses.values()].filter(isOwed).map(brief)
}

/**
 * Has the store say what the session is owed, and does nothing for one that is not paused. Where
 * the store refuses for good, or an older Claude Code has none, a pause ends with the process.
 * `isSign`: also where nothing is new but that the session is still there.
 */
async function write($, isSign = false) {
  const now = owed()
  const said = JSON.stringify([now, before])
  if (now.length + before.length === 0) return mine && forget($, mine.key)
  if (!isSign && mine?.said === said) return
  const at = await $.clock.now()
  if (!hasSwept) await sweep($, at)
  const key = mine?.key ?? OWED + (await $.session.id())
  const { value: was, version } = await $.store.get(key, { isVersioned: true })
  // If not, another process has this session open, and wakes there.
  if (was !== undefined && !(await isFree($, was))) return void (mine = undefined)
  const pauses = [...now.map(pause => ({ ...pause, at })), ...before]
  const { isSet } = await $.store.set(key, { v: 1, by: await self($), pauses }, { ifVersion: version })
  if (!isSet) throw new Error('written by another one meanwhile')
  mine = { key, said }
}

/**
 * Takes away what the store has under `place`, or else of this session, unless another process that
 * still runs is owed it. Where nobody can say, that one writes it again at its next sign.
 */
async function forget($, place) {
  const key = place ?? OWED + (await $.session.id())
  // Tried again after the store refused, and the session has paused anew since.
  if (mine?.key === key && owed().length > 0) return
  const { value: was, version } = await $.store.get(key, { isVersioned: true })
  if (was !== undefined && (await isFree($, was).catch(() => true))) {
    const { isDeleted } = await $.store.delete(key, { ifVersion: version })
    if (!isDeleted) throw new Error('written by another one meanwhile')
  }
  if (mine?.key === key) mine = undefined
}

/** Takes away what is left of sessions that never came back: no pause lasts that long. */
async function sweep($, now) {
  for (const key of await $.store.keys()) {
    if (!key.startsWith(OWED)) continue
    const left = pausesIn(await $.store.get(key))
    if (!left?.some(({ at }) => Math.abs(now - at) < SESSION_WAITS_MS)) await $.store.delete(key)
  }
  hasSwept = true
}

/** The pauses that `value` of the store tells of, or nothing where it cannot be read. */
const pausesIn = value => (value?.v === 1 && Array.isArray(value.pauses) && value.pauses.every(it => typeof it?.model === 'string') ? value.pauses : undefined)

/** The process that `argv` asks `ps` for, or nothing where there is none. */
async function processOf($, argv) {
  const { exitCode, stdout } = await $.process.run(argv, { env: { LC_ALL: 'C', TZ: 'UTC' }, timeoutMs: FRESH_MS })
  const [, pid, began] = /^\s*(\d+)\s+(\S.*?)\s*$/.exec(stdout) ?? []
  if (!pid && exitCode !== 1) throw new Error('`ps` does not say')
  return pid && { pid: Number(pid), began: Date.parse(`${began} UTC`) }
}

/** The process that this runs in. Where there is no `ps`, that is asked for a few times and no more. */
async function self($) {
  if (!own && ownAsked++ < TRIES) own = await processOf($, OWN)
  if (!own) throw new Error('nobody says which process this is')
  return own
}

/** Whether both are the same process. `ps` can say the same moment a second apart. */
const isSame = (one, other) => one?.pid === other?.pid && Math.abs(one?.began - other?.began) < FRESH_MS

/** Whether `was`, of the store, is from this process, or from one that does not run any more. */
async function isFree($, was) {
  if (isSame(was?.by, await self($))) return true
  return !isSame(was?.by, await processOf($, ['ps', '-o', 'pid=,lstart=', '-p', `${was?.by?.pid}`]))
}

/**
 * Goes on with what an earlier process of this session was owed: one that was killed, crashed, or
 * went with the computer. Of several that resume the session at once only one gets that, and none
 * while the one that wrote it still runs.
 */
async function claim($) {
  if (!isFinding) return
  const key = OWED + (await $.session.id())
  const { value: was, version } = await $.store.get(key, { isVersioned: true })
  const left = pausesIn(was)
  if (left && (await isFree($, was))) {
    const { isSet } = await $.store.set(key, { ...was, by: own }, { ifVersion: version })
    // The next look finds who did.
    if (!isSet) throw new Error('taken by another one')
    // Somebody ended the session meanwhile, or its turn: that takes it away next.
    if (!isFinding) return
    mine = { key }
    before = left.filter(({ model }) => !pauses.has(model))
    for (const pause of before) void judge($, pause).catch(() => {})
    // Those of before a reload are there already.
    void keep()
  } else if (was !== undefined && !left) {
    await forget($, key)
  }
  isFinding = false
}

/** Somebody has the session go on, or stops it: what an earlier process left does nothing any more. */
function drop() {
  before = []
  if (isFinding) void letGo()
  isFinding = false
}

/**
 * Has Pacer say what became of `was`, a pause that an earlier process was in and was last there at
 * `was.at`. One that stands is waited for, and wakes the session as it would have. One that is over
 * starts a turn only where this process is back soon. With no answer nobody knows, and nothing is
 * shown of it: a computer that has just started may have no Pacer yet, so it is asked again each
 * minute for as long as the pause can stand.
 */
async function judge($, was) {
  const now = await $.clock.now()
  const isSoon = Math.abs(now - was.at) < SOON_MS
  const pause = { ...was, state: 'on', told: new Set(), children: new Set() }
  if (was.waitsFor) knowsOfSpare()
  // Later it is over at its reset, whatever else is full by then. Spare capacity comes and goes with
  // no such time, and nobody knows then whether there was some meanwhile.
  const canStand = isSoon || (!was.waitsFor && stands(pause, now))
  let said
  for (let ms = Math.random() * NEWS_SPREAD_MS; canStand; ms = MINUTE_MS) {
    await rest($, pause, ms)
    said = await ask($, pause.model, HELD)
    const isOver = !stands(pause, await $.clock.now())
    if (said || isOver || pauses.has(pause.model) || !before.includes(was)) break
  }
  // Somebody ended the session, or its turn, or it met the pause itself.
  if (!before.includes(was)) return
  before = before.filter(it => it !== was)
  // A subagent can have met it meanwhile.
  if (said && said !== ROOM && !pauses.has(pause.model)) pauses.set(pause.model, Object.assign(pause, said, { since: was.since }))
  const known = canStand && pauses.get(pause.model)
  if (known) {
    known.mustWake = true
    return void (known.state === 'on' ? watch(known) : show($))
  }
  isPassed = !isSoon
  void show($)
  // Also where it had a turn since: Claude Code has a session in the background go on when its
  // process died, and one that was told to stop may have said just that.
  if (isSoon) await $.prompt.submit({ text: (said ? words.wake.over : words.wake.lost)(pause) })
}

/**
 * Says every few minutes that the session is still there, for as long as it is in `pause`. Where
 * that is another process's to say, or there is no `ps`, it is looked at once an hour.
 */
async function sign($, pause) {
  for (let looks = 1; ; looks++) {
    await rest($, pause, SIGN_MS)
    if (pause.state !== 'on') return
    if (mine || looks % (HOUR_MS / SIGN_MS) === 0) await keep(true)
  }
}

/**
 * The process ends, and nobody at this session said so: it was killed, it is started again, or the
 * computer is. Says whether the store is left to the next one: with what the session is owed, or as
 * it was found, where nothing `hasGoneOn` here since.
 */
async function leave($, hasGoneOn) {
  const isOwed = owed().length + before.length > 0
  if (isOwed) await write($, true).catch(() => {})
  if (isOwed) mine = undefined
  return isOwed || isFinding || !hasGoneOn
}

function settle($, pause, state) {
  if (pause.state !== 'on') return
  pause.state = state
  if (state === 'over') pauses.delete(pause.model)
  for (const child of pause.children) void child.return().catch(() => {})
  show($)
}

/**
 * Runs a command until it ends, the pause does, or `ms` have passed: its exit code, `late`,
 * or nothing. A hook has ten seconds of its own and is then skipped. Waiting for a command
 * does not count, waiting for a timer does. `meanwhile` is given the command.
 */
async function until($, pause, argv, ms, env = pause.env, meanwhile = undefined) {
  const child = $.process.spawn({ argv, env })
  let isLate = false
  const timer = $.clock.after(ms, () => {
    isLate = true
    void child.return().catch(() => {})
  })
  pause.children.add(child)
  void meanwhile?.(child)
  try {
    let piece
    do piece = await child.next()
    while (!piece.done)
    return isLate ? 'late' : piece.value?.code
  } catch {
    return isLate ? 'late' : undefined
  } finally {
    pause.children.delete(child)
    timer.cancel()
  }
}

/** Waits for `ms`, or until the pause ends. Nothing runs meanwhile. */
function rest($, pause, ms) {
  return new Promise(resolve => {
    let isDone = false
    const waiting = { return: async () => done() }
    const timer = $.clock.after(ms, () => done())
    const done = () => {
      if (isDone) return
      isDone = true
      pause.children.delete(waiting)
      timer.cancel()
      resolve()
    }
    pause.children.add(waiting)
  })
}

/**
 * What tells that the file was written again, which is renamed into place, or nothing where
 * it is not there: a look at it reads nothing as long as this stays.
 */
async function markOf($, file) {
  try {
    const { size, mtimeMs } = await $.fs.stat(file)
    return `${size}@${mtimeMs}`
  } catch {
    return undefined
  }
}

/** What the file says, if there is one that can be read. */
async function readRoom($, file) {
  try {
    const said = JSON.parse(await $.fs.read(file))
    if (said?.version === 1 && Number.isInteger(said.rev) && Array.isArray(said.logins)) return said
  } catch {
    // As if there were none.
  }
  return undefined
}

/** The line of the login that `pause` is on, and the window it waits for there. */
function lineOf(said, pause) {
  const line = said.logins.find(line => line.account === pause.account)
  return { line, held: line?.full?.find(held => held.window === pause.window) }
}

/**
 * Why the window that `pause` waits for may have room: it is used less than where it paused, or
 * it is of another cycle (T3).
 */
function eased(held, pause) {
  if (held.percent < pause.under && !held.refusing) return 'fell'
  if (Number.isFinite(held.until) && Math.abs(held.until - pause.until) > SAME_RESET_MS) return 'cycle'
  return undefined
}

/** The login that the computer is on, where Pacer knows it. */
const activeOf = said => said.logins.find(line => line.active)?.account

/**
 * Why `said` can mean room for `pause`, if it can: its limit is not held any more, it eased, or
 * the computer, which was on the login `active`, moved to another one than that of the pause. Also
 * where it was on another one before: the session can go along with this move. Only `pacer gate`
 * says that there is room.
 */
function news(said, pause, active) {
  const { line, held } = lineOf(said, pause)
  if (!line) return 'gone'
  const to = activeOf(said)
  if (to !== undefined && to !== active && to !== pause.account) return 'switched'
  return held ? eased(held, pause) : 'released'
}

/**
 * Whether the file holds `pause` as its wait would (T2): at the limit it paused at or lower, as
 * a limit that rises because everyone stopped is no room. Not where Pacer was asked for less
 * than its own limits (`PACE_MARGIN`), or the file is not of this pause yet.
 */
function holds(said, pause) {
  const { held } = lineOf(said, pause)
  return held !== undefined && held.limit <= pause.under + 0.05 && !eased(held, pause)
}

/** A name as Pacer compares them: `Opus` is of `claude-opus-5-5`. */
const bare = name => `${name}`.replace(/[^0-9A-Za-z]/g, '').toLowerCase()

/** Whether a limit stops the work of `model`, as Pacer judges that (W3). */
function stops(models, model) {
  if (models === 'all') return true
  const name = bare(model)
  const isOf = of => !name || !bare(of) || name.includes(bare(of)) || bare(of).includes(name)
  return Array.isArray(models) && models.some(isOf)
}

/**
 * The other window that the file still holds of the work of `pause` at `now`, if any: that one is
 * waited for in turn (T4), also where the one it paused for reset with no answer. Of several, the
 * one that resets last, after which there is room (V2); one with no reset is later than any.
 */
function otherHeld(said, pause, now) {
  const { line } = lineOf(said, pause)
  const isOther = held => held.window !== pause.window && stops(held.models, pause.model) && !(held.until <= now)
  const last = held => (Number.isFinite(held.until) ? held.until : Infinity)
  return (line?.full ?? []).filter(isOther).reduce((one, held) => (one && last(one) >= last(held) ? one : held), undefined)
}

/** The file, once it holds `pause`: nothing if it does not by then, or the pause ended. */
async function agreed($, pause, file) {
  for (let tries = 0; pause.state === 'on'; tries++) {
    const said = await readRoom($, file)
    if (said && holds(said, pause)) return said
    if (!said || tries >= AGREE_TRIES) return undefined
    await rest($, pause, AGREE_MS)
  }
  return undefined
}

/**
 * Until when the switcher's `file` says that another login has spare capacity. Where it does not
 * say so, or nobody can read it, that is long ago (H2).
 */
async function spareUntil($, file) {
  try {
    const said = JSON.parse(await $.fs.read(file))
    return said.spare === true ? Date.parse(said.updatedAt) + BEAT_LASTS_MS : 0
  } catch {
    return 0
  }
}

/**
 * Whether Pacer is to be asked now what stops `pause`, of work that needs spare capacity: the
 * switcher says otherwise than Pacer judged, or nobody asked for a while. `beat` is what was seen
 * at the look before: most looks are one `stat`. Only Pacer says whether there is any, as it
 * also knows which login the switcher speaks of.
 */
async function isToAsk($, pause, beat) {
  if (!pause.spareFile) return false
  const now = await $.clock.now()
  const mark = await markOf($, pause.spareFile)
  if (mark !== beat.mark) Object.assign(beat, { mark, until: await spareUntil($, pause.spareFile) })
  const isSpare = now < beat.until
  const isOdd = isSpare === !!pause.waitsFor
  const isNews = isOdd && isSpare !== beat.isSpare
  beat.isSpare = isSpare
  const since = now - beat.askedAt
  if (!isNews && since >= 0 && since < (isOdd ? MINUTE_MS : ASK_AGAIN_MS)) return false
  beat.askedAt = now
  return true
}

/** When a file that says nothing new is given up on: in some 15 minutes. */
const quietFrom = now => now + QUIET_MS + (Math.random() * 2 - 1) * QUIET_SPREAD_MS

/**
 * Waits for room in this process, with nothing of its own running: rests on the clock, looks at
 * the file that Pacer said the pause can be waited out on, and only where that says there may be
 * room asks `pacer gate --hold` once, which judges the pause as its wait would. Says how the pause
 * ended, or nothing where the file cannot be gone by, as when nobody touched it for a long time:
 * then `pacer wait` waits, from where this left off. `TURNED` where it waits for spare capacity now.
 */
async function inPlace($, pause) {
  const file = pause.room
  const isOfFile = file && pause.window && pause.account !== undefined && Number.isFinite(pause.under)
  if (!isOfFile || !pause.until) return undefined
  // Pacer's daemon keeps it in its data folder, beside its socket.
  const socket = file.replace(/[^/]*$/, 'pacer.sock')
  const ends = (await $.clock.now()) + longestWait(pause)
  // Too far off to wait for, and what may hold it until then: `pacer wait` says.
  if (pause.until > ends) return undefined
  let said = await agreed($, pause, file)
  // Read before it was, so that a write in between is not missed.
  let mark
  let missed = 0
  let daemonSeen = -Infinity
  let quietAt = quietFrom(await $.clock.now())
  const beat = { askedAt: pause.at }
  let active = said && activeOf(said)
  // When Pacer was asked last, and since when the computer is on the login that it is on.
  let askedAt = pause.at
  let movedAt = pause.at
  while (said && pause.state === 'on' && !pause.waitsFor) {
    const seen = said.rev
    await rest($, pause, LOOK_EVERY_MS * (0.75 + Math.random() / 4))
    if (pause.state !== 'on') break
    const now = await $.clock.now()
    const isDue = now >= pause.until + AFTER_RESET_MS
    const mayHaveTurned = await isToAsk($, pause, beat)
    // The daemon stopped, and stays away longer than a new one takes to start: nobody keeps the
    // file now. A crash leaves the socket, and the reset still ends the pause.
    if (Math.abs(now - daemonSeen) >= DAEMON_LOOK_MS) {
      daemonSeen = now
      missed = (await $.fs.exists(socket)) ? 0 : missed + 1
      if (missed >= DAEMON_AWAY) return undefined
    }
    // Most looks: one `stat`, and nothing read. The daemon touches the file every few minutes.
    const was = mark
    mark = await markOf($, file)
    if (mark === undefined) return undefined
    if (mark !== was) quietAt = quietFrom(now)
    if (mark !== was || isDue) said = await readRoom($, file)
    if (!said) return undefined
    const isQuiet = now >= quietAt || now < quietAt - QUIET_MS - QUIET_SPREAD_MS
    if (!isDue && isQuiet) return undefined
    const isNews = said.rev !== seen && news(said, pause, active)
    const to = activeOf(said)
    if (to !== active) movedAt = now
    active = to
    // A session that is held on a login that the computer left is held in doubt, and that can end
    // with no word of it in the file.
    const isInDoubt = pause.follows && active !== undefined && active !== pause.account
    const often = Math.abs(now - movedAt) < ASK_AGAIN_MS ? MINUTE_MS : ASK_AGAIN_MS
    const mayBeSure = isInDoubt && Math.abs(now - askedAt) >= often
    if (!isDue && !mayHaveTurned && !mayBeSure && !isNews) continue
    await rest($, pause, Math.random() * NEWS_SPREAD_MS)
    if (pause.state !== 'on') break
    const answer = await ask($, pause.model, HELD)
    // Settled while the look was out (room, per `stillOn`, or `/pacer-go`): what it says is
    // of nothing now.
    if (pause.state !== 'on') break
    askedAt = now
    quietAt = quietFrom(await $.clock.now())
    if (answer === ROOM) return 'over'
    // No answer before the reset is for `pacer wait` to judge, by its own rules: that Pacer has no
    // limits of the computer's new login yet, a refused token, a silence that may pass.
    if (!answer && !isDue) return undefined
    const other = answer ? undefined : otherHeld(said, pause, now)
    // At the reset no answer is room (T6), unless the file holds another window of this work that
    // has not reset (T4). That one is waited for in turn, here, as the wait that holds the pause
    // would: the next answer of Pacer's says the same. A `pacer wait` that took it on would not
    // know of it, and could only give up.
    if (!answer && !other) return 'over'
    const { window, label, limit, until } = other ?? {}
    const when = Number.isFinite(until) ? words.clock(until, now) : undefined
    retake($, pause, answer ?? { window, limit: label, under: limit, until, when })
    if (pause.waitsFor) break
    // Pacer says where this pause can be waited out: nowhere, as an older daemon answered or the
    // file is not kept as it should be, is `pacer wait`.
    if ((answer && answer.room !== file) || !pause.until || pause.until > ends) return undefined
    // The file holds that one too, or soon. If it does not, it and Pacer disagree, and the file
    // cannot be gone by.
    said = await agreed($, pause, file)
    mark = undefined
  }
  if (pause.state !== 'on') return pause.state
  return pause.waitsFor ? TURNED : undefined
}

/**
 * Waits for spare capacity on another login, in this process too, for as long as Pacer says that
 * there is none: rests on the clock, looks at what the switcher last wrote, and asks `pacer gate
 * --hold`, which alone ends it. `lost` where Pacer has no answer: for a quarter of an hour with a
 * switcher that says there is some, so that Pacer's own trouble keeps nobody for good, and for
 * eight days with one that does not. `TURNED` where it waits for a limit now.
 */
async function forSpare($, pause) {
  const beat = { askedAt: pause.at }
  // Since when Pacer has no answer, and since when that is so while the switcher says yes.
  let silentAt
  let unheardAt
  while (pause.state === 'on' && pause.waitsFor) {
    await rest($, pause, LOOK_EVERY_MS * (0.75 + Math.random() / 4))
    if (pause.state !== 'on') break
    if (!(await isToAsk($, pause, beat))) continue
    await rest($, pause, Math.random() * NEWS_SPREAD_MS)
    if (pause.state !== 'on') break
    const answer = await ask($, pause.model, HELD)
    // Settled while the look was out.
    if (pause.state !== 'on') break
    if (answer === ROOM) return 'over'
    if (answer) retake($, pause, answer)
    const now = await $.clock.now()
    silentAt = answer ? undefined : (silentAt ?? now)
    unheardAt = answer || !beat.isSpare ? undefined : (unheardAt ?? now)
    if (now - unheardAt >= QUIET_MS || now - silentAt >= SESSION_WAITS_MS) return 'lost'
  }
  return pause.state === 'on' ? TURNED : pause.state
}

/** Waits until nothing stops the work, and says how the pause ended. */
async function outcome($, pause) {
  for (;;) {
    let ended = pause.waitsFor ? await forSpare($, pause) : await inPlace($, pause).catch(() => undefined)
    if (ended === undefined && pause.state === 'on') ended = pause.waitsFor ? TURNED : await byWaiting($, pause)
    if (ended !== TURNED) return ended ?? pause.state
    if (!attended) say($, words.runBegins(pause))
  }
}

/**
 * While `child`, a `pacer wait`, waits for a limit: whether the work waits for spare capacity by
 * now. That wait would go on for it, but the line under the prompt would not say so, and in this
 * process it takes none.
 */
async function endTurned($, pause, child) {
  const beat = { askedAt: pause.at }
  while (pause.children.has(child) && !pause.waitsFor) {
    await rest($, pause, LOOK_EVERY_MS * (0.75 + Math.random() / 4))
    if (!pause.children.has(child) || pause.waitsFor || !(await isToAsk($, pause, beat))) continue
    const answer = await ask($, pause.model, HELD).catch(() => undefined)
    if (pause.state === 'on' && answer?.waitsFor) retake($, pause, answer)
  }
  if (pause.children.has(child)) void child.return().catch(() => {})
}

/** The same with `pacer wait`, a process for each pause. */
async function byWaiting($, pause) {
  let round = 0
  while (round < ROUNDS) {
    const left = (pause.until ?? Infinity) - (await $.clock.now())
    const longest = longestWait(pause)
    const wait = [...pause.wait, '--max-wait', `${longest / 1000}`]
    // Pacer answered for this pause: a wait that finds no answer at its first look holds it
    // as one that was answered would (T6), and does not end at once.
    const env = { ...pause.env, PACE_WAIT_ANSWERED: `${pause.at}` }
    const meanwhile = pause.spareFile ? child => endTurned($, pause, child).catch(() => {}) : undefined
    const ended = await until($, pause, wait, Math.min(left, longest) + LATE_MS, env, meanwhile)
    if (pause.state !== 'on') return pause.state
    if (pause.spareFile && !pause.waitsFor && ended !== 0) {
      // It gave up on the limit. That is no reason to go on where there is no spare capacity.
      const now = await ask($, pause.model, HELD)
      if (pause.state !== 'on') return pause.state
      if (now?.waitsFor) retake($, pause, now)
    }
    if (pause.waitsFor) return TURNED
    if (ended === 20 && pause.until) return 'far'
    if (ended !== 0 && ended !== 'late') {
      await $.clock.sleep(ENDING_MS)
      return 'lost'
    }
    await until($, pause, ['sleep', `${Math.ceil(Math.random() * SPREAD_S)}`], 2 * SPREAD_S * 1000)
    if (pause.state !== 'on') return pause.state
    // The wait said there is room: a look that fails now takes nothing back of that.
    const said = await ask($, pause.model, HELD)
    // Settled while the look was out (room, per `stillOn`, or `/pacer-go`): not armed again.
    if (pause.state !== 'on') return pause.state
    if (!said || said === ROOM) return 'over'
    // Room on the login that work moved to was there, however soon that one is full too.
    const hasMoved = said.account && pause.account && said.account !== pause.account
    if (!hasMoved) round++
    retake($, pause, said)
    if (pause.waitsFor) return TURNED
  }
  return 'lost'
}

/**
 * A run stops the subagents that are still at work ten minutes after its last turn. A pause
 * is not work, so that this is moved by its length.
 */
async function moveCeiling($, ms) {
  const ceiling = Number((await $.env.get('CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS')) ?? 10 * MINUTE_MS)
  // At 0 a run waits for them without an end.
  if (ceiling > 0) await $.env.set('CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS', `${ceiling + ms}`)
}

/** A line for whatever started a run that nobody sits at. */
function say($, text) {
  try {
    $.ui.log(text)
  } catch {
    // A host without it still waits.
  }
}

/** Waits out a pause in the background, then starts the turn that was put off. */
async function watchPause($, pause) {
  isPassed = false
  const isWatched = pause.isWatched
  pause.isWatched = true
  show($)
  if (isWatched) return
  if (attended) void sign($, pause)
  const began = await $.clock.now()
  // `pacer wait` ends at once for a reset that is too far off, unless a nearer limit is full
  // too, or an account switcher has not answered the limit yet. Only then is there a wait to
  // tell of.
  const isFar = pause.until > began + RUN_WAITS_MS
  let tell
  if (!attended && isFar) tell = $.clock.after(ENDING_MS, () => void (pause.state === 'on' && say($, words.runWaitsAtMost(pause))))
  else if (!attended) say($, words.runBegins(pause))
  // Its length is known at its end. Until then, more than any.
  if (!attended) await moveCeiling($, SESSION_WAITS_MS).catch(() => {})
  const state = await outcome($, pause).catch(() => 'lost')
  // Never less than none, as by a clock that was set back.
  if (!attended) await moveCeiling($, Math.max(0, (await $.clock.now()) - began) - SESSION_WAITS_MS).catch(() => {})
  pause.lostAt = await $.clock.now().catch(() => began)
  tell?.cancel()
  settle($, pause, state)
  if (!attended && pause.state === 'far') say($, words.runGoesOn(pause))
  const text = words.wake[pause.state]
  if (text && pause.mustWake) await $.prompt.submit({ text: text(pause) }).catch(() => {})
}

/** What to tell a loop that is about to read a tool's result, once in each pause. */
async function noteAfter($, e, hasStartedOne) {
  const loop = e.agentId ?? MAIN
  const model = await modelOf($, loop)
  if (model === undefined) return undefined
  const known = attended ? await pauseOf($, model) : pauses.get(model)
  if (known?.state !== (attended ? 'on' : 'far')) return undefined
  if (known.told.has(loop) && !hasStartedOne) return undefined
  const pause = attended ? await stillOn($, known) : known
  if (!pause) return undefined
  pause.told.add(loop)
  if (!attended) return words.tooFarToWait(pause)
  if (loop === MAIN) pause.mustWake = true
  void watch(pause)
  if (hasStartedOne) return words.subagentWaits(pause)
  return loop === MAIN ? words.stop(pause) : words.stopSubagent(pause)
}

/** Keeps a request back while its model is in a pause: any of a run, the first of a subagent. */
async function* hold($, { model, agentId }) {
  const pause = await stillOn($, await pauseOf($, model))
  if (!pause) return
  pause.hasWaiting = true
  void watch(pause)
  // The watch ends the pause, and that the command. Should it fail, this ends by itself.
  for (let left = longestWait(pause) + HOUR_MS; left > 0 && pause.state === 'on'; left -= STEP_MS) {
    const ended = await until($, pause, ['sleep', `${STEP_MS / 1000}`], 2 * STEP_MS)
    if (pause.state !== 'on') return
    // A computer that slept makes it late, and somebody can end it: no reason to go on for work that
    // needs spare capacity, also while it is a limit that it waits for.
    if (ended !== 0) {
      if (ended !== 'late' || !pause.spareFile) await $.clock.sleep(ENDING_MS)
      if (!pause.spareFile) return
    }
    // Claude Code ends a subagent that has shown nothing for ten minutes. This shows nothing
    // either, and is not recorded, but it counts.
    if (agentId !== undefined) yield { kind: 'thinking', index: 0, text: '' }
    // Spare capacity has no time of its own: it is waited for since Pacer last said there is none.
    if (pause.waitsFor) left = Math.max(left, pause.at + SESSION_WAITS_MS + HOUR_MS - (await $.clock.now()))
  }
}

export const register = on => {
  on('session.start', async ($, e, next) => {
    try {
      // An editor and the desktop app run Claude Code as a program does, but a person types.
      const app = (await $.env.get('CLAUDE_CODE_ENTRYPOINT')) ?? ''
      attended = e.isInteractive || /^claude-(vscode|desktop)/.test(app)
      watch = pause => watchPause($, pause)
      keep = isSign => insist($, () => write($, isSign))
      letGo = key => insist($, () => forget($, key))
      await rearm($).catch(() => {})
      if (attended) {
        isFinding = true
        void insist($, () => claim($))
        await $.command.register({ name: 'pacer-go', description: words.command, immediate: true })
      } else {
        // At the prompt a session can change its login, and its first request is never kept back.
        await begins($)
        // So that the first request need not wait for it.
        void pauseOf($, asRequested(await $.session.model()))
        // Whoever resumes a session as a run has the work go on there: nobody is owed it then.
        void forget($).catch(() => {})
      }
    } catch {
      // Without the command there is still the pause's own end.
    }
    return next(e)
  })

  on('command.run', { command: 'pacer-go' }, async $ => {
    const lifted = [...pauses.values()].filter(pause => pause.state === 'on')
    const liftedAt = await $.clock.now()
    // The watch of each starts the turn: Claude Code refuses a prompt from a command.
    for (const pause of lifted) {
      pause.liftedAt = liftedAt
      settle($, pause, 'lifted')
    }
    // What an earlier process left is not shown before Pacer has said what became of it, and may
    // just be being read.
    if (isFinding) await turn
    const left = before
    for (const was of left) pauses.set(was.model, { ...was, state: 'lifted', liftedAt, told: new Set(), children: new Set() })
    drop()
    if (left.length > 0) show($)
    if (lifted.length > 0) return { text: words.lifted(lifted[0]) }
    return { text: left.length > 0 ? words.dropped : words.nothingToLift }
  })

  on('prompt.submit', async ($, e, next) => {
    if (isPassed) {
      isPassed = false
      show($)
    }
    const pause = attended && (await pauseOfMain($).catch(() => undefined))
    if (!pause) return next(e)
    const isMachine = MACHINES.includes(e.origin?.kind)
    pause.told.add(MAIN)
    if (isMachine) pause.mustWake = true
    // It is watched, unless a reload came between: whoever is told of a pause is woken from it.
    void watch(pause)
    const note = (isMachine ? words.stillPaused : words.typedInPause)(pause)
    return next({ ...e, context: [...(e.context ?? []), note] })
  })

  on('turn.step', async function* ($, e, next) {
    try {
      models.set(e.agentId ?? MAIN, e.model)
      const isNewSubagent = e.agentId !== undefined && e.index === 0
      if (!attended || isNewSubagent) yield* hold($, e)
    } catch {
      // The request goes out as it would have.
    }
    hasBegun = true
    return yield* next(e)
  })

  on('tool.call', async ($, e, next) => {
    const hasStartedOne = /^(Agent|Task)$/.test(e.tool) && !!inForce(models.get(e.agentId ?? MAIN))
    const done = await next(e)
    if (done.deny !== undefined) return done
    const note = await noteAfter($, e, hasStartedOne).catch(() => undefined)
    return note ? { ...done, context: [...(done.context ?? []), note] } : done
  })

  on('turn.complete', async ($, e, next) => {
    try {
      if (e.agentId !== undefined) {
        models.delete(e.agentId)
      } else if (attended && e.isAborted) {
        // The user stopped it: it is theirs to start again.
        for (const pause of pauses.values()) pause.mustWake = false
        drop()
        show($)
      } else if (attended && e.reason === 'error') {
        // Perhaps the limit itself came first.
        const pause = await pauseOf($, await modelOf($, MAIN), true)
        if (pause?.state === 'on') {
          pause.told.add(MAIN)
          pause.mustWake = true
          void watch(pause)
        }
      }
    } catch {
      // The turn has ended either way.
    }
    return next(e)
  })

  // At `/clear` the pause goes on, but what was stopped is not in the next conversation. At
  // an exit it goes on too: a request that was let go now would still be sent. Where this plugin
  // alone is turned off, the session goes on without it: turned on again, days later perhaps, it
  // finds the pause and wakes nobody from it. That has to be kept before this returns.
  //
  // `other` is every end that nobody chose at the prompt. A window that was closed is one too, and
  // so is `claude stop`: Claude Code says the same of them as of a computer that shuts down. After
  // any other the store has nothing of this session, also not of a process of it that died before.
  on('session.end', async ($, e, next) => {
    const hasGoneOn = hasBegun
    hasBegun = false
    isPassed = false
    models.delete(MAIN)
    const isLeft = e.reason === 'other' && (await insist($, () => leave($, hasGoneOn)))
    before = []
    isFinding = false
    for (const pause of pauses.values()) {
      pause.mustWake = false
      pause.told.delete(MAIN)
    }
    if (attended && !isLeft) {
      await letGo(OWED + (await $.session.id()))
    }
    await show($)
    // The next conversation has a place of its own.
    mine = undefined
    return next(e)
  })
}
