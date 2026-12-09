pub mod counts;
pub mod rnd;

pub use counts::{CountError, CountRow, PointCounts};

use dealer_core::{Card, Deal, Position, Suit};
use dealer_dds::Denomination;
use dealer_parser::{
    BinaryOp, CsvTerm, EsTerm, Expr, Function, Program, ShapePattern, Statement, UnaryOp,
};
use rustc_hash::FxHashMap;
use std::cell::RefCell;

/// The WBF IMP scale, as the upper bound of each band.
///
/// `IMP_TABLE[i]` is the largest score difference worth `i` IMPs: 0–10 is 0,
/// 20–40 is 1, and so on up to 3500–3990 for 23, with anything from 4000 up
/// worth 24. This is the scale ACBL, EBU and the WBF all use, and has been
/// since 1962 (#142).
///
/// DealerV2_4's `imp_tbl` is read the same way (`imps()` in `dealeval_subs.c`
/// returns the first `i` with `imp_tbl[i] >= |diff|`), but has `1190` where the
/// WBF band ends at `1290`, so it scores 1200–1290 as 16 IMPs. dealer3 follows
/// the WBF there, on purpose.
const IMP_TABLE: [i32; 24] = [
    10, 40, 80, 120, 160, 210, 260, 310, 360, 420, 490, 590, 740, 890, 1090, 1290, 1490, 1740,
    1990, 2240, 2490, 2990, 3490, 3990,
];

/// Convert a score difference to IMPs on the WBF scale.
///
/// The IMPs are the index of the first band whose upper bound is at least the
/// difference, or 24 past the last one. Sign is preserved: a negative
/// difference returns negative IMPs.
fn score_to_imps(score_diff: i32) -> i32 {
    let abs_diff = score_diff.unsigned_abs();
    let imps = IMP_TABLE
        .iter()
        .position(|&upper| upper as u32 >= abs_diff)
        .unwrap_or(IMP_TABLE.len()) as i32;
    if score_diff < 0 {
        -imps
    } else {
        imps
    }
}

/// Strain (denomination) for contract scoring
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strain {
    Clubs,
    Diamonds,
    Hearts,
    Spades,
    NoTrump,
}

impl Strain {
    /// Returns true if this is a minor suit (clubs or diamonds)
    fn is_minor(&self) -> bool {
        matches!(self, Strain::Clubs | Strain::Diamonds)
    }
}

/// Doubled state of a contract
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubled {
    Undoubled,
    Doubled,
    Redoubled,
}

/// A bridge contract
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contract {
    pub level: u8, // 1-7
    pub strain: Strain,
    pub doubled: Doubled,
}

impl Contract {
    /// Parse a contract string like "3n", "4s", "7nt", "3hx", "3hxx"
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.to_lowercase();
        let chars: Vec<char> = s.chars().collect();

        if chars.is_empty() {
            return None;
        }

        // First character must be level 1-7
        let level = chars[0].to_digit(10)? as u8;
        if !(1..=7).contains(&level) {
            return None;
        }

        if chars.len() < 2 {
            return None;
        }

        // Parse strain
        let (strain, rest_start) = if chars.len() >= 3 && chars[1] == 'n' && chars[2] == 't' {
            (Strain::NoTrump, 3)
        } else {
            let strain = match chars[1] {
                'c' => Strain::Clubs,
                'd' => Strain::Diamonds,
                'h' => Strain::Hearts,
                's' => Strain::Spades,
                'n' => Strain::NoTrump,
                _ => return None,
            };
            (strain, 2)
        };

        // Parse doubled state (x, xx, dbl, rdbl)
        let rest: String = chars[rest_start..].iter().collect();
        let doubled = if rest.is_empty() {
            Doubled::Undoubled
        } else if rest == "x" || rest == "dbl" {
            Doubled::Doubled
        } else if rest == "xx" || rest == "rdbl" {
            Doubled::Redoubled
        } else {
            return None;
        };

        Some(Contract {
            level,
            strain,
            doubled,
        })
    }
}

/// Calculate the score for a contract
///
/// # Arguments
/// * `vulnerable` - true if declarer is vulnerable
/// * `contract` - the contract being played
/// * `tricks` - tricks taken by declarer (0-13)
///
/// # Returns
/// Positive score if contract made, negative if failed
pub fn calculate_score(vulnerable: bool, contract: &Contract, tricks: u8) -> i32 {
    let tricks_needed = contract.level as i32 + 6;
    let tricks_taken = tricks as i32;
    let overtricks = tricks_taken - tricks_needed;

    if overtricks < 0 {
        // Contract failed - calculate penalty
        calculate_penalty(vulnerable, contract.doubled, -overtricks)
    } else {
        // Contract made - calculate score
        calculate_made_score(vulnerable, contract, overtricks)
    }
}

/// Calculate penalty for undertricks
fn calculate_penalty(vulnerable: bool, doubled: Doubled, undertricks: i32) -> i32 {
    match doubled {
        Doubled::Undoubled => {
            // 50 per undertrick non-vul, 100 per undertrick vul
            let per_trick = if vulnerable { 100 } else { 50 };
            -(undertricks * per_trick)
        }
        Doubled::Doubled => {
            if vulnerable {
                // First: 200, subsequent: 300 each
                let first = 200;
                let subsequent = (undertricks - 1) * 300;
                -(first + subsequent)
            } else {
                // First: 100, second: 200, third: 200, subsequent: 300 each
                let score = match undertricks {
                    1 => 100,
                    2 => 300,                 // 100 + 200
                    3 => 500,                 // 100 + 200 + 200
                    n => 500 + (n - 3) * 300, // First 3 = 500, then 300 each
                };
                -score
            }
        }
        Doubled::Redoubled => {
            // Redoubled penalties are double the doubled penalties
            let doubled_penalty = calculate_penalty(vulnerable, Doubled::Doubled, undertricks);
            doubled_penalty * 2
        }
    }
}

/// Calculate score for a made contract
fn calculate_made_score(vulnerable: bool, contract: &Contract, overtricks: i32) -> i32 {
    let mut score = 0;

    // Trick score (below the line)
    let trick_value = if contract.strain.is_minor() { 20 } else { 30 };
    let first_nt_bonus = if contract.strain == Strain::NoTrump {
        10
    } else {
        0
    };

    let trick_score = contract.level as i32 * trick_value + first_nt_bonus;

    // Apply doubling to trick score
    let trick_score = match contract.doubled {
        Doubled::Undoubled => trick_score,
        Doubled::Doubled => trick_score * 2,
        Doubled::Redoubled => trick_score * 4,
    };

    score += trick_score;

    // Game/partscore bonus
    let is_game = trick_score >= 100;
    if is_game {
        score += if vulnerable { 500 } else { 300 };
    } else {
        score += 50; // Partscore bonus
    }

    // Slam bonuses
    if contract.level == 6 {
        // Small slam
        score += if vulnerable { 750 } else { 500 };
    } else if contract.level == 7 {
        // Grand slam
        score += if vulnerable { 1500 } else { 1000 };
    }

    // Overtrick bonus
    let overtrick_value = match contract.doubled {
        Doubled::Undoubled => trick_value,
        Doubled::Doubled => {
            if vulnerable {
                200
            } else {
                100
            }
        }
        Doubled::Redoubled => {
            if vulnerable {
                400
            } else {
                200
            }
        }
    };
    score += overtricks * overtrick_value;

    // Insult bonus for making doubled/redoubled contract
    match contract.doubled {
        Doubled::Undoubled => {}
        Doubled::Doubled => score += 50,
        Doubled::Redoubled => score += 100,
    }

    score
}

/// Evaluation error type
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    /// Function requires specific number of arguments
    ///
    /// The range is inclusive, and comes from `Function::arity`, so the two
    /// cannot disagree about what a function takes.
    InvalidArgumentCount {
        function: String,
        min: usize,
        max: usize,
        got: usize,
    },
    /// Invalid argument type or value
    InvalidArgument(String),
    /// Function not yet implemented
    NotImplemented(String),
    /// Variable not found
    UndefinedVariable(String),
}

impl std::fmt::Display for EvalError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            EvalError::InvalidArgumentCount {
                function,
                min,
                max,
                got,
            } => {
                let expected = if min == max {
                    format!("{}", min)
                } else {
                    format!("{} or {}", min, max)
                };
                write!(f, "{} takes {} arguments, not {}", function, expected, got)
            }
            EvalError::InvalidArgument(msg) => write!(f, "Invalid argument: {}", msg),
            EvalError::NotImplemented(feature) => write!(f, "Not implemented: {}", feature),
            EvalError::UndefinedVariable(name) => write!(f, "Undefined variable: {}", name),
        }
    }
}

impl std::error::Error for EvalError {}

/// Scratch space for the variable values worked out on one deal.
///
/// Hoisted out of the context because building it there allocated. An empty
/// `FxHashMap` does not allocate, but the first insert does — so **any** script
/// with a variable in it allocated at least once per deal, and a deal builds
/// several contexts. On wasm that is fatal to threading: the allocator is one
/// dlmalloc behind one lock, so twelve threads queue on it and a script with a
/// single variable ran four times *slower* threaded than serial (#85, #86).
///
/// A caller keeps one of these per thread and lends it to each deal in turn.
/// [`HashMap::clear`](std::collections::HashMap::clear) keeps the capacity, so
/// after the first deal on a thread there is no allocation left to pay for.
///
/// # The deal boundary
///
/// A value cached for one deal is wrong for the next, and wrong *plausibly* —
/// every count would still add up. So the only way to get the shared reference
/// a context is built from is [`VarCache::start_deal`], which takes `&mut self`
/// and empties it first. The borrow checker does the rest: the `&mut` reborrow
/// keeps every context built from one deal's loan alive for exactly as long as
/// that loan, so a second `start_deal` cannot be called while a stale context
/// still exists, and a context cannot exist without a `start_deal` having
/// cleared the scratch. Forgetting to clear is a compile error rather than a
/// wrong answer.
pub struct VarCache<'v> {
    /// `RefCell` because `eval` takes `&self` all the way down.
    ///
    /// Keys are `&str` borrowed from the script's own variable names, so an
    /// insert clones nothing.
    values: RefCell<FxHashMap<&'v str, i32>>,
}

impl Default for VarCache<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'v> VarCache<'v> {
    /// An empty scratch, which has not allocated yet.
    #[inline]
    pub fn new() -> Self {
        VarCache {
            values: RefCell::new(FxHashMap::default()),
        }
    }

    /// Empty it, and lend it to one deal's contexts.
    ///
    /// Every context built from what this returns shares one cache, so a value
    /// the condition worked out is not worked out again for the hand-type pick
    /// or the `average`s. Taking `&mut self` and handing back a shared borrow
    /// is what ties that sharing to one deal: see the type's own note.
    ///
    /// `#[inline]` because this workspace does not link with LTO, so without it
    /// every deal makes a cross-crate call to empty a map that is usually
    /// already empty — worth about 2% of a bare condition, which is a script
    /// with no variables and so nothing here to do at all.
    #[inline]
    pub fn start_deal(&mut self) -> &Self {
        self.values.get_mut().clear();
        self
    }

    /// What is cached for `name` on the deal in hand.
    #[inline]
    fn get(&self, name: &str) -> Option<i32> {
        self.values.borrow().get(name).copied()
    }

    /// Remember `value` for `name` until the deal changes.
    ///
    /// `expected` is how many variables the script has, and it is used once —
    /// on the insert that finds the scratch still unallocated — to size it in
    /// one go. Growing into it instead costs an allocation per doubling, and
    /// the corpus reaches 205 variables in one script, so that is seven
    /// allocations rather than one every time a worker starts a fresh piece of
    /// a batch. On wasm those are seven turns at a single lock.
    #[inline]
    fn put(&self, name: &'v str, value: i32, expected: usize) {
        let mut values = self.values.borrow_mut();
        if values.capacity() == 0 {
            values.reserve(expected.max(1));
        }
        values.insert(name, value);
    }
}

/// Where a context's variable values live.
///
/// The hot path lends one scratch to a whole deal; the convenience
/// constructors — a bare expression, a test — have nobody to lend them one and
/// keep their own. One predictable branch per variable lookup, against a hash
/// lookup that was going to happen anyway.
enum Cache<'d, 'v> {
    /// This context's own, for a caller with no scratch to lend.
    Owned(VarCache<'v>),
    /// One deal's scratch, shared with every other context over that deal.
    Shared(&'d VarCache<'v>),
}

impl<'v> Cache<'_, 'v> {
    #[inline]
    fn get(&self) -> &VarCache<'v> {
        match self {
            Cache::Owned(cache) => cache,
            Cache::Shared(cache) => cache,
        }
    }
}

