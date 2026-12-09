//! The body of a generate loop, shared by the two front ends.
//!
//! The command line and the browser each need their own loop: one draws deals
//! through a rayon batch or a PBN file and writes to a terminal, the other
//! answers to a JavaScript clock and hands deals back to a page. Those are real
//! differences. What sits *inside* the loop is not — classifying a deal against
//! the script's `HandType_*` and `LevelType_*` variables, accumulating its
//! `average` and `frequency` statements, and deciding when a measuring run has
//! learnt enough — and that had been written twice, comment for comment, in
//! `dealer/src/main.rs` and `wasm/src/lib.rs`.
//!
//! Twice meant drift. `mentions_hand_type` tagging reached only the browser;
//! the terminal prints the offending deal when two hand types overlap and the
//! browser does not; the rule for when a measuring run has enough was a single
//! pass with an early stop on one side and a probe that sized a second pass on
//! the other. The last of those is the one that mattered — it decides how
//! precise a levelling is, and a levelling that is measured badly is wrong
//! quietly and permanently.
//!
//! So the loop stays with the front end and its body moves here.
//!
//! # What this deliberately does not do
//!
//! It does not merge the [`EvalContext`]s a matching deal gets. Each block —
//! the condition, the `average`s, the classification — starting a fresh
//! context is what gives a `rnd()` in one a different draw from a `rnd()` in
//! another, which is what the original does, evaluating them as separate
//! calls. Sharing one context would be faster and would change the numbers.
//!
//! So where the boundaries fall is compatibility, not preference, and not a
//! thing for two front ends to each decide: [`RunAccumulator::observe`] builds
//! its own. The condition and `printes` stay with the caller, which builds its
//! own for those.

pub mod dd_demand;
pub mod deal_input;
pub mod rotate;
pub mod run;
pub mod script;

pub use rotate::{Provenance, Rotated};

pub use script::{deal_script, ScriptDeals, ScriptOptions};

/// Deals from a file, each with the double-dummy table it arrived with.
///
/// The engine's use of [`deal_input::read`], kept apart from it: reading a file
/// is decoding and nothing else. What this adds is the shape a run wants —
/// pairs ready to hand to [`run::Deals::Given`], where each table travels with
/// its own deal.
///
/// Nothing is put in a shared store. A table belongs to one deal, lives as long
/// as that deal does, and goes with it when the filter throws it away.
///
/// `window` is which part of a solved-deal library to read — where to start and
/// how much to take. [`deal_input::Window::all`] reads the file as it stands.
pub fn deals_from_file(
    path: &str,
    window: deal_input::Window,
) -> Result<(Vec<run::SolvedDeal>, deal_input::InputReport), String> {
    let (records, report) = deal_input::read(path, window)?;
    Ok((to_solved(records), report))
}

/// The same, from bytes a caller already holds.
///
/// What a front end without a filesystem needs: a page handed a file, or a
/// library fetched over the network. It reaches the same reader as
/// [`deals_from_file`] — the difference between the two is where the bytes came
/// from, and it stops there.
pub fn deals_from_bytes(
    bytes: &[u8],
    window: deal_input::Window,
) -> Result<(Vec<run::SolvedDeal>, deal_input::InputReport), String> {
    let (records, report) = deal_input::read_bytes(bytes, window)?;
    Ok((to_solved(records), report))
}

/// Deals to run over, as [`open_input_deals`] found them.
pub enum InputDeals {
    /// Read whole, with what reading found: text, which has to be read to be
    /// counted.
    Given(Vec<run::SolvedDeal>, deal_input::InputReport),
    /// A library, read as the run asks for deals. What it found is in the
    /// run's report, once there is something to say.
    Streamed(Box<dyn run::DealStream>),
}

impl InputDeals {
    /// The same deals, each offered in all four rotations (#143).
    ///
    /// Either kind comes back as a stream, because a rotated deal has to say
    /// which record and rotation it is, and a stream is what can say so. Deals
    /// read whole become a [`rotate::Listed`] first, and their report then
    /// arrives with the run's, as a library's does.
    ///
    /// What is read is unchanged: a window counts records, so a seed names the
    /// same records with or without this.
    pub fn rotated(self) -> InputDeals {
        match self {
            InputDeals::Given(deals, report) => {
                InputDeals::Streamed(Box::new(Rotated::new(rotate::Listed::new(deals, report))))
            }
            InputDeals::Streamed(stream) => InputDeals::Streamed(Box::new(Rotated::new(stream))),
        }
    }
}

/// Deals from a file or standard input, streamed when they are a library (#21).
///
/// [`deals_from_file`] reads a library into memory before the run begins; this
/// hands the run a reader instead, so a run over ten million records holds a
/// batch of them. Text is read whole either way.
pub fn open_input_deals(source: &str, window: deal_input::Window) -> Result<InputDeals, String> {
    Ok(match deal_input::open(source, window)? {
        deal_input::Opened::Library(stream) => InputDeals::Streamed(Box::new(stream)),
        deal_input::Opened::Read(records, report) => InputDeals::Given(to_solved(records), report),
    })
}

impl<R: std::io::Read + std::io::Seek> run::DealStream for deal_input::LibraryStream<R> {
    fn next_deal(&mut self) -> Result<Option<run::SolvedDeal>, String> {
        Ok(self.next_input().map(solved))
    }

    fn carries_tables(&self) -> bool {
        deal_input::LibraryStream::carries_tables(self)
    }

    fn report(&self) -> deal_input::InputReport {
        deal_input::LibraryStream::report(self).clone()
    }

    fn provenance(&self) -> Option<rotate::Provenance> {
        self.last_record().map(|record| rotate::Provenance {
            record,
            rotation: 0,
        })
    }
}

/// Pair each deal with what is already known of its double-dummy answers.
fn to_solved(records: Vec<deal_input::InputDeal>) -> Vec<run::SolvedDeal> {
    records.into_iter().map(solved).collect()
}

