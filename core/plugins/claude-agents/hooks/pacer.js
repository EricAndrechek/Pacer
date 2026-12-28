// Asks `pacer gate` whether a model is in a pause. `core/docs/gate.md` says what it answers.

import { clock } from './words.js'

const LOOK_TAKES_MS = 5_000
// After Pacer was missing or broken, nobody asks it for this long.
export const LEAVE_ALONE_MS = 15 * 60_000
// A look can take too long because the computer is busy, so that it gets another chance.
const TRY_AGAIN_MS = 60_000
// What Pacer says of work that runs only while another login has some, in a pause for it and in
// a go (H5 and H8 of `core/docs/gate.md`).
const SPARE = 'spare capacity'

// What `ask` says when Pacer says there is room. Nothing is what it says when Pacer has no answer.
export const ROOM = Object.freeze({ room: true })

// The programs it runs: `pacer` for a wait, and for a gate the small one beside it where there
// is one.
let pacer
// Nobody asks from the one moment to the other. A clock that is set back leaves that time.
let leaveAlone = { from: 0, until: 0 }
let wasLate = false
// Whether this session's work needs spare capacity, as Pacer last said. Nothing until it did.
let needsSpare
// What a run says of itself, for `pacer`.
const self = {}

const plain = word => word.replace(/[^0-9A-Za-z-]/g, '').slice(0, 60)

/**
 * The `pacer` of this machine. A Claude Code started from a desktop can lack these folders, and
 * the first one, where Pacer.app keeps a link to its program, is in nobody's PATH. A gate is
 * asked of `pacer-gate` beside it, where there is one: a small program that has the daemon
 * answer, and runs `pacer` where it cannot, which says the same (`core/docs/gate.md`).
 */
async function find($) {
  const home = await $.env.get('HOME')
  const apps = `${home}/Library/Application Support/Pacer/bin`
  const path = ((await $.env.get('PATH')) ?? '').split(':')
  const folders = [apps, ...path, `${home}/.local/bin`, '/usr/local/bin', '/opt/homebrew/bin']
  for (const folder of folders) {
    if (folder.startsWith('/') && (await $.fs.exists(`${folder}/pacer`))) {
      const small = `${folder}/pacer-gate`
      return { wait: `${folder}/pacer`, gate: (await $.fs.exists(small)) ? small : `${folder}/pacer` }
    }
  }
  throw new Error('no pacer')
}

/**
 * What `pacer gate` wrote down of the pause that its exit code has just told, if it could: on a
 * full disk there is no file, or the one of an earlier look.
 */
async function written($, file, since) {
  try {
    const said = JSON.parse(await $.fs.read(file))
    // In whole seconds there.
    const isOld = Date.parse(said.updatedAt) < since - 1000
    if (!isOld && said.status === 'paused' && typeof said.tripWindow === 'string') return said
  } catch {
    // As if there were none.
  }
  return undefined
}

/** Where `pacer gate` writes down what it says of `model` in this session. */
async function fileOf($, model) {
  const session = await $.session.id()
  const home = await $.env.get('HOME')
  return `${home}/.claude/pace/state-session-${plain(session).slice(0, 8)}-${plain(model)}.json`
}

/** Where a switcher of logins says whether there is spare capacity, if Pacer names no other place. */
export async function heartbeatOf($) {
  return `${await $.env.get('HOME')}/.claude/pace/rotation.json`
}

/**
 * The folder that the session is of, which no `cd` of its agent moves. Pacer goes by it where
 * somebody named folders whose work waits for spare capacity. An older Claude Code has no word
 * for it, and then Pacer goes by what else it knows.
 */
async function ownFolder($) {
  try {
    const folder = await $.session.root()
    return typeof folder === 'string' ? { PACE_FOLDER: folder } : {}
  } catch {
    return {}
  }
}

/** A pause that was kept over a reload says that this work needs spare capacity. */
export function knowsOfSpare() {
  needsSpare = true
}

/**
 * Whether what `pacer gate` last wrote down of `model` in this session is a pause. A pause that a
 * reload finds kept is waited for again only where it is: what Claude Code keeps for a session
 * outlives one that was killed, and a pause that ended meanwhile must wake nobody.
 */
export async function isPausedOnFile($, model) {
  try {
    const said = JSON.parse(await $.fs.read(await fileOf($, model)))
    return said?.status === 'paused' && (typeof said.model !== 'string' || said.model === model)
  } catch {
    return false
  }
}

/**
 * When this process began on its session, and whether that was before this load of the plugin: a
 * reload is told from a session that was ended and resumed by what the process has in its
 * environment. Another one that it starts has that too, and another session.
 */
export async function processOf($) {
  const now = await $.clock.now()
  try {
    const session = await $.session.id()
    const [of, began] = ((await $.env.get('PACER_AGENTS_BEGAN')) ?? '').split('@')
    if (of === session && Number(began) > 0) return { began: Number(began), isReload: true }
    await $.env.set('PACER_AGENTS_BEGAN', `${session}@${now}`)
  } catch {
    // Then a reload is taken for one that was resumed.
  }
  return { began: now, isReload: false }
}

/**
 * A run began at `began`. It has the login that was there then, whatever the session that it goes
 * on with was last heard on. A token in its environment counts more than the login file, and Claude
 * Code keeps it from what it starts: `pacer` hears that there is one, and nothing else of it.
 */
