// Card and suit display primitives.
//
// VENDORED from Bridge-Classroom/src/utils/cardFormatting.js, trimmed to what a
// static deal grid needs. The full module also covers bids, vulnerability,
// auction text flow and suit-shorthand colouring, none of which applies here.
//
// HandDisplay.vue was not vendored: at 521 lines it is built for an interactive
// table — clickable cards, a card-selector popup, per-card marks and dynamic
// fit — and needs almost none of that here. These primitives were the reusable
// part.

export const SUIT_SYMBOLS = { spades: '♠', hearts: '♥', diamonds: '♦', clubs: '♣' }
export const SUIT_ORDER = ['spades', 'hearts', 'diamonds', 'clubs']

/** Red suits, for the conventional two-colour deal display. */
export const RED_SUITS = new Set(['hearts', 'diamonds'])

/** Bridge display order within a suit: high to low. */
export const RANK_ORDER = ['A', 'K', 'Q', 'J', 'T', '9', '8', '7', '6', '5', '4', '3', '2']

const HCP = { A: 4, K: 3, Q: 2, J: 1 }

/** Milton Work count for a list of ranks. */
export function countHCP(ranks) {
  return ranks.reduce((sum, r) => sum + (HCP[String(r).toUpperCase()] || 0), 0)
}

/**
 * Sort a suit's ranks into display order, tolerant of source order.
 * Accepts 'T' or '10' for the ten; unknown ranks sort to the end.
 */
export function sortSuitDescending(ranks) {
  const index = (c) => {
    const r = String(c).toUpperCase() === '10' ? 'T' : String(c).toUpperCase()
    const i = RANK_ORDER.indexOf(r)
    return i === -1 ? RANK_ORDER.length : i
  }
  return [...ranks].sort((a, b) => index(a) - index(b))
}

/**
 * Parse one deal in the engine's oneline format into hands.
 *
 *   "n AKQ.J6.K42.95 e 652.AK42.A87.T4 s J74.QT95.T.AK863 w 98.873.965.QJ72"
 *
 * Returns `{ north, east, south, west }`, each a map of suit -> rank array,
 * plus `hcp`. Returns null if the line is not a deal, so a caller can filter a
 * mixed block of output without exception handling.
 */
export function parseOnelineDeal(line) {
  const parts = String(line).trim().split(/\s+/)
  if (parts.length !== 8) return null

  const seats = { n: 'north', e: 'east', s: 'south', w: 'west' }
  const deal = {}
  for (let i = 0; i < 8; i += 2) {
    const seat = seats[parts[i].toLowerCase()]
    if (!seat) return null
    // A hand is four dot-separated suits, high to low: spades.hearts.diamonds.clubs
    const suits = parts[i + 1].split('.')
    if (suits.length !== 4) return null

    const hand = {}
    let hcp = 0
    SUIT_ORDER.forEach((suitName, idx) => {
      const ranks = sortSuitDescending((suits[idx] || '').split('').filter(Boolean))
      hand[suitName] = ranks
      hcp += countHCP(ranks)
    })
    hand.hcp = hcp
    hand.length = SUIT_ORDER.reduce((n, s) => n + hand[s].length, 0)
    deal[seat] = hand
  }

  // A deal that does not hold 52 cards means the line was malformed rather than
  // simply unrecognised, and silently showing 12-card hands would be worse than
  // skipping it.
  const total = ['north', 'east', 'south', 'west'].reduce((n, s) => n + deal[s].length, 0)
  if (total !== 52) return null

  return deal
}

/** Parse a block of oneline output, skipping anything that is not a deal. */
export function parseOnelineDeals(text) {
  return String(text)
    .split('\n')
    .map(parseOnelineDeal)
    .filter(Boolean)
}

/**
 * Parse one deal in the engine's printall layout back into hands.
 *
 *      1.
 *   A K Q J 9 8         7 6                 5 3 2               T 4
 *   K                   J 9 6 5 4 2         A T 8               Q 7 3
 *   ...
 *
 * Four rows, spades to clubs, holding north, east, south and west. Each card is
 * a rank and a space and a void is `- `; a hand is padded out to ten cards'
 * width, so the next one starts 20 columns on, or straight after a suit of ten
 * or more cards. That last case means the columns cannot simply be sliced: a
 * row is split every way its positions allow, and the split kept is the one in
 * which every hand holds thirteen cards. Returns the same shape as
 * `parseOnelineDeal`, or null if the text is not a printall deal.
 */
