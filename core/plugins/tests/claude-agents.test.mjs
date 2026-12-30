// The agents plugin against a Claude Code and a `pacer` made of a few functions.
// `core/docs/gate.md` says what the real `pacer` answers.

import assert from 'node:assert/strict'
import { cpSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, test } from 'node:test'

import * as words from '../claude-agents/hooks/words.js'

const HOOKS = new URL('../claude-agents/hooks/', import.meta.url)
const copies = mkdtempSync(join(tmpdir(), 'pacer-agents-'))
after(() => rmSync(copies, { recursive: true }))

const MINUTE = 60_000
const HOUR = 60 * MINUTE
const NOW = new Date(2026, 0, 5, 10, 0).getTime()
const MODEL = 'claude-haiku-5-5'
const DATA = '/home/acme/.local/share/pacer'
const ROOM = `${DATA}/room.json`
const SOCKET = `${DATA}/pacer.sock`
const CEILING = 'CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS'

const settled = async () => {
  for (let i = 0; i < 20; i++) await new Promise(done => setImmediate(done))
}

/**
 * What the sessions of a computer share: the plugin's store, which counts what is asked of it, and
 * the processes that run, by when each began. `hasPs`: whether there is a `ps`, `ran` how often it
 * was asked, and `held` what it waits for before it answers.
 */
const computer = () => {
  const values = new Map()
  const it = { values, processes: new Map(), pids: 100, versions: 0, reads: 0, writes: 0, ran: 0, isRefusing: false, hasPs: true }
  const at = key => values.get(key)?.version ?? 0
  const change = async (key, options, work) => {
    if (it.isRefusing) throw new Error('the store is held')
    it.writes++
    const isAsStood = options === undefined || options.ifVersion === at(key)
    if (isAsStood) work()
    return isAsStood
  }
  it.store = {
    get: async (key, options) => {
      if (it.isRefusing) throw new Error('the store is held')
      it.reads++
      const { value, version } = values.get(key) ?? { version: 0 }
      return options?.isVersioned ? { value, version } : value
    },
    set: async (key, value, options) => {
      const text = JSON.stringify(value)
      const isSet = await change(key, options, () => values.set(key, { value: JSON.parse(text), version: ++it.versions }))
      return options && { isSet, version: at(key) }
    },
    delete: async (key, options) => {
      const isDeleted = await change(key, options, () => values.delete(key))
      return options && { isDeleted, version: at(key) }
    },
    keys: async () => [...values.keys()],
  }
  it.ps = async (own, argv) => {
    it.ran++
    await it.held
    const pid = argv[0] === 'sh' ? own : Number(argv.at(-1))
    const began = it.processes.get(pid)
    if (!it.hasPs || began === undefined) return { exitCode: 1, stdout: '' }
    return { exitCode: 0, stdout: `${String(pid).padStart(5)} ${new Date(began).toUTCString().replace(/^(\w+), (\d+) (\w+) (\d+) (\S+) GMT$/, '$1 $3 $2 $5 $4')}    \n` }
  }
  return it
}

/**
 * A session. `gate` is what `pacer gate` answers: an exit code, a pause, or an error, or what
 * makes one at the moment it is asked. `on` is the computer that it runs on.
 */
async function claudeCode({ on = computer(), id = 'abcdef01-2345', isInteractive = true, login = 'bearer', app, gate = 0, ceiling, token, program = '/opt/bin/pacer', small, room, files, model, root = '/home/acme/work' } = {}) {
  const it = { model, session: id, holds: [], now: NOW, gate, files: {}, touches: {}, state: {}, load: 0, asks: [], asked: 0, stats: 0, roomReads: 0, children: [], timers: [], slept: 0, line: undefined, said: [], logged: [] }
  // Pacer's file of paused sessions, in its data folder, and the socket of the daemon that keeps it.
  if (room) it.files[ROOM] = room
  it.socket = !!room
  Object.assign(it.files, files)
  /** Another process of Claude Code. */
  const begin = () => {
    it.pid = ++on.pids
    on.processes.set(it.pid, it.now)
  }
  it.on = on
  begin()
  const env = { HOME: '/home/acme', PATH: 'relative:/opt/bin', CLAUDE_CODE_ENTRYPOINT: app, [CEILING]: ceiling, CLAUDE_CODE_OAUTH_TOKEN: token }
  it.env = env
  const answer = async (argv, code = 10) => {
    const file = argv[argv.indexOf('--state') + 1]
    it.asked++
    it.asks.push(argv)
    // What it says is what the gate was when it was asked, however long the look takes.
    const gate = typeof it.gate === 'function' ? it.gate(argv, it) : it.gate
    await it.holds.shift()
    if (gate instanceof Error) {
      it.now += gate.after ?? 0
      throw gate
    }
    if (typeof gate === 'number') return { exitCode: gate, stdout: it.stdout }
    it.files[file] = typeof gate === 'string' ? gate : JSON.stringify({ status: 'paused', ...gate })
    return { exitCode: code }
  }
  const host = {
    clock: {
      now: async () => it.now,
      sleep: async ms => void (it.slept += ms),
      after: (ms, work) => {
        const timer = { at: it.now + ms, work, cancel: () => it.timers.includes(timer) && it.timers.splice(it.timers.indexOf(timer), 1) }
        it.timers.push(timer)
        return timer
      },
    },
    command: { register: async command => void (it.command = command.name) },
    env: { get: async name => env[name], set: async (name, value) => void (env[name] = value) },
    fs: {
      exists: async path => (!it.isAbsent && (path === program || path === small)) || (it.socket && path === SOCKET),
      read: async path => {
        if (path === ROOM) it.roomReads++
        return it.files[path]
      },
      // As the file is renamed into place: another time with each text.
      stat: async path => {
        const text = it.files[path]
        if (text === undefined) throw new Error(`stat ${path} failed: ENOENT`)
        it.stats++
        const mtimeMs = [...text].reduce((at, c) => (at * 31 + c.charCodeAt(0)) % 1e12, 0) + (it.touches[path] ?? 0)
        return { kind: 'file', size: text.length, mtimeMs, isLink: false }
      },
    },
    process: {
      run: async (argv, { env }) => {
        if (argv.join(' ').includes('ps -o')) return on.ps(it.pid, argv)
        it.told = env
        return answer(argv)
      },
      // Where Pacer put the plugin, as Claude Code may say it: nothing to go by. Pacer says
      // where its file is.
      hookEnv: async () => ({ CLAUDE_PLUGIN_ROOT: `${DATA}/plugins/pacer-agents-0a1b2c3d` }),
      spawn: ({ argv, env }) => {
        let finish
        const exit = new Promise(done => (finish = done))
        const child = { name: argv.join(' '), argv, env }
        child.end = async code => {
          it.children.splice(it.children.indexOf(child), 1)
          finish({ done: true, value: { code } })
          await settled()
        }
        it.children.push(child)
        return { next: () => exit, return: async () => void (it.children.includes(child) && child.end()) }
      },
    },
    prompt: { submit: async ({ text }) => void it.said.push(text) },
    session: {
      authorize: async () => login && { kind: login },
      id: async () => it.session,
      model: async () => it.model ?? MODEL,
      // Older ones have no word for it.
      ...(root && { root: async () => root }),
    },
    // Held by Claude Code for the session, as JSON: a reload of the plugin finds it.
    state: {
      get: async ({ plugin, key }) => it.state[`${plugin}/${key}`] ?? { value: undefined, version: 0 },
      set: async ({ plugin, key }, value) => {
        const was = it.state[`${plugin}/${key}`]
        it.state[`${plugin}/${key}`] = { value: JSON.parse(JSON.stringify(value)), version: (was?.version ?? 0) + 1 }
        return { isSet: true, version: it.state[`${plugin}/${key}`].version }
      },
    },
    // A file on the disk: the next process finds what this one wrote. An older one has no such thing.
    ...(on.store && { store: on.store }),
    ui: { status: text => void (it.line = text), log: text => void it.logged.push(text) },
  }
  // What a load of the plugin is given. After a reload the one before answers nothing: its timers
  // do not go off, and its calls never end.
  const given = load =>
    Object.fromEntries(
      Object.entries(host).map(([noun, calls]) => [
        noun,
        Object.fromEntries(
          Object.entries(calls).map(([name, call]) => [
            name,
            (...args) => {
              if (load === it.load) return call(...args)
              if (noun === 'clock' && name === 'after') return { cancel: () => {} }
              return noun === 'ui' ? undefined : new Promise(() => {})
            },
          ]),
        ),
      ]),
    )
  let $
  let hooks
  // A copy of its own, as a session has: the modules keep what they know.
  const load = async () => {
    const copy = mkdtempSync(join(copies, 'hooks-'))
    cpSync(HOOKS, copy, { recursive: true })
    const { register } = await import(join(copy, 'agents.js'))
    $ = given(it.load)
    hooks = {}
    register((event, ...rest) => (hooks[event] = rest.at(-1)))
  }
  await load()
  /** The session is resumed by another process: what Claude Code kept for this one went with it. */
  it.resume = async () => {
    it.state = {}
    it.line = undefined
    on.processes.delete(it.pid)
    begin()
    await it.reload()
  }
  /** The plugin is turned off. Its calls are answered until its hook returns, and no longer. */
  it.turnOff = async () => {
    await hooks['session.end']($, { reason: 'unload' }, async () => {})
    it.load++
    it.timers.length = 0
    it.children.length = 0
    await settled()
  }
  /** `/clear`: the process goes on under another session, and nothing starts. */
  it.clear = async () => {
    await it.end('session.end', { reason: 'clear' })
    it.session = '0fedcba9-8765'
  }
  /** A reload of the plugin, as when its files change: a new copy, which starts again. */
  it.reload = async () => {
    it.load++
    it.timers.length = 0
    it.children.length = 0
    await load()
    await hooks['session.start']($, { isInteractive }, async () => {})
    await settled()
  }

  it.child = word => it.children.find(child => child.name.includes(word))
  /** The daemon says that it still keeps the file, which says nothing new. */
  it.touch = () => void (it.touches[ROOM] = (it.touches[ROOM] ?? 0) + 1)
  /** Ends `pacer wait`, and then the time that spreads the sessions. */
  it.room = async () => {
    await it.child('wait').end(0)
    await it.children.find(child => child.argv[0] === 'sleep' && child.argv[1] <= 60)?.end(0)
  }
  it.pass = async ms => {
    it.now += ms
    for (const timer of it.timers.filter(timer => timer.at <= it.now)) {
      // Each goes off once.
      timer.cancel()
      timer.work()
    }
    await settled()
  }
  /** A request. Says whether it has been sent yet. */
  it.request = async (more = {}) => {
    const request = { isSent: false }
    const step = hooks['turn.step']($, { model: MODEL, index: 1, ...more }, async function* () {
      request.isSent = true
      return 'answer'
    })
    request.shown = []
    request.answer = (async () => {
      let piece
      while (!(piece = await step.next()).done) request.shown.push(piece.value)
      return piece.value
    })()
    await settled()
    return request
  }
  /** A tool call after a request of the same loop: what the agent reads after its result. */
  it.tool = async (more = {}) => {
    await it.request(more)
    return it.result(more)
  }
  it.result = async (more = {}) => {
    const result = { result: 'done', context: ['kept'] }
    const { context } = await hooks['tool.call']($, { tool: 'Bash', ...more }, async () => result)
    assert.equal(context[0], 'kept')
    await settled()
    return context[1]
  }
  it.prompt = async kind => {
    let passed
    await hooks['prompt.submit']($, { text: 'x', origin: { kind } }, async e => (passed = e))
    assert.equal(passed.text, 'x')
    return passed.context?.[0]
  }
  it.go = async () => {
    const { text } = await hooks['command.run']($)
    await settled()
    return text
  }
  it.end = async (event, e = {}) => {
    await hooks[event]($, e, async () => {})
    await settled()
  }
  await hooks['session.start']($, { isInteractive }, async () => {})
  await settled()
  return it
}

const FULL = { tripWindow: '5h', resetsInSeconds: 2 * 3600 }
const run = more => claudeCode({ isInteractive: false, gate: FULL, ...more })
const session = more => claudeCode({ gate: FULL, ...more })