export async function begins($, began) {
  const given = [await $.env.get('CLAUDE_CODE_OAUTH_TOKEN'), await $.env.get('CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR')]
  if (given.some(Boolean)) self.PACE_OWN_LOGIN = '1'
  self.PACE_BEGAN = `${began}`
}

/**
 * The pause `model` is in: its limit and when that resets, if Pacer could write them down, and
 * the command that waits for it. `account`, `window` and `under` are the limit's login, its name
 * in Pacer's file of paused sessions, and the level that is room again; `follows`, that the
 * session goes along when the computer's login changes; `room`, that file, where the daemon that
 * answered keeps it. `waitsFor` is there where it is no limit that stops the work, but that no
 * other login has spare capacity: then nobody knows when that ends, `expected` is when a switcher
 * of logins expects it to, and `spareFile` is where that one says so. Work that needs spare
 * capacity has `spareFile` in a pause for a limit too.
 * `isHeld`: a pause stands, and the answer is the one that its wait would give.
 * `ROOM` when Pacer says there is room, or no limit of Pacer's is on this session. Nothing when
 * Pacer is absent, broken, slow or has no answer, or is left alone for a while: that says
 * nothing of the limit, so that it ends no pause.
 * `isNew` says that Pacer knows nothing of this session: it judged the login it knows, and
 * this can be another. `before` is the login that the session used before it was resumed,
 * where Pacer cannot tell whether it has that one now.
 */
export async function ask($, model, { isHeld = false } = {}) {
  const now = await $.clock.now()
  if (now >= leaveAlone.from && now < leaveAlone.until) return undefined
  try {
    // An API key or another provider is not under the limits that Pacer knows.
    if ((await $.session.authorize())?.kind !== 'bearer') return ROOM
    pacer ??= await find($)
    const session = await $.session.id()
    // A file of its own: the agent may run `pacer gate` too, with other settings.
    const file = await fileOf($, model)
    const about = ['--model', model, '--state', file]
    // A wait outlives a Claude Code that was killed, and nobody reads it then: it ends with its parent.
    const env = { ...self, ...(await ownFolder($)), CLAUDE_CODE_SESSION_ID: session, PACE_END_WITH_PARENT: '1' }
    // While a pause stands it is judged as its wait would hold it: at the limit it began at, as a
    // limit that rises because everyone stopped is no room (T2).
    const hold = isHeld ? ['--hold'] : []
    const { exitCode, stdout = '' } = await $.process.run([pacer.gate, 'gate', ...about, ...hold], { env, timeoutMs: LOOK_TAKES_MS })
    wasLate = false
    if (exitCode === 0) needsSpare = stdout.includes(SPARE)
    if (exitCode === 0) return ROOM
    if (exitCode !== 10) return undefined
    // The exit code is enough. Without the file nobody knows which limit it is, when it resets,
    // and whether Pacer knows this session: its first answer tells that.
    const isSaid = stdout.includes(SPARE)
    const said = (await written($, file, now)) ?? { newSession: !isSaid, waitsFor: isSaid ? 'spare' : undefined }
    const waitsFor = said.waitsFor === 'spare' ? said.waitsFor : undefined
    // Pacer gives a time for the plugins of before, which know only limits.
    const until = !waitsFor && Number.isFinite(said.resetsInSeconds) ? now + said.resetsInSeconds * 1000 : undefined
    const when = until && clock(until, now)
    const isNew = said.newSession === true
    // As everywhere else in Pacer: enough to tell one's own logins apart.
    const before = said.loginFromBefore === true ? plain(`${said.tripAccount}`).slice(0, 8) : undefined
    const wait = [pacer.wait, 'wait', ...about]
    // Which limit it is, as Pacer's file of paused sessions names it, the level under which there
    // is room again, and where that file is: Pacer says, not the folder this plugin is in.
    const room = typeof said.roomFile === 'string' && said.roomFile.startsWith('/') ? said.roomFile : undefined
    const of = { account: said.tripAccount, window: said.tripIdentity, under: said.tripLimit, follows: said.followsLogin !== false, room }
    const next = waitsFor ? Date.parse(said.nextSpareAt) : NaN
    const expected = next > now ? clock(next, now) : undefined
    const beat = typeof said.spareFile === 'string' ? said.spareFile : undefined
    const spareFile = beat ?? (waitsFor && (await heartbeatOf($)))
    needsSpare = spareFile !== undefined
    return { at: now, since: clock(now, now), limit: said.tripWindow, until, when, isNew, before, wait, env, ...of, waitsFor, expected, spareFile }
  } catch {
    const tookLong = (await $.clock.now()) - now >= LOOK_TAKES_MS
    const isLate = tookLong && !wasLate
    // What another login has for others is gone in a quarter of an hour. Until Pacer has said once
    // whether this work needs some, it may; but one that hangs costs everybody the time.
    const mayNeedSpare = needsSpare ?? !tookLong
    leaveAlone = { from: now, until: now + (isLate || mayNeedSpare ? TRY_AGAIN_MS : LEAVE_ALONE_MS) }
    wasLate = isLate
    pacer = undefined
    return undefined
  }
}
