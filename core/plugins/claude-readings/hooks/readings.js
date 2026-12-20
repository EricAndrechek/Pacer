// After each answer from Claude, tells Pacer what its headers say about the limits and
// whose they are. Nothing else leaves: no prompt, no answer, no address.
//
// For an organization's login, and where an organization has settings on this computer,
// Claude Code keeps the answers from plugins, and that is respected: nothing here looks for
// them, or for whose they are, in another way. What it gives to every plugin is what the
// statusline has, two limits without an account. That is told then, and only then.
//
// Rules: say nothing, anywhere, whatever happens; never make the request wait; send the
// words as they came and leave their meaning to Pacer. `core/docs/inbox.md` is the format.
//
// Works from Claude Code 2.1.321 on, the first that shows a plugin these headers.

const LIMITS = 'anthropic-ratelimit-'
const ACCOUNT = 'anthropic-organization-id'

// Pacer keeps one reading a minute of each limit, so the same one sooner says nothing.
const AGAIN_AFTER_MS = 60_000

// The inbox has one name for each five minutes of a day, account and model, and what Pacer
// has not read by the next day is written over. Limits reset on a multiple of five
// minutes, so the last reading before a reset keeps its name.
const SLOT_MS = 5 * 60_000
const SLOTS = 288
// A session's first message, and the first after it changed account, has a name of its own:
// it says whose the session's requests are, and that must not be written over. Once this
// many files wait, nobody has read them for days, and no more are added.
const MOST_WAITING = 2_000
// What has no account is named after its session, and as many names as the statusline step
// has come round again: five minutes of an hour, and one of 64 groups of sessions.
const SLOTS_OF_SESSIONS = 12
const GROUPS = 64

// Longer than any answer takes. After this long without one that was heard, they are kept
// from here now: somebody can sign in to another account under a running session.
const HEARD_FOR_MS = 60 * 60_000

/** The headers Pacer wants, or nothing when an answer has no limits. */
function wanted(headers) {
  const found = {}
  for (const name in headers) {
    if (name.startsWith(LIMITS)) found[name.slice(LIMITS.length)] = headers[name]
  }
  return Object.keys(found).length > 0 ? found : undefined
}

/** The model a request is for. The body is a whole conversation: only its start is looked at. */
function modelOf(body) {
  if (typeof body !== 'string') return undefined
  return /^\s*\{\s*"model"\s*:\s*"([^"\\]{1,100})"/.exec(body.slice(0, 200))?.[1]
}

/** As part of a file name. */
function plain(word, most) {
  return (word ?? '').replace(/[^0-9A-Za-z-]/g, '').slice(0, most) || 'unknown'
}

/** One of the groups, the same one for a session each time. */
function groupOf(session) {
  let group = 0
  for (const letter of session ?? '') group = (group * 31 + letter.charCodeAt(0)) % GROUPS
  return group
}

/** Where Pacer's data can be: as in `core/crates/platform-native/src/locations.rs`. */
function foldersOf(own, shared, home) {
  if (own?.startsWith('/')) return [own]
  if (shared?.startsWith('/')) return [`${shared}/pacer`]
  return [`${home}/.local/share/pacer`, `${home}/Library/Application Support/pacer-core`]
}

/** Pacer makes the inbox. Without it there is no Pacer to write for, and writing would create it. */
async function findInbox($) {
  const folders = foldersOf(
    await $.env.get('PACER_DATA_DIR'),
    await $.env.get('XDG_DATA_HOME'),
    await $.env.get('HOME'),
  )
  for (const folder of folders) {
    if (await $.fs.exists(`${folder}/inbox`)) return `${folder}/inbox`
  }
}

export const register = on => {
  // What was last told of each session, account and model. Two models claim different
  // limits, so a session that uses both would otherwise seem to change with every answer.
  const told = new Map()
  // The account last told of each session.
  const accounts = new Map()
  // When an answer was last heard.
  let heard = -Infinity
  // Whether anybody asked for anything yet.
  let hasAsked = false
  let inbox

  /** Whether this is news. If it is, it counts as told. */
  const isNews = (subject, levels, at) => {
    const last = told.get(subject)
    const since = at - (last?.at ?? -Infinity)
    if (last?.levels === levels && since >= 0 && since < AGAIN_AFTER_MS) return false
    told.set(subject, { at, levels })
    return true
  }

  on('http.fetch', async ($, e, next) => {
    const answer = await next(e)
    const handOver = async limits => {
      try {
        const at = await $.clock.now()
        heard = at
        const { status, headers } = answer.value
        const account = headers[ACCOUNT]
        const model = modelOf(e.init?.body)
        const session = await $.session.id().catch(() => undefined)
        if (!isNews(`${session} ${account} ${model}`, JSON.stringify([status, limits]), at)) return
        inbox ??= await findInbox($)
        if (!inbox) return
        const client = await $.session.version().then(it => it.version, () => undefined)
        const message = `${JSON.stringify({ v: 1, at, session, client, account, model, status, limits })}\n`
        let name = `${Math.floor(at / SLOT_MS) % SLOTS}-${plain(account, 8)}-${plain(model, 40)}`
        if (accounts.get(session) !== account && (await $.fs.list(inbox)).length < MOST_WAITING) {
          name = `${plain(session, 36)}-${at}`
        }
        await $.fs.write(`${inbox}/plugin-${name}.json`, message)
        accounts.set(session, account)
      } catch {
        // Nobody to tell: no Pacer, no room, or no permission.
      }
    }
    try {
      const limits = wanted(answer?.value?.headers)
      if (limits) {
        // Not awaited: the answer goes on while this is written. A `claude -p` may be done
        // before that, so its exit is asked to wait.
        const work = handOver(limits)
        try {
          $.session.waitUntil(work)
        } catch {
          // Claude Code before 2.1.334. An answer takes longer to arrive than this to
          // write, but a refusal has nothing more to come, and it matters most.
          if (answer.value.status !== 200) await work
        }
      }
    } catch {
      // Headers in a shape never seen. The answer is not touched.
    }
    return answer
  })

  // At a prompt Claude Code asks for the limits as it starts, and no plugin hears that answer,
  // whoever's login it is. Passed on, it would look as if all answers were kept from here.
  on('turn.start', ($, e, next) => {
    hasAsked = true
    return next(e)
  })

  // After each answer, once all of it is there.
  on('session.measure', async ($, e, next) => {
    const measured = await next(e)
    try {
      const usage = e.rateLimits
      // Raised for other things too. An old level must not pass for one of now.
      const isOfAnAnswer = e.changed?.some(it => it === 'cost' || it === 'rateLimits')
      const at = await $.clock.now()
      // A clock that was set back has not heard anything yet.
      const isHeard = at >= heard && at - heard < HEARD_FOR_MS
      if (!hasAsked || !isOfAnAnswer || !(usage?.length > 0) || isHeard) return measured
      const session = await $.session.id().catch(() => undefined)
      if (!isNews(`${session}`, JSON.stringify(usage), at)) return measured
      inbox ??= await findInbox($)
      if (!inbox) return measured
      const client = await $.session.version().then(it => it.version, () => undefined)
      const name = `${Math.floor(at / SLOT_MS) % SLOTS_OF_SESSIONS}-${groupOf(session)}`
      // Awaited: nothing waits for this event but the end of a `claude -p`.
      await $.fs.write(`${inbox}/usage-${name}.json`, `${JSON.stringify({ v: 1, at, session, client, usage })}\n`)
    } catch {
      // As above.
    }
    return measured
  })
}