/// One deal with what is already known of its double-dummy answers.
///
/// Public for a front end streaming deals of its own: the pairing is the
/// engine's, and a second copy of it would be a second answer to what an
/// unsolved record means.
pub fn solved(record: deal_input::InputDeal) -> run::SolvedDeal {
    let known = match &record.table {
        Some(table) => dealer_dds::DealTricks::from_table(table),
        None => dealer_dds::DealTricks::nothing(),
    };
    (record.deal, known)
}

pub use run::{
    run, DealStream, Deals, LevelingOptions, LevelingReport, MeasureDeals, Phase, Produced, Rows,
    RunHost, RunOptions, RunReport,
};

use dealer_core::Deal;
use dealer_eval::{eval, EvalContext, PointCounts, Variables};
use dealer_parser::{Expr, Program, Statement};
use std::collections::BTreeMap;
use std::ops::Bound;

/// When a measuring run has nothing left to learn.
///
/// A keep is `mix / natural`, so the precision of a levelling is the precision
/// of the rarest category's measured rate and nothing else. The rule is
/// therefore a floor on the *rarest* count rather than a total: a run that has
/// produced a million deals has still learnt nothing about a category it has
/// seen twice.
#[derive(Debug, Clone, Copy)]
pub struct MeasureStop {
    goal: usize,
}

impl MeasureStop {
    /// Stop once every category has been seen `goal` times.
    pub fn new(goal: usize) -> Self {
        MeasureStop { goal }
    }

    /// The rule the command line has always used, at [`dealer_level::MEASURE_GOAL`].
    pub fn standard() -> Self {
        MeasureStop::new(dealer_level::MEASURE_GOAL)
    }

    /// Has every category been seen enough times to divide by?
    ///
    /// False for an empty decomposition: a script naming no categories is not
    /// measuring, and answering "yes, immediately" would stop a run that had
    /// learnt nothing.
    pub fn satisfied(&self, counts: &[usize]) -> bool {
        !counts.is_empty() && counts.iter().all(|n| *n >= self.goal)
    }
}

/// Which categories a produced deal fell into.
///
/// Both are indices into the accumulator's own ordering, and both are `None`
/// when the script declares no such variables — or, for a script whose types do
/// not cover every deal it produces, when this one matched none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Matched {
    /// Index into [`RunAccumulator::hand_type_labels`].
    pub hand_type: Option<usize>,
    /// Index into [`RunAccumulator::leveling_labels`], which is the hand types
    /// unless the script declares `LevelType_` variables of its own.
    pub level_type: Option<usize>,
}

/// What [`RunAccumulator::observe`] made of a deal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observed {
    pub matched: Matched,
    /// False only when a round robin is being filled and this deal's hand type
    /// is already full — or it has none, which in a round robin is the same
    /// answer. The deal was still dealt and still classified; it is simply not
    /// taken, and has left no mark on any count or statistic.
    pub taken: bool,
}

/// What went wrong while observing a deal.
///
/// Carries the deal for [`RunError::Overlap`] because that is the one a reader
/// cannot act on without seeing it: two category definitions written pages
/// apart overlap on a corner neither author had in mind, and the corner is what
/// has to be looked at. The command line prints it; the browser has no terminal
/// to print it to and says so in the message alone.
#[derive(Debug)]
pub enum RunError {
    /// Two categories of the same decomposition claimed one deal.
    Overlap {
        /// `Hand` or `Level`, for the message.
        kind: &'static str,
        first: String,
        second: String,
        deal: Box<Deal>,
    },
    /// An expression could not be evaluated.
    Eval {
        /// What was being evaluated, for the message: a category's name, or
        /// `average` / `frequency`.
        what: String,
        message: String,
    },
    /// Anything else that stopped a run: a script that would not parse, a
    /// levelling that could not be worked out, a caller's own refusal.
    Failed(String),
}

impl From<String> for RunError {
    fn from(message: String) -> Self {
        RunError::Failed(message)
    }
}

impl From<&str> for RunError {
    fn from(message: &str) -> Self {
        RunError::Failed(message.to_string())
    }
}

impl RunError {
    /// The deal that provoked this, when showing it would help.
    pub fn deal(&self) -> Option<&Deal> {
        match self {
            RunError::Overlap { deal, .. } => Some(deal),
            RunError::Eval { .. } | RunError::Failed(_) => None,
        }
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Overlap {
                kind,
                first,
                second,
                deal: _,
            } => write!(
                f,
                "a deal is both `{}` and `{}`. {} types have to partition the deals, \
                 so at most one may match.",
                first, second, kind
            ),
            RunError::Eval { what, message } => write!(f, "{}: {}", what, message),
            RunError::Failed(message) => write!(f, "{}", message),
        }
    }
}

impl std::error::Error for RunError {}

/// One `average` statement's result.
#[derive(Debug, Clone)]
pub struct AverageStat {
    pub label: Option<String>,
    pub value: f64,
    /// How many deals it was measured over, which is what says whether a rare
    /// category was sampled enough to trust.
    pub count: usize,
    /// Whether the expression mentions a `HandType_`, so a front end that draws
    /// shares can tell an average that is one from an average that is not.
    pub is_hand_type: bool,
}

/// One `frequency` statement's result, binned.
#[derive(Debug, Clone)]
pub struct FrequencyStat {
    pub label: Option<String>,
    /// The declared range. `Option` because the AST allows its absence, though
    /// the grammar does not: `frequency` requires a min and a max, so nothing
    /// the parser produces reaches the absent case today.
    pub min: Option<i32>,
    pub max: Option<i32>,
    /// `(value, count)` across the range, including empty bins.
    pub bins: Vec<(i32, usize)>,
    /// Observations outside a declared range.
    pub below: usize,
    pub above: usize,
    /// Every observation, `below` and `above` included.
    pub total: usize,
    /// The two-dimensional form's grid, when the statement had a second
    /// expression. `None` for an ordinary `frequency`.
    pub grid: Option<FrequencyGrid>,
}

/// A two-dimensional `frequency`, as a cross-tabulation ready to print.
///
/// Both axes run low-outliers, then each value in the range, then
/// high-outliers — so a row or column count is `max - min + 3`, which is the
/// original's `high - low + 3`. `counts` is row-major over the first
/// expression.
#[derive(Debug, Clone)]
pub struct FrequencyGrid {
    pub min1: i32,
    pub max1: i32,
    pub min2: i32,
    pub max2: i32,
    pub counts: Vec<Vec<usize>>,
}

