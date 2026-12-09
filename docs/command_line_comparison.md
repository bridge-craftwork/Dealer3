# Command-line switches: dealer3 vs dealer.exe vs DealerV2_4

Three implementations of the same idea:

1. **dealer.exe** — Hans van Staveren's original, maintained by Henk Uijterwaal.
2. **dealer3** — this project.
3. **DealerV2_4** — Greg Morse's expanded version.

## The table is generated

The dealer3 column is read from the argument parser at test time, not written
down, because the hand-maintained version of this document drifted: it listed
`-R` as unimplemented months after it shipped, never gained `--input-deals`,
`--timeout`, `--stats-on` or `--batch-size`, and still claimed "v0.2.0, 18
switches" when there were 24.

`dealer/src/switches.rs` holds the part no program here can answer — what the
other two implementations do — and `cargo test -p dealer` fails when a switch is
added without a row, or when this file falls behind. Regenerate with:

```bash
UPDATE_DOCS=1 cargo test -p dealer
```

<!-- BEGIN GENERATED: switches -->

dealer3 implements **43 of the 52 switches** listed here. The dealer3 column is read from the argument parser itself, so it cannot drift; the other two columns are reference data (see `dealer/src/switches.rs` for their provenance).

In the dealer3 column ✅ is implemented and ⚠️ means the switch is parsed and then refused with an explanation, so a script using it gets told rather than ignored. In the other two columns ✅ means the same meaning, ⚠️ a different one, and — not present at all.

### Generation

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `-p`, `--produce` | Stop after N deals have matched | ✅ | ✅ | ✅ | Default 40, as in the original. |
| `-g`, `--generate` | Stop after dealing N hands | ✅ | ✅ | ✅ | Default 10,000,000. Whichever limit is reached first ends the run. |
| `-s`, `--seed` | Random seed | ✅ | ✅ | ✅ | Default is the clock. dealer3 has its own RNG (xoshiro256++), so a seed does not reproduce dealer.exe's deals — that went with legacy mode. |
| `-t`, `--timeout` | Give up after N seconds | ✅ | — | — |  |
| `--round-robin` | Divide -p among the hand types: one of each per round | ✅ | — | — | Deals, classifies, and takes the deal only if its `HandType_` still has room in the round. `-p 20` over five types is four of each, on any seed; a remainder makes a partial round from whichever types turn up next, none taking more than its share of it. `HandType_X_Share` weights the round and defaults to 1, so `= 3` puts three of that type in every one. Exact by construction, where levelling is exact on average and inherits the error in the rate it measured. For a set generated once and handed to a class; not for BBO, which runs a script live with nothing to over-generate from. Independent of `--level` and useful with it: that writes the scenario, this shapes the file. |
| `--level` | Level the scenario's hand types and deal it, in one run | ✅ | — | — | Two passes over the same stream: one to find out how often each `HandType_*` comes up, one to deal the levelled copy. `-p` sizes the second; the first stops when the rarest type is worth dividing by, bounded by `--level-measure` and `--level-timeout`. Add `--write-leveled` to keep the scenario it generated. |
| `--write-leveled` | Write a copy of the script with its hand types levelled | ✅ | — | — | Measures how often each `HandType_*` variable comes up, works out the keep rate for each, and writes them into the copy. The measuring run sizes itself — see `--level-measure`. The target mix comes from the script's `HandType_*_Share` declarations unless `--level-target` overrides them. See `docs/leveling-guide.md`. |
| `--level-target` | Target mix when levelling: even, or one weight per hand type | ✅ | — | — | Overrides the script's own `HandType_*_Share` declarations, as `-s` overrides `seed`. Without either, the mix is even. |
| `--level-budget` | Budget when levelling, in deals dealt per deal kept | ✅ | — | — | When a target costs more than this, exactness is relaxed rather than the rarest type sacrificed: every type moves the same fraction toward its target. |
| `--level-measure` | Most deals to produce while characterizing a scenario | ✅ | — | — | A ceiling, not a target: measuring stops as soon as the rarest hand type has been seen enough times to divide by, which is what sets the precision of the whole levelling. How many deals that takes depends on how rare that type is — ten thousand for one at 5% of qualifying deals, a million for one at 0.2% — so it is worked out rather than chosen. |
| `--level-timeout` | Seconds to spend characterizing a scenario before giving up | ✅ | — | — | Reaching it is not an error: the levelling is written with whatever was measured, and the shortfall is reported and stamped into the file. |
| `--param` | Fill a script parameter: `--param 1=west` puts `west` where `$1` stands | ✅ | — | ⚠️ -0 to -9 set $0 to $9 | DealerV2_4's spelling collides with dealer.exe's swapping switches, which win, so only the switch differs — a script written for it is unchanged. A parameter is source rather than a value: a compass, a number, a shape, even a function name, so `$9($0)` with `--param 9=hcp --param 0=west` is `hcp(west)`. Unlike DealerV2_4, a `$n` nothing supplies is an error rather than an empty space — unless the script declares its own default with a `# param 1 = 15` comment, which takes effect when no switch overrides it. |
| `--rnd-seed` | Shift the stream `rnd()` draws from | ✅ | — | — | `rnd()` is reproducible without it. The original draws from the generator it shuffles with, so calling it there changes the deals; dealer3 keeps the two apart. |
| `-0` | No swapping (the default) | ✅ | ✅ | ⚠️ -x MODE | The three swapping switches override one another, so the last one wins. |
| `-2` | Two-way swapping: deal each shuffle again with East and West exchanged | ✅ | ✅ | ⚠️ -x MODE | Refused alongside a predeal to East or West, which it would move. The original allows it and loses the predealt cards without saying so. |
| `-3` | Three-way swapping: six deals a shuffle, rotating East, South and West | ✅ | ✅ | ⚠️ -x MODE | `predeal north` still works, since North never moves — a fixed hand against six defensive layouts is what the switch is for. |