/// Evaluation context - holds the deal being evaluated and variable bindings
///
/// Two lifetimes, because the two halves live for different lengths of time.
/// `'d` is one deal — the cards, what is known about them double-dummy, and the
/// loan of the scratch they are worked out in. `'v` is the script — its
/// variables, their names, and the point counts it redefined — which outlives
/// every deal the run makes. The scratch's keys borrow from the script, so it
/// is a `'v` thing lent for a `'d`; collapsing the two would force the deal to
/// live as long as the script, which a freshly shuffled one cannot.
pub struct EvalContext<'d, 'v> {
    pub deal: &'d Deal,
    /// Variable name -> Expression tree reference mapping
    /// Variables store references to expression trees (no cloning needed)
    /// FxHashMap uses a faster (non-cryptographic) hash function
    pub variables: &'v Variables<'v>,
    /// Where the values worked out for this deal are kept.
    cache: Cache<'d, 'v>,
    /// The stream `rnd()` draws from, seeded from the deal on first use.
    ///
    /// One per context rather than one per deal, so a `rnd()` in a `condition`
    /// and a `rnd()` in an `average` are separate draws — which is also what
    /// the original does, since it evaluates them as separate calls.
    rnd: RefCell<Option<dealer_core::rng::Xoshiro256PlusPlus>>,
    /// Point counts a script redefined with `pointcount` or `altcount`.
    ///
    /// `None` is the ordinary case — no script in the 1,076-script corpus uses
    /// either statement — and it means the hardcoded counts run exactly as they
    /// did before. Only a script that redefines something pays for the table.
    counts: Option<&'v PointCounts>,
    /// Which side is vulnerable, for `par()`.
    ///
    /// `Vulnerability::None` unless a run says otherwise, which is what a
    /// context built for a bare expression has. Carried as the whole value
    /// rather than the two flags `par()` needs, so a script asking *what* the
    /// vulnerability is can be answered from here later without moving
    /// anything.
    vulnerability: dealer_core::Vulnerability,
    /// What is already known about this deal's twenty double-dummy results.
    ///
    /// Complete for a deal read from a file that carried its results — a ZRD
    /// record, or a PBN board with `[DoubleDummyTricks]`. Partial for a deal
    /// whose condition asked a question on a worker thread and handed the
    /// answer back. Empty for a deal nobody has looked at.
    ///
    /// `tricks()`, `dds()` and `par()` read it before searching, which is the
    /// difference between a lookup and a hundred milliseconds. Empty is not a
    /// failure: it is what a freshly dealt deal looks like, and it is solved on
    /// demand.
    dd_tricks: &'d dealer_dds::DealTricks,
}

/// Can evaluating `expr` reach a call to `rnd()`?
///
/// Caching a variable's value for the deal was invisible while every
/// expression in the language was a pure function of that deal. `rnd()` is the
/// first that is not, so a variable that can reach one has to be worked out
/// again at each mention — which is what the original does with every variable,
/// since it stores expression trees and walks them afresh every time.
///
/// Follows variable references, because the property is transitive: given
/// `a = rnd(4)` and `b = a + 1`, `b` is volatile too. `visiting` guards against
/// a variable that refers to itself.
/// Whether an expression can reach `rnd()`, directly or through a variable.
///
/// `visiting` is the cycle guard and belongs to one walk; `known` is the
/// answers and is shared across every walk of a script, which is what makes
/// classifying it linear in the number of definitions rather than quadratic.
/// Without that sharing a name twenty definitions build on is walked twenty
/// times — and this used to run per *deal*, which is how a real scenario came
/// to spend 9.2s on what the original dealer did in 0.46s.
fn reaches_rnd_memo<'a>(
    expr: &'a Expr,
    // The raw map, not `Variables`: this is what decides the volatile set, so
    // it runs while that set is still being built.
    variables: &'a FxHashMap<String, &'a Expr>,
    visiting: &mut std::collections::HashSet<&'a str>,
    known: &mut FxHashMap<&'a str, bool>,
) -> bool {
    match expr {
        Expr::FunctionCall { func, args } => {
            *func == Function::Rnd
                || args
                    .iter()
                    .any(|a| reaches_rnd_memo(a, variables, visiting, known))
        }
        Expr::BinaryOp { left, right, .. } => {
            reaches_rnd_memo(left, variables, visiting, known)
                || reaches_rnd_memo(right, variables, visiting, known)
        }
        Expr::UnaryOp { expr, .. } => reaches_rnd_memo(expr, variables, visiting, known),
        Expr::Ternary {
            condition,
            true_expr,
            false_expr,
        } => {
            reaches_rnd_memo(condition, variables, visiting, known)
                || reaches_rnd_memo(true_expr, variables, visiting, known)
                || reaches_rnd_memo(false_expr, variables, visiting, known)
        }
        Expr::Variable(name) => match variables.get_key_value(name.as_str()) {
            Some((key, referenced)) => {
                let key = key.as_str();
                if let Some(&answer) = known.get(key) {
                    return answer;
                }
                // A cycle cannot reach `rnd()` by going round again.
                if !visiting.insert(key) {
                    return false;
                }
                let found = reaches_rnd_memo(referenced, variables, visiting, known);
                known.insert(key, found);
                found
            }
            None => false,
        },
        Expr::Literal(_)
        | Expr::Position(_)
        | Expr::ShapePattern(_)
        | Expr::Card(_)
        | Expr::Suit(_) => false,
    }
}

/// Empty variables map for contexts without variables
static EMPTY_VARIABLES: std::sync::LazyLock<Variables<'static>> =
    std::sync::LazyLock::new(Variables::default);

impl<'d, 'v> EvalContext<'d, 'v> {
    /// Create a context without any variables (for simple expressions)
    pub fn new(deal: &'d Deal) -> Self {
        EvalContext {
            deal,
            variables: &EMPTY_VARIABLES,
            cache: Cache::Owned(VarCache::new()),
            rnd: RefCell::new(None),
            counts: None,
            vulnerability: dealer_core::Vulnerability::default(),
            dd_tricks: &dealer_dds::NOTHING_KNOWN,
        }
    }

    /// Create a context with pre-defined variable references
    pub fn with_variables(deal: &'d Deal, variables: &'v Variables<'v>) -> Self {
        EvalContext {
            deal,
            variables,
            cache: Cache::Owned(VarCache::new()),
            rnd: RefCell::new(None),
            counts: None,
            vulnerability: dealer_core::Vulnerability::default(),
            dd_tricks: &dealer_dds::NOTHING_KNOWN,
        }
    }

    /// The same context, told which side is vulnerable.
    ///
    /// A builder rather than another constructor: every existing caller wants
    /// the default, and only a run that has been told a vulnerability has one
    /// to pass on.
    pub fn with_vulnerability(mut self, vulnerability: dealer_core::Vulnerability) -> Self {
        self.vulnerability = vulnerability;
        self
    }

    /// Everything a run knows about one deal, in one call.
    ///
    /// A constructor rather than more builders, and every argument required.
    /// `vulnerability` was a builder once and three of the four places that
    /// build a context forgot to call it, so `par()` ignored `--vulnerable` for
    /// months without a test noticing (#54). `dd_tricks` would fail more quietly
    /// still — a missed site re-solves a deal whose answer was already known,
    /// so every number stays right and the run is merely slow.
    ///
    /// Taking both as arguments makes leaving one out a compile error.
    ///
    /// `cache` is there for the same reason, and is the one argument that
    /// cannot be got wrong even in principle: the only way to have a
    /// `&VarCache` at all is [`VarCache::start_deal`], which empties it. A
    /// caller keeps one per thread rather than one per deal, which is what
    /// took the per-deal allocation out of every script with a variable in it
    /// (#86).
    pub fn for_deal(
        deal: &'d Deal,
        variables: &'v Variables<'v>,
        counts: Option<&'v PointCounts>,
        vulnerability: dealer_core::Vulnerability,
        dd_tricks: &'d dealer_dds::DealTricks,
        cache: &'d VarCache<'v>,
    ) -> Self {
        EvalContext {
            deal,
            variables,
            cache: Cache::Shared(cache),
            rnd: RefCell::new(None),
            counts,
            vulnerability,
            dd_tricks,
        }
    }

    /// What is already known about this deal's double-dummy results.
    pub fn dd_tricks(&self) -> &'d dealer_dds::DealTricks {
        self.dd_tricks
    }

    /// Which side is vulnerable.
    pub fn vulnerability(&self) -> dealer_core::Vulnerability {
        self.vulnerability
    }

    /// The next number below `bound` from this context's `rnd()` stream.
    ///
    /// A bound of zero or less has no numbers below it; the original computes
    /// `bound * random() / (RAND_MAX + 1)` and lands on zero, so zero it is.
    pub fn next_random(&self, bound: i32) -> i32 {
        if bound <= 0 {
            return 0;
        }
        let mut stream = self.rnd.borrow_mut();
        let stream = stream.get_or_insert_with(|| {
            dealer_core::rng::Xoshiro256PlusPlus::seed_from_u64(rnd::seed_for(self.deal))
        });
        stream.next_index(bound as u32) as i32
    }

    /// A context whose counts a script has redefined.
    ///
    /// Pass `None` when the script has no `pointcount` or `altcount` statement —
    /// `extract_point_counts` returns exactly that — so the ordinary path keeps
    /// running the hardcoded counts.
    pub fn with_counts(
        deal: &'d Deal,
        variables: &'v Variables<'v>,
        counts: Option<&'v PointCounts>,
    ) -> Self {
        EvalContext {
            deal,
            variables,
            cache: Cache::Owned(VarCache::new()),
            rnd: RefCell::new(None),
            counts,
            vulnerability: dealer_core::Vulnerability::default(),
            dd_tricks: &dealer_dds::NOTHING_KNOWN,
        }
    }
}

/// Extract variable references from a program (call once before the eval loop)
/// Returns a FxHashMap mapping variable names to references to their expression trees
pub fn extract_variables(program: &Program) -> Variables<'_> {
    let mut by_name = FxHashMap::default();
    for statement in &program.statements {
        if let Statement::Assignment { name, expr } = statement {
            by_name.insert(name.clone(), expr);
        }
    }
    Variables::new(by_name)
}

/// A script's variables, and which of them cannot be cached for a deal.
///
/// The second answer is the reason this is a type rather than a map. Whether a
/// variable can reach `rnd()` depends on the expression trees alone, and those
/// do not change between deals — but it used to be worked out inside the
/// per-deal context, so every deal walked the whole definition graph again,
/// once per variable. On a scenario whose definitions build on one another
/// that is quadratic and it dominated everything else: 200,000 deals took 9.2s
/// against the original dealer's 0.46s, and the walk was almost all of it.
///
/// Worked out once here instead, when the script is read.
pub struct Variables<'a> {
    by_name: FxHashMap<String, &'a Expr>,
    /// Names that must be recomputed at every mention.
    ///
    /// A set rather than a map of every name: the volatile ones are the rare
    /// case — almost no script calls `rnd()` at all — so absence is the answer
    /// for nearly every lookup.
    volatile: std::collections::HashSet<String>,
}

impl<'a> Variables<'a> {
    pub fn new(by_name: FxHashMap<String, &'a Expr>) -> Self {
        // One memo across every variable, not one walk per variable: a name
        // that twenty definitions build on is otherwise walked twenty times,
        // which is quadratic in how deeply the script nests.
        let mut known: FxHashMap<&str, bool> = FxHashMap::default();
        let mut volatile = std::collections::HashSet::new();
        for (name, expr) in &by_name {
            let mut visiting = std::collections::HashSet::new();
            if reaches_rnd_memo(expr, &by_name, &mut visiting, &mut known) {
                volatile.insert(name.clone());
            }
        }
        Variables { by_name, volatile }
    }

    /// The stored expression for `name`, with the key, so a cache can borrow it.
    pub fn get_key_value(&self, name: &str) -> Option<(&String, &&'a Expr)> {
        self.by_name.get_key_value(name)
    }

    /// Whether `name`'s value has to be worked out afresh at every mention.
    pub fn is_volatile(&self, name: &str) -> bool {
        self.volatile.contains(name)
    }

    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &&'a Expr)> {
        self.by_name.iter()
    }
}

impl<'a> Default for Variables<'a> {
    fn default() -> Self {
        Variables::new(FxHashMap::default())
    }
}

/// Build the count table a program defines, or `None` if it defines none.
///
/// `None` is the answer for almost every script, and it is what keeps the
/// hardcoded counts on the hot path — see `counts` for why that matters.
/// Statements apply in order, so a later one wins, as in the original.
pub fn extract_point_counts(program: &Program) -> Result<Option<PointCounts>, CountError> {
    let mut counts: Option<PointCounts> = None;
    for statement in &program.statements {
        match statement {
            Statement::PointCount(values) => {
                counts
                    .get_or_insert_with(PointCounts::standard)
                    .set_row(CountRow::Hcp as usize, values)?;
            }
            Statement::AltCount { row, values } => {
                counts
                    .get_or_insert_with(PointCounts::standard)
                    .set_row(*row, values)?;
            }
            _ => {}
        }
    }
    Ok(counts)
}

/// Extract the final constraint expression from a program (call once before the eval loop)
pub fn extract_constraint(program: &Program) -> Option<&Expr> {
    let mut final_expr = None;
    for statement in &program.statements {
        match statement {
            Statement::Expression(expr) => {
                final_expr = Some(expr);
            }
            Statement::Condition(expr) => {
                final_expr = Some(expr);
            }
            _ => {}
        }
    }
    final_expr
}

