import { describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import {
  parsePrintallDeal,
  parsePbnDeal,
  parseDeal,
  countHCP,
  sortSuitDescending,
  parseOnelineDeal,
  parseOnelineDeals,
} from './cardFormatting.js'

const DEAL =
  'n AKQT3.J6.KJ42.95 e 652.AK42.AQ87.T4 s J74.QT95.T.AK863 w 98.873.9653.QJ72'

describe('countHCP', () => {
  it('counts the Milton Work honours', () => {
    expect(countHCP(['A', 'K', 'Q', 'J'])).toBe(10)
  })
  it('ignores spot cards', () => {
    expect(countHCP(['T', '9', '2'])).toBe(0)
  })
  it('is case-insensitive', () => {
    expect(countHCP(['a', 'k'])).toBe(7)
  })
})

describe('sortSuitDescending', () => {
  it('orders high to low regardless of input order', () => {
    expect(sortSuitDescending(['4', 'A', '8', 'J'])).toEqual(['A', 'J', '8', '4'])
  })
  it('accepts 10 as well as T', () => {
    expect(sortSuitDescending(['2', '10'])).toEqual(['10', '2'])
  })
})

describe('parseOnelineDeal', () => {
  it('splits a deal into four hands', () => {
    const d = parseOnelineDeal(DEAL)
    expect(Object.keys(d)).toEqual(['north', 'east', 'south', 'west'])
    expect(d.north.spades).toEqual(['A', 'K', 'Q', 'T', '3'])
    expect(d.north.hearts).toEqual(['J', '6'])
  })

  it('computes HCP per hand', () => {
    const d = parseOnelineDeal(DEAL)
    // North: AKQ spades (9) + J hearts (1) + KJ diamonds (4) = 14
    expect(d.north.hcp).toBe(14)
    const total = d.north.hcp + d.east.hcp + d.south.hcp + d.west.hcp
    expect(total).toBe(40)
  })

  it('gives every hand thirteen cards', () => {
    const d = parseOnelineDeal(DEAL)
    for (const seat of ['north', 'east', 'south', 'west']) {
      expect(d[seat].length, seat).toBe(13)
    }
  })

  it('handles a void', () => {
    const d = parseOnelineDeal(
      'n AKQJT98765432... e .AKQJT98765432.. s ..AKQJT98765432. w ...AKQJT98765432',
    )
    expect(d.north.hearts).toEqual([])
    expect(d.north.spades).toHaveLength(13)
  })

  it('returns null for anything that is not a deal', () => {
    expect(parseOnelineDeal('Generated 156 hands')).toBeNull()
    expect(parseOnelineDeal('')).toBeNull()
    expect(parseOnelineDeal('n AKQ.J6.K42.95')).toBeNull()
  })

  it('returns null rather than showing a short deal', () => {
    // 51 cards. Rendering this would quietly display a 12-card hand, which is
    // worse than skipping the line.
    expect(parseOnelineDeal(DEAL.replace('AKQT3', 'AKQT'))).toBeNull()
  })
})

describe('parseOnelineDeals', () => {
  it('skips the statistics lines mixed in with deals', () => {
    const block = [DEAL, DEAL, 'Generated 156 hands', 'Produced 2 hands'].join('\n')
    expect(parseOnelineDeals(block)).toHaveLength(2)
  })
  it('returns an empty list for output in another format', () => {
    expect(parseOnelineDeals('   1.\nA K Q  6 5 2  J 7 4  9 8')).toEqual([])
  })
})

describe('parsePrintallDeal', () => {
  // Real engine output: the same 200 deals in both formats, the first 60 each
  // with a suit of ten or more cards, where hands run into each other and the
  // columns cannot simply be sliced.
  const here = dirname(fileURLToPath(import.meta.url))
  const read = (f) => readFileSync(join(here, '__fixtures__', f), 'utf8')
  const oneline = read('deals.oneline.txt').trim().split('\n')
  const printall = read('deals.printall.txt')
    .split(/\n(?=\s*\d+\.\n)/)
    .map((s) => s.trim())
    .filter(Boolean)

  it('reads back every deal the engine printed', () => {
    expect(oneline).toHaveLength(200)
    expect(printall).toHaveLength(200)
    printall.forEach((block, i) => {
      expect(parsePrintallDeal(block), `deal ${i + 1}`).toEqual(parseOnelineDeal(oneline[i]))
    })
  })

  it('reads a deal with a trailing blank line, as the page holds it', () => {
    expect(parsePrintallDeal(printall[0] + '\n\n')).toEqual(parseOnelineDeal(oneline[0]))
  })

  it('rejects text that is not a deal', () => {
    expect(parsePrintallDeal('')).toBeNull()
    expect(parsePrintallDeal('   1.\nA K Q\n')).toBeNull()
    // A card missing from west: twelve cards, not a deal.
    expect(parsePrintallDeal(printall[100].replace(/ (\S) $/m, '   '))).toBeNull()
  })

  it('parseDeal takes either format', () => {
    expect(parseDeal(oneline[5])).toEqual(parseDeal(printall[5]))
    expect(parseDeal('[Board "1"]')).toBeNull()
  })
})

describe('parsePbnDeal', () => {
  const ONE = 'n K97.A86.Q2.AJ983 e Q6.KQT9.JT87.KQ5 s AJT32.J32.K53.T7 w 854.754.A964.642'
  it('reads the Deal tag of a board', () => {
    const board =
      '[Board "1"]\n[Dealer "E"]\n' +
      '[Deal "N:K97.A86.Q2.AJ983 Q6.KQT9.JT87.KQ5 AJT32.J32.K53.T7 854.754.A964.642"]\n'
    expect(parsePbnDeal(board)).toEqual(parseOnelineDeal(ONE))
    expect(parseDeal(board)).toEqual(parseOnelineDeal(ONE))
  })
  it('rotates a deal that starts from another seat', () => {
    const tag = '[Deal "E:Q6.KQT9.JT87.KQ5 AJT32.J32.K53.T7 854.754.A964.642 K97.A86.Q2.AJ983"]'
    expect(parsePbnDeal(tag)).toEqual(parseOnelineDeal(ONE))
  })
  it('reads voids, which PBN writes as nothing between the dots', () => {
    const tag = '[Deal "N:AKQ9876543.A2..4 .QJ7543.J62.K862 T.986.743.AQJ973 J2.KT.AKQT985.T5"]'
    expect(parsePbnDeal(tag)?.north.diamonds).toEqual([])
  })
  it('returns null without a Deal tag', () => {
    expect(parsePbnDeal('[Board "1"]')).toBeNull()
  })
})
