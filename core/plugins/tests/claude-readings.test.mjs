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
  let hook
  register((event, handler) => {
    assert.equal(event, 'http.fetch')
    hook = handler
  })
  const headers = { date: 'x', 'request-id': 'r', 'anthropic-organization-id': ACCOUNT }
  for (const name in LIMITS) headers[`anthropic-ratelimit-${name}`] = LIMITS[name]
  /** One answer, and everything that was started for it. */
  it.answer = async (change = {}, value = {}) => {
    const answer = { value: { status: 200, headers: { ...headers, ...change }, ...value } }
    const body = `{"model":"${value.model ?? MODEL}","messages":[{"content":"a secret"}]}`
    assert.equal(await hook(it.$, { url: 'https://example.com', init: { body } }, async () => answer), answer)
    await new Promise(done => setImmediate(done))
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
