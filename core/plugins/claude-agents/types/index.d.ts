// What this plugin keeps in the session (`$.state`), for as long as its process runs: a reload of
// it finds the pauses that stood, and waits out again those that were waited for. Nothing else
// reads it. A session that is resumed by another process has none of it, but finds in the plugin's
// store what it is owed a wake from (`PacerAgentsOwed`).

/** A pause as `hooks/agents.js` keeps it: what Pacer said of it, and what became of it. */
export type PacerAgentsPause = {
  model: string
  state: 'on' | 'lifted' | 'far' | 'lost'
  /** When Pacer last answered for it, and when it began, as a time of day. */
  at: number
  since: string
  /** The limit's name, when it resets, and that as a time of day. */
  limit?: string
  until?: number
  when?: string
  isNew?: boolean
  before?: string
  /** The `pacer wait` that waits for it, and what that is started with. */
  wait: string[]
  env: Record<string, string>
  /** Of Pacer's file of paused sessions: the login, the window, the level that is room again, and where the file is. */
  account?: string
  window?: string
  under?: number
  follows?: boolean
  room?: string
  /**
   * There where the work waits for spare capacity on another login and for no limit: when the
   * switcher of logins expects some, as a time of day, and the limit that the pause was at before.
   */
  waitsFor?: 'spare'
  expected?: string
  beneath?: { account?: string; window?: string; until?: number; under?: number }
  /** Where the switcher says whether there is any, for work that needs it. */
  spareFile?: string
  /** The loops that were told, and whether the session is woken at its end. */
  told: string[]
  mustWake?: boolean
  hasWaiting?: boolean
  isWatched: boolean
  lostAt?: number
  /** When the user went past it. */
  liftedAt?: number
}

/**
 * What is in the plugin's store (`$.store`) under `pause/` and the session's id, for as long as a
 * session waits to be woken: enough to ask Pacer again, and to say what it was stopped at.
 */
export type PacerAgentsOwed = {
  v: 1
  /** The process that waits, so that another one that opens the session leaves it alone. */
  by: { pid: number; began: number }
  /** `at`: when that process was last there, every five minutes. */
  pauses: { model: string; since: string; until?: number; waitsFor?: 'spare'; at: number }[]
}

declare module 'claude-code' {
  interface PluginState {
    'pacer-agents': {
      pauses: PacerAgentsPause[]
      /** When a run began (`claude -p`, the Agent SDK), in milliseconds since 1970. */
      began: number
    }
  }
}
