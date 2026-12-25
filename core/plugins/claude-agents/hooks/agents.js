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
// Works from Claude Code 2.1.300 on. It reads the source before it loads it: `$` may only
// go to functions at the top of a file, and only be used as `$.noun.call(...)`.

import { LEAVE_ALONE_MS, ROOM, ask, begins, isPausedOnFile } from './pacer.js'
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
// Every session of a login sees room at the same moment, and `pacer wait` does not spread
// them. Each goes on at some point in this time, if there is still room then.
const SPREAD_S = 60
// How long one of the commands runs that keep a request back.
const STEP_MS = 4 * MINUTE_MS
// Claude Code kills the commands it runs half a second before it ends. A request that went
// on at once, because its wait is gone, would still be sent and paid for.
const ENDING_MS = 2_000
// How often a wait may find the room gone again. More than that is no limit, but a fault.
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

const MAIN = 'main'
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
// The pauses, as Claude Code keeps them for the session: a reload of this plugin starts it with
// none of the above, and no timer of before goes off again. A pause that was waited for is
// waited for again, and wakes the session as it would have.
const KEPT = { plugin: 'pacer-agents', key: 'pauses' }

// Where no reset is known, only a new reading ends a wait, and a session that waits makes none.
const longestWait = pause => (attended && pause.until ? SESSION_WAITS_MS : RUN_WAITS_MS)

function inForce(model) {
  const pause = pauses.get(model)
  return pause?.state === 'on' ? pause : undefined
}

/** Whether what became of `pause` still holds. Not before it began: then the clock was set back. */
function stands(pause, now) {
  if (pause.state === 'lost') return now >= pause.lostAt && now < pause.lostAt + LEAVE_ALONE_MS
  return now >= pause.at && now < (pause.until ?? pause.at + RUN_WAITS_MS) + LATE_MS
}