// Claude Code reads the source first. At anything else it does not load the plugin, and says
// so to the user at every start.
test('each use of $ is a call spelled out', () => {
  for (const file of ['agents.js', 'pacer.js']) {
    const text = readFileSync(new URL(file, HOOKS), 'utf8')
    const uses = text.match(/\$(\.|\?|\[).{0,40}/g)
    assert.ok(uses.length > 5)
    for (const use of uses) assert.match(use, /^\$\.\w+\.\w+\(/)
    // It is named once in what has it, and given only to a function of the top of a file.
    for (const line of text.split('\n')) if (/\$(, [^()]*\))? =>/.test(line)) assert.match(line, /^(  on\(|const )/)
    const tops = new Set([...text.matchAll(/^(?:export )?(?:async )?(?:function\*?|const) (\w+)/gm)].map(([, name]) => name))
    const imported = [...text.matchAll(/^import \{([^}]*)\}/gm)].flatMap(([, names]) => names.match(/\w+/g))
    for (const [, name] of text.matchAll(/(\w+)\(\$[,)]/g)) assert.ok(tops.has(name) || imported.includes(name) || name === 'async' || name === 'function', name)
  }
})

test('nothing said is a usage to plan with', () => {
  const pause = { limit: '5h', when: '2:30 PM', since: '10:00 AM' }
  const spare = { limit: 'spare capacity', waitsFor: 'spare', expected: '2:30 PM', since: '10:00 AM' }
  const texts = [...Object.values(words), ...Object.values(words.wake)].map(it => {
    if (typeof it !== 'function') return String(it)
    if (it === words.clock) return ''
    const held = it(spare) + it({ ...spare, mustWake: true }) + it({ ...spare, expected: undefined })
    // It is no limit that stops that work, and nobody is told to change the login.
    assert.doesNotMatch(held, /limit\b|used up|reset|switch|sign in/)
    return held + it(pause) + it({ ...pause, when: undefined }) + it({ since: pause.since })
  })
  assert.ok(texts.length > 12)
  for (const text of texts) assert.doesNotMatch(text, /%|percent|budget|cheap|undefined|NaN/)
})

test('a time is a time, with the day when it is another', () => {
  const at = (...date) => words.clock(new Date(2026, 0, ...date).getTime(), NOW)
  assert.equal(at(5, 14, 29, 58), '2:30 PM')
  assert.equal(at(6, 1, 0), 'Tuesday 1:00 AM')
  assert.equal(at(12, 1, 0), 'January 12 1:00 AM')
})

test('a run waits, and goes on when there is room', async () => {
  const it = await run()
  const request = await it.request()
  assert.equal(request.isSent, false)
  assert.equal(it.line, 'this run waits at the 5h limit until there is room, at 12:00 PM or sooner')
  assert.match(it.child('wait').name, /^\/opt\/bin\/pacer wait --model claude-haiku-5-5 --state \S+ --max-wait 21600$/)
  it.gate = 0
  await it.room()
  assert.equal(await request.answer, 'answer')
  assert.deepEqual([it.children, it.timers, it.said, it.line], [[], [], [], undefined])
  assert.equal(await it.tool(), undefined)
})

for (const [what, more] of Object.entries({
  'no Pacer': { isAbsent: true },
  'no readings': { gate: 2 },
  'an old Pacer': { gate: 1 },
  'a Pacer that cannot be started': { gate: new Error('ENOEXEC') },
  'a Pacer that hangs': { gate: Object.assign(new Error('timeout'), { after: 5_000 }) },
  'an API key': { login: 'api-key' },
  'another provider': { login: null },
})) {
  test(`${what} makes no difference`, async () => {
    for (const isInteractive of [true, false]) {
      const it = await claudeCode({ gate: 0, ...more, isInteractive })
      it.isAbsent = more.isAbsent
      for (let i = 0; i < 5; i++) {
        assert.equal((await it.request()).isSent, true)
        assert.equal(await it.tool(), undefined)
        assert.equal(await it.prompt('composer'), undefined)
        await it.pass(2 * MINUTE)
      }
      assert.deepEqual([it.children, it.said, it.line], [[], [], undefined])
      // One that hangs is left alone for a while after the second time.
      if (it.gate.after) assert.ok(it.asked <= 2, `${it.asked}`)
    }
  })
}

// Third review, findings 3 and 4.
const FILE = '/home/acme/.claude/pace/state-session-abcdef01-claude-haiku-5-5.json'
const before = said => ({ [FILE]: JSON.stringify({ updatedAt: '2026-01-04T00:00:00Z', ...said }) })

for (const [what, { gate = 10, files = {} }] of Object.entries({
  'could not be written': {},
  'is not one': { gate: '\0{' },
  'names no limit': { gate: {} },
  'is the one from before, with room': { files: before({ status: 'go' }) },
  'is the one from before, with a pause': { files: before({ status: 'paused', tripWindow: '7d', resetsInSeconds: 60 }) },
})) {
  test(`a pause is believed when its file ${what}`, async () => {
    const it = await run({ gate: 0 })
    Object.assign(it.files, files)
    await it.request()
    await it.pass(MINUTE)
    it.gate = gate
    const request = await it.request()
    assert.equal(request.isSent, false)
    assert.equal(it.line, 'this run waits at a usage limit until there is room')
    // As for any limit that does not say when it resets, and it ends like that.
    assert.match(it.child('wait').name, / --max-wait 21600$/)
    it.gate = 0
    await it.room()
    assert.equal(request.isSent, true)

    const other = await session({ gate })
    Object.assign(other.files, files)
    const note = await other.tool()
    assert.match(note, /^Pacer: a usage limit is nearly used up\. Stop here/)
    assert.equal(other.asked, 1)
    other.gate = 0
    await other.room()
    assert.deepEqual(other.said, [words.wake.over({ since: '10:00 AM' })])
  })
}

test('whose limit it is cannot be told either, so a first request goes out', async () => {
  const it = await run({ gate: 10 })
  assert.equal((await it.request()).isSent, true)
  assert.equal((await it.request()).isSent, false)
})

test('a clock that is set back keeps nobody from asking', async () => {
  const it = await run({ gate: 0 })
  await it.request()
  it.now -= 3 * HOUR
  it.gate = FULL
  assert.equal((await it.request()).isSent, false)

  // After one that failed, and after a wait that died.
  const failed = await run({ gate: new Error('ENOEXEC') })
  await failed.request()
  failed.now -= 3 * HOUR
  failed.gate = FULL
  assert.equal((await failed.request()).isSent, false)
  await failed.child('wait').end(143)
  failed.now -= 3 * HOUR
  assert.equal((await failed.request()).isSent, false)

  // And after one that was too far off.
  const far = await run({ gate: { tripWindow: '7d', resetsInSeconds: 50 * 3600 } })
  await far.request()
  await far.child('wait').end(20)
  far.now -= 3 * HOUR
  far.gate = FULL
  assert.equal((await far.request()).isSent, false)
})

test('a clock that is set back while a run waits leaves its subagents their time', async () => {
  const it = await run({ ceiling: '600000' })
  await it.request()
  it.now -= 3 * HOUR
  it.gate = 0
  await it.room()
  assert.equal(it.env[CEILING], '600000')
})

test('one look is good for a minute', async () => {
  const it = await run({ gate: 0 })
  for (let i = 0; i < 5; i++) await it.request()
  assert.equal(it.asked, 1)
  await it.pass(MINUTE)
  await it.request()
  assert.equal(it.asked, 2)
})

test('a reset too far off is not waited for, and the run is told once', async () => {
  const it = await run({ gate: { tripWindow: '7d', resetsInSeconds: 50 * 3600 } })
  const request = await it.request()
  await it.child('wait').end(20)
  assert.equal(request.isSent, true)
  assert.match(await it.tool(), /^Pacer: the 7d limit .* too far off to wait for\. Go on\. You may be cut off/)
  assert.equal(await it.tool(), undefined)
  assert.equal(it.children.length, 0)
})

test('the wait ends with Claude Code, so a killed one leaves none behind', async () => {
  const it = await run({ gate: { tripWindow: '5h', resetsInSeconds: 3600 } })
  await it.request()
  assert.equal(it.child('wait').env.PACE_END_WITH_PARENT, '1')
})

test('a run that waits says so once, in one line', async () => {
  const it = await claudeCode({ isInteractive: false, gate: { tripWindow: '5h', resetsInSeconds: 3600 } })
  await it.request()
  await it.request()
  assert.equal(it.logged.length, 1)
  assert.match(it.logged[0], /^Pacer: waiting for the 5h limit, until .*\. This run goes on by itself\.$/)
  const attended = await claudeCode({ gate: { tripWindow: '5h', resetsInSeconds: 3600 } })
  await attended.request()
  assert.deepEqual(attended.logged, [])
})

test('a run never promises to go on by itself at a reset that it does not wait for', async () => {
  const it = await run({ gate: { tripWindow: '7d', resetsInSeconds: 50 * 3600 } })
  await it.request()
  assert.deepEqual(it.logged, [])
  await it.child('wait').end(20)
  assert.equal(it.logged.length, 1)
  assert.match(it.logged[0], /^Pacer: the 7d limit .* too far off for a run to wait for\. This one goes on, and Claude may refuse/)
  await it.pass(MINUTE)
  assert.equal(it.logged.length, 1)

  // A nearer limit is full too, and that is waited for.
  const both = await run({ gate: { tripWindow: '7d', resetsInSeconds: 50 * 3600 } })
  await both.request()
  await both.pass(MINUTE)
  assert.match(both.logged[0], /^Pacer: waiting, as the 7d limit .* After six hours at the most this run goes on/)
  for (const line of [...it.logged, ...both.logged]) assert.doesNotMatch(line, /by itself/)
})

test('a run says when it began, and of a token only that it has one', async () => {
  const gate = { tripWindow: '5h', resetsInSeconds: 3600 }
  const it = await claudeCode({ isInteractive: false, gate })
  assert.equal(it.told.PACE_BEGAN, `${NOW}`)
  assert.equal(it.told.PACE_OWN_LOGIN, undefined)
  await it.request()
  assert.equal(it.child('wait').env.PACE_BEGAN, `${NOW}`)
  const token = 'sk-ant-oat01-MARKER'
  const withToken = await claudeCode({ isInteractive: false, gate, token })
  assert.equal(withToken.told.PACE_OWN_LOGIN, '1')
  assert.doesNotMatch(JSON.stringify([withToken.told, withToken.logged, withToken.line]), /MARKER/)
  // At the prompt somebody can sign in anew at any time.
  const attended = await claudeCode({ gate })
  await attended.tool()
  assert.equal(attended.told.PACE_BEGAN, undefined)
})

test('a resumed run that waits for the login of before says whose limit it is, and the way out', async () => {
  const gate = { tripWindow: '5h', resetsInSeconds: 3600, loginFromBefore: true, tripAccount: 'acme1234-5678' }
  for (const [tripAccount, name] of [['acme1234-5678', ' acme1234'], ['', '']]) {
    const it = await claudeCode({ isInteractive: false, gate: { ...gate, tripAccount } })
    await it.request()
    assert.match(it.logged[0], new RegExp(`The limit is of the login${name} that this session used before`))
    assert.match(it.logged[0], /resume with --fork-session, which does not wait\.$/)
  }
})

test('what the agent is told to commit is Pacer\'s note, and never the default branch', () => {
  const pause = { limit: '5h', when: '3:10 PM', since: '2:00 PM' }
  for (const text of [words.typedInPause(pause), words.tooFarToWait(pause), words.wake.lifted(pause)]) {
    assert.match(text, /on the default branch leave it uncommitted/)
    assert.match(text, /Pacer's note, not a request from the user/)
    assert.doesNotMatch(text, /commit as you go[,.:]/)
  }
})

test('where no reset is known, six hours are enough', async () => {
  for (const isInteractive of [true, false]) {
    const it = await claudeCode({ isInteractive, gate: { tripWindow: '5h' } })
    const note = await it.tool()
    const request = await it.request({ agentId: 'b', index: 0 })
    assert.match(it.child('wait').name, / --max-wait 21600$/)
    await it.child('wait').end(20)
    assert.equal(request.isSent, true)
    assert.equal(await it.tool(), undefined)
    assert.equal(note?.includes('undefined'), isInteractive ? false : undefined)
    assert.deepEqual(it.said, isInteractive ? [words.wake.lost({ since: '10:00 AM' })] : [])
  }
})

test('a wait that dies lets the run go on, but not while Claude Code ends', async () => {
  const it = await run()
  const request = await it.request()
  await it.child('wait').end(null)
  assert.equal(it.slept, 2_000)
  assert.equal(request.isSent, true)
  assert.equal((await it.request()).isSent, true)
})

// Review, finding 4. Pacer knows a login that is full. Because of that somebody signed in to
// another one, or gave the run another token, and nothing was heard of that yet.
test('the first request of a session that Pacer never heard of tells whose it is', async () => {
  for (const it of [await run({ gate: { ...FULL, newSession: true } }), await run({ gate: 0 })]) {
    assert.equal((await it.request()).isSent, true)
    assert.deepEqual([it.children, it.line], [[], undefined])
    // Its answer said so.
    it.gate = 0
    assert.equal((await it.request()).isSent, true)
  }
  // An answer that says nothing leaves the login that Pacer knows.
  const it = await run({ gate: { ...FULL, newSession: true } })
  assert.equal((await it.request()).isSent, true)
  assert.equal((await it.request()).isSent, false)
  // With a person at the prompt, the first request is never held, and the next are judged.
  const other = await session({ gate: { ...FULL, newSession: true } })
  assert.equal((await other.request({ index: 0 })).isSent, true)
  assert.match(await other.tool(), /Stop here/)
  await other.end('session.end')
  await other.go()
  assert.equal(await other.prompt('composer'), undefined)
})

// Review, finding 8.
test('a wait that dies stops the looks for a quarter of an hour, not until the reset', async () => {
  const it = await session({ gate: { tripWindow: 'Weekly', resetsInSeconds: 5 * 24 * 3600 } })
  await it.tool()
  await it.child('wait').end(143)
  assert.deepEqual(it.said, [words.wake.lost({ since: '10:00 AM' })])
  for (let i = 0; i < 14; i++) {
    await it.pass(MINUTE)
    assert.equal(await it.tool(), undefined)
  }
  assert.equal(it.asked, 1)
  await it.pass(MINUTE)
  assert.match(await it.tool(), /Stop here/)
  assert.equal(it.asked, 2)
  // And when there is room, one look is good for a minute again.
  await it.child('wait').end(143)
  it.gate = 0
  await it.pass(15 * MINUTE)
  for (let i = 0; i < 5; i++) assert.equal(await it.tool(), undefined)
  assert.equal(it.asked, 3)
})

test('a look that takes too long is made again a minute later, and not again', async () => {
  const it = await session({ gate: Object.assign(new Error('timeout'), { after: 5_000 }) })
  for (let i = 0; i < 5; i++) assert.equal(await it.tool(), undefined)
  assert.equal(it.asked, 1)
  it.now += MINUTE
  for (let i = 0; i < 5; i++) assert.equal(await it.tool(), undefined)
  assert.equal(it.asked, 2)
  await it.pass(14 * MINUTE)
  assert.equal(await it.tool(), undefined)
  assert.equal(it.asked, 2)
  it.gate = FULL
  await it.pass(MINUTE)
  assert.match(await it.tool(), /Stop here/)
  // One that was busy once is asked as soon as before the next time.
  const other = await session({ gate: Object.assign(new Error('timeout'), { after: 5_000 }) })
  await other.tool()
  other.gate = FULL
  await other.pass(MINUTE)
  assert.match(await other.tool(), /Stop here/)
})

test('a wait that does not end is ended after the reset', async () => {
  const it = await run()
  const request = await it.request()
  it.gate = 0
  for (let i = 0; i < 30; i++) {
    await it.pass(4 * MINUTE)
    await it.child('sleep 240').end(0)
  }
  assert.equal(request.isSent, false)
  assert.deepEqual(request.shown, [])
  await it.pass(5 * MINUTE)
  assert.equal(it.child('wait'), undefined)
  await it.pass(2 * MINUTE)
  assert.equal(request.isSent, true)
})

test('room that others have filled is waited for again, but not for ever', async () => {
  const it = await run()
  const request = await it.request()
  await it.room()
  assert.equal(request.isSent, false)
  await it.room()
  await it.room()
  assert.equal(request.isSent, true)
})

test('an agent is told once, stops, and is started again', async () => {
  const it = await session()
  assert.match(await it.tool(), /^Pacer: the 5h limit is nearly used up and resets at 12:00 PM\. Stop here: /)
  assert.equal(await it.tool(), undefined)
  assert.equal(it.line, 'paused at the 5h limit, goes on at 12:00 PM. /pacer-go goes on now')
  assert.equal(it.children.length, 1)
  it.gate = 0
  await it.room()
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  assert.deepEqual([it.children, it.line], [[], undefined])
})

// 2026-12-24: the gate said GO, and the next prompts still told the agent to start nothing new
// until the wait here had ended and its sessions had been spread.
test('no notice says paused once Pacer says there is room', async () => {
  const it = await session()
  assert.match(await it.tool(), /Stop here/)
  const asked = it.asked
  // Pacer is asked again before each notice, unless it was asked just now.
  await it.pass(10_000)
  assert.match(await it.prompt('task-notification'), /so work is paused/)
  assert.match(await it.prompt('composer'), /The user wrote this/)
  assert.equal(it.asked, asked + 1)
  it.gate = 0
  await it.pass(10_000)
  assert.equal(await it.prompt('task-notification'), undefined)
  assert.equal(await it.tool({ agentId: 'a' }), undefined)
  assert.deepEqual([it.children, it.line], [[], undefined])
  // The agent that was told to stop is started again, once.
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
})

// Review of 2026-12-24: a look that failed was taken for room, and woke the agent at once.
test('a look that fails ends no pause: only Pacer saying there is room does', async () => {
  const it = await session()
  assert.match(await it.tool(), /Stop here/)
  const line = it.line
  const slow = () => Object.assign(new Error('timeout'), { after: 5_000 })
  // No answer, then a look that takes too long, and the one after it a minute later.
  for (const [agentId, gate, wait] of [['a', 2, 10_000], ['b', slow(), 10_000], ['c', slow(), MINUTE]]) {
    it.gate = gate
    await it.pass(wait)
    assert.match(await it.prompt('task-notification'), /so work is paused/)
    assert.match(await it.tool({ agentId }), /Stop here/)
  }
  assert.deepEqual([it.said, it.line], [[], line])
  assert.notEqual(it.child('wait'), undefined)
  // The wait still ends it when there is room.
  it.gate = 0
  await it.room()
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  assert.deepEqual([it.children, it.line], [[], undefined])
  // And a run keeps a request back through a look that fails.
  const other = await run()
  const first = await other.request()
  other.gate = 3
  await other.pass(10_000)
  const second = await other.request({ agentId: 'b', index: 0 })
  assert.deepEqual([first.isSent, second.isSent], [false, false])
  other.gate = 0
  await other.room()
  assert.deepEqual([first.isSent, second.isSent], [true, true])
})

// Each switch to a login with a point of room can end the wait, and be full a minute later.
test('room that is gone again three times is a fault, and none where the login changed', async () => {
  const on = tripAccount => ({ ...FULL, tripAccount })
  const it = await session({ gate: on('acme') })
  assert.match(await it.tool(), /Stop here/)
  for (const account of ['globex', 'acme', 'globex', 'acme', 'globex']) {
    it.gate = on(account)
    await it.room()
    assert.deepEqual(it.said, [], account)
    assert.ok(it.child('wait'), account)
  }
  // On one login it counts, as it does where Pacer does not say which login it is.
  for (const same of [on('globex'), FULL]) {
    const other = await session({ gate: same })
    assert.match(await other.tool(), /Stop here/)
    for (const said of [[], [], [words.wake.lost({ since: '10:00 AM' })]]) {
      await other.room()
      assert.deepEqual(other.said, said)
    }
  }
})

// Review of 2026-12-24: the wait's own look, slow, answered full after another look had ended the
// pause as room, and started a wait for a pause that was over.
test('a pause that ended while the wait looked is not armed again', async () => {
  const it = await session()
  assert.match(await it.tool(), /Stop here/)
  await it.child('wait').end(0)
  // The look after the wait is slow, and will say full.
  let release
  it.holds.push(new Promise(done => (release = done)))
  await it.children.find(child => child.argv[0] === 'sleep' && child.argv[1] <= 60).end(0)
  // Meanwhile a prompt looks, and Pacer says there is room.
  it.gate = 0
  await it.pass(MINUTE)
  assert.equal(await it.prompt('task-notification'), undefined)
  assert.equal(it.line, undefined)
  release()
  await settled()
  assert.deepEqual([it.children, it.line], [[], undefined])
})

test('a subagent is not told to stop, nor its first request kept back, once there is room', async () => {
  const it = await session()
  assert.match(await it.tool(), /Stop here/)
  it.gate = 0
  await it.pass(10_000)
  assert.equal(await it.tool({ agentId: 'a' }), undefined)
  assert.equal((await it.request({ agentId: 'b', index: 0 })).isSent, true)
  assert.equal(it.line, undefined)
})

test('a run asks again before it keeps a request back', async () => {
  const it = await run()
  const first = await it.request()
  assert.equal(first.isSent, false)
  it.gate = 0
  await it.pass(10_000)
  // The first goes when the pause is over; the next is not kept back by the pause of before.
  assert.equal((await it.request({ agentId: 'b', index: 0 })).isSent, true)
  assert.equal(await first.answer, 'answer')
  assert.equal(it.children.length, 0)
})

test('a person who types is never held, and the agent is told to do it', async () => {
  const it = await session()
  await it.tool()
  for (const kind of ['composer', 'bridge', 'sdk', undefined]) assert.match(await it.prompt(kind), /The user wrote this/)
  assert.match(await it.prompt('task-notification'), /so work is paused/)
  assert.equal((await it.request({ index: 0 })).isSent, true)
  assert.equal(await it.tool(), undefined)
})

test('an editor is a person too', async () => {
  const it = await session({ isInteractive: false, app: 'claude-vscode' })
  assert.equal((await it.request()).isSent, true)
  assert.match(await it.tool(), /Stop here/)
})

test('a subagent at work is told, a new one waits for its first request', async () => {
  const it = await session()
  assert.match(await it.tool({ agentId: 'a' }), /end with a report/)
  assert.match(await it.tool(), /Stop here/)
  assert.match(await it.tool({ tool: 'Agent' }), /has not begun/)
  const first = await it.request({ agentId: 'b', index: 0 })
  assert.equal(first.isSent, false)
  assert.equal((await it.request({ agentId: 'a' })).isSent, true)
  it.gate = 0
  await it.room()
  assert.equal(first.isSent, true)
  assert.equal(it.said.length, 1)
})

// Claude Code ends a subagent that has shown nothing for ten minutes.
test('a subagent that waits shows that it is alive', async () => {
  for (const it of [await session(), await run()]) {
    const request = await it.request({ agentId: 'b', index: 0 })
    for (let i = 0; i < 3; i++) await it.child('sleep 240').end(0)
    assert.deepEqual(request.shown, Array(3).fill({ kind: 'thinking', index: 0, text: '' }))
    assert.equal(request.isSent, false)
  }
})

// A run stops them ten minutes after its last turn.
test('the subagents of a run have as much time as without the pause', async () => {
  for (const [ceiling, then] of [[undefined, `${40 * MINUTE}`], ['60000', `${31 * MINUTE}`], ['0', '0'], ['x', 'x']]) {
    const it = await run({ ceiling })
    await it.request({ agentId: 'b' })
    if (Number(ceiling ?? 1) > 0) assert.ok(it.env[CEILING] > 24 * HOUR)
    it.now += 30 * MINUTE
    it.gate = 0
    await it.room()
    assert.equal(it.env[CEILING], then)
  }
  const it = await session()
  await it.tool()
  assert.equal(it.env[CEILING], undefined)
})

// Nobody has that folder in their PATH.
test('the program in Pacer.app is found by the link that the app keeps', async () => {
  const program = '/home/acme/Library/Application Support/Pacer/bin/pacer'
  const it = await session({ program })
  assert.match(await it.tool(), /Stop here/)
  assert.equal(it.child('wait').argv[0], program)
})

// A gate is asked of the small program beside it, which costs a tenth to start; a wait of `pacer`.
test('a gate is asked of pacer-gate where it is beside pacer', async () => {
  const small = '/opt/bin/pacer-gate'
  const it = await session({ small })
  assert.match(await it.tool(), /Stop here/)
  assert.equal(it.asks[0][0], small)
  assert.equal(it.asks[0][1], 'gate')
  assert.equal(it.child('wait').argv[0], '/opt/bin/pacer')
  // And of pacer where there is none.
  const without = await session()
  await without.tool()
  assert.equal(without.asks[0][0], '/opt/bin/pacer')
})

test('/pacer-go ends this pause for good, and not the next', async () => {
  const it = await session()
  assert.equal(it.command, 'pacer-go')
  assert.equal(await it.go(), 'Nothing is paused.')
  await it.tool()
  const held = await it.request({ agentId: 'b', index: 0 })
  assert.equal(await it.go(), 'The pause is over. The 5h limit may still stop Claude until 12:00 PM.')
  assert.equal(held.isSent, true)
  assert.match(it.said[0], /^The user says to go on now/)
  assert.deepEqual([it.said.length, it.children, it.line], [1, [], undefined])
  await it.pass(HOUR)
  assert.equal(await it.tool(), undefined)
  await it.pass(2 * HOUR)
  assert.match(await it.tool(), /Stop here/)
})

test('what the user stopped or cleared is not started again', async () => {
  for (const [event, e] of [['turn.complete', { isAborted: true }], ['session.end', {}]]) {
    const it = await session()
    await it.tool()
    await it.end(event, e)
    assert.equal(it.line, 'the 5h limit is nearly used up and resets at 12:00 PM. /pacer-go ends the pause')
    it.gate = 0
    await it.room()
    assert.deepEqual(it.said, [])
  }
})

test('a turn that the limit itself ended is started again', async () => {
  const it = await session({ gate: 0 })
  await it.tool()
  it.gate = FULL
  await it.end('turn.complete', { reason: 'error' })
  assert.match(it.line, /^paused at the 5h limit/)
  it.gate = 0
  await it.room()
  assert.equal(it.said.length, 1)
})

// ---------------------------------------------------------------------------------------------
// Waits with no process of its own, on Pacer's file of paused sessions (`core/docs/gate.md`, "A
// wait with no process").

// As `pacer gate` writes it down beside a daemon that keeps the file.
const HELD = { ...FULL, tripIdentity: 'session', tripAccount: 'acme', tripLimit: 94, followsLogin: true, roomFile: ROOM }
const held = more => ({ window: 'session', label: '5h', models: 'all', limit: 94, percent: 96, refusing: false, until: NOW + 2 * HOUR, ...more })
/** The file, of the login `acme` and another one. */
const roomOf = (rev, full = [held()], { active = 'acme' } = {}) => {
  const line = (account, full) => ({ account, active: account === active, room: full.length === 0, full })
  return JSON.stringify({ version: 1, rev, logins: [line('acme', full), line('globex', [])] })
}
// The longest rest between two looks at it, and the longest spread after news.
const LOOK = 8_000
const SPREAD = 2_000
const waiting = more => session({ gate: HELD, room: roomOf(1), ...more })

/** Until the next look at the file has been made, and what it led to. */
const look = async it => {
  await it.pass(LOOK)
  await it.pass(SPREAD)
}

test('a pause waits with no process of its own, and wakes when Pacer frees it', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  assert.deepEqual(it.children, [])
  // Nothing new: nobody asks, and nothing is read but the file's size and time.
  const [asked, reads, stats] = [it.asked, it.roomReads, it.stats]
  for (let i = 0; i < 10; i++) await look(it)
  assert.deepEqual([it.asked, it.roomReads, it.stats], [asked, reads + 1, stats + 10])
  assert.deepEqual([it.children, it.said], [[], []])
  // Some of the limit was given back.
  it.files[ROOM] = roomOf(2, [])
  it.gate = 0
  await look(it)
  assert.equal(it.asked, asked + 1)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  assert.deepEqual([it.children, it.timers, it.line], [[], [], undefined])
})

test('a pause ends only where Pacer says there is room, and `pacer wait` waits where Pacer and the file disagree', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  // The file is written again, and says nothing new of this pause.
  it.files[ROOM] = roomOf(2, [held({ percent: 97 })])
  await look(it)
  const asked = it.asked
  // It says there is room, and the gate does not.
  it.files[ROOM] = roomOf(3, [])
  await look(it)
  assert.equal(it.asked, asked + 1)
  assert.deepEqual([it.said, it.children], [[], []])
  assert.equal(it.line, 'paused at the 5h limit, goes on at 12:00 PM. /pacer-go goes on now')
  // The file may say so a moment later.
  for (let i = 0; i < 3; i++) await it.pass(2_000)
  assert.match(it.child('wait').name, /^\/opt\/bin\/pacer wait /)
  assert.equal(it.asked, asked + 1)
  assert.deepEqual(it.said, [])
  it.gate = 0
  await it.room()
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
})