/// Evaluate a constraint expression with pre-extracted variables against a deal
///
/// This is the optimized hot-path function. Call extract_variables() and
/// extract_constraint() once before the loop, then call this for each deal.
pub fn eval_with_context(
    constraint: &Expr,
    variables: &Variables,
    deal: &Deal,
) -> Result<i32, EvalError> {
    eval_with_context_and_counts(constraint, variables, deal, None)
}

/// As `eval_with_context`, honouring counts the script redefined.
///
/// `counts` is `None` for any script without a `pointcount` or `altcount`
/// statement, which is the case that has to stay fast.
pub fn eval_with_context_and_counts(
    constraint: &Expr,
    variables: &Variables,
    deal: &Deal,
    counts: Option<&PointCounts>,
) -> Result<i32, EvalError> {
    let ctx = EvalContext::with_counts(deal, variables, counts);
    eval(constraint, &ctx)
}

/// Evaluate a program (assignments + final expression) against a deal
///
/// NOTE: This function is convenient but not optimal for hot loops because it
/// extracts variables on every call. For performance-critical code, use
/// extract_variables(), extract_constraint(), and eval_with_context() instead.
///
/// Processes statements in order:
/// - Assignments populate the variables HashMap
/// - The last expression/condition is the constraint to evaluate
///
/// Note: Multiple bare expressions in a file - only the LAST one is used as the condition.
/// Earlier expressions are evaluated for side effects but don't affect matching.
/// This matches dealer.exe behavior where earlier bare expressions appear to be ignored.
pub fn eval_program(program: &Program, deal: &Deal) -> Result<i32, EvalError> {
    let variables = extract_variables(program);

    let constraint = extract_constraint(program).ok_or_else(|| {
        EvalError::InvalidArgument("Program must end with a constraint expression".to_string())
    })?;

    eval_with_context(constraint, &variables, deal)
}

/// The value of the variable `name` on this context's deal.
///
/// The same thing `eval` does for an `Expr::Variable`, without one: `pick`
/// classifies a deal by asking for `HandType_1`, `HandType_2` and so on by
/// name, and building an `Expr::Variable` to ask with allocated a `String` per
/// category per deal — on the levelling path, which is the one that builds the
/// most contexts already.
pub fn eval_variable(name: &str, ctx: &EvalContext) -> Result<i32, EvalError> {
    // Check the deal's scratch first (a &str lookup, so nothing is allocated).
    if let Some(cached_value) = ctx.cache.get().get(name) {
        return Ok(cached_value);
    }

    // Look up variable and evaluate its stored expression tree.
    // `get_key_value` hands back the key with the script's lifetime, which is
    // what lets the scratch borrow the name instead of cloning it.
    match ctx.variables.get_key_value(name) {
        Some((key, var_expr)) => {
            let value = eval(var_expr, ctx)?;
            // Cache the computed value using the key reference (no clone!)
            // — unless the variable can reach `rnd()`, whose whole point
            // is to answer differently each time it is asked.
            if !ctx.variables.is_volatile(key.as_str()) {
                ctx.cache
                    .get()
                    .put(key.as_str(), value, ctx.variables.len());
            }
            Ok(value)
        }
        None => Err(EvalError::UndefinedVariable(name.to_string())),
    }
}

/// Evaluate an expression against a deal
pub fn eval(expr: &Expr, ctx: &EvalContext) -> Result<i32, EvalError> {
    match expr {
        Expr::Literal(value) => Ok(*value),

        Expr::Variable(name) => eval_variable(name, ctx),

        Expr::Position(pos) => {
            // Check if this position name is actually a variable override
            // dealer.exe allows variables named n, s, e, w to shadow position keywords
            let pos_name: &'static str = match pos {
                Position::North => "n",
                Position::South => "s",
                Position::East => "e",
                Position::West => "w",
            };

            // Check cache first for the single-letter variable
            if let Some(cached_value) = ctx.cache.get().get(pos_name) {
                return Ok(cached_value);
            }

            // Check if variable is defined - if so, use it instead of position
            // Use get_key_value to get the key with the script's lifetime, so
            // the cache borrows the name rather than cloning it.
            if let Some((key, var_expr)) = ctx.variables.get_key_value(pos_name) {
                let value = eval(var_expr, ctx)?;
                ctx.cache
                    .get()
                    .put(key.as_str(), value, ctx.variables.len());
                return Ok(value);
            }

            // No variable override - return position index (0-3)
            Ok(*pos as i32)
        }

        Expr::BinaryOp { op, left, right } => {
            // Short-circuit evaluation for logical operators
            match op {
                BinaryOp::And => {
                    let left_val = eval(left, ctx)?;
                    if left_val == 0 {
                        return Ok(0); // Short-circuit: false && _ = false
                    }
                    let right_val = eval(right, ctx)?;
                    return Ok(if right_val != 0 { 1 } else { 0 });
                }
                BinaryOp::Or => {
                    let left_val = eval(left, ctx)?;
                    if left_val != 0 {
                        return Ok(1); // Short-circuit: true || _ = true
                    }
                    let right_val = eval(right, ctx)?;
                    return Ok(if right_val != 0 { 1 } else { 0 });
                }
                _ => {}
            }

            // Non-short-circuit operators: evaluate both sides
            let left_val = eval(left, ctx)?;
            let right_val = eval(right, ctx)?;

            match op {
                // Arithmetic
                BinaryOp::Add => Ok(left_val + right_val),
                BinaryOp::Sub => Ok(left_val - right_val),
                BinaryOp::Mul => Ok(left_val * right_val),
                BinaryOp::Div => {
                    if right_val == 0 {
                        Err(EvalError::InvalidArgument("Division by zero".to_string()))
                    } else {
                        Ok(left_val / right_val)
                    }
                }
                BinaryOp::Mod => {
                    if right_val == 0 {
                        Err(EvalError::InvalidArgument("Modulo by zero".to_string()))
                    } else {
                        Ok(left_val % right_val)
                    }
                }

                // Comparison (return 1 for true, 0 for false)
                BinaryOp::Eq => Ok(if left_val == right_val { 1 } else { 0 }),
                BinaryOp::Ne => Ok(if left_val != right_val { 1 } else { 0 }),
                BinaryOp::Lt => Ok(if left_val < right_val { 1 } else { 0 }),
                BinaryOp::Le => Ok(if left_val <= right_val { 1 } else { 0 }),
                BinaryOp::Gt => Ok(if left_val > right_val { 1 } else { 0 }),
                BinaryOp::Ge => Ok(if left_val >= right_val { 1 } else { 0 }),

                // Already handled above with short-circuit
                BinaryOp::And | BinaryOp::Or => unreachable!(),
            }
        }

        Expr::UnaryOp { op, expr } => {
            let val = eval(expr, ctx)?;
            match op {
                UnaryOp::Negate => Ok(-val),
                UnaryOp::Not => Ok(if val == 0 { 1 } else { 0 }),
            }
        }

        Expr::Ternary {
            condition,
            true_expr,
            false_expr,
        } => {
            let cond_val = eval(condition, ctx)?;
            if cond_val != 0 {
                eval(true_expr, ctx)
            } else {
                eval(false_expr, ctx)
            }
        }

        Expr::FunctionCall { func, args } => eval_function(func, args, ctx),

        Expr::ShapePattern(_pattern) => {
            // Shape patterns shouldn't be evaluated directly, they're arguments to shape()
            Err(EvalError::InvalidArgument(
                "Shape pattern can only be used as argument to shape() function".to_string(),
            ))
        }

        Expr::Card(_card) => {
            // Cards shouldn't be evaluated directly, they're arguments to hascard()
            Err(EvalError::InvalidArgument(
                "Card can only be used as argument to hascard() function".to_string(),
            ))
        }

        Expr::Suit(_suit) => {
            // Suits shouldn't be evaluated directly, they're arguments to suit-specific functions
            Err(EvalError::InvalidArgument(
                "Suit can only be used as argument to functions like losers()".to_string(),
            ))
        }
    }
}

/// One of the twelve counts, honouring a table the script redefined.
///
/// The `None` arm is the ordinary case and calls exactly the hardcoded routine
/// that ran before this existed, so a script with no `pointcount` or `altcount`
/// pays a single well-predicted branch rather than a table walk. See
/// `counts` for the measurements behind that choice.
#[inline(always)]
fn counted(
    ctx: &EvalContext,
    hand: &dealer_core::Hand,
    row: CountRow,
    suit: Option<Suit>,
    standard: impl FnOnce() -> i32,
) -> i32 {
    match ctx.counts {
        None => standard(),
        Some(counts) => match suit {
            Some(suit) => counts.count_suit(hand, row, suit),
            None => counts.count_hand(hand, row),
        },
    }
}

/// Refuse a call whose argument count `Function::arity` does not allow.
fn check_call_arity(function: &Function, got: usize) -> Result<(), EvalError> {
    let (min, max) = function.arity();
    if (min..=max).contains(&got) {
        return Ok(());
    }
    Err(EvalError::InvalidArgumentCount {
        function: function.name().to_string(),
        min,
        max,
        got,
    })
}

/// Check everything about an expression that can be known without a deal.
///
/// Today that is argument counts, which are a property of the script. Running
/// this once, before the first card is dealt, is what keeps a miscounted call
/// from being mistaken for a condition that simply never matches (#36).
///
/// Errors it cannot reach — a strain computed at run time that lands outside
/// 0 to 4, say — are genuinely per-deal and are reported by the run when they
/// happen, rather than discarded.
pub fn check_static(expr: &Expr) -> Result<(), EvalError> {
    match expr {
        Expr::FunctionCall { func, args } => {
            check_call_arity(func, args.len())?;
            for arg in args {
                check_static(arg)?;
            }
            Ok(())
        }
        Expr::BinaryOp { left, right, .. } => {
            check_static(left)?;
            check_static(right)
        }
        Expr::UnaryOp { expr, .. } => check_static(expr),
        Expr::Ternary {
            condition,
            true_expr,
            false_expr,
        } => {
            check_static(condition)?;
            check_static(true_expr)?;
            check_static(false_expr)
        }
        Expr::Literal(_)
        | Expr::Position(_)
        | Expr::ShapePattern(_)
        | Expr::Card(_)
        | Expr::Suit(_)
        | Expr::Variable(_) => Ok(()),
    }
}

/// Check every expression a program contains, before any deal is made.
///
/// Reaches the condition, each variable, and the expressions inside `average`,
/// `frequency`, `printes`, `printrpt` and `csvrpt` — a miscounted call in a
/// statistic used to surface only once a deal matched, so a script that matched
/// nothing never reported it at all.
///
/// The name that comes back with the error is the statement it was found in, so
/// a script with several can be told which one to look at.
pub fn check_program(program: &Program) -> Result<(), (String, EvalError)> {
    let at = |what: &str, expr: &Expr| check_static(expr).map_err(|e| (what.to_string(), e));

    for statement in &program.statements {
        match statement {
            Statement::Assignment { name, expr } => {
                check_static(expr).map_err(|e| (format!("`{}`", name), e))?
            }
            Statement::Expression(expr) | Statement::Condition(expr) => at("condition", expr)?,
            Statement::Action {
                averages,
                frequencies,
                printes,
                print_reports,
                ..
            } => {
                for average in averages {
                    at("average", &average.expr)?;
                }
                for frequency in frequencies {
                    at("frequency", &frequency.expr)?;
                }
                for terms in printes {
                    for term in terms {
                        if let EsTerm::Expression(expr) = term {
                            at("printes", expr)?;
                        }
                    }
                }
                for terms in print_reports {
                    check_csv_terms("printrpt", terms)?;
                }
            }
            Statement::CsvReport(terms) => check_csv_terms("csvrpt", terms)?,
            Statement::PrintReport(terms) => check_csv_terms("printrpt", terms)?,
            _ => {}
        }
    }
    Ok(())
}

/// The expressions in a `csvrpt` or `printrpt` list; the other terms are
/// literals and seats, with nothing to check.
fn check_csv_terms(what: &str, terms: &[CsvTerm]) -> Result<(), (String, EvalError)> {
    for term in terms {
        if let CsvTerm::Expression(expr) = term {
            check_static(expr).map_err(|e| (what.to_string(), e))?;
        }
    }
    Ok(())
}