export function parsePrintallDeal(text) {
  const rows = String(text)
    .split('\n')
    .map((l) => l.replace(/\s+$/, ''))
    .filter((l) => l && !/^\s*\d+\.$/.test(l))
  if (rows.length !== 4) return null

  const options = rows.map(rowSplits)
  if (options.some((o) => !o.length)) return null

  // Every combination of each row's possible splits; in practice each row has
  // one, and only a suit of ten or more cards gives a second.
  let found = null
  const pick = (r, chosen) => {
    if (found) return
    if (r === 4) {
      const lengths = [0, 1, 2, 3].map((h) => chosen.reduce((n, row) => n + row[h].length, 0))
      if (lengths.every((n) => n === 13)) found = chosen
      return
    }
    for (const split of options[r]) pick(r + 1, [...chosen, split])
  }
  pick(0, [])
  if (!found) return null

  const deal = {}
  ;['north', 'east', 'south', 'west'].forEach((seat, h) => {
    const hand = {}
    let hcp = 0
    SUIT_ORDER.forEach((suit, s) => {
      hand[suit] = found[s][h]
      hcp += countHCP(found[s][h])
    })
    hand.hcp = hcp
    hand.length = 13
    deal[seat] = hand
  })
  const cards = new Set()
  for (const seat of ['north', 'east', 'south', 'west'])
    SUIT_ORDER.forEach((suit) => deal[seat][suit].forEach((r) => cards.add(suit + r)))
  return cards.size === 52 ? deal : null
}

/** Every way one printall row splits into four hands' worth of one suit. */
function rowSplits(line) {
  const tokens = []
  for (let i = 0; i < line.length; i++) {
    if (line[i] !== ' ') tokens.push({ c: line[i].toUpperCase(), at: i })
  }
  if (tokens.some((t) => t.c !== '-' && !RANK_ORDER.includes(t.c))) return []

  const out = []
  const walk = (from, start, hands) => {
    if (hands.length === 3) {
      const last = takeHand(tokens, from, tokens.length, start)
      if (last) out.push([...hands, last.ranks])
      return
    }
    for (let to = from + 1; to <= tokens.length; to++) {
      const hand = takeHand(tokens, from, to, start)
      if (!hand) continue
      walk(to, start + 2 * Math.max(10, hand.width), [...hands, hand.ranks])
    }
  }
  walk(0, 0, [])
  return out
}

/** Tokens [from, to) as one hand starting at column `start`, or null. */
function takeHand(tokens, from, to, start) {
  const group = tokens.slice(from, to)
  if (!group.length) return null
  if (group.some((t, i) => t.at !== start + 2 * i)) return null
  if (group.length === 1 && group[0].c === '-') return { ranks: [], width: 1 }
  if (group.some((t) => t.c === '-')) return null
  const ranks = group.map((t) => t.c)
  for (let i = 1; i < ranks.length; i++) {
    if (RANK_ORDER.indexOf(ranks[i]) <= RANK_ORDER.indexOf(ranks[i - 1])) return null
  }
  return { ranks, width: ranks.length }
}

/**
 * Parse the hands out of a PBN board, from its `[Deal "N:… … … …"]` tag.
 *
 * The tag names the seat its first hand belongs to and goes on clockwise, so
 * the hands are rotated into place and handed to `parseOnelineDeal`, which
 * checks the result holds 52 cards. Returns null when there is no Deal tag.
 */
export function parsePbnDeal(text) {
  const m = /\[Deal\s+"([NESW]):([^"]*)"\]/i.exec(String(text))
  if (!m) return null
  const hands = m[2].trim().split(/\s+/)
  if (hands.length !== 4) return null
  const seats = ['n', 'e', 's', 'w']
  const first = seats.indexOf(m[1].toLowerCase())
  const line = hands.map((h, i) => `${seats[(first + i) % 4]} ${h}`).join(' ')
  return parseOnelineDeal(line)
}

/** Parse one deal in whichever format the engine rendered it. */
export function parseDeal(text) {
  return parseOnelineDeal(text) || parsePbnDeal(text) || parsePrintallDeal(text)
}