### Output

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `-u` | Upper-case the honour cards in output | ✅ | ✅ | ✅ | Accepted and ignored, because it does nothing in dealer.exe either: `-u` sets a flag read only by the `representation` macro in `dealer.c`, and that macro is never invoked — every output path uses `ucrep` directly. Verified; the reference binary's output is byte-identical with and without it. dealer3's honours are upper case too, so the switch is accepted rather than refused and a command line carrying it still runs. `-v` says so. DealerV2_4 also accepts it and ignores it: `u` is in its option string and `mainsubs.c:212-214` toggles a flag that only a debug print reads (from the source; not run). |
| `--interleave` | Order the output so each hand type appears before any repeats | ✅ | — | — | Needs `HandType_*` variables to classify against. Rare types are spread across the run rather than exhausted early. See `docs/leveling-guide.md`. |
| `-f`, `--format` | Output format | ✅ | — | — | The original selects a format with an `action` statement instead. `-f none` writes no deals and keeps the statistics, for a run that only wants its `average` and `frequency` results. |
| `--dd-tags` | Which double-dummy tags a PBN export writes | ✅ | — | — | dealer3's own. `none`, `optimum` (the default), `tricks` or `both`: the two PBN encodings are redundant and which one a consumer wants depends on the consumer. Only for a deal that already knows all twenty cells — one read from a solved library, or one whose script asked for every cell. Nothing is solved to fill a tag, so choosing an output format never decides how long a run takes. |
| `-d`, `--dealer` | Dealer position | ✅ | — | — | The original uses the `dealer` statement, which dealer3 also accepts. |
| `--vulnerable` | Vulnerability | ✅ | — | ⚠️ -P sets vulnerability for par | Long form only. `-v` is verbose, as in the original — this was the 0.2.0 breaking change. |
| `-v`, `--verbose` | Toggle the closing statistics | ✅ | ✅ | ✅ |  |
| `-X`, `--stats-on` | Force statistics on, past any -v | ✅ | ✅ | ⚠️ -X exports predeal holdings | In dealer.exe's getopt string but not its usage line. DealerV2_4 reuses the letter for something else entirely. |
| `-q`, `--quiet` | Suppress the deals, keep the statistics | ✅ | ✅ | ✅ |  |
| `-m`, `--progress` | Progress meter | ✅ | ✅ | ✅ | Every 10,000 deals. |
| `-V`, `--version` | Print the version and exit | ✅ | ✅ | ✅ |  |
| `--license` | Print the licence and exit | ✅ | — | — |  |
| `--credits` | Print credits and exit | ✅ | — | — |  |
| `-h`, `--help` | Print help and exit | ❌ | ✅ | ✅ |  |

### Predeal

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `-N`, `--north` | Predeal cards to North | ✅ | — | ✅ | Format `S8743,HA9,D642,CQT64`, as DealerV2_4 writes it. |
| `-E`, `--east` | Predeal cards to East | ✅ | — | ✅ |  |
| `-S`, `--south` | Predeal cards to South | ✅ | — | ✅ |  |
| `-W`, `--west` | Predeal cards to West | ✅ | — | ✅ |  |

### Reporting

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `--params` | List the script parameters and their declared defaults, without running | ✅ | — | — | A parameterised script handed on without the invocation that goes with it is otherwise unrunnable: nothing in the file says what `$3` was meant to be. This reads the script and stops, listing every `$n` it uses, the default its `# param n = ...` line declares and what that line says it is for. With `--stats-json`, the same as JSON for a build script to fill in. |
| `--stats-json` | Report the statistics as JSON instead of tables | ✅ | — | — | For a tool rather than a reader: full precision, and the sample size behind each average. Pair with `-q` for a stdout that is nothing but JSON. See `docs/leveling-guide.md`. |
| `-C`, `--CSV` | Write a CSV report to a file | ✅ | — | ✅ | Appends by default; `w:filename` truncates. Driven by the `csvrpt` statement. |
| `-T`, `--title` | Title for PBN output | ✅ | — | ✅ |  |