/// Evaluate a function call
fn eval_function(function: &Function, args: &[Expr], ctx: &EvalContext) -> Result<i32, EvalError> {
    // One check for every function, against `Function::arity`, rather than a
    // count written out again in each arm below. `check_arity` walks the whole
    // script before any deal is made and reports the same thing there, so in
    // practice this arm is unreachable from a run — it stays because the
    // evaluator is a public entry point of its own.
    check_call_arity(function, args.len())?;

    match function {
        Function::Hcp => {
            // hcp(position) - total HCP for a hand
            // hcp(position, suit) - HCP in a specific suit
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 2 {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Hcp, Some(suit), || {
                    // Over the hand, filtering, rather than `cards_in_suit` —
                    // which builds a `Vec` and so allocates once per call, on
                    // every deal. See `VarCache` for why that matters: it is the
                    // same lock, and a scenario asking about four suits in four
                    // seats reaches here a dozen times a deal (#86).
                    cards_in(hand, suit).map(|c| c.hcp() as i32).sum()
                }))
            } else {
                Ok(counted(ctx, hand, CountRow::Hcp, None, || {
                    hand.hcp() as i32
                }))
            }
        }

        Function::Hearts => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);
            Ok(hand.suit_length(dealer_core::Suit::Hearts) as i32)
        }

        Function::Spades => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);
            Ok(hand.suit_length(dealer_core::Suit::Spades) as i32)
        }

        Function::Diamonds => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);
            Ok(hand.suit_length(dealer_core::Suit::Diamonds) as i32)
        }

        Function::Clubs => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);
            Ok(hand.suit_length(dealer_core::Suit::Clubs) as i32)
        }

        Function::Controls => {
            // controls(position) - total controls for a hand
            // controls(position, suit) - controls in a specific suit
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 2 {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Controls, Some(suit), || {
                    cards_in(hand, suit)
                        .map(|c| match c.rank {
                            dealer_core::Rank::Ace => 2,
                            dealer_core::Rank::King => 1,
                            _ => 0,
                        })
                        .sum()
                }))
            } else {
                Ok(counted(ctx, hand, CountRow::Controls, None, || {
                    hand.controls() as i32
                }))
            }
        }

        Function::Shape => {
            let position = eval_position_arg(&args[0], ctx)?;
            let pattern = match &args[1] {
                Expr::ShapePattern(p) => p,
                _ => {
                    return Err(EvalError::InvalidArgument(
                        "Second argument to shape() must be a shape pattern".to_string(),
                    ))
                }
            };

            let hand = ctx.deal.hand(position);
            let matches = eval_shape_pattern(hand, pattern)?;
            Ok(if matches { 1 } else { 0 })
        }

        Function::Losers => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            // Losers are derived from the controls and top3 rows, so a script
            // that redefines either moves the loser count with it — which is
            // what dealer.exe does, verified on the VM.
            if args.len() == 1 {
                Ok(match ctx.counts {
                    None => hand.losers() as i32,
                    Some(counts) => counts.losers(hand),
                })
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(match ctx.counts {
                    None => hand.losers_in_suit(suit) as i32,
                    Some(counts) => counts.losers_in_suit(hand, suit),
                })
            }
        }

        Function::HasCard => {
            let position = eval_position_arg(&args[0], ctx)?;
            let card = eval_card_arg(&args[1])?;
            let hand = ctx.deal.hand(position);

            Ok(if hand.has_card(card) { 1 } else { 0 })
        }

        // Alternative point counts (pt0-pt9 / readable synonyms)
        Function::Tens => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Tens, None, || {
                    hand.tens() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Tens, Some(suit), || {
                    hand.tens_in_suit(suit) as i32
                }))
            }
        }

        Function::Jacks => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Jacks, None, || {
                    hand.jacks() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Jacks, Some(suit), || {
                    hand.jacks_in_suit(suit) as i32
                }))
            }
        }

        Function::Queens => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Queens, None, || {
                    hand.queens() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Queens, Some(suit), || {
                    hand.queens_in_suit(suit) as i32
                }))
            }
        }

        Function::Kings => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Kings, None, || {
                    hand.kings() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Kings, Some(suit), || {
                    hand.kings_in_suit(suit) as i32
                }))
            }
        }

        Function::Aces => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Aces, None, || {
                    hand.aces() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Aces, Some(suit), || {
                    hand.aces_in_suit(suit) as i32
                }))
            }
        }

        Function::Top2 => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Top2, None, || {
                    hand.top2() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Top2, Some(suit), || {
                    hand.top2_in_suit(suit) as i32
                }))
            }
        }

        Function::Top3 => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Top3, None, || {
                    hand.top3() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Top3, Some(suit), || {
                    hand.top3_in_suit(suit) as i32
                }))
            }
        }

        Function::Top4 => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Top4, None, || {
                    hand.top4() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Top4, Some(suit), || {
                    hand.top4_in_suit(suit) as i32
                }))
            }
        }

        Function::Top5 => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::Top5, None, || {
                    hand.top5() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::Top5, Some(suit), || {
                    hand.top5_in_suit(suit) as i32
                }))
            }
        }

        Function::C13 => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            if args.len() == 1 {
                Ok(counted(ctx, hand, CountRow::C13, None, || {
                    hand.c13() as i32
                }))
            } else {
                let suit = eval_suit_arg(&args[1])?;
                Ok(counted(ctx, hand, CountRow::C13, Some(suit), || {
                    hand.c13_in_suit(suit) as i32
                }))
            }
        }

        Function::Quality => {
            let position = eval_position_arg(&args[0], ctx)?;
            let suit = eval_suit_arg(&args[1])?;
            let hand = ctx.deal.hand(position);

            Ok(hand.suit_quality(suit))
        }

        Function::Cccc => {
            let position = eval_position_arg(&args[0], ctx)?;
            let hand = ctx.deal.hand(position);

            Ok(hand.cccc())
        }

        Function::Tricks => {
            // tricks(position, denomination)
            // position: north/south/east/west
            // denomination: 0=C, 1=D, 2=H, 3=S, 4=NT (or use suit keywords)

            let declarer = eval_position_arg(&args[0], ctx)?;

            // Parse denomination - can be numeric (0-4) or suit keyword
            let denomination = match &args[1] {
                Expr::Suit(suit) => Denomination::from_suit(*suit),
                // Anything else has to be a number, whether written as one or
                // computed.
                other => {
                    let n = match other {
                        Expr::Literal(n) => *n,
                        _ => eval(other, ctx)?,
                    };
                    match Denomination::from_index(n) {
                        Some(denomination) => denomination,
                        None => {
                            return Err(EvalError::InvalidArgument(format!(
                                "Invalid denomination: {} (must be 0=C, 1=D, 2=H, 3=S, 4=NT)",
                                n
                            )));
                        }
                    }
                }
            };

            // Solved by bridge-solver, and remembered for this deal: several
            // denominations, or the same one asked for from the condition and
            // again from a statistic, cost one search each at most.
            Ok(dealer_dds::tricks(ctx.dd_tricks(), ctx.deal, denomination, declarer) as i32)
        }

        Function::Score => {
            // score(vulnerability, contract, tricks)
            // vulnerability: 0 = non-vul, 1 = vul, or the words `nv` and `vul`
            // contract: the word `x3N`, or the number that word stands for —
            //   level * 5 + strain, plus 40 for each level of doubling, which
            //   is what both references encode (tree.h's MAKECONTRACT, and
            //   DealerV2_4's make_contract).
            //   strain: 0=C, 1=D, 2=H, 3=S, 4=NT
            //   Examples: 3NT = 19, 4S = 23, 4Sx = 63, 4Sxx = 103
            // tricks: 0-13

            let vul_arg = eval(&args[0], ctx)?;
            let contract_code = eval(&args[1], ctx)?;
            let tricks = eval(&args[2], ctx)?;

            // Parse vulnerability
            let vulnerable = vul_arg != 0;

            // Parse contract code. A negative code would divide towards zero
            // and land inside a valid range, so it is refused up front.
            if contract_code < 0 {
                return Err(EvalError::InvalidArgument(format!(
                    "Invalid contract: {} (must not be negative)",
                    contract_code
                )));
            }
            let doubled_flag = contract_code / 40;
            let remainder = contract_code % 40;
            let level = remainder / 5;
            let strain_num = remainder % 5;

            // Validate level
            if !(1..=7).contains(&level) {
                return Err(EvalError::InvalidArgument(format!(
                    "Invalid contract level: {} (must be 1-7)",
                    level
                )));
            }

            // Parse strain. The remainder of a division by five cannot be
            // anything else, so there is no failing arm to write.
            let strain = match strain_num {
                0 => Strain::Clubs,
                1 => Strain::Diamonds,
                2 => Strain::Hearts,
                3 => Strain::Spades,
                _ => Strain::NoTrump,
            };

            // Parse doubled state
            let doubled = match doubled_flag {
                0 => Doubled::Undoubled,
                1 => Doubled::Doubled,
                2 => Doubled::Redoubled,
                _ => {
                    return Err(EvalError::InvalidArgument(format!(
                        "Invalid doubled flag: {} (must be 0, 1, or 2)",
                        doubled_flag
                    )));
                }
            };

            // Validate tricks
            if !(0..=13).contains(&tricks) {
                return Err(EvalError::InvalidArgument(format!(
                    "Invalid tricks: {} (must be 0-13)",
                    tricks
                )));
            }

            let contract = Contract {
                level: level as u8,
                strain,
                doubled,
            };

            Ok(calculate_score(vulnerable, &contract, tricks as u8))
        }

        Function::Rnd => {
            // rnd(bound) - a random number in 0..bound, drawn from a stream of
            // this deal's own rather than from the shuffle. See `rnd`.
            Ok(ctx.next_random(eval(&args[0], ctx)?))
        }

        Function::Imps => {
            // Evaluate the score difference expression
            let score_diff = eval(&args[0], ctx)?;

            // Convert to IMPs using the standard table
            Ok(score_to_imps(score_diff))
        }

        Function::Par => {
            // par(ns) / par(ew), or a compass for the side that seat is on —
            // `dds_parscore` in DealerV2_4 takes either. The score is worked
            // out for North-South and negated for East-West, as it is there.
            let north_south = match &args[0] {
                Expr::Position(position) => {
                    matches!(position, Position::North | Position::South)
                }
                other => match eval(other, ctx)? {
                    0 => true,
                    1 => false,
                    n => {
                        return Err(EvalError::InvalidArgument(format!(
                            "Invalid side: {} (must be ns or ew, or 0 for NS and 1 for EW)",
                            n
                        )))
                    }
                },
            };

            let vulnerability = ctx.vulnerability();
            let score_ns = dealer_dds::par_score_ns(
                ctx.dd_tricks(),
                ctx.deal,
                vulnerability.ns(),
                vulnerability.ew(),
            );
            Ok(if north_south { score_ns } else { -score_ns })
        }
    }
}

/// One hand's cards in `suit`, without collecting them.
///
/// `Hand::cards_in_suit` returns a `Vec`, which is an allocation per call — and
/// these are called per deal, from a worker thread, where wasm's single-locked
/// allocator turns one into a queue. Nothing here needs the cards in a
/// collection; it needs to add something up.
fn cards_in(hand: &dealer_core::Hand, suit: Suit) -> impl Iterator<Item = &Card> {
    hand.cards().iter().filter(move |c| c.suit == suit)
}

/// Evaluate an argument that should be a position
fn eval_position_arg(arg: &Expr, _ctx: &EvalContext) -> Result<Position, EvalError> {
    match arg {
        Expr::Position(pos) => Ok(*pos),
        _ => Err(EvalError::InvalidArgument(
            "Expected position (north, south, east, west)".to_string(),
        )),
    }
}

/// Evaluate an argument that should be a suit
fn eval_suit_arg(arg: &Expr) -> Result<Suit, EvalError> {
    match arg {
        Expr::Suit(suit) => Ok(*suit),
        _ => Err(EvalError::InvalidArgument(
            "Expected suit (spades, hearts, diamonds, clubs)".to_string(),
        )),
    }
}

/// Evaluate an argument that should be a card
fn eval_card_arg(arg: &Expr) -> Result<Card, EvalError> {
    match arg {
        Expr::Card(card) => Ok(*card),
        _ => Err(EvalError::InvalidArgument(
            "Expected card (e.g., AS, KH, TC)".to_string(),
        )),
    }
}

