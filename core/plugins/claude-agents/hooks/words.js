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

const nearlyFull = ({ limit, when }) =>
  `the ${limit} limit is nearly used up${when ? ` and resets at ${when}` : ''}`
const room = ({ when }) => (when ? `there is room, at ${when} or sooner` : 'there is room')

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

export const typedInPause = pause =>
  `Pacer: ${nearlyFull(pause)}. The user wrote this all the same, so do it. You may be cut off: commit as ` +
  `you go. A subagent you start would wait until ${room(pause)}.`

export const tooFarToWait = pause =>
  `Pacer: ${nearlyFull(pause)}, too far off to wait for. Go on, but you may be cut off at any moment: ` +
  'commit what you have now (on the default branch leave it uncommitted) and as you go.'

const ifNothing = 'If nothing was left, say so in one line.'

/** Starts the turn that was put off, by how the pause ended. */
export const wake = {
  over: ({ since }) => `There is room again. Go on with the work you stopped at ${since}. ${ifNothing}`,
  lost: ({ since }) =>
    `Pacer can no longer say whether there is room, so go on with the work you stopped at ${since}. ${ifNothing}`,
  lifted: pause =>
    `The user says to go on now, although ${nearlyFull(pause)}. Go on with the work you stopped at ` +
    `${pause.since}, and commit as you go: you may be cut off. ${ifNothing}`,
}

/** The one line under the prompt. Claude Code writes `pacer-agents:` before it. */
export const line = pause =>
  pause.mustWake || pause.hasWaiting
    ? `paused at the ${pause.limit} limit, goes on ${pause.when ? `at ${pause.when}` : 'when there is room'}. /pacer-go goes on now`
    : `${nearlyFull(pause)}. /pacer-go ends the pause`

/** The same for a run that nobody sits at, for what started it: `ui_status` in its stream. */
export const runWaits = pause => `this run waits at the ${pause.limit} limit until ${room(pause)}`

export const lifted = ({ limit, when }) =>
  `The pause is over. The ${limit} limit may still stop Claude${when ? ` until ${when}` : ''}.`
export const nothingToLift = 'Nothing is paused.'

export const command = 'Go on now, although a usage limit is nearly reached'