impl FrequencyGrid {
    /// The bucket a value falls in: 0 below the range, `max - min + 2` above
    /// it, and its offset plus one within. The original's arithmetic.
    fn bucket(value: i32, min: i32, max: i32) -> usize {
        if value > max {
            (max - min + 2) as usize
        } else if value < min {
            0
        } else {
            (value - min + 1) as usize
        }
    }

    /// Row sums, one per first-expression bucket.
    pub fn row_sums(&self) -> Vec<usize> {
        self.counts.iter().map(|row| row.iter().sum()).collect()
    }

    /// Column sums, one per second-expression bucket.
    pub fn column_sums(&self) -> Vec<usize> {
        let width = self.counts.first().map_or(0, |row| row.len());
        (0..width)
            .map(|column| self.counts.iter().map(|row| row[column]).sum())
            .collect()
    }
}

/// Everything a run gathered, once it is over.
#[derive(Debug, Clone)]
pub struct Stats {
    pub averages: Vec<AverageStat>,
    pub frequencies: Vec<FrequencyStat>,
}

/// One `average` statement, mid-run.
struct Running<'a> {
    label: Option<String>,
    expr: &'a Expr,
    is_hand_type: bool,
    sum: f64,
    count: usize,
}

/// One `frequency` statement, mid-run. Ordered rather than hashed so the tails
/// outside a declared range are a pair of `range` queries.
struct Histogram<'a> {
    label: Option<String>,
    expr: &'a Expr,
    counts: BTreeMap<i32, usize>,
    range: Option<(i32, i32)>,
    /// The second expression and its range, for the two-dimensional form, with
    /// the grid it fills. Counted straight into buckets rather than kept as
    /// raw pairs: the ranges are declared up front, so there is nothing to
    /// decide at the end.
    second: Option<(&'a Expr, (i32, i32))>,
    grid: Vec<Vec<usize>>,
}

/// The body of a generate loop: classify a produced deal and count it.
///
/// Built once per script, then fed every deal the condition accepted. It does
/// not deal, does not render and does not decide when to stop generating —
/// only when a *measuring* run has learnt enough, which it answers through
/// [`RunAccumulator::measure_satisfied`].
pub struct RunAccumulator<'a> {
    hand_type_names: Vec<&'a str>,
    hand_type_labels: Vec<String>,
    hand_type_counts: Vec<usize>,

    /// The levelling decomposition's variables, empty when it is the hand types.
    level_type_names: Vec<&'a str>,
    /// Its labels, which are the hand types' when it declares none of its own.
    leveling_labels: Vec<String>,
    leveling_counts: Vec<usize>,
    /// Which prefix the levelling decomposition came from, for `Measurement`.
    leveling_prefix: &'static str,

    /// `joint[hand type][levelling category]`, empty unless the two differ.
    joint: Vec<Vec<usize>>,

    averages: Vec<Running<'a>>,
    frequencies: Vec<Histogram<'a>>,

    /// A round robin's shape: what one round holds, how many rounds there are,
    /// and how many deals are left over for a partial round at the end. Absent
    /// for an ordinary run, and then nothing is refused.
    round_robin: Option<dealer_level::RoundRobinPlan>,
    /// Leftover slots already given out. At most one per hand type, which is
    /// what keeps a partial round from repeating a type.
    extras_taken: usize,

    produced: usize,
    stop: MeasureStop,

    /// The run's vulnerability, for `par()` and `score()` in a statistic or a
    /// hand-type expression.
    ///
    /// A required argument of `new` rather than a builder like the rest: it was
    /// a builder on `EvalContext`, three of the four places that build one
    /// forgot it, and `par()` silently answered every run as though nobody was
    /// vulnerable. Making it impossible to leave out is the fix.
    vulnerability: dealer_core::Vulnerability,
}

impl<'a> RunAccumulator<'a> {
    /// Read a script's categories and statistics statements.
    ///
    /// Fails only on a script whose `HandType_X_Share` declarations do not
    /// resolve — refused here rather than after a run, so a mixed-up set of
    /// shares costs nothing.
    pub fn new(
        program: &'a Program,
        stop: MeasureStop,
        vulnerability: dealer_core::Vulnerability,
    ) -> Result<Self, String> {
        let hand_type_names = dealer_level::hand_types(program);
        let hand_type_labels: Vec<String> = hand_type_names
            .iter()
            .map(|n| dealer_level::hand_type_label(n).to_string())
            .collect();
        let level_type_names = dealer_level::level_types(program);
        let leveling = dealer_level::leveling_types(program)?;

        let mut averages = Vec::new();
        let mut frequencies = Vec::new();
        for statement in &program.statements {
            if let Statement::Action {
                averages: avg_specs,
                frequencies: freq_specs,
                ..
            } = statement
            {
                for a in avg_specs {
                    averages.push(Running {
                        label: a.label.clone(),
                        expr: &a.expr,
                        is_hand_type: dealer_level::mentions_hand_type(&a.expr),
                        sum: 0.0,
                        count: 0,
                    });
                }
                for f in freq_specs {
                    let second = f.second.as_ref().map(|(expr, range)| (expr, *range));
                    // Sized from the declared ranges, so every cell exists
                    // before the first deal and nothing grows mid-run.
                    let grid = match (f.range, second) {
                        (Some((min1, max1)), Some((_, (min2, max2)))) => {
                            let width = (max2 - min2 + 3).max(0) as usize;
                            let height = (max1 - min1 + 3).max(0) as usize;
                            vec![vec![0usize; width]; height]
                        }
                        _ => Vec::new(),
                    };
                    frequencies.push(Histogram {
                        label: f.label.clone(),
                        expr: &f.expr,
                        counts: BTreeMap::new(),
                        range: f.range,
                        second,
                        grid,
                    });
                }
            }
        }

        let hand_type_counts = vec![0; hand_type_names.len()];
        let leveling_counts = vec![0; leveling.labels.len()];
        let joint = if level_type_names.is_empty() {
            Vec::new()
        } else {
            vec![vec![0; leveling.labels.len()]; hand_type_names.len()]
        };

        Ok(RunAccumulator {
            round_robin: None,
            extras_taken: 0,
            hand_type_names,
            hand_type_labels,
            hand_type_counts,
            level_type_names,
            leveling_labels: leveling.labels,
            leveling_counts,
            leveling_prefix: leveling.prefix,
            joint,
            averages,
            frequencies,
            produced: 0,
            stop,
            vulnerability,
        })
    }

