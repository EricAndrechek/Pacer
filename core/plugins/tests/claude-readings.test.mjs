// The readings plugin against a Claude Code made of a few functions: `node --test core/plugins/tests/*.test.mjs`.
// What it sends is compared with the message that Pacer's own tests read.

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import { register } from '../claude-readings/hooks/readings.js'

const FIXTURE = new URL('../../crates/source-claude/src/readings/tests/plugin-message.json', import.meta.url)
const EXPECTED = readFileSync(FIXTURE, 'utf8')
const { at: AT, account: ACCOUNT, limits: LIMITS, model: MODEL, session: SESSION } = JSON.parse(EXPECTED)
const INBOX = '/data/inbox/plugin-'
// What it sends where an organization keeps the answers from plugins.
const USAGE = readFileSync(new URL('usage-message.json', FIXTURE), 'utf8')
const HOUR_MS = 3_600_000

function claudeCode({ inbox = true, waitUntil = true } = {}) {
  const it = { now: AT, files: {}, waited: [], env: { PACER_DATA_DIR: '/data' } }
  it.$ = {
    clock: { now: async () => it.now },
    env: { get: async name => it.env[name] },
    session: {
      id: async () => it.session ?? SESSION,
      version: async () => ({ version: '2.1.353' }),
      ...(waitUntil ? { waitUntil: work => void it.waited.push(work) } : {}),
    },
    fs: {
      exists: async path => inbox && path.endsWith('/inbox'),
      list: async () => [...Object.keys(it.files), ...Array(it.others ?? 0).keys()],
      write: async (path, text) => {
        if (it.full) throw new Error('ENOSPC')
        it.files[path] = text
      },
    },
  }
  const hooks = {}
  register((event, handler) => (hooks[event] = handler))
  assert.deepEqual(Object.keys(hooks), ['http.fetch', 'turn.start', 'session.measure'])
  const headers = { date: 'x', 'request-id': 'r', 'anthropic-organization-id': ACCOUNT }
  for (const name in LIMITS) headers[`anthropic-ratelimit-${name}`] = LIMITS[name]
  /** One answer, and everything that was started for it. */
  it.answer = async (change = {}, value = {}) => {
    const answer = { value: { status: 200, headers: { ...headers, ...change }, ...value } }
    const body = `{"model":"${value.model ?? MODEL}","messages":[{"content":"a secret"}]}`
    assert.equal(await hooks['http.fetch'](it.$, { url: 'https://example.com', init: { body } }, async () => answer), answer)
    await new Promise(done => setImmediate(done))
  }
  /** Somebody asks for something. */
  it.ask = () => assert.equal(hooks['turn.start'](it.$, {}, () => 'begun'), 'begun')
  /** What Claude Code raises after each answer, and at other times. */
  it.measure = async (rateLimits = JSON.parse(USAGE).usage, changed = ['cost']) => {
    const measured = {}
    if (!it.isIdle) it.ask()
    assert.equal(await hooks['session.measure'](it.$, { rateLimits, changed, cost: { usd: 1 } }, async () => measured), measured)
  }
  return it
}

const names = it => Object.keys(it.files).map(path => path.replace(INBOX, ''))
const FIRST = `${SESSION}-${AT}.json`
const HIGHER = { 'anthropic-ratelimit-unified-5h-utilization': '0.5' }

