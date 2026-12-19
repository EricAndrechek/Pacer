// Asks `pacer gate` whether a model is in a pause. `core/docs/gate.md` says what it answers.

import { clock } from './words.js'

const LOOK_TAKES_MS = 5_000
// After Pacer was missing or broken, nobody asks it for this long.
const LEAVE_ALONE_MS = 15 * 60_000

let pacer
let leaveAloneUntil = 0

const plain = word => word.replace(/[^0-9A-Za-z-]/g, '').slice(0, 60)

/** The `pacer` of this machine. A Claude Code started from a desktop can lack these folders. */
async function find($) {
  const home = await $.env.get('HOME')
  const folders = [...((await $.env.get('PATH')) ?? '').split(':'), `${home}/.local/bin`, '/usr/local/bin', '/opt/homebrew/bin']
  for (const folder of folders) {
    if (folder.startsWith('/') && (await $.fs.exists(`${folder}/pacer`))) return `${folder}/pacer`
  }
  throw new Error('no pacer')
}

/**
 * The pause `model` is in: its limit, when that resets, and the command that waits for it.
 * Nothing when there is room, and nothing when Pacer is absent, broken or has no answer.
 */
export async function ask($, model) {
  const now = await $.clock.now()
  if (now < leaveAloneUntil) return undefined
  try {
    // An API key or another provider is not under the limits that Pacer knows.
    if ((await $.session.authorize())?.kind !== 'bearer') return undefined
    pacer ??= await find($)
    const session = await $.session.id()
    // A file of its own: the agent may run `pacer gate` too, with other settings.
    const home = await $.env.get('HOME')
    const file = `${home}/.claude/pace/state-session-${plain(session).slice(0, 8)}-${plain(model)}.json`
    const about = ['--model', model, '--state', file]
    const env = { CLAUDE_CODE_SESSION_ID: session }
    const { exitCode } = await $.process.run([pacer, 'gate', ...about], { env, timeoutMs: LOOK_TAKES_MS })
    if (exitCode !== 10) return undefined
    // Believed only when the file says the same.
    const said = JSON.parse(await $.fs.read(file))
    if (said.status !== 'paused' || typeof said.tripWindow !== 'string') throw new Error('no pause')
    const until = Number.isFinite(said.resetsInSeconds) ? now + said.resetsInSeconds * 1000 : undefined
    const when = until && clock(until, now)
    return { at: now, since: clock(now, now), limit: said.tripWindow, until, when, wait: [pacer, 'wait', ...about], env }
  } catch {
    leaveAloneUntil = now + LEAVE_ALONE_MS
    pacer = undefined
    return undefined
  }
}