    /// Deal a round robin: whole rounds of the plan's shape, then a partial
    /// round from whichever types turn up next, up to their share apiece.
    ///
    /// A deal whose type is full is still dealt and still classified — there is
    /// no way to make a rare hand arrive sooner — but it is not taken, and
    /// contributes to nothing.
    pub fn with_round_robin(mut self, plan: dealer_level::RoundRobinPlan) -> Self {
        self.round_robin = Some(plan);
        self
    }

    /// Observe one deal the condition accepted.
    ///
    /// Contexts are built here rather than passed in: where their boundaries
    /// fall is what a `rnd()` in an `average` draws against a `rnd()` in a hand
    /// type, and that is compatibility rather than preference. Drawn exactly
    /// where both front ends drew them — one shared by the `average`s and the
    /// `frequency`s, one for the hand types, one for the levelling types — and
    /// each built only when something needs it.
    ///
    /// A round robin reverses the first two, because it has to: whether a deal
    /// counts at all is a question about its hand type, and a deal that turns
    /// out not to be wanted must leave no trace in an `average`. So it
    /// classifies first and averages second, and a script with `rnd()` in both
    /// an `average` and a `HandType_` draws them the other way round from the
    /// same deal. `--round-robin` is a new mode with nothing to be compatible
    /// with, where a plain `-p` has dealer.exe behind it.
    ///
    /// `cache` is the caller's per-thread scratch, and the reason this takes
    /// it rather than making one: a context that builds its own allocates, and
    /// this builds up to three of them per produced deal. Emptied here, once,
    /// so the three share what they work out — a value the `average`s need is
    /// not worked out again for the hand types — and so nothing a previous deal
    /// left behind can be read. `&mut` is what makes that a compile-time fact
    /// rather than a discipline: see [`dealer_eval::VarCache`].
    pub fn observe<'d, 'v>(
        &mut self,
        deal: &'d Deal,
        variables: &'v Variables<'v>,
        counts: Option<&'v PointCounts>,
        dd_tricks: &'d dealer_dds::DealTricks,
        cache: &'d mut dealer_eval::VarCache<'v>,
    ) -> Result<Observed, RunError> {
        let cache = cache.start_deal();
        if let Some(plan) = self.round_robin.clone() {
            let hand_type = self.pick_hand_type(deal, variables, counts, dd_tricks, cache)?;
            // Untyped deals are not wanted either: a round robin is a statement
            // about the categories, and a deal in none of them is in no round.
            //
            // A type the complete rounds have paid for may still take from the
            // leftovers, up to one more round's worth of itself and no further
            // — which is what makes the partial round at the end a round rather
            // than a repeat.
            let wanted = match hand_type {
                Some(i) if self.hand_type_counts[i] < plan.owed(i) => true,
                Some(i)
                    if self.hand_type_counts[i] < plan.owed(i) + plan.per_round[i]
                        && self.extras_taken < plan.remainder =>
                {
                    self.extras_taken += 1;
                    true
                }
                _ => false,
            };
            if !wanted {
                return Ok(Observed {
                    matched: Matched {
                        hand_type,
                        level_type: None,
                    },
                    taken: false,
                });
            }
            let level_type =
                self.pick_level_type(hand_type, deal, variables, counts, dd_tricks, cache)?;
            self.accumulate_statistics(deal, variables, counts, dd_tricks, cache)?;
            self.count(hand_type, level_type);
            return Ok(Observed {
                matched: Matched {
                    hand_type,
                    level_type,
                },
                taken: true,
            });
        }

        self.accumulate_statistics(deal, variables, counts, dd_tricks, cache)?;
        let hand_type = self.pick_hand_type(deal, variables, counts, dd_tricks, cache)?;
        let level_type =
            self.pick_level_type(hand_type, deal, variables, counts, dd_tricks, cache)?;
        self.count(hand_type, level_type);
        Ok(Observed {
            matched: Matched {
                hand_type,
                level_type,
            },
            taken: true,
        })
    }

    /// The `average` and `frequency` statements, over one taken deal.
    fn accumulate_statistics<'d, 'v>(
        &mut self,
        deal: &'d Deal,
        variables: &'v Variables<'v>,
        counts: Option<&'v PointCounts>,
        dd_tricks: &'d dealer_dds::DealTricks,
        cache: &'d dealer_eval::VarCache<'v>,
    ) -> Result<(), RunError> {
        if self.averages.is_empty() && self.frequencies.is_empty() {
            return Ok(());
        }
        let ctx = EvalContext::for_deal(
            deal,
            variables,
            counts,
            self.vulnerability,
            dd_tricks,
            cache,
        );
        for average in self.averages.iter_mut() {
            let value = eval(average.expr, &ctx).map_err(|e| RunError::Eval {
                what: "Average evaluation error".to_string(),
                message: e.to_string(),
            })?;
            average.sum += value as f64;
            average.count += 1;
        }
        for frequency in self.frequencies.iter_mut() {
            let value = eval(frequency.expr, &ctx).map_err(|e| RunError::Eval {
                what: "Frequency evaluation error".to_string(),
                message: e.to_string(),
            })?;
            *frequency.counts.entry(value).or_insert(0) += 1;

            // The two-dimensional form counts into the grid as well, so the
            // one-dimensional numbers stay available beside it.
            if let (Some((expr2, (min2, max2))), Some((min1, max1))) =
                (frequency.second, frequency.range)
            {
                let value2 = eval(expr2, &ctx).map_err(|e| RunError::Eval {
                    what: "Frequency evaluation error".to_string(),
                    message: e.to_string(),
                })?;
                let row = FrequencyGrid::bucket(value, min1, max1);
                let column = FrequencyGrid::bucket(value2, min2, max2);
                if let Some(cell) = frequency.grid.get_mut(row).and_then(|r| r.get_mut(column)) {
                    *cell += 1;
                }
            }
        }
        Ok(())
    }