// Claude Code reads the source first. At anything else it does not load the plugin, and says
// so to the user at every start.
test('each use of $ is a call spelled out', () => {
  const source = readFileSync(new URL('../claude-readings/hooks/readings.js', import.meta.url), 'utf8')
  const uses = source.match(/\$(\.|\?|\[).{0,40}/g)
  assert.ok(uses.length > 5)
  for (const use of uses) assert.match(use, /^\$\.\w+\.\w+\(/)
})

test('what it leaves in the inbox is what Pacer reads', async () => {
  const it = claudeCode()
  await it.answer()
  assert.deepEqual(it.files, { [`${INBOX}${FIRST}`]: EXPECTED })
  assert.equal(it.waited.length, 1)
})

test('where no exit can be asked to wait, a refusal does, as nothing comes after it', async () => {
  const it = claudeCode({ waitUntil: false })
  await it.answer()
  it.now += 1
  let written
  const write = it.$.fs.write
  it.$.fs.write = (path, text) => new Promise(done => setTimeout(done, 20)).then(() => write(path, text)).then(() => (written = path))
  await it.answer(HIGHER)
  assert.equal(written, undefined)
  await it.answer({}, { status: 429 })
  assert.match(it.files[written], /"status":429/)
})

test('the same again within a minute is not told, a change is', async () => {
  const it = claudeCode()
  await it.answer()
  it.now += 59_000
  await it.answer()
  assert.equal(names(it).length, 1)
  it.now += 1_000
  await it.answer()
  await it.answer(HIGHER)
  await it.answer({}, { model: 'claude-opus-5-5' })
  assert.deepEqual(names(it), [FIRST, '283-11111111-claude-haiku-5-5.json', '283-11111111-claude-opus-5-5.json'])
  await it.answer({}, { status: 429 })
  assert.match(it.files[`${INBOX}283-11111111-claude-haiku-5-5.json`], /"status":429/)
})

test('whose a session is cannot be written over', async () => {
  const it = claudeCode()
  const own = async (change, session) => {
    it.now += 1
    it.session = session
    const before = names(it).length
    await it.answer(change)
    return names(it).length > before && names(it).at(-1) === `${session ?? SESSION}-${it.now}.json`
  }
  const globex = { 'anthropic-organization-id': 'globex/../1' }
  assert.ok(await own({}))
  assert.ok(await own(globex))
  // Back again, and a session begun in the same window.
  assert.ok(await own({ ...HIGHER }))
  assert.ok(await own({}, 'another'))
  // The same account goes on.
  assert.ok(!(await own({}, 'another')))
})

test('nobody reads, and the inbox stops growing', async () => {
  const it = claudeCode()
  it.others = 2_000
  for (let day = 0; day < 3; day++) {
    for (let n = 0; n < 2_000; n++) {
      it.session = `session-${day}-${n}`
      it.now = AT + day * 86_400_000 + n * 43_200
      await it.answer()
    }
  }
  assert.ok(names(it).length <= 289, `${names(it).length}`)
})

test('without Pacer, room or limits it does nothing and says nothing', async () => {
  const none = claudeCode({ inbox: false })
  await none.answer()
  assert.deepEqual(none.files, {})

  const full = claudeCode()
  full.full = true
  await full.answer()

  const other = claudeCode()
  for (const value of [{ headers: {} }, { headers: undefined }, { headers: null }]) await other.answer({}, value)
  assert.deepEqual(other.files, {})
})

test('nothing of the conversation or the address is sent', async () => {
  const it = claudeCode()
  await it.answer()
  assert.doesNotMatch(Object.values(it.files).join(''), /secret|example|request-id/)
})

test('the folder is where Pacer has it', async () => {
  const usual = '/h/.local/share/pacer'
  const onMac = '/h/Library/Application Support/pacer-core'
  for (const [env, folder] of [
    [{ PACER_DATA_DIR: '/own', XDG_DATA_HOME: '/x', HOME: '/h' }, '/own'],
    [{ PACER_DATA_DIR: '', XDG_DATA_HOME: '/x', HOME: '/h' }, '/x/pacer'],
    [{ XDG_DATA_HOME: 'x', HOME: '/h' }, usual],
    [{ PACER_DATA_DIR: '.pacer', XDG_DATA_HOME: '/x', HOME: '/h' }, '/x/pacer'],
    [{ HOME: '/h' }, usual],
    [{ HOME: '/h' }, onMac],
  ]) {
    const it = claudeCode()
    it.env = env
    it.$.fs.exists = async path => path === `${folder}/inbox`
    await it.answer()
    assert.deepEqual(Object.keys(it.files), [`${folder}/inbox/plugin-${FIRST}`])
  }
})

test('where the answers are kept from it, it tells what every plugin may know', async () => {
  const it = claudeCode()
  await it.measure()
  // Written when the event is over: nothing else keeps a `claude -p` from ending.
  const [[path, text]] = Object.entries(it.files)
  assert.match(path, /^\/data\/inbox\/usage-\d+-\d+\.json$/)
  assert.equal(text, USAGE)
  assert.equal(it.waited.length, 0)
})

test('the limits that a session asks for as it starts are no answer that was kept', async () => {
  const it = claudeCode()
  it.isIdle = true
  await it.measure(undefined, ['rateLimits', 'cost'])
  assert.deepEqual(it.files, {})
  it.ask()
  await it.measure()
  assert.equal(Object.keys(it.files).length, 1)
})

test('an answer that was heard is not told a second time', async () => {
  const it = claudeCode()
  for (let hour = 0; hour < 3; hour++) {
    it.now = AT + hour * HOUR_MS
    await it.answer()
    // A long answer is measured when all of it is there.
    it.now += 50 * 60_000
    await it.measure()
  }
  assert.ok(Object.keys(it.files).every(path => path.startsWith(INBOX)))
  // Somebody signed in to an organization's account in the running session.
  it.now += HOUR_MS
  await it.measure()
  assert.match(Object.keys(it.files).at(-1), /\/usage-/)

  // The same where the clock was set back since.
  const other = claudeCode()
  await other.answer()
  other.now -= 3 * HOUR_MS
  await other.measure()
  assert.match(Object.keys(other.files).at(-1), /\/usage-/)
})

test('only what an answer brought is told, and the same only once a minute', async () => {
  const told = async (it, ...measured) => {
    it.files = {}
    await it.measure(...measured)
    return Object.keys(it.files).length === 1
  }
  const [level] = JSON.parse(USAGE).usage
  const at = percentUsed => [{ ...level, percentUsed }]
  const it = claudeCode()
  // Before the first answer, and when something else changed.
  for (const none of [null, []]) assert.ok(!(await told(it, none)))
  assert.ok(!(await told(it, at(41), ['context'])))
  assert.ok(!(await told(it, at(41), null)))
  assert.ok(await told(it, at(42), ['rateLimits']))
  it.now += 59_000
  assert.ok(!(await told(it, at(42))))
  it.now += 1_000
  assert.ok(await told(it, at(42)))
  // Other sessions do not write over this one's, as a rule, and their names come round again.
  const all = claudeCode()
  for (let n = 0; n < 5_000; n++) {
    all.session = `${n}-session`
    all.now = AT + n * 60_000
    await all.measure()
  }
  assert.ok(Object.keys(all.files).length <= 12 * 64)
  assert.ok(Object.keys(all.files).length > 600)
})

test('without Pacer or room it keeps quiet about that too', async () => {
  const none = claudeCode({ inbox: false })
  await none.measure()
  assert.deepEqual(none.files, {})
  const full = claudeCode()
  full.full = true
  await full.measure()
})