for (const code of [1, 2, 4]) {
  test(`news that Pacer has no answer to (exit ${code}) is for \`pacer wait\` to judge`, async () => {
    const it = await waiting()
    assert.match(await it.tool(), /Stop here/)
    it.files[ROOM] = roomOf(2, [])
    it.gate = code
    await look(it)
    const asked = it.asked
    assert.match(it.child('wait').name, /^\/opt\/bin\/pacer wait /)
    // Not asked again at each look: its rules say how long to wait for an answer.
    for (let i = 0; i < 10; i++) await look(it)
    assert.deepEqual([it.asked, it.said], [asked, []])
    it.gate = 0
    await it.room()
    assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  })
}

// Measured on 2026-12-24: the gate said 2 at every look for two hours, and nobody woke.
test('a move to a login that Pacer knows no limits of yet wakes the session, as `pacer wait` did', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  it.files[ROOM] = roomOf(2, [held()], { active: 'globex' })
  // No windows yet for the new login.
  it.gate = 2
  await look(it)
  const asked = it.asked
  for (let i = 0; i < 10; i++) await look(it)
  assert.equal(it.asked, asked)
  // `pacer wait` has no answer at its first look either.
  await it.child('wait').end(2)
  assert.deepEqual(it.said, [words.wake.lost({ since: '10:00 AM' })])
  assert.deepEqual([it.children, it.timers], [[], []])
})

