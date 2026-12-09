//! Each supplied deal offered in all four rotations (#143).
//!
//! A solved-deal library is read over the network in the browser and by a
//! live simulator, and a script with a narrow condition — one hand class at
//! one seat — matches rarely, so the fetch is the cost. Turning a deal one,
//! two and three seats clockwise gives three more candidate deals for no extra
//! bytes, and a pre-solved table turns with it: a double-dummy result belongs
//! to a hand, so the declarer moves by the same steps and nothing is solved.
//!
//! Off unless asked for. A rotation is a different deal, not the same board
//! seen from another seat, so a curated set — a lesson's boards, a PBN file
//! somebody chose deal by deal — usually wants it off.
//!
//! ## What stays the same
//!
//! - **The window counts records.** [`Rotated`] wraps a stream and multiplies
//!   what comes out of it; what goes in is read exactly as without it, so a
//!   seed or an `--input-offset` names the same records either way.
//! - **Each rotation is one deal** toward `produce` and `generate`, because
//!   the run counts what the stream yields and that is all it sees.
//! - **Dealer and vulnerability follow the board as printed**, not the
//!   rotation. They come from the board number or the run's settings, as for
//!   any other deal; rotating the cards does not move them.
//!
//! ## Where a deal came from
//!
//! [`Provenance`] says which record and which rotation, so a printed deal can
//! be traced back. [`DealStream::provenance`] is how a stream says so, and the
//! run hands it to the host with each produced deal.

use std::collections::VecDeque;

use dealer_core::{Deal, Position};

use crate::deal_input::InputReport;
use crate::run::{DealStream, SolvedDeal};

/// Where a supplied deal came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Provenance {
    /// Which record it was read from, counting from zero. For a library this
    /// is the record ordinal the file numbers by, separators included; for
    /// text, which has no records, it is the deal's place among the deals read.
    pub record: u64,
    /// How many seats clockwise it was turned: 0 is the deal as read, 1 gives
    /// North's hand to East, and so on up to 3.
    pub rotation: u8,
}

/// `deal` turned `steps` seats clockwise: North's hand goes to East, East's to
/// South, South's to West and West's to North, for each step.
pub fn rotate_deal(deal: &Deal, steps: u8) -> Deal {
    let mut rotated = Deal::new();
    for (index, seat) in Position::ALL.iter().enumerate() {
        let to = Position::ALL[(index + steps as usize) % 4];
        *rotated.hand_mut(to) = *deal.hand(*seat);
    }
    rotated
}

/// A supplied deal and what is known of it, turned `steps` seats clockwise.
pub fn rotate_solved(solved: &SolvedDeal, steps: u8) -> SolvedDeal {
    (rotate_deal(&solved.0, steps), solved.1.rotated(steps))
}

/// A stream that yields each deal of another four times: as read, then turned
/// one, two and three seats clockwise, each with its table turned to match.
///
/// What it reads from the stream inside is unchanged, which is what keeps a
/// seed naming the same records. Its report is the inner stream's, with a note
/// saying the deals were rotated.
pub struct Rotated<S> {
    inner: S,
    /// The deal being rotated, with where it came from, once one has been read.
    current: Option<(SolvedDeal, u64)>,
    /// The rotation to yield next from `current`.
    next: u8,
    /// Deals read from the inner stream, which stands in for a record number
    /// when the inner stream does not say.
    read: u64,
    last: Option<Provenance>,
}

impl<S: DealStream> Rotated<S> {
    /// Every deal of `inner`, in all four rotations.
    pub fn new(inner: S) -> Self {
        Rotated {
            inner,
            current: None,
            next: 0,
            read: 0,
            last: None,
        }
    }
}

impl<S: DealStream> DealStream for Rotated<S> {
    fn next_deal(&mut self) -> Result<Option<SolvedDeal>, String> {
        if self.current.is_none() || self.next == 4 {
            match self.inner.next_deal()? {
                Some(deal) => {
                    let record = self
                        .inner
                        .provenance()
                        .map_or(self.read, |from| from.record);
                    self.read += 1;
                    self.current = Some((deal, record));
                    self.next = 0;
                }
                None => {
                    self.current = None;
                    self.last = None;
                    return Ok(None);
                }
            }
        }
        let Some((deal, record)) = &self.current else {
            return Ok(None);
        };
        let rotation = self.next;
        self.next += 1;
        self.last = Some(Provenance {
            record: *record,
            rotation,
        });
        Ok(Some(if rotation == 0 {
            deal.clone()
        } else {
            rotate_solved(deal, rotation)
        }))
    }

    fn carries_tables(&self) -> bool {
        self.inner.carries_tables()
    }

    fn report(&self) -> InputReport {
        let mut report = self.inner.report();
        report.notes.push(
            "each deal read was offered in four rotations, so the run saw four deals per record."
                .to_string(),
        );
        report
    }

    fn provenance(&self) -> Option<Provenance> {
        self.last
    }
}