    fn pick_hand_type<'d, 'v>(
        &self,
        deal: &'d Deal,
        variables: &'v Variables<'v>,
        counts: Option<&'v PointCounts>,
        dd_tricks: &'d dealer_dds::DealTricks,
        cache: &'d dealer_eval::VarCache<'v>,
    ) -> Result<Option<usize>, RunError> {
        if self.hand_type_names.is_empty() {
            return Ok(None);
        }
        let ctx = EvalContext::for_deal(
            deal,
            variables,
            counts,
            self.vulnerability,
            dd_tricks,
            cache,
        );
        pick(&self.hand_type_names, &ctx, deal, "Hand")
    }

    /// The levelling decomposition, which is usually the hand types — and then
    /// their counts serve for both, rather than classifying twice.
    fn pick_level_type<'d, 'v>(
        &self,
        hand_type: Option<usize>,
        deal: &'d Deal,
        variables: &'v Variables<'v>,
        counts: Option<&'v PointCounts>,
        dd_tricks: &'d dealer_dds::DealTricks,
        cache: &'d dealer_eval::VarCache<'v>,
    ) -> Result<Option<usize>, RunError> {
        if self.level_type_names.is_empty() {
            return Ok(hand_type);
        }
        let ctx = EvalContext::for_deal(
            deal,
            variables,
            counts,
            self.vulnerability,
            dd_tricks,
            cache,
        );
        pick(&self.level_type_names, &ctx, deal, "Level")
    }

    /// Add a taken deal to the counts.
    fn count(&mut self, hand_type: Option<usize>, level_type: Option<usize>) {
        if let Some(i) = hand_type {
            self.hand_type_counts[i] += 1;
        }
        if let Some(i) = level_type {
            self.leveling_counts[i] += 1;
            if let (Some(g), false) = (hand_type, self.joint.is_empty()) {
                self.joint[g][i] += 1;
            }
        }
        self.produced += 1;
    }

    /// Has the levelling decomposition been seen enough times to divide by?
    ///
    /// The whole of what a measuring run is for. A front end checks it once per
    /// produced deal and stops when it turns true.
    pub fn measure_satisfied(&self) -> bool {
        self.stop.satisfied(&self.leveling_counts)
    }

    /// How many times the rarest levelling category has been seen.
    ///
    /// What the precision of a levelling rests on, and so the honest measure of
    /// how far a characterizing pass has got: a run that has produced a million
    /// deals is no further along than its scarcest category says it is.
    pub fn rarest_measured(&self) -> usize {
        self.leveling_counts.iter().copied().min().unwrap_or(0)
    }

    /// Deals observed, which is the run's produced count.
    pub fn produced(&self) -> usize {
        self.produced
    }

    /// The script's hand types, in declaration order, without their prefix.
    pub fn hand_type_labels(&self) -> &[String] {
        &self.hand_type_labels
    }

    /// How many produced deals matched each, parallel to the labels.
    pub fn hand_type_counts(&self) -> &[usize] {
        &self.hand_type_counts
    }

    /// The levelling decomposition's labels, which are the hand types' unless
    /// the script declares `LevelType_` variables of its own.
    pub fn leveling_labels(&self) -> &[String] {
        &self.leveling_labels
    }

    /// How many produced deals matched each, parallel to those labels.
    pub fn leveling_counts(&self) -> &[usize] {
        &self.leveling_counts
    }

    /// Whether the script declares a levelling decomposition of its own.
    ///
    /// False says the levelling categories *are* the hand types, so the two
    /// sets of counts are the same numbers under the same names, and a caller
    /// reporting both would print each twice.
    pub fn levels_on_level_types(&self) -> bool {
        !self.level_type_names.is_empty()
    }

    /// What was measured, in the form the levelling arithmetic reads.
    ///
    /// `generated` is the caller's: this counts what the condition accepted and
    /// has no idea how many deals it was offered.
    pub fn measurement(&self, generated: usize) -> dealer_level::Measurement {
        dealer_level::Measurement {
            produced: self.produced,
            generated,
            names: self.leveling_labels.clone(),
            // As declared, which is what the generated block has to reference:
            // the levelling decomposition when the script names one, the hand
            // types otherwise.
            variables: if self.level_type_names.is_empty() {
                self.hand_type_names.iter().map(|n| n.to_string()).collect()
            } else {
                self.level_type_names
                    .iter()
                    .map(|n| n.to_string())
                    .collect()
            },
            counts: self.leveling_counts.clone(),
            prefix: self.leveling_prefix,
            groups: if self.joint.is_empty() {
                Vec::new()
            } else {
                self.hand_type_labels.clone()
            },
            joint: self.joint.clone(),
        }
    }

    /// The `average` and `frequency` results, binned.
    pub fn finish(self) -> Stats {
        let averages = self
            .averages
            .into_iter()
            .map(|a| AverageStat {
                label: a.label,
                value: if a.count > 0 {
                    a.sum / a.count as f64
                } else {
                    0.0
                },
                count: a.count,
                is_hand_type: a.is_hand_type,
            })
            .collect();

        let frequencies = self
            .frequencies
            .into_iter()
            .map(|f| {
                let histogram = f.counts;
                let total: usize = histogram.values().sum();
                let (lo, hi) = match f.range {
                    Some((lo, hi)) => (lo, hi),
                    None => (
                        histogram.keys().copied().min().unwrap_or(0),
                        histogram.keys().copied().max().unwrap_or(0),
                    ),
                };
                FrequencyStat {
                    label: f.label,
                    min: f.range.map(|(lo, _)| lo),
                    max: f.range.map(|(_, hi)| hi),
                    bins: (lo..=hi)
                        .map(|v| (v, histogram.get(&v).copied().unwrap_or(0)))
                        .collect(),
                    // Excluded rather than `hi + 1`, which overflows on a
                    // range ending at `i32::MAX`.
                    below: histogram.range(..lo).map(|(_, v)| v).sum(),
                    above: histogram
                        .range((Bound::Excluded(hi), Bound::Unbounded))
                        .map(|(_, v)| v)
                        .sum(),
                    total,
                    grid: f.second.and_then(|(_, (min2, max2))| {
                        f.range.map(|(min1, max1)| FrequencyGrid {
                            min1,
                            max1,
                            min2,
                            max2,
                            counts: f.grid,
                        })
                    }),
                }
            })
            .collect();

        Stats {
            averages,
            frequencies,
        }
    }
}