/// Evaluate a shape pattern against a hand using precomputed bitmask.
///
/// This is O(1) - just a single bit lookup after computing the hand's shape index.
#[inline]
fn eval_shape_pattern(hand: &dealer_core::Hand, pattern: &ShapePattern) -> Result<bool, EvalError> {
    Ok(pattern.matches_index(hand.shape_index()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dealer_core::{FastDealGenerator, Suit};
    use dealer_parser::parse;

    /// The reference deal these evaluator tests are written against.
    ///
    /// Previously obtained via `DealGenerator::new(1)`, which used the ported GNU
    /// `random()`. Pinning the hand explicitly instead keeps these tests about the
    /// evaluator rather than about whichever RNG happens to be in use — they broke
    /// exactly once, when the generator changed, which is the argument for this.
    const REFERENCE_DEAL: &str =
        "n AKQT3.J6.KJ42.95 e 652.AK42.AQ87.T4 s J74.QT95.T.AK863 w 98.873.9653.QJ72";

    /// North: AKQT3.J6.KJ42.95
    fn reference_deal() -> dealer_core::Deal {
        dealer_pbn::parse_oneline(REFERENCE_DEAL).expect("reference deal must parse")
    }

    #[test]
    fn test_eval_literal() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        let expr = Expr::Literal(42);
        assert_eq!(eval(&expr, &ctx).unwrap(), 42);
    }

    #[test]
    fn test_eval_arithmetic() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // 5 + 3
        let expr = Expr::binary(BinaryOp::Add, Expr::Literal(5), Expr::Literal(3));
        assert_eq!(eval(&expr, &ctx).unwrap(), 8);

        // 10 - 4
        let expr = Expr::binary(BinaryOp::Sub, Expr::Literal(10), Expr::Literal(4));
        assert_eq!(eval(&expr, &ctx).unwrap(), 6);

        // 6 * 7
        let expr = Expr::binary(BinaryOp::Mul, Expr::Literal(6), Expr::Literal(7));
        assert_eq!(eval(&expr, &ctx).unwrap(), 42);
    }

    #[test]
    fn test_eval_comparison() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // 5 > 3 (true)
        let expr = Expr::binary(BinaryOp::Gt, Expr::Literal(5), Expr::Literal(3));
        assert_eq!(eval(&expr, &ctx).unwrap(), 1);

        // 5 < 3 (false)
        let expr = Expr::binary(BinaryOp::Lt, Expr::Literal(5), Expr::Literal(3));
        assert_eq!(eval(&expr, &ctx).unwrap(), 0);
    }

    #[test]
    fn test_eval_logical() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // 1 && 1 (true)
        let expr = Expr::binary(BinaryOp::And, Expr::Literal(1), Expr::Literal(1));
        assert_eq!(eval(&expr, &ctx).unwrap(), 1);

        // 1 && 0 (false)
        let expr = Expr::binary(BinaryOp::And, Expr::Literal(1), Expr::Literal(0));
        assert_eq!(eval(&expr, &ctx).unwrap(), 0);

        // 0 || 1 (true)
        let expr = Expr::binary(BinaryOp::Or, Expr::Literal(0), Expr::Literal(1));
        assert_eq!(eval(&expr, &ctx).unwrap(), 1);
    }

    #[test]
    fn test_eval_hcp_function() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Get north's HCP
        let north_hand = deal.hand(Position::North);
        let expected_hcp = north_hand.hcp() as i32;

        let expr = Expr::call(Function::Hcp, Expr::Position(Position::North));
        assert_eq!(eval(&expr, &ctx).unwrap(), expected_hcp);
    }

    #[test]
    fn test_eval_suit_length_functions() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        let south_hand = deal.hand(Position::South);

        // hearts(south)
        let expr = Expr::call(Function::Hearts, Expr::Position(Position::South));
        assert_eq!(
            eval(&expr, &ctx).unwrap(),
            south_hand.suit_length(Suit::Hearts) as i32
        );

        // spades(south)
        let expr = Expr::call(Function::Spades, Expr::Position(Position::South));
        assert_eq!(
            eval(&expr, &ctx).unwrap(),
            south_hand.suit_length(Suit::Spades) as i32
        );

        // diamonds(south)
        let expr = Expr::call(Function::Diamonds, Expr::Position(Position::South));
        assert_eq!(
            eval(&expr, &ctx).unwrap(),
            south_hand.suit_length(Suit::Diamonds) as i32
        );

        // clubs(south)
        let expr = Expr::call(Function::Clubs, Expr::Position(Position::South));
        assert_eq!(
            eval(&expr, &ctx).unwrap(),
            south_hand.suit_length(Suit::Clubs) as i32
        );
    }

    #[test]
    fn test_eval_parsed_constraint() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Parse and evaluate: hcp(north) >= 15
        let ast = parse("hcp(north) >= 15").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north_hcp = deal.hand(Position::North).hcp();
        let expected = if north_hcp >= 15 { 1 } else { 0 };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_complex_constraint() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Parse and evaluate: hearts(north) >= 5 && hcp(south) <= 13
        let ast = parse("hearts(north) >= 5 && hcp(south) <= 13").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north_hearts = deal.hand(Position::North).suit_length(Suit::Hearts);
        let south_hcp = deal.hand(Position::South).hcp();
        let expected = if north_hearts >= 5 && south_hcp <= 13 {
            1
        } else {
            0
        };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_arithmetic_combination() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Parse and evaluate: hcp(north) + hcp(south) >= 25
        let ast = parse("hcp(north) + hcp(south) >= 25").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north_hcp = deal.hand(Position::North).hcp();
        let south_hcp = deal.hand(Position::South).hcp();
        let expected = if north_hcp + south_hcp >= 25 { 1 } else { 0 };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_shape_exact() {
        use dealer_parser::preprocess;

        // North has 5-2-4-2 shape: AKQT3.J6.KJ42.95
        let deal = reference_deal();
        let ctx = EvalContext::new(&deal);

        // North has 5 spades, 2 hearts, 4 diamonds, 2 clubs
        let input = "shape(north, 5242)";
        let ast = parse(&preprocess(input)).unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 1);

        // Should not match different exact shape
        let input = "shape(north, 5431)";
        let ast = parse(&preprocess(input)).unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 0);
    }

    #[test]
    fn test_shape_any_distribution() {
        // Find a hand with 4-3-3-3 distribution (balanced)
        let mut gen = FastDealGenerator::new(1);
        let mut found_4333 = false;

        for _ in 0..1000 {
            let deal = gen.next_deal();
            let north = deal.hand(Position::North);
            let dist = north.distribution();

            if dist == [4, 3, 3, 3] {
                let ctx = EvalContext::new(&deal);
                let ast = parse("shape(north, any 4333)").unwrap();
                let result = eval(&ast, &ctx).unwrap();
                assert_eq!(result, 1);
                found_4333 = true;
                break;
            }
        }

        assert!(
            found_4333,
            "Should find at least one 4-3-3-3 hand in 1000 deals"
        );
    }

    #[test]
    fn test_shape_wildcard() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);
        let north = deal.hand(Position::North);
        let lengths = north.suit_lengths();

        // Build pattern 54xx dynamically based on actual hand
        if lengths[0] == 5 && lengths[1] == 4 {
            let ast = parse("shape(north, 54xx)").unwrap();
            let result = eval(&ast, &ctx).unwrap();
            assert_eq!(result, 1);
        }

        // Pattern that definitely won't match
        let ast = parse("shape(north, xx00)").unwrap(); // No voids in first 2 suits
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 0);
    }

    #[test]
    fn test_shape_combination() {
        let mut gen = FastDealGenerator::new(42);
        let mut found = false;

        // Find a hand that's balanced (4333 or 4432 or 5332)
        for _ in 0..1000 {
            let deal = gen.next_deal();
            let north = deal.hand(Position::North);
            let dist = north.distribution();

            if matches!(dist, [4, 3, 3, 3] | [4, 4, 3, 2] | [5, 3, 3, 2]) {
                let ctx = EvalContext::new(&deal);
                let ast = parse("shape(north, any 4333 + any 4432 + any 5332)").unwrap();
                let result = eval(&ast, &ctx).unwrap();
                assert_eq!(result, 1);
                found = true;
                break;
            }
        }

        assert!(found, "Should find balanced hand in 1000 deals");
    }

    #[test]
    fn test_shape_exclusion() {
        use dealer_parser::preprocess;

        // Test that exclusion pattern works
        let mut gen = FastDealGenerator::new(1);

        for _ in 0..100 {
            let deal = gen.next_deal();
            let ctx = EvalContext::new(&deal);
            let north = deal.hand(Position::North);
            let lengths = north.suit_lengths();

            // any 4333 - 4333 should match 4333 distributions that aren't exactly S=4,H=3,D=3,C=3
            let input = "shape(north, any 4333 - 4333)";
            let ast = parse(&preprocess(input)).unwrap();
            let result = eval(&ast, &ctx).unwrap();

            let dist = north.distribution();
            let is_any_4333 = dist == [4, 3, 3, 3];
            let is_exact_4333 = lengths == [4, 3, 3, 3];

            if is_any_4333 && !is_exact_4333 {
                assert_eq!(
                    result, 1,
                    "Should match 4333 distributions except exact 4333"
                );
            } else if is_exact_4333 {
                assert_eq!(result, 0, "Should not match exact 4333 (excluded)");
            }
        }
    }

    #[test]
    fn test_losers_total() {
        // North: AKQT3.J6.KJ42.95
        // Spades AKQ = 0, Hearts doubleton no honors = 2, Diamonds K = 2, Clubs doubleton no honors = 2
        // Total = 6 losers
        let deal = reference_deal();
        let ctx = EvalContext::new(&deal);

        let ast = parse("losers(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 6);
    }

    #[test]
    fn test_losers_in_suit() {
        // Test losers in a specific suit
        let deal = reference_deal();
        let ctx = EvalContext::new(&deal);

        // North has AKQ in spades → 0 losers
        let ast = parse("losers(north, spades)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 0);

        // North has J6 in hearts → 2 losers (doubleton without A or K)
        let ast = parse("losers(north, hearts)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 2);
    }

    #[test]
    fn test_hascard() {
        // North: AKQT3.J6.KJ42.95
        let deal = reference_deal();
        let ctx = EvalContext::new(&deal);

        // North has AS
        let ast = parse("hascard(north, AS)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 1);

        // North doesn't have 2S
        let ast = parse("hascard(north, 2S)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 0);

        // North has KD
        let ast = parse("hascard(north, KD)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 1);
    }

    #[test]
    fn test_losers_various_holdings() {
        use dealer_core::{Card, Hand, Rank, Suit};

        // Test specific loser counts for known holdings
        let mut hand = Hand::new();

        // AKQxx in spades = 0 losers
        hand.add_card(Card::new(Suit::Spades, Rank::Ace));
        hand.add_card(Card::new(Suit::Spades, Rank::King));
        hand.add_card(Card::new(Suit::Spades, Rank::Queen));
        hand.add_card(Card::new(Suit::Spades, Rank::Jack));
        hand.add_card(Card::new(Suit::Spades, Rank::Ten));

        assert_eq!(hand.losers_in_suit(Suit::Spades), 0);

        // Singleton Ace = 0 losers
        let mut hand2 = Hand::new();
        hand2.add_card(Card::new(Suit::Hearts, Rank::Ace));
        assert_eq!(hand2.losers_in_suit(Suit::Hearts), 0);

        // Singleton King = 1 loser
        let mut hand3 = Hand::new();
        hand3.add_card(Card::new(Suit::Hearts, Rank::King));
        assert_eq!(hand3.losers_in_suit(Suit::Hearts), 1);

        // AK doubleton = 0 losers
        let mut hand4 = Hand::new();
        hand4.add_card(Card::new(Suit::Diamonds, Rank::Ace));
        hand4.add_card(Card::new(Suit::Diamonds, Rank::King));
        assert_eq!(hand4.losers_in_suit(Suit::Diamonds), 0);

        // Qx doubleton = 2 losers
        let mut hand5 = Hand::new();
        hand5.add_card(Card::new(Suit::Clubs, Rank::Queen));
        hand5.add_card(Card::new(Suit::Clubs, Rank::Two));
        assert_eq!(hand5.losers_in_suit(Suit::Clubs), 2);
    }

    #[test]
    fn test_honor_count_functions() {
        use dealer_core::{Card, Hand, Rank, Suit};

        let mut hand = Hand::new();
        // Add AKQJT in spades
        hand.add_card(Card::new(Suit::Spades, Rank::Ace));
        hand.add_card(Card::new(Suit::Spades, Rank::King));
        hand.add_card(Card::new(Suit::Spades, Rank::Queen));
        hand.add_card(Card::new(Suit::Spades, Rank::Jack));
        hand.add_card(Card::new(Suit::Spades, Rank::Ten));

        // Add KQ in hearts
        hand.add_card(Card::new(Suit::Hearts, Rank::King));
        hand.add_card(Card::new(Suit::Hearts, Rank::Queen));

        // Add A in diamonds
        hand.add_card(Card::new(Suit::Diamonds, Rank::Ace));

        // Test individual honor counts
        assert_eq!(hand.aces(), 2);
        assert_eq!(hand.kings(), 2);
        assert_eq!(hand.queens(), 2);
        assert_eq!(hand.jacks(), 1);
        assert_eq!(hand.tens(), 1);

        // Test suit-specific counts
        assert_eq!(hand.aces_in_suit(Suit::Spades), 1);
        assert_eq!(hand.kings_in_suit(Suit::Hearts), 1);
    }

    #[test]
    fn test_top_honors_functions() {
        use dealer_core::{Card, Hand, Rank, Suit};

        let mut hand = Hand::new();
        // AKQJT in spades, KQ in hearts, A in diamonds
        hand.add_card(Card::new(Suit::Spades, Rank::Ace));
        hand.add_card(Card::new(Suit::Spades, Rank::King));
        hand.add_card(Card::new(Suit::Spades, Rank::Queen));
        hand.add_card(Card::new(Suit::Spades, Rank::Jack));
        hand.add_card(Card::new(Suit::Spades, Rank::Ten));
        hand.add_card(Card::new(Suit::Hearts, Rank::King));
        hand.add_card(Card::new(Suit::Hearts, Rank::Queen));
        hand.add_card(Card::new(Suit::Diamonds, Rank::Ace));

        // Test top2 (AK)
        assert_eq!(hand.top2(), 4); // AS, KS, KH, AD
        assert_eq!(hand.top2_in_suit(Suit::Spades), 2); // AS, KS

        // Test top3 (AKQ)
        assert_eq!(hand.top3(), 6); // AS, KS, QS, KH, QH, AD
        assert_eq!(hand.top3_in_suit(Suit::Hearts), 2); // KH, QH

        // Test top4 (AKQJ)
        assert_eq!(hand.top4(), 7); // +JS
        assert_eq!(hand.top4_in_suit(Suit::Spades), 4);

        // Test top5 (AKQJT)
        assert_eq!(hand.top5(), 8); // +TS
        assert_eq!(hand.top5_in_suit(Suit::Spades), 5);
    }

    #[test]
    fn test_c13_points() {
        use dealer_core::{Card, Hand, Rank, Suit};

        let mut hand = Hand::new();
        // A=6, K=4, Q=2, J=1
        hand.add_card(Card::new(Suit::Spades, Rank::Ace)); // 6
        hand.add_card(Card::new(Suit::Hearts, Rank::King)); // 4
        hand.add_card(Card::new(Suit::Diamonds, Rank::Queen)); // 2
        hand.add_card(Card::new(Suit::Clubs, Rank::Jack)); // 1

        assert_eq!(hand.c13(), 13);
        assert_eq!(hand.c13_in_suit(Suit::Spades), 6);
        assert_eq!(hand.c13_in_suit(Suit::Hearts), 4);
    }

    #[test]
    fn test_eval_tens_function() {
        // North: AKQT3.J6.KJ42.95
        let deal = reference_deal();
        let ctx = EvalContext::new(&deal);

        // North has T in spades
        let ast = parse("tens(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 1);

        let ast = parse("tens(north, spades)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 1);
    }

    #[test]
    fn test_eval_aces_kings_function() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Test aces(north)
        let ast = parse("aces(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        let north = deal.hand(Position::North);
        assert_eq!(result, north.aces() as i32);

        // Test kings(north)
        let ast = parse("kings(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, north.kings() as i32);
    }

    #[test]
    fn test_eval_top_honors() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);
        let north = deal.hand(Position::North);

        // Test top2
        let ast = parse("top2(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, north.top2() as i32);

        // Test top3
        let ast = parse("top3(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, north.top3() as i32);

        // Test top4
        let ast = parse("top4(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, north.top4() as i32);

        // Test top5
        let ast = parse("top5(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, north.top5() as i32);
    }

    #[test]
    fn test_eval_c13() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);
        let north = deal.hand(Position::North);

        let ast = parse("c13(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, north.c13() as i32);
    }

    #[test]
    fn test_pt_synonyms() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Test that pt0-pt9 work as synonyms
        let ast1 = parse("tens(north)").unwrap();
        let ast2 = parse("pt0(north)").unwrap();
        assert_eq!(eval(&ast1, &ctx).unwrap(), eval(&ast2, &ctx).unwrap());

        let ast1 = parse("aces(north)").unwrap();
        let ast2 = parse("pt4(north)").unwrap();
        assert_eq!(eval(&ast1, &ctx).unwrap(), eval(&ast2, &ctx).unwrap());

        let ast1 = parse("top3(north)").unwrap();
        let ast2 = parse("pt6(north)").unwrap();
        assert_eq!(eval(&ast1, &ctx).unwrap(), eval(&ast2, &ctx).unwrap());

        let ast1 = parse("c13(north)").unwrap();
        let ast2 = parse("pt9(north)").unwrap();
        assert_eq!(eval(&ast1, &ctx).unwrap(), eval(&ast2, &ctx).unwrap());
    }

    #[test]
    fn test_quality_function() {
        use dealer_core::{Card, Hand, Rank, Suit};

        // Create a hand with a strong spade suit: AKQ32
        let mut hand = Hand::new();
        hand.add_card(Card::new(Suit::Spades, Rank::Ace));
        hand.add_card(Card::new(Suit::Spades, Rank::King));
        hand.add_card(Card::new(Suit::Spades, Rank::Queen));
        hand.add_card(Card::new(Suit::Spades, Rank::Three));
        hand.add_card(Card::new(Suit::Spades, Rank::Two));

        // Add filler cards in other suits
        for _ in 0..3 {
            hand.add_card(Card::new(Suit::Hearts, Rank::Two));
        }
        for _ in 0..3 {
            hand.add_card(Card::new(Suit::Diamonds, Rank::Two));
        }
        for _ in 0..2 {
            hand.add_card(Card::new(Suit::Clubs, Rank::Two));
        }

        // Calculate expected quality for spades
        // Length = 5, SuitFactor = 50
        // A = 4*50 = 200, K = 3*50 = 150, Q = 2*50 = 100
        // Total = 450
        let quality = hand.suit_quality(Suit::Spades);
        assert_eq!(quality, 450);

        // Test with void suit
        let quality_clubs = hand.suit_quality(Suit::Clubs);
        // Clubs has 2 cards (length 2, SuitFactor = 20), but no honors
        assert_eq!(quality_clubs, 0);
    }

    #[test]
    fn test_quality_with_tens_and_nines() {
        use dealer_core::{Card, Hand, Rank, Suit};

        // Create a hand with AKT9 in hearts
        let mut hand = Hand::new();
        hand.add_card(Card::new(Suit::Hearts, Rank::Ace));
        hand.add_card(Card::new(Suit::Hearts, Rank::King));
        hand.add_card(Card::new(Suit::Hearts, Rank::Ten));
        hand.add_card(Card::new(Suit::Hearts, Rank::Nine));

        // Add filler cards
        for _ in 0..9 {
            hand.add_card(Card::new(Suit::Spades, Rank::Two));
        }

        // Length = 4, SuitFactor = 40
        // A = 4*40 = 160, K = 3*40 = 120
        // HigherHonors = 2 when we reach T
        // T with HigherHonors > 1: +40
        // 9 with HigherHonors == 2: +20 (half of 40)
        // Total = 160 + 120 + 40 + 20 = 340
        let quality = hand.suit_quality(Suit::Hearts);
        assert_eq!(quality, 340);
    }

    #[test]
    fn test_cccc_function() {
        use dealer_core::{Card, Hand, Rank, Suit};

        // Create a balanced hand with 15 HCP
        let mut north = Hand::new();
        north.add_card(Card::new(Suit::Spades, Rank::Ace));
        north.add_card(Card::new(Suit::Spades, Rank::King));
        north.add_card(Card::new(Suit::Spades, Rank::Three));
        north.add_card(Card::new(Suit::Spades, Rank::Two));

        north.add_card(Card::new(Suit::Hearts, Rank::Queen));
        north.add_card(Card::new(Suit::Hearts, Rank::Jack));
        north.add_card(Card::new(Suit::Hearts, Rank::Ten));

        north.add_card(Card::new(Suit::Diamonds, Rank::King));
        north.add_card(Card::new(Suit::Diamonds, Rank::Nine));
        north.add_card(Card::new(Suit::Diamonds, Rank::Eight));

        north.add_card(Card::new(Suit::Clubs, Rank::Ace));
        north.add_card(Card::new(Suit::Clubs, Rank::Four));
        north.add_card(Card::new(Suit::Clubs, Rank::Two));

        let cccc_value = north.cccc();

        // This should be a positive value (values are multiplied by 100)
        // The exact value depends on the algorithm, but it should be reasonable
        assert!(cccc_value > 0);

        // For this hand with 15 HCP and balanced shape, expect value around 1200-1800
        assert!(cccc_value > 1000 && cccc_value < 2000);
    }

    #[test]
    fn test_cccc_with_singleton_honors() {
        use dealer_core::{Card, Hand, Rank, Suit};

        // Create a hand with singleton King (penalized)
        let mut hand = Hand::new();
        hand.add_card(Card::new(Suit::Spades, Rank::Ace));
        hand.add_card(Card::new(Suit::Spades, Rank::Queen));
        hand.add_card(Card::new(Suit::Spades, Rank::Jack));
        hand.add_card(Card::new(Suit::Spades, Rank::Ten));
        hand.add_card(Card::new(Suit::Spades, Rank::Nine));

        hand.add_card(Card::new(Suit::Hearts, Rank::King)); // Singleton King

        hand.add_card(Card::new(Suit::Diamonds, Rank::Ace));
        hand.add_card(Card::new(Suit::Diamonds, Rank::Three));
        hand.add_card(Card::new(Suit::Diamonds, Rank::Two));

        hand.add_card(Card::new(Suit::Clubs, Rank::Queen));
        hand.add_card(Card::new(Suit::Clubs, Rank::Five));
        hand.add_card(Card::new(Suit::Clubs, Rank::Four));
        hand.add_card(Card::new(Suit::Clubs, Rank::Two));

        let cccc_value = hand.cccc();

        // The singleton King gets +200 but -150 penalty = +50 net
        // Plus shape points for singleton
        assert!(cccc_value > 0);
    }

    #[test]
    fn test_eval_quality() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Parse and evaluate quality function
        let ast = parse("quality(north, spades)").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        // Result should match direct calculation
        let north = deal.hand(Position::North);
        assert_eq!(result, north.suit_quality(Suit::Spades));
    }

    #[test]
    fn test_eval_cccc() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Parse and evaluate cccc function
        let ast = parse("cccc(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        // Result should match direct calculation
        let north = deal.hand(Position::North);
        assert_eq!(result, north.cccc());
    }

    #[test]
    fn test_cccc_constraint() {
        let mut gen = FastDealGenerator::new(42);

        // Find a deal where north has a good CCCC evaluation
        let mut found = false;
        for _ in 0..1000 {
            let deal = gen.next_deal();
            let north = deal.hand(Position::North);

            // CCCC values around 1500+ indicate strong hands
            if north.cccc() >= 1500 {
                found = true;
                break;
            }
        }

        assert!(found, "Should find a deal with high CCCC value");
    }

    #[test]
    fn test_four_digit_number_in_shape() {
        // Test that 4-digit numbers in shape() functions work correctly
        // when preprocessed with %s marker
        use dealer_parser::preprocess;

        let deal = reference_deal();
        let ctx = EvalContext::new(&deal);

        // North has 5-2-4-2 shape with seed 1
        let input = "shape(north, 5242)";
        let preprocessed = preprocess(input);
        assert_eq!(preprocessed, "shape(north, %s5242)");

        let ast = parse(&preprocessed).unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert_eq!(result, 1);
    }

    #[test]
    fn test_four_digit_number_in_comparison() {
        // Test that 4-digit numbers in regular comparisons work correctly
        use dealer_parser::preprocess;

        let mut gen = FastDealGenerator::new(42);

        // Find a deal with CCCC >= 1500
        let mut found = false;
        for _ in 0..1000 {
            let deal = gen.next_deal();
            let ctx = EvalContext::new(&deal);

            let input = "cccc(north) >= 1500";
            let preprocessed = preprocess(input);
            // Preprocessor should NOT mark this 1500 (not in shape function)
            assert_eq!(preprocessed, "cccc(north) >= 1500");

            let ast = parse(&preprocessed).unwrap();
            let result = eval(&ast, &ctx).unwrap();

            let north = deal.hand(Position::North);
            let expected = if north.cccc() >= 1500 { 1 } else { 0 };
            assert_eq!(result, expected);

            if result == 1 {
                found = true;
                break;
            }
        }

        assert!(found, "Should find a deal with CCCC >= 1500");
    }

    #[test]
    fn test_four_digit_mixed_expression() {
        // Test expression with both shape pattern AND 4-digit comparison
        use dealer_parser::preprocess;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // North has 5-2-4-2 shape and CCCC value with seed 1
        let input = "cccc(north) >= 1000 && shape(north, 5242)";
        let preprocessed = preprocess(input);
        // Only the shape number should be marked
        assert_eq!(preprocessed, "cccc(north) >= 1000 && shape(north, %s5242)");

        let ast = parse(&preprocessed).unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north = deal.hand(Position::North);
        let cccc_value = north.cccc();
        let cccc_ok = cccc_value >= 1000;
        // Check exact suit lengths in S-H-D-C order
        let shape_ok = north.suit_lengths() == [5, 2, 4, 2];
        let expected = if cccc_ok && shape_ok { 1 } else { 0 };

        assert_eq!(
            result,
            expected,
            "CCCC value: {}, suit_lengths: {:?}, cccc_ok: {}, shape_ok: {}",
            cccc_value,
            north.suit_lengths(),
            cccc_ok,
            shape_ok
        );
    }

    #[test]
    fn test_eval_program_simple_variable() {
        use dealer_parser::parse_program;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();

        // Simple variable assignment and usage
        let input = "opener = hcp(north) >= 15\nopener";
        let program = parse_program(input).unwrap();
        let result = eval_program(&program, &deal).unwrap();

        let north = deal.hand(Position::North);
        let expected = if north.hcp() >= 15 { 1 } else { 0 };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_program_multiple_variables() {
        use dealer_parser::parse_program;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();

        // Multiple variables
        let input =
            "strong = hcp(north) >= 15\nlong_hearts = hearts(north) >= 5\nstrong && long_hearts";
        let program = parse_program(input).unwrap();
        let result = eval_program(&program, &deal).unwrap();

        let north = deal.hand(Position::North);
        let expected = if north.hcp() >= 15 && north.suit_length(Suit::Hearts) >= 5 {
            1
        } else {
            0
        };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_program_variable_reference_in_expression() {
        use dealer_parser::parse_program;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();

        // Use variable in arithmetic expression
        let input = "points = hcp(north)\npoints + hcp(south) >= 25";
        let program = parse_program(input).unwrap();
        let result = eval_program(&program, &deal).unwrap();

        let north = deal.hand(Position::North);
        let south = deal.hand(Position::South);
        let expected = if north.hcp() + south.hcp() >= 25 {
            1
        } else {
            0
        };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_program_variables_referencing_variables() {
        use dealer_parser::parse_program;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();

        // Variable referencing another variable
        let input = "north_hcp = hcp(north)\nopener = north_hcp >= 15\nopener";
        let program = parse_program(input).unwrap();
        let result = eval_program(&program, &deal).unwrap();

        let north = deal.hand(Position::North);
        let expected = if north.hcp() >= 15 { 1 } else { 0 };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_program_undefined_variable() {
        use dealer_parser::parse_program;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();

        // Reference undefined variable
        let input = "undefined_var >= 15";
        let program = parse_program(input).unwrap();
        let result = eval_program(&program, &deal);

        assert!(result.is_err());
        match result {
            Err(EvalError::UndefinedVariable(name)) => {
                assert_eq!(name, "undefined_var");
            }
            _ => panic!("Expected UndefinedVariable error"),
        }
    }

    #[test]
    fn test_eval_program_complex_example() {
        use dealer_parser::parse_program;

        let mut gen = FastDealGenerator::new(1);

        // Find a deal matching complex constraints
        let mut found = false;
        for _ in 0..1000 {
            let deal = gen.next_deal();

            let input = "nt_opener = hcp(north) >= 15 && hcp(north) <= 17\n\
                         balanced = shape(north, any 4333 + any 4432 + any 5332)\n\
                         nt_opener && balanced";
            let program = parse_program(input).unwrap();
            let result = eval_program(&program, &deal).unwrap();

            if result != 0 {
                let north = deal.hand(Position::North);
                let hcp = north.hcp();
                assert!((15..=17).contains(&hcp), "HCP should be 15-17, got {}", hcp);

                let lengths = north.suit_lengths();
                let is_balanced = north.is_balanced();
                assert!(
                    is_balanced,
                    "Hand should be balanced, got suit lengths {:?}",
                    lengths
                );

                found = true;
                break;
            }
        }

        assert!(found, "Should find at least one 1NT opening hand");
    }

    #[test]
    fn test_eval_program_no_final_expression() {
        use dealer_parser::parse_program;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();

        // Program with only assignments, no final expression
        let input = "x = hcp(north)\ny = hcp(south)";
        let program = parse_program(input).unwrap();
        let result = eval_program(&program, &deal);

        assert!(result.is_err());
        match result {
            Err(EvalError::InvalidArgument(msg)) => {
                assert!(msg.contains("constraint expression"));
            }
            _ => panic!("Expected InvalidArgument error"),
        }
    }

    #[test]
    fn test_eval_ternary_operator() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Simple ternary: hcp(north) >= 15 ? 1 : 0
        let ast = parse("hcp(north) >= 15 ? 1 : 0").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north_hcp = deal.hand(Position::North).hcp();
        let expected = if north_hcp >= 15 { 1 } else { 0 };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_ternary_with_arithmetic() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Ternary with arithmetic: hcp(north) >= 20 ? hcp(north) + 100 : hcp(north)
        let ast = parse("hcp(north) >= 20 ? hcp(north) + 100 : hcp(north)").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north_hcp = deal.hand(Position::North).hcp() as i32;
        let expected = if north_hcp >= 20 {
            north_hcp + 100
        } else {
            north_hcp
        };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_nested_ternary() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Nested ternary: hcp(north) >= 15 ? (hearts(north) >= 5 ? 2 : 1) : 0
        let ast = parse("hcp(north) >= 15 ? (hearts(north) >= 5 ? 2 : 1) : 0").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north = deal.hand(Position::North);
        let expected = if north.hcp() >= 15 {
            if north.suit_length(Suit::Hearts) >= 5 {
                2
            } else {
                1
            }
        } else {
            0
        };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_logical_not() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Test ! operator: !(hcp(north) < 10)
        let ast = parse("!(hcp(north) < 10)").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north_hcp = deal.hand(Position::North).hcp();
        let expected = if north_hcp < 10 { 0 } else { 1 };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_not_keyword() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Test not keyword: not (hcp(north) >= 20)
        let ast = parse("not (hcp(north) >= 20)").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north_hcp = deal.hand(Position::North).hcp();
        let expected = if north_hcp >= 20 { 0 } else { 1 };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_eval_not_in_compound() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Test NOT in compound expression: hcp(north) >= 15 && not (hearts(north) >= 5)
        let ast = parse("hcp(north) >= 15 && not (hearts(north) >= 5)").unwrap();
        let result = eval(&ast, &ctx).unwrap();

        let north = deal.hand(Position::North);
        let expected = if north.hcp() >= 15 && north.suit_length(Suit::Hearts) < 5 {
            1
        } else {
            0
        };
        assert_eq!(result, expected);
    }

    #[test]
    fn test_score_to_imps() {
        // Every band edge of the WBF scale: the top of each band and the
        // first score of the next (#142).
        let bands: [(i32, i32, i32); 25] = [
            (0, 10, 0),
            (20, 40, 1),
            (50, 80, 2),
            (90, 120, 3),
            (130, 160, 4),
            (170, 210, 5),
            (220, 260, 6),
            (270, 310, 7),
            (320, 360, 8),
            (370, 420, 9),
            (430, 490, 10),
            (500, 590, 11),
            (600, 740, 12),
            (750, 890, 13),
            (900, 1090, 14),
            (1100, 1290, 15),
            (1300, 1490, 16),
            (1500, 1740, 17),
            (1750, 1990, 18),
            (2000, 2240, 19),
            (2250, 2490, 20),
            (2500, 2990, 21),
            (3000, 3490, 22),
            (3500, 3990, 23),
            (4000, 7600, 24),
        ];
        for (low, high, imps) in bands {
            for diff in [low, high] {
                assert_eq!(score_to_imps(diff), imps, "{} points", diff);
                assert_eq!(score_to_imps(-diff), -imps, "-{} points", diff);
            }
        }
        // Scores are multiples of ten, but a difference need not be.
        assert_eq!(score_to_imps(15), 1);
        assert_eq!(score_to_imps(425), 10);
        // 420 against 0, the commonest swing there is, is 9 IMPs, not 10.
        assert_eq!(score_to_imps(420), 9);
        // Where DealerV2_4's table has 1190 for 1290: WBF says 15.
        assert_eq!(score_to_imps(1200), 15);
    }

    #[test]
    fn test_eval_imps() {
        use dealer_parser::parse;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // imps(420) is 9: 370-420 is the 9-IMP band on the WBF scale
        let ast = parse("imps(420)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), 9);

        // imps with negative value using subtraction (parser issue with negative literals in function args)
        let ast = parse("imps(0 - 420)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), -9);

        // imps with expression
        let ast = parse("imps(400 + 20)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), 9);

        // imps(0)
        let ast = parse("imps(0)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), 0);
    }

    #[test]
    fn test_contract_parse() {
        // Test contract parsing
        let c = Contract::parse("3n").unwrap();
        assert_eq!(c.level, 3);
        assert_eq!(c.strain, Strain::NoTrump);
        assert_eq!(c.doubled, Doubled::Undoubled);

        let c = Contract::parse("4s").unwrap();
        assert_eq!(c.level, 4);
        assert_eq!(c.strain, Strain::Spades);
        assert_eq!(c.doubled, Doubled::Undoubled);

        let c = Contract::parse("7nt").unwrap();
        assert_eq!(c.level, 7);
        assert_eq!(c.strain, Strain::NoTrump);
        assert_eq!(c.doubled, Doubled::Undoubled);

        let c = Contract::parse("3hx").unwrap();
        assert_eq!(c.level, 3);
        assert_eq!(c.strain, Strain::Hearts);
        assert_eq!(c.doubled, Doubled::Doubled);

        let c = Contract::parse("4sxx").unwrap();
        assert_eq!(c.level, 4);
        assert_eq!(c.strain, Strain::Spades);
        assert_eq!(c.doubled, Doubled::Redoubled);

        // Invalid contracts
        assert!(Contract::parse("8n").is_none()); // Level > 7
        assert!(Contract::parse("0s").is_none()); // Level < 1
        assert!(Contract::parse("3x").is_none()); // Invalid strain
    }

    #[test]
    fn test_calculate_score_made_contracts() {
        // 3NT making exactly = 400 non-vul (100 trick score + 300 game bonus)
        let contract = Contract {
            level: 3,
            strain: Strain::NoTrump,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(false, &contract, 9), 400);

        // 3NT making exactly = 600 vul (100 trick score + 500 game bonus)
        assert_eq!(calculate_score(true, &contract, 9), 600);

        // 3NT making with 1 overtrick = 430 non-vul
        assert_eq!(calculate_score(false, &contract, 10), 430);

        // 4H making exactly = 420 non-vul (120 trick score + 300 game bonus)
        let contract = Contract {
            level: 4,
            strain: Strain::Hearts,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(false, &contract, 10), 420);

        // 4S making exactly = 620 vul
        let contract = Contract {
            level: 4,
            strain: Strain::Spades,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(true, &contract, 10), 620);

        // 5C making exactly = 400 non-vul (100 trick score + 300 game bonus)
        let contract = Contract {
            level: 5,
            strain: Strain::Clubs,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(false, &contract, 11), 400);

        // 6NT making = 990 non-vul (190 trick score + 300 game + 500 small slam)
        let contract = Contract {
            level: 6,
            strain: Strain::NoTrump,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(false, &contract, 12), 990);

        // 6NT making = 1440 vul
        assert_eq!(calculate_score(true, &contract, 12), 1440);

        // 7NT making = 1520 non-vul
        let contract = Contract {
            level: 7,
            strain: Strain::NoTrump,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(false, &contract, 13), 1520);

        // 7NT making = 2220 vul
        assert_eq!(calculate_score(true, &contract, 13), 2220);

        // 2C partscore = 90 non-vul (40 trick score + 50 partscore)
        let contract = Contract {
            level: 2,
            strain: Strain::Clubs,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(false, &contract, 8), 90);

        // 1NT doubled making = 180 + 50 + 300 = 530 non-vul (redoubled game)
        let contract = Contract {
            level: 1,
            strain: Strain::NoTrump,
            doubled: Doubled::Doubled,
        };
        assert_eq!(calculate_score(false, &contract, 7), 180);

        // 3NT doubled making = 750 non-vul (200 trick score + 300 game + 200 insult)
        // Wait, 3NT = 100, doubled = 200 which is game, so 200 + 300 + 50 = 550
        let contract = Contract {
            level: 3,
            strain: Strain::NoTrump,
            doubled: Doubled::Doubled,
        };
        assert_eq!(calculate_score(false, &contract, 9), 550);
    }

    #[test]
    fn test_calculate_score_failed_contracts() {
        // 3NT down 1 = -50 non-vul
        let contract = Contract {
            level: 3,
            strain: Strain::NoTrump,
            doubled: Doubled::Undoubled,
        };
        assert_eq!(calculate_score(false, &contract, 8), -50);

        // 3NT down 1 = -100 vul
        assert_eq!(calculate_score(true, &contract, 8), -100);

        // 3NT down 3 = -150 non-vul
        assert_eq!(calculate_score(false, &contract, 6), -150);

        // 4H doubled down 1 = -100 non-vul
        let contract = Contract {
            level: 4,
            strain: Strain::Hearts,
            doubled: Doubled::Doubled,
        };
        assert_eq!(calculate_score(false, &contract, 9), -100);

        // 4H doubled down 1 = -200 vul
        assert_eq!(calculate_score(true, &contract, 9), -200);

        // 4H doubled down 2 = -300 non-vul (100 + 200)
        assert_eq!(calculate_score(false, &contract, 8), -300);

        // 4H doubled down 3 = -500 non-vul (100 + 200 + 200)
        assert_eq!(calculate_score(false, &contract, 7), -500);

        // 4H doubled down 4 = -800 non-vul (100 + 200 + 200 + 300)
        assert_eq!(calculate_score(false, &contract, 6), -800);

        // 4H doubled down 2 = -500 vul (200 + 300)
        assert_eq!(calculate_score(true, &contract, 8), -500);

        // 4H redoubled down 1 = -200 non-vul
        let contract = Contract {
            level: 4,
            strain: Strain::Hearts,
            doubled: Doubled::Redoubled,
        };
        assert_eq!(calculate_score(false, &contract, 9), -200);

        // 4H redoubled down 1 = -400 vul
        assert_eq!(calculate_score(true, &contract, 9), -400);
    }

    #[test]
    fn test_eval_score() {
        use dealer_parser::parse;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // score(nv, x3N, 9) = 3NT non-vul making exactly = 400
        // Contract code: 19 = 3 * 5 + 4 (NT)
        let ast = parse("score(nv, x3N, 9)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), 400);

        // score(vul, x3N, 9) = 3NT vul making exactly = 600
        let ast = parse("score(vul, x3N, 9)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), 600);

        // score(nv, x4S, 10) = 4S non-vul making exactly = 420
        // Contract code: 23 = 4 * 5 + 3 (spades)
        let ast = parse("score(nv, x4S, 10)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), 420);

        // score(nv, x3N, 8) = 3NT down 1 = -50
        let ast = parse("score(nv, x3N, 8)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), -50);

        // score(nv, x4Sx, 9) = 4S doubled down 1 = -100
        // Contract code: 63 = doubled (40) + 4 * 5 + 3 (spades)
        let ast = parse("score(nv, x4Sx, 9)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), -100);
    }

    /// The number a contract word stands for, and the word itself, must reach
    /// the same score. Both spellings are supported on purpose — the word is
    /// what a script written for dealer.exe uses, the number is what a
    /// `--param` can supply — so neither may drift from the other.
    #[test]
    fn a_contract_word_and_its_number_agree() {
        use dealer_parser::parse;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        for (word, code) in [
            ("x1C", 5),
            ("x3N", 19),
            ("x4S", 23),
            ("x7N", 39),
            ("x3Nx", 59),
            ("x4Sxx", 103),
            // The sigil carries no meaning, so `z` and `x` are one contract.
            ("z4S", 23),
        ] {
            for tricks in 0..=13 {
                let by_word = parse(&format!("score(nv, {}, {})", word, tricks)).unwrap();
                let by_number = parse(&format!("score(0, {}, {})", code, tricks)).unwrap();
                assert_eq!(
                    eval(&by_word, &ctx).unwrap(),
                    eval(&by_number, &ctx).unwrap(),
                    "{} and {} disagree at {} tricks",
                    word,
                    code,
                    tricks
                );
            }
        }
    }

    /// `nv` and `vul` are recognised only where `score` takes them, so a script
    /// may still use either as a variable name anywhere else. The same goes for
    /// a name shaped like a contract.
    #[test]
    fn the_score_words_are_not_reserved_elsewhere() {
        use dealer_parser::parse_program;

        for script in [
            "vul = 3\ncondition hcp(north) >= vul\n",
            "nv = 2\ncondition hcp(north) >= nv\n",
            "x3N = 20\ncondition hcp(north) >= x3N\n",
        ] {
            assert!(
                parse_program(script).is_ok(),
                "the name in `{}` should still be an ordinary variable",
                script.lines().next().unwrap_or_default()
            );
        }
    }

    /// Case follows both references exactly: lowercase sigil and suffix,
    /// uppercase strain, level 1 to 7. Anything else is a name the script never
    /// defined, which is reported rather than guessed at.
    #[test]
    fn a_misspelled_contract_is_not_quietly_accepted() {
        use dealer_parser::parse;

        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        for word in ["X3N", "x3n", "x8N", "x0N", "x3NX", "x3Nxxx", "3N"] {
            let script = format!("score(nv, {}, 9)", word);
            let refused = match parse(&script) {
                Err(_) => true,
                Ok(ast) => eval(&ast, &ctx).is_err(),
            };
            assert!(refused, "`{}` should not be read as a contract", word);
        }
    }

    /// A value worked out for one deal must not be read back on the next.
    ///
    /// The scratch a context evaluates variables in is now the caller's, kept
    /// across deals so that a script with variables in it stops allocating per
    /// deal (#86). That is exactly the shape of failure this project is worst
    /// at noticing: a stale entry crossing a deal boundary answers plausibly,
    /// every count still adds up, and every other test stays green.
    ///
    /// So: two deals in a row, the same variable name, different values, one
    /// scratch. The second answer must be the second deal's.
    #[test]
    fn a_reused_scratch_does_not_carry_a_value_across_a_deal() {
        use dealer_parser::parse_program;

        let program = parse_program("x = hcp(north)\ncondition x > 0\n").expect("should parse");
        let variables = extract_variables(&program);
        let expr = Expr::Variable("x".to_string());

        // Two deals in a row whose North hands are worth different amounts, so
        // that carrying the first value into the second is visible.
        let mut generator = FastDealGenerator::new(20260908);
        let first = generator.next_deal();
        let second = loop {
            let deal = generator.next_deal();
            if deal.hand(Position::North).hcp() != first.hand(Position::North).hcp() {
                break deal;
            }
        };

        let mut scratch = VarCache::new();

        let first_value = {
            let ctx = EvalContext::for_deal(
                &first,
                &variables,
                None,
                dealer_core::Vulnerability::default(),
                &dealer_dds::NOTHING_KNOWN,
                scratch.start_deal(),
            );
            eval(&expr, &ctx).expect("first")
        };
        let second_value = {
            let ctx = EvalContext::for_deal(
                &second,
                &variables,
                None,
                dealer_core::Vulnerability::default(),
                &dealer_dds::NOTHING_KNOWN,
                scratch.start_deal(),
            );
            eval(&expr, &ctx).expect("second")
        };

        // What each deal is worth on its own, with nothing carried at all.
        let alone = |deal: &Deal| {
            let ctx = EvalContext::with_variables(deal, &variables);
            eval(&expr, &ctx).expect("alone")
        };

        assert_ne!(
            alone(&first),
            alone(&second),
            "the two deals must disagree, or the test cannot fail"
        );
        assert_eq!(first_value, alone(&first));
        assert_eq!(
            second_value,
            alone(&second),
            "the second deal read the first deal's cached value"
        );
    }

    /// The other half of the same guarantee: within one deal the scratch is
    /// shared, so a value is worked out once however many contexts ask.
    ///
    /// Which is the point of sharing it — a levelled run evaluates the same
    /// variables for the condition, the hand-type pick, the levelling pick and
    /// the statistics — and it is only safe because a non-volatile variable is
    /// a pure function of its deal.
    #[test]
    fn one_deal_s_contexts_share_what_they_work_out() {
        use dealer_parser::parse_program;

        let program = parse_program("x = hcp(north)\ncondition x > 0\n").expect("should parse");
        let variables = extract_variables(&program);
        let expr = Expr::Variable("x".to_string());
        let deal = reference_deal();
        let mut scratch = VarCache::new();
        let lent = scratch.start_deal();

        let mut answers = Vec::new();
        for _ in 0..3 {
            let ctx = EvalContext::for_deal(
                &deal,
                &variables,
                None,
                dealer_core::Vulnerability::default(),
                &dealer_dds::NOTHING_KNOWN,
                lent,
            );
            answers.push(eval(&expr, &ctx).expect("value"));
        }
        assert_eq!(answers, vec![answers[0]; 3]);
        assert_eq!(answers[0], deal.hand(Position::North).hcp() as i32);
    }

    /// `rnd()` is the one thing a deal's scratch must not remember, and
    /// sharing one across a deal's contexts must not start remembering it.
    #[test]
    fn a_volatile_variable_is_still_drawn_afresh_from_a_shared_scratch() {
        use dealer_parser::parse_program;

        let program = parse_program("r = rnd(1000000)\ncondition r >= 0\n").expect("should parse");
        let variables = extract_variables(&program);
        let expr = Expr::Variable("r".to_string());
        let deal = reference_deal();
        let mut scratch = VarCache::new();
        let lent = scratch.start_deal();

        let ctx = EvalContext::for_deal(
            &deal,
            &variables,
            None,
            dealer_core::Vulnerability::default(),
            &dealer_dds::NOTHING_KNOWN,
            lent,
        );
        let draws: Vec<i32> = (0..8).map(|_| eval(&expr, &ctx).expect("draw")).collect();
        assert!(
            draws.iter().any(|d| *d != draws[0]),
            "a shared scratch cached a volatile variable: {:?}",
            draws
        );
    }

    /// The cycle guard in `reaches_rnd`. A variable referring to itself cannot
    /// be evaluated at all — that recursion is unbounded and predates this —
    /// but the walk that decides whether to cache it must still terminate,
    /// because it runs before any attempt to evaluate.
    #[test]
    fn the_volatility_walk_terminates_on_a_cycle() {
        use dealer_parser::parse_program;

        for script in ["a = a\n", "a = b\nb = a\n", "a = b + 1\nb = a + rnd(4)\n"] {
            let program = parse_program(script).expect("should parse");
            // Building the set is what walks every definition, so this is the
            // assertion: that it returns at all.
            let variables = extract_variables(&program);
            let _ = variables.len();
        }
    }

    #[test]
    fn test_eval_tricks() {
        use dealer_parser::parse;

        let mut gen = FastDealGenerator::new(42);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Test tricks with numeric denomination
        // tricks(north, 4) = tricks in NT for North as declarer
        let ast = parse("tricks(north, 4)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        // Result should be 0-13
        assert!(
            (0..=13).contains(&result),
            "tricks should be 0-13, got {}",
            result
        );

        // Test tricks with suit keyword
        // tricks(south, spades) = tricks in spades for South as declarer
        let ast = parse("tricks(south, spades)").unwrap();
        let result = eval(&ast, &ctx).unwrap();
        assert!(
            (0..=13).contains(&result),
            "tricks should be 0-13, got {}",
            result
        );

        // Each declarer is asked separately, and each answer must be a legal
        // trick count in its own right.
        for position in ["north", "east", "south", "west"] {
            let ast = parse(&format!("tricks({}, 4)", position)).unwrap();
            let result = eval(&ast, &ctx).unwrap();
            assert!(
                (0..=13).contains(&result),
                "tricks for {} should be 0-13, got {}",
                position,
                result
            );
        }

        // Asking again must give the same answer: the per-deal memo is only
        // allowed to save work, never to change one.
        let ast = parse("tricks(south, spades)").unwrap();
        assert_eq!(eval(&ast, &ctx).unwrap(), result);
    }

    #[test]
    fn test_tricks_with_score() {
        use dealer_parser::parse;

        let mut gen = FastDealGenerator::new(42);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        // Use tricks() result in score() calculation
        // score(nv, x3N, tricks(north, 4)) = 3NT non-vul on the double-dummy result
        let ast = parse("score(nv, x3N, tricks(north, 4))").unwrap();
        let score = eval(&ast, &ctx).unwrap();

        // The score should be:
        // - Positive if making (tricks >= 9): 400+ for 3NT
        // - Negative if failing (tricks < 9): -50 per undertrick
        // We can't predict exact value, but it should be a valid bridge score
        eprintln!("3NT score with DD tricks: {}", score);
    }
}

#[cfg(test)]
mod arity_tests {
    use super::*;
    use dealer_core::{FastDealGenerator, Position};
    use dealer_parser::vocabulary;

    /// Every spelling the language accepts, as the function it names.
    ///
    /// Driven by `vocabulary::FUNCTIONS`, which is already held to the grammar
    /// by `tests/vocabulary_matches_grammar.rs`, so a function added to the
    /// language cannot slip past these checks by not being listed here.
    fn every_function() -> Vec<Function> {
        let mut seen = Vec::new();
        for name in vocabulary::FUNCTIONS {
            if let Some(function) = Function::parse(name) {
                if !seen.contains(&function) {
                    seen.push(function);
                }
            }
        }
        assert!(seen.len() > 20, "the vocabulary should name every function");
        seen
    }

    /// `Function::arity` says what each function takes, and the evaluator now
    /// asks it rather than counting for itself. This checks the table describes
    /// the real thing from the outside: a call inside the range is never
    /// refused *for its argument count*, and one outside it always is.
    ///
    /// Arguments are all seats, so a function wanting something else fails on
    /// the argument's kind — which is the point. Only the count is under test.
    #[test]
    fn the_arity_table_is_what_the_evaluator_accepts() {
        let mut gen = FastDealGenerator::new(1);
        let deal = gen.next_deal();
        let ctx = EvalContext::new(&deal);

        for function in every_function() {
            let (min, max) = function.arity();
            for count in 0..=max + 1 {
                let args: Vec<Expr> = (0..count)
                    .map(|_| Expr::Position(Position::North))
                    .collect();
                let miscounted = matches!(
                    eval_function(&function, &args, &ctx),
                    Err(EvalError::InvalidArgumentCount { .. })
                );
                assert_eq!(
                    miscounted,
                    !(min..=max).contains(&count),
                    "{} takes {}..={} but {} arguments were {}",
                    function.name(),
                    min,
                    max,
                    count,
                    if miscounted { "refused" } else { "allowed" }
                );
            }
        }
    }

    /// The name in the message is one the script could have written, so a
    /// reader can search for it.
    #[test]
    fn every_function_names_itself_as_the_language_spells_it() {
        for function in every_function() {
            assert_eq!(
                Function::parse(function.name()),
                Some(function),
                "`{}` is not a spelling the parser accepts",
                function.name()
            );
        }
    }

    /// The walk has to reach an argument, not just the outermost call — a
    /// miscounted call nested inside a good one is the same mistake.
    #[test]
    fn check_static_reaches_nested_calls() {
        use dealer_parser::parse;

        for script in [
            "hcp(north, spades, clubs)",
            "hcp(north) + hcp(south, spades, clubs)",
            "hcp(north) > 10 ? 1 : shape(north)",
            "!hascard(north)",
            "-cccc(north, south)",
        ] {
            let ast = parse(script).expect("should parse");
            assert!(
                matches!(
                    check_static(&ast),
                    Err(EvalError::InvalidArgumentCount { .. })
                ),
                "`{}` miscounts a call and should be refused",
                script
            );
        }

        let good = parse("hcp(north) + hcp(south, spades) > shape(north, any 4333)").unwrap();
        assert!(check_static(&good).is_ok());
    }
}