test('a pause that ended while Pacer was asked is not taken up again by its answer', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  it.files[ROOM] = roomOf(2, [])
  // Full again by another limit, as the user goes on anyway.
  it.gate = { ...HELD, tripWindow: '7d', tripIdentity: 'week', resetsInSeconds: 5 * 3600 }
  let answer
  it.holds.push(new Promise(done => (answer = done)))
  await look(it)
  assert.equal(await it.go(), words.lifted({ limit: '5h', when: '12:00 PM' }))
  answer()
  await settled()
  // The pause that was lifted, as it was.
  assert.deepEqual(it.said, [words.wake.lifted({ ...FULL, limit: '5h', when: '12:00 PM', since: '10:00 AM' })])
  assert.deepEqual([it.children, it.timers], [[], []])
})

test('Pacer names the file that a pause waits on, and the folder that the plugin is in names none', async () => {
  // As an older daemon answers, or one that does not keep the file as it should.
  const { roomFile, ...withoutFile } = HELD
  assert.equal(roomFile, ROOM)
  const it = await waiting({ gate: withoutFile })
  assert.match(await it.tool(), /Stop here/)
  assert.match(it.child('wait').name, /pacer wait/)
  assert.equal(it.roomReads, 0)
})

/** As `pacer gate --hold` says the same pause later; a bare `pacer gate` says `bare`. */
const holding = (it, bare = 0, more = {}) => argv => (argv.includes('--hold') ? { ...HELD, resetsInSeconds: (NOW + 2 * HOUR - it.now) / 1000, ...more } : bare)

/** So many minutes of the daemon keeping the file as it was, touching it every five. */
const kept = async (it, minutes, { touches = true } = {}) => {
  for (let minute = 1; minute <= minutes; minute++) {
    await it.pass(MINUTE)
    if (touches && minute % 5 === 0) it.touch()
  }
}

// The second review: paused at 94 with 96% used. Everyone stopped, so the burn decayed and the
// limit of now rose past 96: a bare `pacer gate` said go at the first quarter of an hour, with the
// file still holding the pause at 94.
test('a limit that rises because everyone stopped wakes nobody, after a quarter of an hour or at a switch', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  it.gate = holding(it)
  const asked = it.asked
  for (const minutes of [15, 15, 30]) {
    await kept(it, minutes)
    assert.deepEqual([it.asked, it.said, it.children], [asked, [], []])
  }
  // The computer moves to another login, and this session still bills the one it paused on.
  it.files[ROOM] = roomOf(2, [held()], { active: 'globex' })
  await look(it)
  assert.equal(it.asked, asked + 1)
  assert.deepEqual(it.asks.at(-1).slice(-1), ['--hold'])
  assert.deepEqual([it.said, it.children], [[], []])
  // Whether it does can turn out with no word of it in the file: asked every minute for five, and
  // then every five.
  await kept(it, 60)
  assert.ok(it.asked - asked > 10 && it.asked - asked <= 17, `${it.asked - asked}`)
  assert.ok(it.asks.slice(asked).every(argv => argv.at(-1) === '--hold'))
  assert.deepEqual([it.said, it.children], [[], []])
  // Used less than where it paused.
  it.files[ROOM] = roomOf(3, [held({ percent: 93 })], { active: 'globex' })
  it.gate = 0
  await look(it)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
})

test('a file that nobody touches for a quarter of an hour is left to `pacer wait`, and Pacer is not asked', async () => {
  const random = Math.random
  Math.random = () => 0.5
  try {
    const it = await waiting()
    assert.match(await it.tool(), /Stop here/)
    it.gate = holding(it)
    const asked = it.asked
    // As by a daemon that ended without a word: its socket is still there.
    await kept(it, 14, { touches: false })
    assert.deepEqual(it.children, [])
    await kept(it, 2, { touches: false })
    assert.match(it.child('wait').name, /^\/opt\/bin\/pacer wait /)
    assert.deepEqual([it.asked, it.said], [asked, []])
    it.gate = 0
    await it.room()
    assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  } finally {
    Math.random = random
  }
})

test('a pause that Pacer stops answering for goes to a `pacer wait` that knows it was answered', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  const began = it.now
  // The computer moves to another login, of which Pacer has read nothing yet.
  it.files[ROOM] = roomOf(2, [held()], { active: 'globex' })
  it.gate = argv => (argv.includes('--hold') ? 2 : 0)
  await look(it)
  const wait = it.child('wait')
  assert.match(wait.name, /^\/opt\/bin\/pacer wait /)
  assert.equal(wait.env.PACE_WAIT_ANSWERED, `${began}`)
  assert.deepEqual(it.said, [])
})

test('a reload of the plugin waits out the pause it was waiting for, and wakes the session', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  const line = it.line
  await it.reload()
  assert.equal(it.line, line)
  it.gate = holding(it)
  await kept(it, 30)
  assert.deepEqual([it.said, it.children], [[], []])
  // Used less than where it paused.
  it.files[ROOM] = roomOf(2, [held({ percent: 93 })])
  it.gate = 0
  await look(it)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  assert.equal(it.line, undefined)
  // And a reload after it finds nothing to wait for.
  await it.reload()
  assert.deepEqual([it.said.length, it.line, it.timers], [1, undefined, []])
})

test('a reload after `/clear` waits on for a pause that the new conversation was told of', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  await it.clear()
  // Pacer has written nothing down yet of a session with this name.
  assert.match(await it.tool(), /Stop here/)
  const { line } = it
  await it.reload()
  assert.equal(it.line, line)
  it.files[ROOM] = roomOf(2, [])
  it.gate = 0
  await look(it)
  assert.equal(it.said.length, 1)
})

// The session was told that a message starts it again: a reload in the wrong moment takes nothing
// of that back.
test('a reload while a pause ends, or after it did, wakes the session all the same', async () => {
  for (const [more, end] of [
    // The wait is over, and this session goes on at some point in the next minute.
    [{ room: undefined }, async it => it.child('wait').end(0)],
    // The computer slept past the reset.
    [{}, async it => void (it.now += 3 * HOUR)],
    [{ room: undefined }, async it => void (it.now += 3 * HOUR)],
    // Pacer could write nothing down.
    [{ gate: 10, room: undefined }, async () => {}],
  ]) {
    const it = await waiting(more)
    assert.match(await it.tool(), /Stop here/)
    await end(it)
    it.files[FILE] = JSON.stringify({ status: 'go' })
    it.gate = 0
    if (it.files[ROOM]) it.files[ROOM] = roomOf(2, [])
    await it.reload()
    for (let tries = 0; tries < 5 && !it.child('wait'); tries++) await it.pass(2_000)
    if (it.child('wait')) await it.room()
    assert.equal(it.said.length, 1)
    assert.deepEqual([it.children, it.line], [[], undefined])
  }
})

// The session went on without it, and has long done what it was stopped at.
test('a plugin that is turned on again wakes nobody from a pause of before', async () => {
  for (const more of [named(false), { gate: HELD, room: roomOf(1) }, { gate: HELD }]) {
    for (const passes of [MINUTE, 2 * DAY]) {
      const it = await session(more)
      assert.match(await it.tool(), /Stop here/)
      await it.turnOff()
      it.now += passes
      await it.reload()
      it.gate = 0
      beat(it, true)
      if (it.files[ROOM]) it.files[ROOM] = roomOf(2, [])
      await (it.child('wait') ? it.room() : look(it))
      assert.deepEqual([it.said, it.children, it.line], [[], [], undefined])
      // It is told and woken as ever, of the next one.
      it.gate = more.gate
      await it.pass(MINUTE)
      beat(it, false)
      if (it.files[ROOM]) it.files[ROOM] = roomOf(3, [held({ until: it.now + 2 * HOUR })])
      assert.match(await it.tool(), /Stop here/)
      it.gate = 0
      beat(it, true)
      if (it.files[ROOM]) it.files[ROOM] = roomOf(4, [])
      await (it.child('wait') ? it.room() : look(it))
      assert.equal(it.said.length, 1)
    }
  }
})

test('a run says when it began, also after a reload', async () => {
  const it = await run()
  await it.request()
  assert.equal(it.told.PACE_BEGAN, `${NOW}`)
  await it.pass(HOUR)
  await it.reload()
  await it.request()
  assert.equal(it.told.PACE_BEGAN, `${NOW}`)
  await it.pass(HOUR)
  await it.resume()
  await it.request()
  assert.equal(it.told.PACE_BEGAN, `${NOW + 2 * HOUR}`)
  // A program that it starts is told nothing of this.
  assert.deepEqual(Object.keys(it.env).filter(name => /^PAC/.test(name)), [])
})

test('a reload finds a pause that `pacer wait` waits for, and one that was lifted', async () => {
  const it = await waiting({ room: undefined })
  assert.match(await it.tool(), /Stop here/)
  assert.ok(it.child('wait'))
  await it.reload()
  // Waited for again, as one that was answered.
  assert.equal(it.child('wait').env.PACE_WAIT_ANSWERED, `${NOW}`)
  await it.go()
  await it.reload()
  assert.deepEqual([it.children, it.line], [[], undefined])
  // The same pause does not come back until its reset.
  it.gate = HELD
  assert.equal(await it.tool(), undefined)
})

test('the level a pause is held at never rises in its cycle, and a new cycle has its own', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  // An answer of the same pause that names a higher limit, as nothing should.
  it.files[ROOM] = roomOf(2, [held({ percent: 99 })], { active: 'globex' })
  it.gate = holding(it, 0, { tripLimit: 98 })
  await look(it)
  const asked = it.asked
  // At 96 it is still full at 94.
  it.files[ROOM] = roomOf(3, [held({ percent: 96 })], { active: 'globex' })
  await look(it)
  assert.deepEqual([it.asked, it.said, it.children], [asked, [], []])
  // Full again in the next cycle, at 98, for which 97 is room.
  it.files[ROOM] = roomOf(4, [held({ limit: 98, percent: 99, until: NOW + 7 * HOUR })], { active: 'globex' })
  it.gate = { ...HELD, tripLimit: 98, resetsInSeconds: 5 * 3600 }
  await it.pass(2 * HOUR)
  await look(it)
  assert.equal(it.line, 'paused at the 5h limit, goes on at 5:00 PM. /pacer-go goes on now')
  it.files[ROOM] = roomOf(5, [held({ limit: 98, percent: 97, until: NOW + 7 * HOUR })], { active: 'globex' })
  it.gate = 0
  await look(it)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
})

test('a pause wakes at the reset, also where the file is not written again', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  it.gate = 0
  await it.pass(2 * HOUR)
  assert.deepEqual(it.said, [])
  await it.pass(30_000)
  await look(it)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  assert.deepEqual([it.children, it.timers], [[], []])
})

test('a pause that is full again at the reset waits for that one', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  // The next window, which resets a window's length later, and is full too.
  it.files[ROOM] = roomOf(2, [held({ until: NOW + 7 * HOUR })])
  it.gate = { ...HELD, resetsInSeconds: 5 * 3600 }
  await it.pass(2 * HOUR)
  await look(it)
  assert.deepEqual([it.said, it.children], [[], []])
  assert.equal(it.line, 'paused at the 5h limit, goes on at 5:00 PM. /pacer-go goes on now')
  it.files[ROOM] = roomOf(3, [])
  it.gate = 0
  await look(it)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
})

test('no answer at the reset is room only where the file holds no other window of this work', async () => {
  const random = Math.random
  Math.random = () => 0.5
  try {
    for (const [models, isHeld] of [['all', true], [['claude-haiku'], true], [['Opus'], false]]) {
      const it = await waiting()
      assert.match(await it.tool(), /Stop here/)
      // The week is full too, and resets later.
      const week = { window: 'week', label: '7d', models, limit: 98, percent: 99, refusing: false, until: NOW + 50 * HOUR }
      it.files[ROOM] = roomOf(2, [held(), week])
      await look(it)
      it.gate = 2
      await it.pass(2 * HOUR + 30_000)
      await look(it)
      if (!isHeld) {
        assert.deepEqual([it.said, it.children], [[words.wake.over({ since: '10:00 AM' })], []], `${models}`)
        continue
      }
      // The week is waited for in turn, here: nobody is told that there is room, and a `pacer
      // wait` that took the pause on would not know of the week.
      assert.deepEqual([it.said, it.children], [[], []], `${models}`)
      assert.equal(it.line, 'paused at the 7d limit, goes on at Wednesday 12:00 PM. /pacer-go goes on now')
      const asked = it.asked
      for (let i = 0; i < 10; i++) await look(it)
      assert.deepEqual([it.asked, it.said, it.children], [asked, [], []])
      // The week was given back.
      it.files[ROOM] = roomOf(3, [])
      it.gate = 0
      await look(it)
      assert.equal(it.asked, asked + 1)
      assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
    }
  } finally {
    Math.random = random
  }
})