/// Which of `names` this deal is, refusing two.
///
/// Two matching is refused rather than resolved: the categories are meant to
/// partition the deals, and a tag that silently picked the first would leave a
/// practice set quietly wrong about what it contains.
fn pick(
    names: &[&str],
    ctx: &EvalContext,
    deal: &Deal,
    kind: &'static str,
) -> Result<Option<usize>, RunError> {
    let mut matched: Option<usize> = None;
    for (i, name) in names.iter().enumerate() {
        let value = dealer_eval::eval_variable(name, ctx).map_err(|e| RunError::Eval {
            what: format!("{} type `{}` could not be evaluated", kind, name),
            message: e.to_string(),
        })?;
        if value != 0 {
            if let Some(first) = matched {
                return Err(RunError::Overlap {
                    kind,
                    first: names[first].to_string(),
                    second: (*name).to_string(),
                    deal: Box::new(deal.clone()),
                });
            }
            matched = Some(i);
        }
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dealer_core::FastDealGenerator;
    use dealer_eval::extract_variables;

    /// Run `count` deals from a fixed seed through an accumulator, accepting
    /// every one. The condition is the front end's business, so the tests give
    /// it nothing to reject and watch what the body does with what it sees.
    fn observe_all(
        program: &Program,
        stop: MeasureStop,
        count: usize,
    ) -> (RunAccumulator<'_>, Vec<Matched>) {
        let variables = extract_variables(program);
        let mut acc = RunAccumulator::new(program, stop, dealer_core::Vulnerability::default())
            .expect("accumulator");
        let mut generator = FastDealGenerator::new(20260829);
        let mut cache = dealer_eval::VarCache::new();
        let mut matched = Vec::new();
        for _ in 0..count {
            let deal = generator.next_deal();
            matched.push(
                acc.observe(
                    &deal,
                    &variables,
                    None,
                    &dealer_dds::NOTHING_KNOWN,
                    &mut cache,
                )
                .expect("observe")
                .matched,
            );
        }
        (acc, matched)
    }

    fn parse(source: &str) -> Program {
        dealer_parser::parse_program(source).expect("parse")
    }

    const LADDER: &str = "\
HandType_Weak = hcp(north) <= 9
HandType_Middling = hcp(north) >= 10 and hcp(north) <= 14
HandType_Strong = hcp(north) >= 15
condition 1
";

    #[test]
    fn nothing_to_divide_by_is_not_enough_measured() {
        let stop = MeasureStop::new(2);
        assert!(!stop.satisfied(&[]), "a script naming no categories");
        assert!(!stop.satisfied(&[5, 5, 1]), "one category still short");
        assert!(stop.satisfied(&[2, 9, 2]), "every category at the goal");
    }

    /// One scratch across a run must record exactly what a fresh one per deal
    /// would.
    ///
    /// `observe` builds up to three contexts per deal and they now share one
    /// cache, kept across deals so that classifying a levelled scenario stops
    /// allocating per deal (#86). Getting the deal boundary wrong there would
    /// not crash or even look odd: the counts would still add up, the
    /// categories would still partition, and only the answers would be another
    /// deal's. So this runs the same deals both ways and demands the same
    /// numbers.
    #[test]
    fn one_scratch_across_deals_records_what_a_fresh_one_would() {
        // Variables in all three places a deal's contexts read them: the hand
        // types, the levelling types and the statistics.
        let program = parse(
            "\
strength = hcp(north)
shapely = shape(north, any 5431) + shape(north, any 4441)
HandType_Weak = strength <= 9
HandType_Middling = strength >= 10 and strength <= 14
HandType_Strong = strength >= 15
LevelType_Flat = shapely == 0
LevelType_Odd = shapely > 0
average \"strength\" strength
frequency \"band\" (strength, 0, 37)
condition 1
",
        );
        let variables = extract_variables(&program);

        let run = |per_deal: bool| {
            let mut acc = RunAccumulator::new(
                &program,
                MeasureStop::standard(),
                dealer_core::Vulnerability::default(),
            )
            .expect("accumulator");
            let mut generator = FastDealGenerator::new(20260829);
            let mut kept = dealer_eval::VarCache::new();
            let mut matched = Vec::new();
            for _ in 0..300 {
                let deal = generator.next_deal();
                let mut fresh = dealer_eval::VarCache::new();
                let cache = if per_deal { &mut fresh } else { &mut kept };
                matched.push(
                    acc.observe(&deal, &variables, None, &dealer_dds::NOTHING_KNOWN, cache)
                        .expect("observe")
                        .matched,
                );
            }
            let hand_types = acc.hand_type_counts().to_vec();
            let levels = acc.leveling_counts().to_vec();
            (matched, hand_types, levels, acc.finish())
        };

        let shared = run(false);
        let fresh = run(true);
        assert_eq!(shared.0, fresh.0, "a deal was classified differently");
        assert_eq!(shared.1, fresh.1, "the hand-type counts differ");
        assert_eq!(shared.2, fresh.2, "the levelling counts differ");
        assert_eq!(
            format!("{:?}", shared.3),
            format!("{:?}", fresh.3),
            "the averages or frequencies differ"
        );
        // And the deals really do disagree with each other, or none of the
        // above could have failed.
        assert!(
            shared.1.iter().filter(|n| **n > 0).count() > 1,
            "every deal landed in one band, so nothing was being compared"
        );
    }

    #[test]
    fn hand_types_are_counted_and_partition_what_was_produced() {
        let program = parse(LADDER);
        let (acc, matched) = observe_all(&program, MeasureStop::standard(), 500);

        assert_eq!(acc.produced(), 500);
        assert_eq!(acc.hand_type_labels(), ["Weak", "Middling", "Strong"]);
        assert_eq!(acc.hand_type_counts().iter().sum::<usize>(), 500);
        assert!(
            acc.hand_type_counts().iter().all(|n| *n > 0),
            "every band should show up over 500 deals: {:?}",
            acc.hand_type_counts()
        );
        // The indices handed back are the ones the counts are kept under.
        let mut tally = vec![0usize; 3];
        for m in &matched {
            tally[m.hand_type.expect("the bands cover every deal")] += 1;
        }
        assert_eq!(tally, acc.hand_type_counts());
    }

    #[test]
    fn a_deal_in_two_categories_is_refused_and_the_deal_comes_back() {
        // Deliberately overlapping: every deal with 15+ is also 10+.
        let program = parse(
            "HandType_Ten = hcp(north) >= 10\nHandType_Fifteen = hcp(north) >= 15\ncondition 1\n",
        );
        let variables = extract_variables(&program);
        let mut acc = RunAccumulator::new(
            &program,
            MeasureStop::standard(),
            dealer_core::Vulnerability::default(),
        )
        .expect("accumulator");
        let mut generator = FastDealGenerator::new(20260829);
        let mut cache = dealer_eval::VarCache::new();

        let error = loop {
            let deal = generator.next_deal();
            if let Err(e) = acc.observe(
                &deal,
                &variables,
                None,
                &dealer_dds::NOTHING_KNOWN,
                &mut cache,
            ) {
                break e;
            }
        };
        match &error {
            RunError::Overlap {
                kind,
                first,
                second,
                ..
            } => {
                assert_eq!(*kind, "Hand");
                assert_eq!(first, "HandType_Ten");
                assert_eq!(second, "HandType_Fifteen");
            }
            other => panic!("expected an overlap, got {:?}", other),
        }
        assert!(
            error.deal().is_some(),
            "the overlapping deal is what a reader has to look at"
        );
        assert!(error.to_string().contains("partition"));
    }

    #[test]
    fn measuring_stops_on_the_rarest_category_not_the_total() {
        // `Strong` is much the rarest of the three, so a goal of 20 is reached
        // long after the other two have passed it.
        let program = parse(LADDER);
        let variables = extract_variables(&program);
        let mut acc = RunAccumulator::new(
            &program,
            MeasureStop::new(20),
            dealer_core::Vulnerability::default(),
        )
        .expect("accumulator");
        let mut generator = FastDealGenerator::new(20260829);
        let mut cache = dealer_eval::VarCache::new();
        while !acc.measure_satisfied() {
            let deal = generator.next_deal();
            acc.observe(
                &deal,
                &variables,
                None,
                &dealer_dds::NOTHING_KNOWN,
                &mut cache,
            )
            .expect("observe");
            assert!(
                acc.produced() < 10_000,
                "should have stopped long before now"
            );
        }
        assert!(
            acc.leveling_counts().iter().all(|n| *n >= 20),
            "stopped with a category short: {:?}",
            acc.leveling_counts()
        );
        assert_eq!(
            acc.leveling_counts().iter().filter(|n| **n == 20).count(),
            1,
            "exactly one category should be sitting on the goal — the rarest, \
             which is what stopped it: {:?}",
            acc.leveling_counts()
        );
    }

    #[test]
    fn a_declared_level_decomposition_is_counted_apart_from_the_hand_types() {
        let program = parse(
            "\
HandType_Weak = hcp(north) <= 11
HandType_Strong = hcp(north) >= 12
LevelType_Short = spades(north) <= 3
LevelType_Long = spades(north) >= 4
condition 1
",
        );
        let (acc, matched) = observe_all(&program, MeasureStop::standard(), 400);

        assert_eq!(acc.hand_type_labels(), ["Weak", "Strong"]);
        assert_eq!(acc.leveling_labels(), ["Short", "Long"]);
        assert_eq!(acc.hand_type_counts().iter().sum::<usize>(), 400);
        assert_eq!(acc.leveling_counts().iter().sum::<usize>(), 400);
        // Independent decompositions, so the two should disagree.
        assert_ne!(acc.hand_type_counts(), acc.leveling_counts());

        // The joint table is what says where the keeps leave each hand type,
        // so its rows have to add up to the hand types and its columns to the
        // levelling categories.
        let measured = acc.measurement(400);
        assert_eq!(measured.groups, ["Weak", "Strong"]);
        for (row, count) in measured.joint.iter().zip(acc.hand_type_counts()) {
            assert_eq!(row.iter().sum::<usize>(), *count);
        }
        for (i, count) in acc.leveling_counts().iter().enumerate() {
            assert_eq!(measured.joint.iter().map(|r| r[i]).sum::<usize>(), *count);
        }
        // Both classifications reach the caller.
        assert!(matched
            .iter()
            .all(|m| m.hand_type.is_some() && m.level_type.is_some()));
    }

    #[test]
    fn without_level_types_the_hand_types_serve_for_both() {
        let program = parse(LADDER);
        let (acc, matched) = observe_all(&program, MeasureStop::standard(), 200);
        assert_eq!(acc.leveling_labels(), acc.hand_type_labels());
        assert_eq!(acc.leveling_counts(), acc.hand_type_counts());
        assert!(
            acc.measurement(200).joint.is_empty(),
            "one decomposition needs no joint table"
        );
        assert!(matched.iter().all(|m| m.hand_type == m.level_type));
    }

    /// Each hand holds one whole suit. A degenerate deal, but the double-dummy
    /// solver gets through it almost instantly, which is what makes this
    /// affordable as a unit test -- a handful of real deals costs a minute in a
    /// debug build.
    fn one_suit_each() -> Deal {
        use dealer_core::{Card, Position, Rank, Suit};
        let mut deal = Deal::new();
        for (position, suit) in [
            (Position::North, Suit::Spades),
            (Position::East, Suit::Hearts),
            (Position::South, Suit::Diamonds),
            (Position::West, Suit::Clubs),
        ] {
            for rank in Rank::ALL {
                deal.hand_mut(position).add_card(Card::new(suit, rank));
            }
        }
        deal
    }

    fn par_at(program: &Program, vulnerability: dealer_core::Vulnerability) -> f64 {
        let variables = extract_variables(program);
        let mut acc = RunAccumulator::new(program, MeasureStop::standard(), vulnerability)
            .expect("accumulator");
        let deal = one_suit_each();
        let mut cache = dealer_eval::VarCache::new();
        acc.observe(
            &deal,
            &variables,
            None,
            &dealer_dds::NOTHING_KNOWN,
            &mut cache,
        )
        .expect("observe");
        acc.finish().averages[0].value
    }

    /// `par()` has to be told who is vulnerable, and the accumulator is what
    /// tells it.
    ///
    /// This is the test that was missing. `EvalContext` defaults its
    /// vulnerability and offers a builder to set one, and three of the four
    /// places that built a context never called the builder -- so `par()`
    /// answered every run as though neither side were vulnerable, whatever the
    /// script or `--vulnerable` said, and nothing noticed. A test that checks a
    /// single vulnerability cannot catch that; it takes two that disagree.
    #[test]
    fn par_is_told_which_side_is_vulnerable() {
        let program = parse(
            "\
condition 1
action average \"par\" par(NS)
",
        );

        let none = par_at(&program, dealer_core::Vulnerability::None);
        let ns = par_at(&program, dealer_core::Vulnerability::NorthSouth);
        let both = par_at(&program, dealer_core::Vulnerability::Both);

        // What the numbers are is the par algorithm's business. What matters
        // here is only that the setting arrives: the same cards cannot be worth
        // the same to North-South whether or not North-South are vulnerable.
        //
        // East-West's vulnerability is deliberately not asserted on this deal.
        // On one-suit-each North-South simply make their contract and East-West
        // never come in, so nothing about East-West's vulnerability can reach
        // the score, and a test demanding that it did would be wrong rather
        // than strict.
        assert_ne!(
            none, ns,
            "par to NS did not change when NS became vulnerable ({none} both times)"
        );
        assert_ne!(
            none, both,
            "par to NS did not change when both sides became vulnerable ({none} both times)"
        );
    }

    #[test]
    fn averages_and_frequencies_accumulate_over_what_was_observed() {
        let program = parse(
            "\
condition 1
action printall,
  average \"N HCP\" hcp(north),
  frequency \"NHCP\" (hcp(north), 10, 16)
",
        );
        let (acc, _) = observe_all(&program, MeasureStop::standard(), 1000);
        let stats = acc.finish();

        assert_eq!(stats.averages.len(), 1);
        let avg = &stats.averages[0];
        assert_eq!(avg.label.as_deref(), Some("N HCP"));
        assert_eq!(avg.count, 1000);
        assert!(!avg.is_hand_type);
        // A hand is a quarter of a 40-point pack.
        assert!(
            (avg.value - 10.0).abs() < 0.6,
            "mean hcp over 1000 deals was {}",
            avg.value
        );

        assert_eq!(stats.frequencies.len(), 1);
        let freq = &stats.frequencies[0];
        assert_eq!((freq.min, freq.max), (Some(10), Some(16)));
        assert_eq!(
            freq.bins.iter().map(|(v, _)| *v).collect::<Vec<_>>(),
            (10..=16).collect::<Vec<_>>()
        );
        assert_eq!(
            freq.total, 1000,
            "every observation is counted, in range or not"
        );
        let inside: usize = freq.bins.iter().map(|(_, c)| c).sum();
        assert_eq!(inside + freq.below + freq.above, freq.total);
        assert!(
            freq.below > 0 && freq.above > 0,
            "10..16 leaves both tails out"
        );
    }

    /// The boundary that keeps `rnd()` compatible with the original.
    ///
    /// The `average`s and the hand types are evaluated in separate contexts, so
    /// each starts the deal's `rnd()` stream afresh and a hand type's draw does
    /// not depend on how many `average`s were declared. Share one context and
    /// adding an unrelated `average` silently reclassifies deals — which is why
    /// this is asserted rather than left to the comment explaining it.
    ///
    /// One rnd-driven type, not two: the hand types share a context with each
    /// other, so a second would draw a different number from the same stream
    /// and the two could claim the same deal.
    #[test]
    fn an_average_calling_rnd_does_not_move_a_hand_type_calling_rnd() {
        let bands = "HandType_Coin = rnd(100) < 50\ncondition 1\n";
        let alone = parse(bands);
        let (without, _) = observe_all(&alone, MeasureStop::standard(), 400);

        let with_average = parse(&format!(
            "{}action printall,\n  average \"noise\" rnd(100)\n",
            bands
        ));
        let (with, _) = observe_all(&with_average, MeasureStop::standard(), 400);

        assert_eq!(
            without.hand_type_counts(),
            with.hand_type_counts(),
            "declaring an average that draws from rnd() moved the hand type's \
             own draw, so the two share a context when they must not"
        );
        // And the draws really are being made, or the test proves nothing.
        let heads = without.hand_type_counts()[0];
        assert!(
            heads > 0 && heads < 400,
            "a coin landed the same way 400 times: {}",
            heads
        );
    }

    #[test]
    fn an_average_over_a_hand_type_is_marked_as_one() {
        let program = parse(
            "\
HandType_Strong = hcp(north) >= 15
condition 1
action printall,
  average \"share\" 100 * HandType_Strong,
  average \"points\" hcp(north)
",
        );
        let (acc, _) = observe_all(&program, MeasureStop::standard(), 100);
        let stats = acc.finish();
        assert_eq!(
            stats
                .averages
                .iter()
                .map(|a| a.is_hand_type)
                .collect::<Vec<_>>(),
            [true, false],
            "only the first mentions a HandType_"
        );
    }
}