### Performance

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `-R`, `--threads` | Worker threads, 0 to auto-detect | ✅ | — | ✅ | DealerV2_4 uses it for its double-dummy solver; here it parallelises generation. |
| `--batch-size` | Work units per batch when parallel | ✅ | — | — |  |

### Reading deals in

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `--input-deals` | Filter deals from a file instead of generating | ✅ | ⚠️ -l replays from a library file by index | ⚠️ -L names a library path: Pavlicek's solved-deal library, in ZRD format | Reads a Pavlicek `.zrd` library, PBN or one-line, decided by the content, `-` for stdin. Unrecognised lines are skipped, so check the reported count. |
| `--input-offset` | Start a solved-deal library at this record | ✅ | — | ⚠️ `-s` doubles as the offset: it counts 1000-record blocks to skip | Counts records, separators included, not deals. Without it the seed picks the starting record, so a library run reproduces from `-s` the way a generated one does. DealerV2_4's block skip is not followed: it makes a seed mean different deals in different libraries, an error in a small one, and adjacent seeds adjacent blocks. |
| `--input-limit` | Read this many deals from a solved-deal library | ✅ | — | — | Counts deals, so separators do not spend it. Only the window is read. More than the library holds wraps round and repeats deals, which `average` and `frequency` then count twice; the run says when that happened. |
| `--rotate` | Offer each supplied deal in all four rotations | ✅ | — | — | Each deal read is tried as read, then turned one, two and three seats clockwise, its double-dummy table turned with it. Each rotation is one deal toward `-p` and `-g`; the seed, `--input-offset` and `--input-limit` still count records, so a seed names the same records. Dealer and vulnerability follow the board as printed. PBN output carries `[InputRecord]` and `[Rotation]` tags. Off by default; a curated set usually wants it off. |

### Recognised but not supported

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `-e` | Exhaust mode | ⚠️ rejected with a message | ⚠️ compiled out; prints "not included" | — | Never finished in the original either. |
| `-l` | Replay deals from a library file | ⚠️ rejected with a message | ✅ | — | `--input-deals` covers this use case in dealer3's own way. |
| `--legacy` | The old single-threaded RNG mode | ⚠️ rejected with a message | — | — | Removed in 0.5.0; still parsed so a script using it gets an explanation. |

### Not implemented

| Switch | What it does | dealer3 | dealer.exe | DealerV2_4 | Notes |
|---|---|---|---|---|---|
| `-M` | Double-dummy solver mode — nothing to implement | ❌ | — | ✅ | It prints nothing. DealerV2_4's own docs describe it as "1 Single result mode; 2 all 20 strain-compass combinations" (`docs/Handstat_layout.txt`), so it chooses how the DDS library is called, not what comes out — and DealerV2_4 switches to mode 2 by itself whenever `par` or `trix` needs it. dealer3 has no such choice to offer: results are kept per (deal, denomination, declarer) and travel with their deal, so asking once costs one search, asking twenty costs twenty, and asking again costs nothing. |
| `-U` | DealerServer path | ❌ | — | ✅ |  |
| `-O` | OPC evaluation for the opener | ❌ | — | ✅ |  |
| `-D` | Debug verbosity 0-9 | ❌ | — | ✅ |  |
| `-L` | Path to the RP library the deals are read from | ❌ | — | ✅ | DealerV2_4's own library switch, and the same idea as dealer.exe's `-l`: deals that arrive with their double-dummy results already worked out, so `tricks()` is a lookup rather than a search. Different libraries — Pavlicek's ZRD here, Ginsberg's `library.dat` there. DealerV2_4 has no `-l`. |
<!-- END GENERATED: switches -->

## Sources

dealer.exe's switches are its own getopt string, from `dealer.c` in
`Dealer-cleanup`:

```c
getopt (argc, argv, "023ehuvmqXp:g:s:l:V")
```

`-X` is in there but missing from the program's own usage line, so the usage
line is not a reliable source for what it accepts.

DealerV2_4's column comes from `dealer_vs_dealer2_switches.md`, compiled from
its manual. Treat it as the weaker of the two columns. Both are now tested for
whether a switch exists at all, against option strings read from each program's
source (`dealer/tests/data/reference_option_strings.txt`), but not for what it
means there.

## The `-v` breaking change

dealer3 0.1 used `-v` for vulnerability. dealer.exe uses it for verbose, and
compatibility with dealer.exe matters more, so 0.2.0 moved vulnerability to
`--vulnerable` (long form only) and gave `-v` its original meaning. See
`CHANGELOG.md`.

## Where the letters collide

Three letters mean different things in different implementations, which is why
the table marks them ⚠️ rather than ✅:

- `-X` — force statistics on (dealer.exe, dealer3) vs export predeal holdings
  (V2_4).
- `-l` — replay from a library by index (dealer.exe). DealerV2_4 has no `-l`;
  its library switch is `-L`, naming a Pavlicek ZRD library.
  dealer3 does neither; `--input-deals` covers the first use case in its own
  way.
- `-P` — vulnerability for par in V2_4; dealer3 uses `--vulnerable`.