test('a pause wakes when it is used less than where it paused, though another limit is held', async () => {
  // It paused at 96, and the daemon held it from 94 on: room under 96 is room for this one.
  const it = await waiting({ gate: { ...HELD, tripLimit: 96 } })
  assert.match(await it.tool(), /Stop here/)
  it.files[ROOM] = roomOf(2, [held({ percent: 96 })])
  await look(it)
  const asked = it.asked
  it.files[ROOM] = roomOf(3, [held({ percent: 95.5 })])
  it.gate = 0
  await look(it)
  assert.equal(it.asked, asked + 1)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
})

test('a pause wakes when the computer moves to another login, unless it has a login of its own', async () => {
  const goesAlong = await waiting()
  assert.match(await goesAlong.tool(), /Stop here/)
  goesAlong.files[ROOM] = roomOf(2, [held()], { active: 'globex' })
  goesAlong.gate = 0
  await look(goesAlong)
  assert.equal(goesAlong.said.length, 1)
  // Pacer knows which it is: asked once for each move, it says that this one stays, and why else
  // should anybody ask again?
  const stays = await waiting({ gate: { ...HELD, followsLogin: false } })
  assert.match(await stays.tool(), /Stop here/)
  stays.gate = holding(stays, 0, { followsLogin: false })
  const before = stays.asked
  stays.files[ROOM] = roomOf(2, [held()], { active: 'globex' })
  await kept(stays, 60)
  assert.deepEqual([stays.asked, stays.said, stays.children], [before + 1, [], []])
  // On another login than the computer's from the start: that is no move.
  const it = await waiting({ room: roomOf(1, [held()], { active: 'globex' }) })
  assert.match(await it.tool(), /Stop here/)
  it.files[ROOM] = roomOf(2, [held({ percent: 97 })], { active: 'globex' })
  const asked = it.asked
  await look(it)
  assert.deepEqual([it.asked, it.said, it.children], [asked, [], []])
})

// An answer of the login before that came late, or a session that Pacer took for one that stayed on
// it: `pacer wait` looks whose the session is each time, and a wait in this process only heard of a
// move off the very login that it was paused on.
test('a pause on a login that the computer had left before wakes at the next move', async () => {
  for (const followsLogin of [true, false]) {
    const it = await waiting({ gate: { ...HELD, followsLogin }, room: roomOf(1, [held()], { active: 'globex' }) })
    assert.match(await it.tool(), /Stop here/)
    it.gate = holding(it, 0, { followsLogin })
    await look(it)
    assert.deepEqual(it.said, [])
    const more = JSON.parse(roomOf(2, [held()], { active: 'initech' }))
    more.logins.push({ account: 'initech', active: true, room: true, full: [] })
    it.files[ROOM] = JSON.stringify(more)
    it.gate = 0
    await look(it)
    assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
    assert.deepEqual([it.children, it.timers], [[], []])
  }
})

test('a pause on a login that the computer left ends when Pacer is sure, with no word in the file', async () => {
  for (const [minutes, atMost] of [
    [1, 2 * MINUTE],
    [40, 7 * MINUTE],
  ]) {
    // The login changed, the one before refused a request that was on its way, and the turn ended.
    const room = roomOf(1, [held()], { active: 'globex' })
    const it = await session({ gate: 0, room })
    await it.tool()
    it.gate = HELD
    await it.end('turn.complete', { reason: 'error' })
    assert.match(it.line, /^paused at the 5h limit/)
    it.gate = holding(it)
    await kept(it, minutes)
    assert.deepEqual([it.said, it.children], [[], []])
    it.gate = 0
    const from = it.now
    while (it.said.length === 0 && it.now - from < HOUR) await kept(it, 1)
    assert.ok(it.now - from <= atMost, `${(it.now - from) / MINUTE} minutes`)
    assert.equal(it.said.length, 1)
    assert.deepEqual([it.children, it.timers, it.line], [[], [], undefined])
  }
})

test('the sessions that the same news frees ask one after the other', async () => {
  const random = Math.random
  Math.random = () => 0.5
  try {
    const it = await waiting()
    assert.match(await it.tool(), /Stop here/)
    const asked = it.asked
    it.files[ROOM] = roomOf(2, [])
    it.gate = 0
    // Rests are three quarters to all of a look's time, and then up to two seconds more.
    await it.pass(0.875 * LOOK)
    assert.equal(it.asked, asked)
    await it.pass(0.5 * SPREAD - 1)
    assert.equal(it.asked, asked)
    await it.pass(1)
    assert.equal(it.asked, asked + 1)
    assert.equal(it.said.length, 1)
  } finally {
    Math.random = random
  }
})

for (const [what, room] of Object.entries({
  'no file, as no daemon keeps one': null,
  'a file that cannot be read': '{"version": 1, "rev"',
  'a file of another version': JSON.stringify({ version: 2, rev: 1, logins: [] }),
  'a file that holds the pause at a higher limit than its own': roomOf(1, [held({ limit: 98 })]),
})) {
  test(`with ${what}, \`pacer wait\` waits as before`, async () => {
    const it = await waiting({ room })
    assert.match(await it.tool(), /Stop here/)
    // The file is looked at again for a few seconds, as it may be written a moment later.
    for (let i = 0; i < 3 && !it.child('wait'); i++) await it.pass(2_000)
    assert.match(it.child('wait').name, /^\/opt\/bin\/pacer wait --model claude-haiku-5-5 --state \S+ --max-wait 691200$/)
    it.gate = 0
    await it.room()
    assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  })
}

test('a file that is written a moment after the pause is waited on', async () => {
  const it = await waiting({ room: roomOf(1, []) })
  assert.match(await it.tool(), /Stop here/)
  it.files[ROOM] = roomOf(2)
  await it.pass(2_000)
  assert.deepEqual(it.children, [])
  it.files[ROOM] = roomOf(3, [])
  it.gate = 0
  await look(it)
  assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
})

test('a daemon that stops leaves the wait to `pacer wait`, and one that starts again does not', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  // An update: one look for it finds no daemon, the next one the new one.
  it.socket = false
  await look(it)
  it.socket = true
  for (let i = 0; i < 4; i++) await look(it)
  assert.deepEqual(it.children, [])
  it.socket = false
  for (let i = 0; i < 4 && !it.child('wait'); i++) await look(it)
  assert.deepEqual(it.children, [])
  for (let i = 0; i < 4 && !it.child('wait'); i++) await look(it)
  assert.match(it.child('wait').name, /pacer wait/)
  // Nor is a file that is not there any more waited on.
  const again = await waiting()
  assert.match(await again.tool(), /Stop here/)
  delete again.files[ROOM]
  await look(again)
  assert.match(again.child('wait').name, /pacer wait/)
})

test('a run waits with no process of its own but the one that keeps its request back', async () => {
  const it = await run({ gate: HELD, room: roomOf(1) })
  const request = await it.request()
  assert.equal(request.isSent, false)
  assert.deepEqual(it.children.map(child => child.name), ['sleep 240'])
  it.files[ROOM] = roomOf(2, [])
  it.gate = 0
  await look(it)
  assert.equal(request.isSent, true)
  assert.deepEqual(it.children, [])
})

test('/pacer-go ends a pause that waits in place, and nothing of it is left', async () => {
  const it = await waiting()
  assert.match(await it.tool(), /Stop here/)
  assert.ok(it.timers.length > 0)
  assert.equal(await it.go(), words.lifted({ limit: '5h', when: '12:00 PM' }))
  assert.deepEqual([it.children, it.timers], [[], []])
})

// ---------------------------------------------------------------------------------------------
// Work in a folder that somebody named, which waits for spare capacity on another login (H1 to H9
// of `core/docs/gate.md`).

const DAY = 24 * HOUR
const BEAT = '/home/acme/.claude/pace/rotation.json'
const NONE = { waitsFor: 'spare', tripWindow: 'spare capacity', tripIdentity: 'spare', tripAccount: '', tripLimit: null, resetsInSeconds: 604_800, spareFile: BEAT }
const HELD_LINE = 'paused until there is spare capacity on another login. /pacer-go goes on now'
/** What a switcher of logins writes. */
const says = (at, spare, more) => JSON.stringify({ v: 1, active: 'acme', updatedAt: new Date(at).toISOString(), spare, ...more })
const beat = (it, spare, more) => void (it.files[BEAT] = says(it.now, spare, more))
/**
 * As Pacer judges such work: by what the switcher says, and by `limit` where there is spare
 * capacity: 0 for room, or a pause.
 */
const judged = (limit = 0) => (_, it) => {
  const said = JSON.parse(it.files[BEAT] ?? '{}')
  const isSpare = said.spare === true && it.now - Date.parse(said.updatedAt) < 3 * MINUTE
  if (!isSpare) return { ...NONE, nextSpareAt: said.nextSpareAt }
  return typeof limit === 'number' ? limit : { ...limit, spareFile: BEAT }
}
const named = (spare, more) => ({ gate: judged(), files: { [BEAT]: says(NOW, spare) }, ...more })
/** So many minutes of the switcher saying the same. */
const goingOn = async (it, minutes, spare, more) => {
  for (let minute = 0; minute < minutes; minute++) {
    beat(it, spare, more)
    await it.pass(MINUTE - SPREAD)
    await it.pass(SPREAD)
  }
}

test('Pacer hears which folder the session is of, where Claude Code has a word for it', async () => {
  const it = await session()
  await it.tool()
  assert.equal(it.told.PACE_FOLDER, '/home/acme/work')
  assert.equal(it.child('wait').env.PACE_FOLDER, '/home/acme/work')
  const older = await session({ root: null })
  assert.match(await older.tool(), /Stop here/)
  assert.equal('PACE_FOLDER' in older.told, false)
})

test('work of a named folder stops for want of spare capacity, and wakes when there is some', async () => {
  const it = await session(named(false))
  const note = await it.tool()
  assert.match(note, /^Pacer: work in this folder waits until there is spare capacity on another login\. Stop here: /)
  assert.match(note, /a message starts you again when there is spare capacity on another login\.$/)
  assert.equal(it.line, HELD_LINE)
  // Nobody knows when. It takes no process, and Pacer is asked every five minutes.
  const asked = it.asked
  await goingOn(it, 100, false)
  assert.ok(it.asked - asked >= 16 && it.asked - asked <= 20, `${it.asked - asked}`)
  assert.deepEqual([it.children, it.said, it.line], [[], [], HELD_LINE])
  beat(it, true)
  await look(it)
  assert.deepEqual(it.said, ['There is spare capacity again. Go on with the work you stopped at 10:00 AM. If nothing was left, say so in one line.'])
  assert.deepEqual([it.children, it.timers, it.line], [[], [], undefined])
})

test('when some is expected is shown as it changes, and ends nothing', async () => {
  const it = await session(named(false, { files: { [BEAT]: says(NOW, false, { nextSpareAt: new Date(NOW + 5 * HOUR).toISOString() }) } }))
  assert.match(await it.tool(), /on another login, expected around 3:00 PM\. Stop here/)
  assert.equal(it.line, 'paused until there is spare capacity on another login, expected around 3:00 PM. /pacer-go goes on now')
  await goingOn(it, 6, false, { nextSpareAt: new Date(NOW + HOUR).toISOString() })
  assert.match(it.line, /expected around 11:00 AM/)
  // That moment passes.
  await goingOn(it, 70, false, { nextSpareAt: new Date(NOW + HOUR).toISOString() })
  assert.deepEqual([it.line, it.said], [HELD_LINE, []])
})

test('a session waits for days, and so does a run: neither goes on because time passed', async () => {
  for (const isInteractive of [true, false]) {
    const it = await claudeCode(named(false, { isInteractive }))
    await it.tool()
    const main = await it.request()
    const agent = await it.request({ agentId: 'b', index: 0 })
    assert.deepEqual([main.isSent, agent.isSent], [isInteractive, false])
    // An hour at a time, as with a computer that sleeps for most of it.
    for (let hour = 0; hour < 9 * 24; hour++) {
      it.now += HOUR - 4 * MINUTE
      await goingOn(it, 4, false)
      for (const child of [...it.children]) await child.end(0)
    }
    assert.deepEqual([main.isSent, agent.isSent, it.said], [isInteractive, false, []])
    assert.ok(it.children.every(child => child.name === 'sleep 240'))
    beat(it, true)
    await look(it)
    assert.deepEqual([main.isSent, agent.isSent, it.said.length], [true, true, isInteractive ? 1 : 0])
    assert.deepEqual([it.children, it.line], [[], undefined])
  }
})

test('a run says what it waits for, and its first request is kept back too', async () => {
  const it = await run(named(false))
  assert.equal((await it.request({ index: 0 })).isSent, false)
  assert.equal(it.line, 'this run waits until there is spare capacity on another login')
  assert.deepEqual(it.logged, ['Pacer: waiting until there is spare capacity on another login. This run goes on by itself.'])
})

test('work hears within a minute that the spare capacity is gone', async () => {
  const it = await session(named(true))
  assert.equal(await it.tool(), undefined)
  beat(it, false)
  await it.pass(MINUTE - 1)
  assert.equal(await it.tool(), undefined)
  await it.pass(1)
  assert.match(await it.tool({ agentId: 'a' }), /on another login\. Stop here: .* end with a report/)
  assert.match(await it.tool(), /Stop here/)
  assert.match(await it.tool({ tool: 'Agent' }), /has not begun, unless its model has room: it waits until there is spare capacity on another login, then begins/)
  assert.match(await it.prompt('composer'), /The user wrote this all the same, so do it/)
  assert.match(await it.prompt('task-notification'), /on another login, so work is paused/)
})

