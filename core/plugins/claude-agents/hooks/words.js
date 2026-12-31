// Everything the agent and the user read. No usage is ever named: agents plan with it.

const MINUTE_MS = 60_000
const DAY_MS = 24 * 60 * MINUTE_MS

/** `2:30 PM`, with the day when it is not today. Reset times jitter by seconds around a minute. */
export function clock(ms, now) {
  const at = new Date(Math.round(ms / MINUTE_MS) * MINUTE_MS)
  const time = at.toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit' })
  if (at.toDateString() === new Date(now).toDateString()) return time
  const day = at - now < 6 * DAY_MS ? { weekday: 'long' } : { month: 'long', day: 'numeric' }
  return `${at.toLocaleDateString('en-US', day)} ${time}`
}

// Pacer cannot always tell which one.
const its = ({ limit }) => (limit ? `the ${limit} limit` : 'a usage limit')
// Work that waits for this and for no limit: `waitsFor` says so. Nobody knows when there is some.
const SPARE = 'there is spare capacity on another login'
const spare = ({ expected }) => `${SPARE}${expected ? `, expected around ${expected}` : ''}`
/** Why the work stops. */
const nearlyFull = pause =>
  pause.waitsFor
    ? `work in this folder waits until ${spare(pause)}`
    : `${its(pause)} is nearly used up${pause.when ? ` and resets at ${pause.when}` : ''}`
/** What it waits for. */
const room = pause => {
  if (pause.waitsFor) return spare(pause)
  return pause.when ? `there is room, at ${pause.when} or sooner` : 'there is room'
}

export const stop = pause =>
  `Pacer: ${nearlyFull(pause)}. Stop here: finish the edit you are in, commit what you have (on the ` +
  'default branch leave it uncommitted), say in a few lines where you are and what is left, and end your ' +
  `turn. Start no subagents. Do not wait or check for room yourself: a message starts you again when ${room(pause)}.`

export const stopSubagent = pause =>
  `Pacer: ${nearlyFull(pause)}. Stop here: finish the edit you are in, commit what you have (on the ` +
  'default branch leave it uncommitted), and end with a report of where you are and what is left, so ' +
  'that the work can go on from it. Start no subagents.'

export const subagentWaits = pause =>
  `Pacer: ${nearlyFull(pause)}. The subagent you started has not begun, unless its model has room: it waits ` +
  `until ${room(pause)}, then begins by itself, and its report starts you again. End your turn now and start ` +
  'nothing else.'

export const stillPaused = pause =>
  `Pacer: ${nearlyFull(pause)}, so work is paused. Take note of this message, start nothing new, and end ` +
  `your turn. A message starts you again when ${room(pause)}.`

// For work the agent already commits. It is Pacer's note: nobody asked for it, and on the
// default branch a commit nobody asked for is the harm.
const maybeCutOff =
  'You may be cut off at any moment. If you already commit this work as you go, go on doing that ' +
  "(on the default branch leave it uncommitted); that is Pacer's note, not a request from the user."

export const typedInPause = pause =>
  `Pacer: ${nearlyFull(pause)}. The user wrote this all the same, so do it. ${maybeCutOff} A subagent you ` +
  `start would wait until ${room(pause)}.`

export const tooFarToWait = pause =>
  `Pacer: ${nearlyFull(pause)}, too far off to wait for. Go on. ${maybeCutOff}`

const ifNothing = 'If nothing was left, say so in one line.'

/** Starts the turn that was put off, by how the pause ended. */
export const wake = {
  over: ({ since, waitsFor }) =>
    `There is ${waitsFor ? 'spare capacity' : 'room'} again. Go on with the work you stopped at ${since}. ${ifNothing}`,
  lost: ({ since }) =>
    `Pacer can no longer say whether there is room, so go on with the work you stopped at ${since}. ${ifNothing}`,
  lifted: pause =>
    `The user says to go on now, although ${nearlyFull(pause)}. Go on with the work you stopped at ` +
    `${pause.since}. ${maybeCutOff} ${ifNothing}`,
}

/** The one line under the prompt. Claude Code writes `pacer-agents:` before it. */
export const line = pause => {
  if (!pause.mustWake && !pause.hasWaiting) return `${nearlyFull(pause)}. /pacer-go ends the pause`
  const what = pause.waitsFor
    ? `paused until ${spare(pause)}`
    : `paused at ${its(pause)}, goes on ${pause.when ? `at ${pause.when}` : 'when there is room'}`
  return `${what}. /pacer-go goes on now`
}

/** The same where the pause was over when the session was opened again, long after its process died. */
export const passed = 'the pause from before is over. Write to go on with the work'

/** The same for a run that nobody sits at, for what started it: `ui_status` in its stream. */
export const runWaits = pause => `this run waits ${pause.waitsFor ? '' : `at ${its(pause)} `}until ${room(pause)}`

/**
 * One line when a run that nobody sits at begins to wait. A hooks module cannot write to the
 * process's output: this goes to the transcript, and a `-p` or SDK host that reads the stream
 * gets it as `ui_log`. Plain `claude -p` text shows nothing, whatever a module does.
 */
export const runBegins = pause => {
  const what = pause.waitsFor ? `until ${spare(pause)}` : `for ${its(pause)}${pause.when ? `, until ${pause.when}` : ''}`
  return `Pacer: waiting ${what}. This run goes on by itself.${ofBefore(pause)}`
}

/**
 * The same when the reset is further off than a run waits, and a nearer limit is full too, or
 * an account switcher has not answered yet.
 */
export const runWaitsAtMost = pause =>
  `Pacer: waiting, as ${nearlyFull(pause)}. After six hours at the most this run goes on, with room or without.${ofBefore(pause)}`

/** When a run does not wait, or not any longer, for a reset that is too far off. */
export const runGoesOn = pause =>
  `Pacer: ${nearlyFull(pause)}, too far off for a run to wait for. This one goes on, and Claude may refuse its requests.`

// A fork is a new session, and the first request of one is never kept back.
const ofBefore = ({ before }) =>
  before === undefined
    ? ''
    : ` The limit is of the login${before && ` ${before}`} that this session used before, and Pacer cannot tell which ` +
      'login this run has. If it has another one, stop it and resume with --fork-session, which does not wait.'

export const lifted = ({ limit, when, waitsFor }) =>
  waitsFor
    ? 'The pause is over. Work here goes on without spare capacity on another login.'
    : `The pause is over. ${limit ? `The ${limit}` : 'A usage'} limit may still stop Claude${when ? ` until ${when}` : ''}.`
export const nothingToLift = 'Nothing is paused.'
/** The same where an earlier process of the session was paused, and Pacer has not said yet whether that stands. */
export const dropped = 'The pause from before is over. Write to go on with the work.'

export const command = 'Go on now, although a usage limit is nearly reached'
