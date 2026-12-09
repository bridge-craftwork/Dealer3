// Remembering the last thing you were working on.
//
// Deliberately ONE session, not a library: the script currently in the editor
// and the parameters beside it. Keeping a history would need naming, listing and
// deleting — a feature in its own right — and the common case is simply coming
// back to what you had open.
//
// Results are not stored. They can run to megabytes, they are reproducible from
// the script and seed in a fraction of a second, and a stored result could
// silently disagree with the script shown next to it.

const KEY = 'dealer3:session:v1'

// Well beyond any real script (the largest of the ~350 PBS scripts is ~20 kB)
// but far short of the ~5 MB localStorage typically allows.
const MAX_SCRIPT_BYTES = 256 * 1024

/**
 * Read the saved session, or null.
 *
 * Every access is guarded: localStorage throws outright in some privacy modes
 * rather than returning null, and a corrupt or outdated value should mean
 * "start fresh", never a page that fails to load.
 */
export function loadSession() {
  let raw
  try {
    raw = localStorage.getItem(KEY)
  } catch {
    return null // storage disabled or blocked
  }
  if (!raw) return null

  try {
    const v = JSON.parse(raw)
    if (!v || typeof v !== 'object') return null
    return {
      script: typeof v.script === 'string' ? v.script : '',
      seed: Number.isFinite(v.seed) ? v.seed : 1,
      produce: Number.isFinite(v.produce) ? v.produce : 20,
      roundRobin: typeof v.roundRobin === 'boolean' ? v.roundRobin : false,
      maxGenerate: Number.isFinite(v.maxGenerate) ? v.maxGenerate : 1000000,
      format: typeof v.format === 'string' ? v.format : 'oneline',
      // Where the deals came from last time. Anything unrecognised falls back
      // to random: a stored value that no longer means anything should not
      // silently start a run by downloading a library.
      dealSource: v.dealSource === 'library' ? 'library' : 'random',
      // Whether library deals are offered in all four rotations. Off unless it
      // was explicitly on.
      rotate: v.rotate === true,
      scenario: typeof v.scenario === 'string' ? v.scenario : '',
      // Whether the scenario list is showing. Open unless it was explicitly
      // closed: the list is how a first visit finds anything to run, and a
      // stored value that is not a boolean says nothing about that.
      pickerOpen: typeof v.pickerOpen === 'boolean' ? v.pickerOpen : true,
      // Which of the list's tabs was showing. PBS unless it was one of the
      // others: a session from before the tabs existed was looking at PBS.
      pickerTab: ['demos', 'history'].includes(v.pickerTab) ? v.pickerTab : 'pbs',
      // Where the script in the editor came from, for History (#97) to file
      // the next run under the right script: `pbs:File` or `demo:id`, and the
      // History entry it was opened from, if any.
      origin: typeof v.origin === 'string' ? v.origin : undefined,
      historyId: typeof v.historyId === 'string' ? v.historyId : '',
      // Whether the script holds work History has not got. Left undefined when
      // a session does not say, which the page reads as yes: filing a script
      // twice costs nothing, and losing it does.
      unrecorded: typeof v.unrecorded === 'boolean' ? v.unrecorded : undefined,
      // Closed unless it was explicitly opened, which is the opposite of the
      // scenario list above: that one shows what to run, this one holds
      // settings someone has already chosen.
      settingsOpen: typeof v.settingsOpen === 'boolean' ? v.settingsOpen : false,
      // Left undefined rather than defaulted, so the caller can tell "never
      // chosen" from "chosen false" — auto-level ticks itself the first time a
      // script names hand types, and only until someone has had an opinion.
      autoLevel: typeof v.autoLevel === 'boolean' ? v.autoLevel : undefined,
      // Whether that was somebody's choice rather than the page's default.
      // Stored as itself: `autoLevel` is always saved, so reading an opinion
      // off it meant every return visit had one, and a leveled scenario opened
      // later loaded with levelling off (#132). A session from before this
      // field reads as no choice made, which is the default reasserting itself.
      autoLevelTouched: v.autoLevelTouched === true,
      newSeedEachRun:
        typeof v.newSeedEachRun === 'boolean' ? v.newSeedEachRun : undefined,
      // Seconds to spend characterizing. Left undefined rather than defaulted,
      // so a first visit takes the engine's own number instead of a copy of it
      // kept here — see `defaultMeasureSeconds`.
      measureSeconds: Number.isFinite(v.measureSeconds) ? v.measureSeconds : undefined,
      // Whether a PBN export carries the double-dummy tables its deals
      // arrived with. Stored as the engine's own word rather than a boolean,
      // since the engine takes four values and the page offers two of them.
      ddTags: v.ddTags === 'none' ? 'none' : 'optimum',
      // What was typed into the script's parameter fields, by parameter
      // number. Restored with the script, since a parameterised scenario is
      // only half itself without them.
      paramValues:
        v.paramValues && typeof v.paramValues === 'object' && !Array.isArray(v.paramValues)
          ? v.paramValues
          : {},
    }
  } catch {
    // Malformed: drop it rather than tripping over it on every load.
    try {
      localStorage.removeItem(KEY)
    } catch {
      /* nothing useful to do */
    }
    return null
  }
}

/** Save the session. Silently does nothing when storage is unavailable. */
export function saveSession(session) {
  if (typeof session?.script === 'string' && session.script.length > MAX_SCRIPT_BYTES) {
    return // implausibly large; not worth filling the quota with
  }
  try {
    localStorage.setItem(KEY, JSON.stringify(session))
  } catch {
    // Full, or disabled. Losing the session is not worth interrupting anyone.
  }
}

export function clearSession() {
  try {
    localStorage.removeItem(KEY)
  } catch {
    /* nothing useful to do */
  }
}