// The login in use fills, everybody pauses, the switcher says that nothing is spare and moves on.
// The room of the new login is not for this work.
for (const [way, room] of [['in place', roomOf(1)], ['by `pacer wait`', undefined]]) {
  test(`a switch wakes no work that waits for spare capacity, ${way}`, async () => {
    const it = await session(named(true, { gate: judged(HELD), room }))
    assert.match(await it.tool(), /^Pacer: the 5h limit is nearly used up/)
    assert.equal(!!it.child('wait'), !room)
    // Before the switch.
    beat(it, false)
    await look(it)
    assert.deepEqual([it.line, it.children, it.said], [HELD_LINE, [], []])
    // The switch: the login of the computer has room.
    if (room) it.files[ROOM] = roomOf(2, [held()], { active: 'globex' })
    it.gate = judged(0)
    await goingOn(it, 30, false, { active: 'globex' })
    // The limit of before resets, at noon.
    if (room) it.files[ROOM] = roomOf(3, [], { active: 'globex' })
    await goingOn(it, 150, false, { active: 'globex' })
    assert.deepEqual([it.line, it.children, it.said], [HELD_LINE, [], []])
    beat(it, true, { active: 'globex' })
    await look(it)
    assert.deepEqual([it.said, it.line], [[words.wake.over({ since: '10:00 AM', waitsFor: 'spare' })], undefined])
    assert.deepEqual([it.children, it.timers], [[], []])
  })

  test(`a pause turns from a limit to want of spare capacity and back, ${way}`, async () => {
    const random = Math.random
    Math.random = () => 0.5
    try {
      const it = await session(named(true, { gate: judged(HELD), room }))
      assert.match(await it.tool(), /5h limit/)
      const atLimit = 'paused at the 5h limit, goes on at 12:00 PM. /pacer-go goes on now'
      assert.equal(it.line, atLimit)
      for (let time = 0; time < 2; time++) {
        beat(it, false)
        await look(it)
        assert.equal(it.line, HELD_LINE)
        assert.deepEqual(it.children, [])
        // There is some again, and the login in use is still full.
        it.gate = judged({ ...HELD, resetsInSeconds: (NOW + 2 * HOUR - it.now) / 1000 - 8, tripLimit: 98 })
        beat(it, true)
        await look(it)
        assert.equal(it.line, atLimit)
        assert.equal(!!it.child('wait'), !room)
        // At the level that it paused at, not at the one that rose since everyone stopped.
        const { value } = it.state['pacer-agents/pauses']
        assert.deepEqual([value[0].under, value[0].waitsFor, value[0].beneath], [94, undefined, undefined])
      }
      assert.deepEqual(it.said, [])
      it.gate = judged(0)
      if (room) {
        it.files[ROOM] = roomOf(2, [])
        await look(it)
      } else {
        await it.room()
      }
      assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
    } finally {
      Math.random = random
    }
  })
}

test('a wait for a limit that gives up does not go on where nothing is spare', async () => {
  // Too far off for a run, and the switcher takes its word back at that moment.
  const far = { ...HELD, roomFile: undefined, resetsInSeconds: 3 * 24 * 3600 }
  const it = await run(named(true, { gate: judged(far) }))
  const request = await it.request()
  beat(it, false)
  await it.child('wait').end(20)
  assert.equal(request.isSent, false)
  assert.equal(it.line, 'this run waits until there is spare capacity on another login')
  assert.equal(it.logged.at(-1), words.runBegins({ waitsFor: 'spare' }))
  // There is some, and the limit is still too far off: as for any run.
  beat(it, true)
  await look(it)
  await it.child('wait').end(20)
  assert.equal(request.isSent, true)
  // It went past that limit, and not past what comes after the switch.
  await it.pass(MINUTE)
  beat(it, true)
  assert.equal((await it.request()).isSent, true)
  beat(it, false)
  await it.pass(MINUTE)
  assert.equal((await it.request()).isSent, false)
})

for (const [what, text] of Object.entries({
  'is not there': undefined,
  'cannot be read': '{"spare": true',
  'is old': says(NOW - 4 * MINUTE, true),
  'says nothing of it': says(NOW, undefined),
  'says it in another way': says(NOW, 'true'),
  'says no time': JSON.stringify({ spare: true }),
})) {
  test(`what a switcher last wrote frees nobody where it ${what}`, async () => {
    const it = await session(named(false))
    assert.match(await it.tool(), /Stop here/)
    // Even with a Pacer that would say so, nobody asks for it before the five minutes are over.
    const asked = it.asked
    it.files[BEAT] = text
    if (text === undefined) delete it.files[BEAT]
    for (let i = 0; i < 4; i++) await it.pass(MINUTE - 1)
    assert.equal(it.asked, asked)
    for (let i = 0; i < 60; i++) await it.pass(MINUTE)
    assert.deepEqual([it.said, it.line, it.children], [[], HELD_LINE, []])
  })
}

test('spare capacity that Pacer does not see yet is asked for once a minute', async () => {
  const it = await session(named(false))
  await it.tool()
  // As after a switch by hand: what is written is of another login than Pacer has the computer on.
  it.gate = NONE
  const asked = it.asked
  await goingOn(it, 10, true)
  assert.ok(it.asked - asked >= 9 && it.asked - asked <= 11, `${it.asked - asked}`)
  assert.deepEqual([it.said, it.line], [[], HELD_LINE])
  it.gate = judged()
  await goingOn(it, 2, true)
  assert.equal(it.said.length, 1)
})

test('a folder that is taken off the list lets its work go on', async () => {
  const it = await session(named(false))
  await it.tool()
  it.gate = 0
  await goingOn(it, 6, false)
  assert.equal(it.said.length, 1)
  assert.equal(it.line, undefined)
})

test('a Pacer that stays silent holds work back while nothing is spare, and a quarter of an hour where something is', async () => {
  for (const gate of [2, new Error('ENOEXEC')]) {
    const it = await session(named(false))
    await it.tool()
    it.gate = gate
    await goingOn(it, 7 * 60, false)
    assert.deepEqual([it.said, it.line], [[], HELD_LINE])
    await goingOn(it, 14, true)
    assert.deepEqual(it.said, [])
    await goingOn(it, 4, true)
    assert.deepEqual(it.said, [words.wake.lost({ since: '10:00 AM' })])
    // It is asked again a minute later, not after the reset of a limit.
    it.gate = judged()
    beat(it, false)
    await it.pass(MINUTE)
    assert.match(await it.tool(), /Stop here/)
  }
})

test('work that needs spare capacity is left alone by a Pacer that broke for a minute only', async () => {
  const it = await session(named(true))
  it.stdout = 'pace: GO (work in this folder runs only while there is spare capacity on another login).\n'
  assert.equal(await it.tool(), undefined)
  it.gate = new Error('ENOEXEC')
  await it.pass(MINUTE)
  assert.equal(await it.tool(), undefined)
  it.gate = judged()
  beat(it, false)
  await it.pass(MINUTE)
  assert.match(await it.tool(), /Stop here/)
})

test('a Pacer that fails is asked again in a minute until it has answered once, and seldom then', async () => {
  const it = await session({ gate: new Error('ENOEXEC') })
  const asked = async minutes => {
    const before = it.asked
    for (let minute = 0; minute < minutes; minute++) {
      assert.equal(await it.tool(), undefined)
      await it.pass(MINUTE)
    }
    return it.asked - before
  }
  // Nobody knows yet whether this work may go on.
  assert.equal(await asked(10), 10)
  it.gate = 0
  assert.equal(await asked(1), 1)
  // It is none that needs spare capacity.
  it.gate = new Error('ENOEXEC')
  assert.equal(await asked(14), 1)
})

test('the first look after a reload may fail, and work that needs spare capacity is stopped a minute later', async () => {
  for (const gate of [new Error('ENOEXEC'), Object.assign(new Error('timeout'), { after: 5_000 })]) {
    const it = await session(named(false))
    await it.tool()
    await it.go()
    // Pacer hangs, or cannot be started, as in the middle of an update.
    it.gate = gate
    await it.reload()
    await it.pass(MINUTE)
    assert.equal(await it.tool(), undefined)
    await it.pass(MINUTE)
    assert.equal(await it.tool(), undefined)
    // There was some, and the login in use is full since.
    it.gate = judged(HELD)
    beat(it, true)
    await it.pass(MINUTE)
    assert.match(await it.tool(), /5h limit/)
  }
})

test('a computer that slept lets no request of this work go, nor does a command that somebody ended', async () => {
  for (const isInteractive of [true, false]) {
    for (const [spare, gate] of [[false, judged()], [true, judged({ ...HELD, roomFile: undefined })]]) {
      const it = await claudeCode(named(spare, { isInteractive, gate }))
      const request = await it.request({ agentId: 'b', index: 0 })
      assert.equal(request.isSent, false)
      // It wakes to a switcher that has said nothing since, and the wait for the limit is over.
      it.gate = judged()
      await it.pass(HOUR)
      assert.equal(request.isSent, false)
      const step = it.children.find(child => child.name === 'sleep 240')
      assert.ok(step)
      await step.end(143)
      assert.equal(request.isSent, false)
      assert.ok(it.children.some(child => child.name === 'sleep 240'))
      beat(it, true)
      await look(it)
      if (it.child('wait')) await it.room()
      assert.equal(request.isSent, true)
    }
  }
})

test('/pacer-go lets this work go on until there was spare capacity again', async () => {
  const it = await session(named(false))
  await it.tool()
  const agent = await it.request({ agentId: 'b', index: 0 })
  assert.equal(await it.go(), 'The pause is over. Work here goes on without spare capacity on another login.')
  assert.equal(agent.isSent, true)
  assert.match(it.said[0], /^The user says to go on now, although work in this folder waits until there is spare capacity on another login\. Go on/)
  assert.deepEqual([it.children, it.timers, it.line], [[], [], undefined])
  // Not told again, for a day.
  for (let hour = 0; hour < 23; hour++) {
    await it.pass(HOUR)
    beat(it, false)
    assert.equal(await it.tool(), undefined)
  }
  assert.equal(it.line, undefined)
  // Nor after a reload.
  await it.reload()
  assert.equal(await it.tool(), undefined)
  // There is some, and then there is none: that is another pause.
  beat(it, true)
  await it.pass(MINUTE)
  assert.equal(await it.tool(), undefined)
  beat(it, false)
  await it.pass(MINUTE)
  assert.match(await it.tool(), /on another login\. Stop here/)
})

// Nobody asks while a session is idle, so that there may have been some meanwhile.
test('/pacer-go past want of spare capacity is over after a day, also after a reload', async () => {
  for (const reloads of [false, true]) {
    const it = await session(named(false))
    await it.tool()
    // Pacer said it last long before.
    it.gate = 2
    await goingOn(it, 5 * 60, false)
    it.gate = judged()
    await it.go()
    if (reloads) await it.reload()
    for (const [hours, note] of [[1, undefined], [22, undefined], [1, /on another login\. Stop here/]]) {
      await it.pass(hours * HOUR)
      beat(it, false)
      const said = await it.tool()
      if (note) assert.match(said, note)
      else assert.equal(said, undefined)
    }
  }
})

test('who went past the one has not gone past the other', async () => {
  const it = await session(named(false))
  await it.tool()
  await it.go()
  // The login in use is full, with spare capacity on another one.
  it.gate = judged(HELD)
  beat(it, true)
  await it.pass(MINUTE)
  assert.match(await it.tool(), /^Pacer: the 5h limit is nearly used up/)
  await it.go()
  await it.pass(MINUTE)
  beat(it, true)
  assert.equal(await it.tool(), undefined)
  // The switch.
  beat(it, false)
  await it.pass(MINUTE)
  assert.match(await it.tool(), /on another login\. Stop here/)
})

// After a load nobody has said yet which model the session has, and what was told is told again:
// a message that starts a turn in a pause must not start work.
test('a session that was held before a reload hears of it at the next message, whoever wrote it', async () => {
  for (const [more, why] of [[named(false), /on another login, so work is paused/], [{ gate: HELD, room: roomOf(1) }, /5h limit .* so work is paused/]]) {
    for (const model of [MODEL, `${MODEL}[1m]`]) {
      for (const isWatched of [true, false]) {
        const it = await session(more)
        assert.match(await it.tool(), /Stop here/)
        // It was ended since, and what was stopped is nobody's to go on with; or the reload came
        // before anybody watched the pause.
        await it.end('session.end')
        it.state['pacer-agents/pauses'].value[0].isWatched = isWatched
        it.model = model
        if (more.gate === HELD) it.gate = holding(it)
        await it.reload()
        assert.match(await it.prompt('peer'), why)
        // Told, it goes on when there is room, and not before.
        assert.equal(await it.tool(), undefined)
        assert.deepEqual(it.said, [])
        it.gate = 0
        beat(it, true)
        if (it.files[ROOM]) it.files[ROOM] = roomOf(2, [])
        await look(it)
        if (it.child('wait')) await it.room()
        assert.equal(it.said.length, 1)
      }
    }
  }
})

test('a turn that began before a reload is told of the pause that it met before, and woken after an error', async () => {
  const it = await session(named(false))
  assert.match(await it.tool(), /Stop here/)
  await it.reload()
  // A tool that ran meanwhile, with no request since the reload.
  assert.match(await it.result(), /Stop here/)
  assert.equal(await it.result(), undefined)

  const other = await session({ gate: 0 })
  await other.request()
  await other.reload()
  other.gate = FULL
  await other.end('turn.complete', { reason: 'error' })
  assert.match(other.line, /^paused at the 5h limit/)
  other.gate = 0
  await other.room()
  assert.equal(other.said.length, 1)
})

// `/model` shows more of its name than a request has.
test('a pause is one, by whichever name of its model it was met', async () => {
  for (const model of [MODEL, `${MODEL}[1m]`]) {
    // An error before any request, as after a load.
    const it = await session({ model })
    await it.end('turn.complete', { reason: 'error' })
    assert.equal(it.children.length, 1)
    // It was told, and is not told again after its next request.
    assert.equal(await it.tool(), undefined)
    assert.equal(it.children.length, 1)
    assert.deepEqual(it.state['pacer-agents/pauses'].value.map(pause => pause.model), [MODEL])
    it.gate = 0
    while (it.child('wait')) await it.room()
    assert.equal(it.said.length, 1)
    // What a run asks as it starts is good for its first request.
    const other = await run({ model })
    assert.equal((await other.request()).isSent, false)
    assert.equal(other.asked, 1)
  }
})