/** The pause `model` is in, if any, whatever became of it. */
async function pauseOf($, model, isFresh = false) {
  if (inForce(model)) return inForce(model)
  const now = await $.clock.now()
  const known = pauses.get(model)
  if (!isFresh) {
    if (known && stands(known, now)) return known
    pauses.delete(model)
    const last = looks.get(model)
    if (last && now >= last.at && now - last.at < GOOD_FOR_MS) return last.answer
  }
  const look = { at: now, answer: newPause($, model) }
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
 * (T2).
 */
function retake($, pause, said) {
  const isSame = said.account === pause.account && said.window === pause.window && Math.abs(said.until - pause.until) <= SAME_RESET_MS
  const isHeld = isSame && Number.isFinite(pause.under) && !(said.under < pause.under)
  Object.assign(pause, { ...said, since: pause.since, under: isHeld ? pause.under : said.under })
  show($)
}

async function newPause($, model) {
  const said = await ask($, model)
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
  $.ui.status(pause && (attended ? words.line(pause) : words.runWaits(pause)))
  try {
    void $.state.set(KEPT, [...pauses.values()].map(kept)).catch(() => {})
  } catch {
    // A Claude Code without it loses them at a reload.
  }
}

/** What a reload needs of a pause, as plain data: no children, no look under way. */
function kept({ children, looking, isWatched, told, ...pause }) {
  return JSON.parse(JSON.stringify({ ...pause, told: [...told], isWatched: !!isWatched }))
}

/**
 * The pauses of before a reload of this plugin: those that were waited for are again. Only those
 * that still stand, and of those in force only the ones that Pacer's verdict on file still holds:
 * what Claude Code keeps for a session outlives one that was killed, and a session resumed after
 * its pause ended must not be told later that there is room again. The rest are dropped.
 */
async function rearm($) {
  const { value } = await $.state.get(KEPT)
  const now = await $.clock.now()
  for (const { told, isWatched, ...was } of Array.isArray(value) ? value : []) {
    if (typeof was?.model !== 'string' || pauses.has(was.model)) continue
    const pause = { ...was, told: new Set(told), children: new Set() }
    if (!stands(pause, now)) continue
    if (pause.state === 'on' && !(await isPausedOnFile($, pause.model))) continue
    pauses.set(pause.model, pause)
    if (pause.state === 'on' && isWatched) void watch(pause)
  }
  show($)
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
 * does not count, waiting for a timer does.
 */
async function until($, pause, argv, ms, env = pause.env) {
  const child = $.process.spawn({ argv, env })
  let isLate = false
  const timer = $.clock.after(ms, () => {
    isLate = true
    void child.return().catch(() => {})
  })
  pause.children.add(child)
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

/**
 * Why `said` can mean room for `pause`, if it can: its limit is not held any more, it eased, or
 * the computer moved off its login and it goes along. Only `pacer gate` says that there is room.
 */
function news(said, pause) {
  const { line, held } = lineOf(said, pause)
  if (!line) return 'gone'
  const isMoved = pause.wasActive && !line.active && said.logins.some(other => other.active)
  if (pause.follows && isMoved) return 'switched'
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
    if (said && holds(said, pause)) {
      // A move off the login is news only from the login the file had the computer on.
      pause.wasActive = lineOf(said, pause).line.active === true
      return said
    }
    if (!said || tries >= AGREE_TRIES) return undefined
    await rest($, pause, AGREE_MS)
  }
  return undefined
}

/** When a file that says nothing new is given up on: in some 15 minutes. */
const quietFrom = now => now + QUIET_MS + (Math.random() * 2 - 1) * QUIET_SPREAD_MS

/**
 * Waits for room in this process, with nothing of its own running: rests on the clock, looks at
 * the file that Pacer said the pause can be waited out on, and only where that says there may be
 * room asks `pacer gate --hold` once, which judges the pause as its wait would. Says how the pause
 * ended, or nothing where the file cannot be gone by, as when nobody touched it for a long time:
 * then `pacer wait` waits, from where this left off.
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
  while (said && pause.state === 'on') {
    const seen = said.rev
    await rest($, pause, LOOK_EVERY_MS * (0.75 + Math.random() / 4))
    if (pause.state !== 'on') break
    const now = await $.clock.now()
    const isDue = now >= pause.until + AFTER_RESET_MS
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
    if (!isDue && !(said.rev !== seen && news(said, pause))) continue
    await rest($, pause, Math.random() * NEWS_SPREAD_MS)
    if (pause.state !== 'on') break
    const answer = await ask($, pause.model, HELD)
    // Settled while the look was out (room, per `stillOn`, or `/pacer-go`): what it says is
    // of nothing now.
    if (pause.state !== 'on') break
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
    // Pacer says where this pause can be waited out: nowhere, as an older daemon answered or the
    // file is not kept as it should be, is `pacer wait`.
    if ((answer && answer.room !== file) || !pause.until || pause.until > ends) return undefined
    // The file holds that one too, or soon. If it does not, it and Pacer disagree, and the file
    // cannot be gone by.
    said = await agreed($, pause, file)
    mark = undefined
  }
  return pause.state === 'on' ? undefined : pause.state
}

/** Waits for room, and says how the pause ended. */
async function outcome($, pause) {
  const ended = await inPlace($, pause).catch(() => undefined)
  if (ended !== undefined || pause.state !== 'on') return ended ?? pause.state
  return byWaiting($, pause)
}

/** The same with `pacer wait`, a process for each pause. */
async function byWaiting($, pause) {
  for (let round = 0; round < ROUNDS; round++) {
    const left = (pause.until ?? Infinity) - (await $.clock.now())
    const longest = longestWait(pause)
    const wait = [...pause.wait, '--max-wait', `${longest / 1000}`]
    // Pacer answered for this pause: a wait that finds no answer at its first look holds it
    // as one that was answered would (T6), and does not end at once.
    const env = { ...pause.env, PACE_WAIT_ANSWERED: `${pause.at}` }
    const ended = await until($, pause, wait, Math.min(left, longest) + LATE_MS, env)
    if (pause.state !== 'on') return pause.state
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
    retake($, pause, said)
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
  const isWatched = pause.isWatched
  pause.isWatched = true
  show($)
  if (isWatched) return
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
  const model = models.get(loop)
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
    if (ended !== 0) return void (await $.clock.sleep(ENDING_MS))
    // Claude Code ends a subagent that has shown nothing for ten minutes. This shows nothing
    // either, and is not recorded, but it counts.
    if (agentId !== undefined) yield { kind: 'thinking', index: 0, text: '' }
  }
}

export const register = on => {
  on('session.start', async ($, e, next) => {
    try {
      // An editor and the desktop app run Claude Code as a program does, but a person types.
      const app = (await $.env.get('CLAUDE_CODE_ENTRYPOINT')) ?? ''
      attended = e.isInteractive || /^claude-(vscode|desktop)/.test(app)
      watch = pause => watchPause($, pause)
      await rearm($).catch(() => {})
      if (attended) {
        await $.command.register({ name: 'pacer-go', description: words.command, immediate: true })
      } else {
        // At the prompt a session can change its login, and its first request is never kept back.
        await begins($)
        // So that the first request need not wait for it.
        void pauseOf($, await $.session.model())
      }
    } catch {
      // Without the command there is still the pause's own end.
    }
    return next(e)
  })

  on('command.run', { command: 'pacer-go' }, async $ => {
    const lifted = [...pauses.values()].filter(pause => pause.state === 'on')
    // The watch of each starts the turn: Claude Code refuses a prompt from a command.
    for (const pause of lifted) settle($, pause, 'lifted')
    return { text: lifted.length > 0 ? words.lifted(lifted[0]) : words.nothingToLift }
  })

  on('prompt.submit', async ($, e, next) => {
    const pause = attended && (await stillOn($, inForce(models.get(MAIN))).catch(() => undefined))
    if (!pause) return next(e)
    const isMachine = MACHINES.includes(e.origin?.kind)
    pause.told.add(MAIN)
    if (isMachine) pause.mustWake = true
    show($)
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
        show($)
      } else if (attended && e.reason === 'error' && models.has(MAIN)) {
        // Perhaps the limit itself came first.
        const pause = await pauseOf($, models.get(MAIN), true)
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
  // an exit it goes on too: a request that was let go now would still be sent.
  on('session.end', async ($, e, next) => {
    hasBegun = false
    for (const pause of pauses.values()) {
      pause.mustWake = false
      pause.told.delete(MAIN)
    }
    show($)
    return next(e)
  })
}