/// Deals already read, handed out as a stream: what lets text input, which is
/// read whole, go through [`Rotated`] like a library.
///
/// The record a deal is given is its place among the deals read, from zero.
pub struct Listed {
    deals: VecDeque<SolvedDeal>,
    report: InputReport,
    carries_tables: bool,
    handed: u64,
    last: Option<Provenance>,
}

impl Listed {
    /// A stream over `deals`, reporting `report` as what reading found.
    pub fn new(deals: Vec<SolvedDeal>, report: InputReport) -> Self {
        let carries_tables = deals.iter().any(|(_, known)| !known.is_empty());
        Listed {
            deals: deals.into(),
            report,
            carries_tables,
            handed: 0,
            last: None,
        }
    }
}

impl DealStream for Listed {
    fn next_deal(&mut self) -> Result<Option<SolvedDeal>, String> {
        let next = self.deals.pop_front();
        self.last = next.as_ref().map(|_| Provenance {
            record: self.handed,
            rotation: 0,
        });
        if next.is_some() {
            self.handed += 1;
        }
        Ok(next)
    }

    fn carries_tables(&self) -> bool {
        self.carries_tables
    }

    fn report(&self) -> InputReport {
        self.report.clone()
    }

    fn provenance(&self) -> Option<Provenance> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deal_input::{self, Window};

    const LIBRARY: &[u8] = include_bytes!("../tests/fixtures/rpdd_10First.zrd");

    fn library() -> Vec<SolvedDeal> {
        let (deals, _) = deal_input::read_bytes(LIBRARY, Window::all()).expect("fixture reads");
        deals.into_iter().map(crate::solved).collect()
    }

    #[test]
    fn one_step_gives_norths_hand_to_east() {
        let (deal, _) = &library()[0];
        let turned = rotate_deal(deal, 1);
        assert_eq!(turned.east, deal.north);
        assert_eq!(turned.south, deal.east);
        assert_eq!(turned.west, deal.south);
        assert_eq!(turned.north, deal.west);
        assert_eq!(rotate_deal(deal, 0), *deal);
    }

    #[test]
    fn four_rotations_return_a_deal_and_its_table_to_themselves() {
        for solved in library() {
            assert!(!solved.1.is_empty(), "the fixture is solved");
            let mut turned = solved.clone();
            for _ in 0..4 {
                turned = rotate_solved(&turned, 1);
            }
            assert_eq!(turned.0, solved.0);
            assert_eq!(turned.1, solved.1);
            // And two steps twice is the same as four.
            let twice = rotate_solved(&rotate_solved(&solved, 2), 2);
            assert_eq!(twice, solved);
        }
    }

    #[test]
    fn a_rotated_table_agrees_with_a_fresh_solve() {
        // The library's tables were solved by somebody else; turning one must
        // give what solving the turned deal gives.
        for solved in library().into_iter().take(3) {
            for steps in 1..4 {
                let (deal, known) = rotate_solved(&solved, steps);
                let fresh = dealer_dds::solve_table(&deal);
                assert_eq!(
                    known.table(),
                    Some(fresh),
                    "rotation {} of a deal disagrees with the solver",
                    steps
                );
            }
        }
    }

    #[test]
    fn a_rotated_stream_yields_each_deal_four_times_with_where_it_came_from() {
        let deals = library();
        let mut stream = Rotated::new(Listed::new(deals.clone(), InputReport::default()));
        let mut seen = Vec::new();
        while let Some(deal) = stream.next_deal().expect("a list cannot fail") {
            seen.push((deal, stream.provenance().expect("every deal says where")));
        }
        assert_eq!(seen.len(), deals.len() * 4);
        for (index, (deal, from)) in seen.iter().enumerate() {
            let record = index / 4;
            let rotation = (index % 4) as u8;
            assert_eq!(
                *from,
                Provenance {
                    record: record as u64,
                    rotation
                }
            );
            assert_eq!(*deal, rotate_solved(&deals[record], rotation));
        }
        assert!(stream.carries_tables());
        assert!(stream
            .report()
            .notes
            .iter()
            .any(|note| note.contains("four rotations")));
    }

    #[test]
    fn a_rotated_library_names_its_file_records() {
        // A library stream knows its record numbers, and a rotation keeps them:
        // starting at record 7 the first deals are records 7, 8, 9, 0.
        let reader = bridge_encodings::zrd::ZrdReader::new(std::io::Cursor::new(LIBRARY))
            .expect("fixture opens");
        let inner = deal_input::LibraryStream::new(
            reader,
            Window {
                start: deal_input::Start::Record(7),
                take: deal_input::Take::Pass,
            },
        );
        let mut stream = Rotated::new(inner);
        let mut records = Vec::new();
        while stream.next_deal().expect("fixture reads").is_some() {
            records.push(stream.provenance().expect("says where"));
        }
        assert_eq!(records.len(), 40);
        let firsts: Vec<u64> = records.iter().step_by(4).map(|p| p.record).collect();
        assert_eq!(firsts, vec![7, 8, 9, 0, 1, 2, 3, 4, 5, 6]);
    }
}