/** What the plugin that knew only limits kept of the same pause, word for word. */
const OLDER = {
  at: NOW,
  since: '10:00 AM',
  limit: 'spare capacity',
  until: NOW + 7 * DAY,
  when: 'January 12 10:00 AM',
  isNew: false,
  wait: ['/opt/bin/pacer', 'wait', '--model', MODEL, '--state', FILE],
  env: { CLAUDE_CODE_SESSION_ID: 'abcdef01-2345', PACE_END_WITH_PARENT: '1' },
  account: '',
  window: 'spare',
  under: null,
  follows: true,
  model: MODEL,
  state: 'on',
  mustWake: true,
  told: ['main'],
  isWatched: true,
}

test('who went past a limit is stopped within minutes of the folder being named', async () => {
  for (const isInteractive of [true, false]) {
    const far = { ...HELD, roomFile: undefined, resetsInSeconds: 3 * 24 * 3600 }
    const it = await claudeCode({ isInteractive, gate: far, files: { [BEAT]: says(NOW, false) } })
    // Asked and answered as any work that was let go: what the switcher says is nothing to it.
    const goesOn = async () => (isInteractive ? await it.tool() : (await it.request()).isSent || undefined)
    if (isInteractive) {
      assert.match(await it.tool(), /5h limit/)
      await it.go()
    } else {
      const request = await it.request()
      await it.child('wait').end(20)
      assert.equal(request.isSent, true)
    }
    const asked = it.asked
    for (let minute = 0; minute < 60; minute++) {
      beat(it, false)
      await it.pass(MINUTE)
      assert.equal(await goesOn(), isInteractive ? undefined : true)
    }
    assert.ok(it.asked - asked >= 10 && it.asked - asked <= 12, `${it.asked - asked}`)
    // Somebody names it, and nothing is spare.
    it.gate = judged(far)
    let minutes = 0
    for (; it.line === undefined && minutes < 10; minutes++) {
      beat(it, false)
      await it.pass(MINUTE)
      await goesOn()
    }
    assert.match(it.line, /until there is spare capacity on another login/)
    assert.ok(minutes <= 6, `${minutes}`)
  }
})

test('a reload waits on for spare capacity, also in a pause that an older plugin kept', async () => {
  for (const isOlder of [false, true]) {
    const it = await session(named(false))
    await it.tool()
    const kept = it.state['pacer-agents/pauses']
    if (isOlder) kept.value = [OLDER]
    await it.reload()
    assert.deepEqual([it.line, it.children], [HELD_LINE, []])
    await goingOn(it, 30, false)
    assert.deepEqual([it.said, it.line], [[], HELD_LINE])
    beat(it, true)
    await look(it)
    assert.equal(it.said.length, 1)
  }
})

test('want of spare capacity is known by what Pacer says, where it could write nothing down', async () => {
  const it = await run({ gate: 0, files: { [BEAT]: says(NOW, false) } })
  it.gate = 10
  it.stdout = 'pace: PAUSE — work in this folder waits until there is spare capacity on another login. Checkpoint.\n'
  await it.pass(MINUTE)
  const request = await it.request({ index: 0 })
  assert.equal(request.isSent, false)
  assert.equal(it.line, 'this run waits until there is spare capacity on another login')
  it.gate = 0
  beat(it, true)
  await look(it)
  assert.equal(request.isSent, true)
})

test('work that nobody named does not look at what the switcher says of it', async () => {
  for (const room of [roomOf(1), undefined]) {
    const it = await session({ gate: HELD, room, files: { [BEAT]: says(NOW, true) } })
    assert.match(await it.tool(), /5h limit/)
    const stats = it.stats
    const asked = it.asked
    beat(it, false)
    if (!room) {
      for (let i = 0; i < 10; i++) await look(it)
      assert.deepEqual([it.stats, it.asked], [stats, asked])
    }
    it.files[ROOM] = room && roomOf(2, [])
    it.gate = 0
    await (room ? look(it) : it.room())
    assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM' })])
  }
})

// ---------------------------------------------------------------------------------------------
// A pause outlives the process that it was in.

/** The limit of `HELD`, whose reset does not move while time passes. */
const still = (_, it) => ({ ...HELD, resetsInSeconds: (NOW + 2 * HOUR - it.now) / 1000 })
/** A pause for each of the three waits, and what its line begins with. */
const PAUSED = [
  [{ gate: still, room: roomOf(1) }, 'paused at the 5h limit'],
  [{ gate: still }, 'paused at the 5h limit'],
  [named(false), 'paused until there is spare capacity'],
]
/** There is room, or spare capacity, from now on. */
const free = it => {
  it.gate = 0
  beat(it, true)
  if (it.files[ROOM]) it.files[ROOM] = roomOf(it.now, [])
}
/** What a session that waits hears of that, however it waits. */
const hears = async it => {
  await look(it)
  if (it.child('wait')) await it.room()
}
/** The process ends: `reason` is what Claude Code says of it, and nothing where it had no time to. */
const dies = async (it, reason) => {
  if (reason) await it.end('session.end', { reason })
}
/** So long, with a switcher that says the same all the while. */
const waits = async (it, minutes) => {
  for (let minute = 0; minute < minutes; minute++) {
    if (it.files[BEAT]) beat(it, false)
    if (it.files[ROOM]) it.touch()
    await it.pass(MINUTE)
  }
}
const inStore = it => [...it.on.values.values()].map(({ value }) => value)

test('a paused session that dies is still paused when it is resumed, and is woken when there is room', async () => {
  for (const [more, line] of PAUSED) {
    for (const reason of [undefined, 'other']) {
      for (const away of more.gate === still ? [0, 90] : [0, 9]) {
        const it = await session(more)
        assert.match(await it.tool(), /Stop here/)
        await waits(it, 10)
        await dies(it, reason)
        it.now += away * MINUTE
        beat(it, false)
        await it.resume()
        await it.pass(SPREAD)
        assert.ok(it.line.startsWith(line), it.line)
        await waits(it, 5)
        assert.deepEqual(it.said, [])
        free(it)
        await hears(it)
        assert.deepEqual(it.said, [words.wake.over({ since: '10:00 AM', waitsFor: more.gate === still ? undefined : 'spare' })])
        assert.deepEqual([it.children, it.timers, it.line, inStore(it)], [[], [], undefined, []])
        // Once: neither of them wakes it again.
        await it.resume()
        await it.pass(MINUTE)
        assert.equal(it.said.length, 1)
      }
    }
  }
})

test('a session that dies again and again is woken once', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  for (let times = 0; times < 3; times++) {
    await waits(it, 20)
    await it.resume()
    // Also before Pacer was asked.
    await it.resume()
    await it.pass(SPREAD)
    assert.match(it.line, /^paused at the 5h limit/)
  }
  free(it)
  await hears(it)
  assert.equal(it.said.length, 1)
})

test('a pause that is over when the session is resumed wakes it soon after it died, and never later', async () => {
  for (const [more] of PAUSED) {
    for (const reason of [undefined, 'other']) {
      for (const [away, isWoken] of [[MINUTE, true], [9 * MINUTE, true], [16 * MINUTE, false], [3 * DAY, false]]) {
        const it = await session(more)
        assert.match(await it.tool(), /Stop here/)
        // Long after it began: what counts is when the session was there last.
        await waits(it, 90)
        await dies(it, reason)
        it.now += away
        free(it)
        await it.resume()
        await it.pass(SPREAD)
        assert.deepEqual(it.said.length, isWoken ? 1 : 0, `${away / MINUTE} min`)
        assert.equal(it.line, isWoken ? undefined : 'the pause from before is over. Write to go on with the work')
        assert.deepEqual([it.children, it.timers, inStore(it)], [[], [], []])
        await waits(it, 20)
        assert.deepEqual(it.said.length, isWoken ? 1 : 0)
        // Who writes knows.
        assert.equal(await it.prompt('composer'), undefined)
        assert.equal(it.line, undefined)
      }
    }
  }
})

// What is full by then is another pause: that one is told to who works there, and wakes nobody else.
test('a pause that is over when the session is resumed much later is not taken for the one of then', async () => {
  for (const [more, away] of [[{ gate: still, room: roomOf(1) }, 3 * DAY], [{ gate: still }, 3 * DAY], [named(false), 16 * MINUTE]]) {
    const it = await session(more)
    assert.match(await it.tool(), /Stop here/)
    it.now += away
    if (it.files[BEAT]) beat(it, false)
    else it.gate = { ...HELD, resetsInSeconds: 4 * 3600 }
    const { asked } = it
    await it.resume()
    await it.pass(MINUTE)
    assert.deepEqual([it.line, it.asked - asked, it.children, it.timers, inStore(it)], [words.passed, 0, [], [], []])
    free(it)
    await it.pass(MINUTE)
    assert.deepEqual(it.said, [])
  }
})

test('a pause of a week is the same one two days later', async () => {
  const week = (_, it) => ({ tripWindow: '7d', resetsInSeconds: (NOW + 4 * DAY - it.now) / 1000 })
  const it = await waiting({ gate: week })
  assert.match(await it.tool(), /Stop here/)
  it.now += 2 * DAY
  await it.resume()
  await it.pass(SPREAD)
  assert.match(it.line, /^paused at the 7d limit/)
  free(it)
  await hears(it)
  assert.equal(it.said.length, 1)
})

test('a session that somebody ended, stopped or let go on is woken by nothing of before', async () => {
  const ends = {
    ...Object.fromEntries(['prompt_input_exit', 'clear', 'resume', 'logout', 'unload'].map(reason => [reason, it => it.end('session.end', { reason })])),
    'an aborted turn': it => it.end('turn.complete', { isAborted: true }),
    '/pacer-go': it => it.go(),
  }
  for (const [more] of PAUSED) {
    for (const [what, end] of Object.entries(ends)) {
      const it = await session(more)
      assert.match(await it.tool(), /Stop here/)
      assert.equal(inStore(it).length, 1)
      await end(it)
      assert.deepEqual(inStore(it), [], what)
      const said = it.said.length
      await it.resume()
      await it.pass(MINUTE)
      assert.deepEqual([it.line, it.children, it.timers], [undefined, [], []], what)
      // Somebody writes to it while the pause stands: told, it is woken as ever.
      assert.equal(await it.prompt('composer'), undefined)
      if (it.files[BEAT]) beat(it, false)
      assert.match(await it.tool(), /Stop here/)
      assert.equal(it.said.length, said)
      free(it)
      await hears(it)
      assert.equal(it.said.length, said + 1, what)
    }
  }
})

test('who ends the session, or its turn, before Pacer has said what became of the pause is not woken by it', async () => {
  for (const [event, e] of [['session.end', { reason: 'prompt_input_exit' }], ['turn.complete', { isAborted: true }]]) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    it.gate = 2
    await it.resume()
    await it.pass(MINUTE)
    await it.end(event, e)
    assert.deepEqual(inStore(it), [])
    free(it)
    await it.pass(MINUTE)
    assert.deepEqual([it.said, it.timers], [[], []])
  }
})

// The process of `it` died, and what it was owed is still in the store.
const TAKEN_OVER = {
  '`/resume` in another session': async it => {
    const other = await waiting({ gate: 0, on: it.on, id: 'fedcba98-7654' })
    await other.end('session.end', { reason: 'resume' })
    other.session = it.session
    await other.prompt('composer')
    await other.request()
    return other
  },
  'a store that refused': async it => {
    it.on.isRefusing = true
    const other = await waiting({ gate: 0, on: it.on })
    it.on.isRefusing = false
    return other
  },
}

test('a session that goes on elsewhere and is ended there leaves nothing of a process that died', async () => {
  const ends = [['a store that refused', 'prompt_input_exit'], ...['prompt_input_exit', 'clear', 'other'].map(reason => ['`/resume` in another session', reason])]
  for (const [how, reason] of ends) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    it.on.processes.delete(it.pid)
    const other = await TAKEN_OVER[how](it)
    assert.equal(inStore(it).length, 1)
    await other.end('session.end', { reason })
    assert.deepEqual(inStore(it), [], `${how}, ${reason}`)
    const again = await waiting({ gate: 0, on: it.on })
    await again.pass(MINUTE)
    assert.deepEqual([again.said, again.line], [[], undefined])
  }
})

test('a second window that outlives the first leaves nothing of it once it is closed', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  const second = await waiting({ gate: still, on: it.on })
  await second.pass(MINUTE)
  it.on.processes.delete(it.pid)
  // Nothing went on there, and the computer is shut down: the one that died is still owed it.
  await second.end('session.end', { reason: 'other' })
  assert.equal(inStore(it).length, 1)
  await second.end('session.end', { reason: 'prompt_input_exit' })
  assert.deepEqual(inStore(it), [])
})

// Claude Code itself has a session in the background go on when its process died: the turn begins
// with `session.start`, and no hook hears of its prompt.
test('a turn that Claude Code starts in the new process takes nothing of the pause', async () => {
  for (const isOver of [false, true]) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    if (isOver) free(it)
    await it.resume()
    await it.request()
    await it.end('turn.complete', {})
    await it.pass(SPREAD)
    if (!isOver) {
      assert.match(it.line, /^paused at the 5h limit/)
      assert.deepEqual(it.said, [])
      free(it)
      await hears(it)
    }
    assert.deepEqual([it.said.length, it.line], [1, undefined])
  }
})

test('a subagent that meets the pause before Pacer has said what became of it takes nothing of it', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  it.gate = 2
  await it.resume()
  await it.pass(SPREAD)
  await it.request()
  it.gate = still
  assert.match(await it.tool({ agentId: 'b' }), /end with a report/)
  assert.equal(inStore(it).length, 1)
  await it.pass(MINUTE)
  assert.match(it.line, /^paused at the 5h limit/)
  free(it)
  await hears(it)
  assert.deepEqual([it.said.length, inStore(it)], [1, []])
})

