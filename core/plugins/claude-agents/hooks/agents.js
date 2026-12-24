// Pauses work before a usage limit and starts it again when there is room.
//
// With a person at the prompt: the agent is told to commit and stop, and a new turn starts
// when there is room. In `claude -p` and the Agent SDK, where nobody can start a turn, the
// next request waits. No tool is ever refused.
//
// Rules: Pacer absent, old, silent or hanging makes no difference to a session; a pause is what
// its exit code says, also where it could write nothing down; a wait always has an end; while
// nobody works, nothing runs.
//
// Works from Claude Code 2.1.300 on. It reads the source before it loads it: `$` may only
// go to functions at the top of a file, and only be used as `$.noun.call(...)`.

import { LEAVE_ALONE_MS, ROOM, ask, begins } from './pacer.js'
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

const MAIN = 'main'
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
  pause.looking ??= ask($, pause.model).finally(() => void (pause.looking = undefined))
  const said = await pause.looking
  if (pause.state !== 'on') return undefined
  if (said === ROOM) return void settle($, pause, 'over')
  if (!said) return pause
  // Full again, by this limit or another. The work was stopped when it was.
  Object.assign(pause, { ...said, since: pause.since })
  show($)
  return pause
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

/** The line under the prompt. */
function show($) {
  const pause = [...pauses.values()].find(it => it.state === 'on')
  $.ui.status(pause && (attended ? words.line(pause) : words.runWaits(pause)))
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
async function until($, pause, argv, ms) {
  const child = $.process.spawn({ argv, env: pause.env })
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

/** Waits for room, and says how the pause ended. */
async function outcome($, pause) {
  for (let round = 0; round < ROUNDS; round++) {
    const left = (pause.until ?? Infinity) - (await $.clock.now())
    const longest = longestWait(pause)
    const wait = [...pause.wait, '--max-wait', `${longest / 1000}`]
    const ended = await until($, pause, wait, Math.min(left, longest) + LATE_MS)
    if (pause.state !== 'on') return pause.state
    if (ended === 20 && pause.until) return 'far'
    if (ended !== 0 && ended !== 'late') {
      await $.clock.sleep(ENDING_MS)
      return 'lost'
    }
    await until($, pause, ['sleep', `${Math.ceil(Math.random() * SPREAD_S)}`], 2 * SPREAD_S * 1000)
    if (pause.state !== 'on') return pause.state
    // The wait said there is room: a look that fails now takes nothing back of that.
    const said = await ask($, pause.model)
    // Settled while the look was out (room, per `stillOn`, or `/pacer-go`): not armed again.
    if (pause.state !== 'on') return pause.state
    if (!said || said === ROOM) return 'over'
    // Filled again, by this limit or another. The work was stopped when it was.
    Object.assign(pause, { ...said, since: pause.since })
    show($)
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
  show($)
  if (pause.isWatched) return
  pause.isWatched = true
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