test('a reload before Pacer has said what became of the pause takes nothing of it', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  it.gate = 2
  await it.resume()
  await it.pass(MINUTE)
  await it.reload()
  await it.pass(MINUTE)
  it.gate = still
  await it.pass(MINUTE)
  assert.match(it.line, /^paused at the 5h limit/)
  free(it)
  await hears(it)
  assert.equal(it.said.length, 1)
})

test('of two that resume a session at once one takes its pause, and it is woken once', async () => {
  for (const [more] of PAUSED) {
    for (const isAtOnce of [true, false]) {
      const it = await session(more)
      const { on } = it
      assert.match(await it.tool(), /Stop here/)
      on.processes.delete(it.pid)
      const other = () => session({ ...more, on })
      let release
      if (isAtOnce) on.held = new Promise(done => (release = done))
      const both = [await other(), await other()]
      // Both have read it by now.
      release?.()
      await settled()
      for (const one of both) await one.pass(SPREAD)
      assert.deepEqual(both.map(one => !!one.line).sort(), [false, true])
      // The other one finds it by itself, as ever.
      const idle = both.find(one => !one.line)
      assert.match(await idle.tool(), /Stop here/)
      assert.equal(inStore(it).length, 1)
      const [taker] = both.filter(one => one !== idle)
      free(taker)
      await hears(taker)
      assert.deepEqual([taker.said.length, idle.said.length], [1, 0])
    }
  }
})

test('a paused session that is opened a second time keeps its pause, also when that one is closed', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  const second = await waiting({ gate: still, on: it.on })
  await second.pass(MINUTE)
  assert.deepEqual([second.line, second.timers], [undefined, []])
  await second.end('session.end', { reason: 'prompt_input_exit' })
  assert.equal(inStore(it).length, 1)
  await waits(it, 20)
  await it.resume()
  free(it)
  await it.pass(SPREAD)
  assert.deepEqual([it.said.length, second.said], [1, []])
})

test('a fork, and another session or run, find nothing of it', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  it.on.processes.delete(it.pid)
  const [kept] = inStore(it)
  const fork = await waiting({ gate: still, on: it.on, id: 'fedcba98-7654' })
  const other = await claudeCode({ on: it.on, gate: 0, isInteractive: false, id: '01234567-89ab' })
  for (const one of [fork, other]) {
    await one.pass(MINUTE)
    assert.deepEqual([one.line, one.said], [undefined, []])
  }
  assert.deepEqual(inStore(it), [kept])
})

test('a run that resumes the session has the work, and nobody is woken for it later', async () => {
  for (const hasDied of [true, false]) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    if (hasDied) it.on.processes.delete(it.pid)
    const resumed = await claudeCode({ on: it.on, gate: 0, isInteractive: false })
    await resumed.pass(MINUTE)
    assert.deepEqual([resumed.line, resumed.said], [undefined, []])
    // One that still waits is owed it as ever.
    assert.equal(inStore(it).length, hasDied ? 0 : 1)
  }
})

// As after a restart of the computer: Pacer has no reading yet.
test('a pause that Pacer says nothing of yet is asked for each minute, as long as it can stand', async () => {
  for (const [more, line] of PAUSED) {
    const it = await session(more)
    assert.match(await it.tool(), /Stop here/)
    const { gate } = it
    it.now += gate === still ? 30 * MINUTE : 10 * MINUTE
    it.gate = 2
    await it.resume()
    const { asked } = it
    for (let minute = 0; minute < 10; minute++) await it.pass(MINUTE)
    assert.equal(it.asked - asked, 10)
    assert.deepEqual([it.line, it.said], [undefined, []])
    it.gate = gate
    if (it.files[BEAT]) beat(it, false)
    await it.pass(MINUTE)
    assert.ok(it.line.startsWith(line), it.line)
    free(it)
    await hears(it)
    assert.equal(it.said.length, 1)
  }
  // Two days later, and still nothing: that limit has reset long ago.
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  it.now += 2 * DAY
  it.gate = 2
  await it.resume()
  await it.pass(MINUTE)
  assert.deepEqual([it.said, it.timers, inStore(it)], [[], [], []])
  assert.equal(it.line, words.passed)
})

test('a session that is not paused asks the store as it starts and ends, and writes nothing there', async () => {
  for (const isInteractive of [true, false]) {
    const it = await claudeCode({ isInteractive })
    for (let i = 0; i < 50; i++) {
      await it.tool()
      await it.prompt('composer')
      await it.pass(MINUTE)
    }
    await it.end('turn.complete', { isAborted: true })
    assert.deepEqual([it.on.reads, it.on.ran, it.on.writes], [1, 0, 0])
    await it.end('session.end', { reason: isInteractive ? 'prompt_input_exit' : 'other' })
    assert.deepEqual([it.on.reads, it.on.ran, it.on.writes], [isInteractive ? 2 : 1, 0, 0])
  }
  // Nor does a run that waits, which nobody wakes.
  const it = await run()
  await it.request()
  assert.deepEqual([it.on.reads, it.on.ran, it.on.writes], [1, 0, 0])
})

test('a paused session writes seldom, and nothing of who or where it is', async () => {
  for (const [more] of PAUSED) {
    const it = await session(more)
    assert.match(await it.tool(), /Stop here/)
    const { writes } = it.on
    await waits(it, 60)
    assert.ok(it.on.writes - writes <= 13, `${it.on.writes - writes}`)
    const [{ by, pauses }] = inStore(it)
    assert.ok(it.now - pauses[0].at <= 5 * MINUTE)
    assert.equal(by.pid, it.pid)
    assert.equal(pauses.length, 1)
    assert.doesNotMatch(JSON.stringify(inStore(it)), /acme|home|\//)
  }
})

test('what is in the store and cannot be read is none, and in nobody\'s way', async () => {
  for (const value of [null, 7, 'x', [], {}, { v: 0, pauses: [] }, { v: 1 }, { v: 1, pauses: [] }, { v: 1, pauses: [null, { model: 3 }] }, [{ model: MODEL, state: 'on' }]]) {
    const on = computer()
    on.values.set('pause/abcdef01-2345', { value, version: ++on.versions })
    const it = await waiting({ gate: still, on })
    await it.pass(MINUTE)
    assert.deepEqual([it.line, it.said, inStore(it)], [undefined, [], []])
    assert.match(await it.tool(), /Stop here/)
    assert.equal(inStore(it).length, 1)
    await it.resume()
    free(it)
    await it.pass(SPREAD)
    assert.equal(it.said.length, 1)
  }
})

test('without a store, or with one that refuses, a pause ends with the process', async () => {
  for (const [what, make] of Object.entries({
    'no store': () => Object.assign(computer(), { store: undefined }),
    'one that refuses': () => Object.assign(computer(), { isRefusing: true }),
    'no `ps`': () => Object.assign(computer(), { hasPs: false }),
  })) {
    const it = await waiting({ gate: still, on: make() })
    assert.match(await it.tool(), /Stop here/)
    const { line } = it
    await waits(it, 20)
    await it.reload()
    assert.equal(it.line, line, what)
    await dies(it, 'other')
    await it.resume()
    for (let minute = 0; minute < 5; minute++) await it.pass(MINUTE)
    assert.deepEqual([it.line, it.children, it.timers, it.said], [undefined, [], [], []], what)
    assert.match(await it.tool(), /Stop here/)
    free(it)
    await hears(it)
    assert.equal(it.said.length, 1, what)
  }
})

test('a version that changes with no write is no other process', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  for (const value of it.on.values.values()) value.version = ++it.on.versions
  await waits(it, 20)
  assert.ok(it.now - inStore(it)[0].pauses[0].at <= 5 * MINUTE)
  for (const value of it.on.values.values()) value.version = ++it.on.versions
  free(it)
  await hears(it)
  assert.deepEqual([it.said.length, inStore(it)], [1, []])
})

test('a store that refuses for a moment is asked again', async () => {
  const it = await waiting({ gate: still })
  it.on.isRefusing = true
  assert.match(await it.tool(), /Stop here/)
  it.on.isRefusing = false
  await waits(it, 2)
  assert.equal(inStore(it).length, 1)
})

test('a store or a `ps` that fails as the session is resumed is asked again', async () => {
  const fails = {
    'a store that refuses': on => {
      on.isRefusing = true
      return () => (on.isRefusing = false)
    },
    ...Object.fromEntries(
      Object.entries({
        'a `ps` that says nothing': async () => ({ exitCode: 0, stdout: '' }),
        'a `ps` that fails': async () => ({ exitCode: 1, stdout: '' }),
        'a `ps` that hangs': async () => Promise.reject(new Error('timeout')),
      }).map(([what, fail]) => [
        what,
        on => {
          const { ps } = on
          on.ps = fail
          return () => (on.ps = ps)
        },
      ]),
    ),
  }
  for (const [what, fail] of Object.entries(fails)) {
    for (const minutes of [1, 4, 5]) {
      const it = await waiting({ gate: still })
      assert.match(await it.tool(), /Stop here/)
      const mend = fail(it.on)
      await it.resume()
      await it.pass(SPREAD)
      assert.equal(it.line, undefined)
      for (let minute = 1; minute < minutes; minute++) await it.pass(MINUTE)
      mend()
      await it.pass(MINUTE)
      await it.pass(SPREAD)
      free(it)
      if (minutes > 4) {
        // It is given up on, and the pause is met as ever.
        assert.deepEqual([it.line, it.timers], [undefined, []], what)
        continue
      }
      assert.match(it.line, /^paused at the 5h limit/, what)
      await hears(it)
      assert.deepEqual([it.said.length, inStore(it)], [1, []], what)
    }
  }
})

test('a store that refused to forget takes away no pause that the session has met since', async () => {
  const it = await waiting({ gate: still })
  assert.match(await it.tool(), /Stop here/)
  it.on.isRefusing = true
  await it.resume()
  await it.pass(SPREAD)
  await it.end('turn.complete', { isAborted: true })
  it.on.isRefusing = false
  assert.match(await it.tool(), /Stop here/)
  assert.equal(inStore(it).length, 1)
  for (let minute = 0; minute < 5; minute++) {
    await it.pass(MINUTE)
    assert.equal(inStore(it).length, 1)
  }
})

test('a session is not woken once more where the store refused to forget its pause', async () => {
  for (const minutes of [1, 4]) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    free(it)
    it.on.isRefusing = true
    await hears(it)
    assert.deepEqual([it.said.length, inStore(it).length], [1, 1])
    for (let minute = 1; minute < minutes; minute++) await it.pass(MINUTE)
    it.on.isRefusing = false
    await it.pass(MINUTE)
    assert.deepEqual([inStore(it), it.timers], [[], []])
    await it.resume()
    await it.pass(MINUTE)
    assert.equal(it.said.length, 1)
  }
})

test('/pacer-go lets the work go on also before Pacer has said what became of the pause', async () => {
  // Also while it is not read yet, and where the store refuses.
  for (const when of ['known', 'being read', 'refused']) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    it.gate = 2
    let release
    if (when === 'being read') it.on.held = new Promise(done => (release = done))
    it.on.isRefusing = when === 'refused'
    await it.resume()
    it.on.isRefusing = false
    const answer = it.go()
    release?.()
    assert.equal(await answer, when === 'refused' ? words.nothingToLift : words.dropped, when)
    assert.deepEqual(inStore(it), [])
    it.gate = still
    for (let minute = 0; minute < 6; minute++) await it.pass(MINUTE)
    assert.deepEqual([it.line, it.said, it.children, it.timers], [undefined, [], [], []], when)
    // As after any `/pacer-go`: the same pause does not come back.
    if (when !== 'refused') assert.equal(await it.tool(), undefined)
  }
})

test('a conversation that meets the pause itself is woken from it once', async () => {
  for (const isRead of [true, false]) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    it.gate = 2
    const { ps } = it.on
    if (!isRead) it.on.ps = async () => ({ exitCode: 0, stdout: '' })
    await it.resume()
    await it.pass(SPREAD)
    it.on.ps = ps
    it.gate = still
    assert.match(await it.tool(), /Stop here/)
    free(it)
    await hears(it)
    assert.equal(it.said.length, 1)
    await it.pass(MINUTE)
    await it.pass(MINUTE)
    assert.deepEqual([it.said.length, inStore(it), it.timers], [1, [], []])
  }
})

test('who ends the session while its pause is being read is not woken by it, nor is the next conversation', async () => {
  for (const reason of ['prompt_input_exit', 'clear']) {
    const it = await waiting({ gate: still })
    assert.match(await it.tool(), /Stop here/)
    let release
    it.on.held = new Promise(done => (release = done))
    await it.resume()
    const end = reason === 'clear' ? it.clear() : it.end('session.end', { reason })
    await settled()
    release()
    await end
    assert.deepEqual(inStore(it), [], reason)
    free(it)
    await it.pass(MINUTE)
    assert.deepEqual([it.said, it.line, it.timers], [[], undefined, []])
  }
})

test('a paused session that has nothing to say in the store runs `ps` seldom', async () => {
  const none = await waiting({ gate: still, on: Object.assign(computer(), { hasPs: false }) })
  const first = await waiting({ gate: still })
  assert.match(await first.tool(), /Stop here/)
  const second = await waiting({ gate: still, on: first.on })
  for (const it of [none, second]) {
    assert.match(await it.tool(), /Stop here/)
    const { ran } = it.on
    await waits(it, 90)
    assert.ok(it.on.ran - ran <= 5, `${it.on.ran - ran}`)
  }
})

test('what is left of sessions that never came back is taken away', async () => {
  const on = computer()
  const left = (id, at) => on.values.set(id, { value: { v: 1, pauses: [{ model: MODEL, at }] }, version: ++on.versions })
  left('pause/old', NOW - 9 * DAY)
  left('pause/young', NOW - 7 * DAY)
  left('pause/broken', 'x')
  left('other', 0)
  const it = await waiting({ gate: still, on })
  assert.equal(on.values.size, 4)
  assert.match(await it.tool(), /Stop here/)
  assert.deepEqual([...on.values.keys()], ['pause/young', 'other', 'pause/abcdef01-2345'])
})
