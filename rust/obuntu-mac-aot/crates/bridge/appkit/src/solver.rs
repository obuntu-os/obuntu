//! Solves layout: linear equations and inequalities over the edges and sizes of views, some
//! required and some only wished for.
//!
//! This is the simplex method in the shape Badros, Borning and Stuckey gave it for user
//! interfaces ("Cassowary"). What a wish of lower priority costs never outweighs one of higher
//! priority: the costs of each priority are kept, and compared, apart.

use std::collections::{BTreeMap, HashMap};

pub type Var = usize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Relation {
    LessOrEqual,
    Equal,
    GreaterOrEqual,
}

/// `terms + constant  relation  0`, at a priority up to [`REQUIRED`].
#[derive(Clone, Debug)]
pub struct Equation {
    pub terms: Vec<(Var, f64)>,
    pub constant: f64,
    pub relation: Relation,
    pub priority: f32,
}
pub const REQUIRED: f32 = 1000.0;
const NEAR: f64 = 1e-7;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// One of the unknowns asked for, which may be below nothing.
    Outer,
    /// How far an inequality is from its limit.
    Slack,
    /// How far a wish is from being met.
    Error,
    /// Marks an equation that must hold; it never changes.
    Dummy,
}
type Symbol = usize;

#[derive(Clone, Default, Debug)]
struct Row {
    constant: f64,
    cells: BTreeMap<Symbol, f64>,
}
impl Row {
    fn add(&mut self, s: Symbol, by: f64) {
        let v = self.cells.entry(s).or_insert(0.0);
        *v += by;
        if v.abs() < NEAR {
            self.cells.remove(&s);
        }
    }
    fn add_row(&mut self, other: &Row, by: f64) {
        self.constant += other.constant * by;
        for (&s, &c) in &other.cells {
            self.add(s, c * by);
        }
    }
    fn at(&self, s: Symbol) -> f64 {
        self.cells.get(&s).copied().unwrap_or(0.0)
    }
    /// Turns `0 = row` into `subject = row`.
    fn solve_for(&mut self, subject: Symbol) {
        let c = -1.0 / self.cells.remove(&subject).expect("the subject is in its row");
        self.constant *= c;
        self.cells.values_mut().for_each(|v| *v *= c);
    }
    fn substitute(&mut self, s: Symbol, row: &Row) {
        if let Some(c) = self.cells.remove(&s) {
            self.add_row(row, c);
        }
    }
}

#[derive(Default)]
pub struct Solver {
    kinds: Vec<Kind>,
    vars: HashMap<Var, Symbol>,
    rows: BTreeMap<Symbol, Row>,
    /// What to make as small as it can be, the most important first. Priorities as bits, turned
    /// round, so that they sort that way.
    costs: BTreeMap<u32, Row>,
}

impl Solver {
    fn symbol(&mut self, kind: Kind) -> Symbol {
        self.kinds.push(kind);
        self.kinds.len() - 1
    }
    fn outer(&mut self, v: Var) -> Symbol {
        if let Some(&s) = self.vars.get(&v) {
            return s;
        }
        let s = self.symbol(Kind::Outer);
        self.vars.insert(v, s);
        s
    }

    /// Adds an equation; whether it can hold. One that must and cannot is left out.
    pub fn add(&mut self, e: &Equation) -> bool {
        let mut row = Row { constant: e.constant, ..Row::default() };
        for &(v, c) in e.terms.iter().filter(|t| t.1 != 0.0) {
            let s = self.outer(v);
            match self.rows.get(&s) {
                Some(r) => row.add_row(r, c),
                None => row.add(s, c),
            }
        }
        let wish = e.priority < REQUIRED;
        let cost = u32::MAX - e.priority.max(0.0).to_bits();
        let mut own = Vec::new();
        let sides: &[f64] = match e.relation {
            Relation::LessOrEqual => {
                let s = self.symbol(Kind::Slack);
                row.add(s, 1.0);
                own.push(s);
                &[-1.0]
            }
            Relation::GreaterOrEqual => {
                let s = self.symbol(Kind::Slack);
                row.add(s, -1.0);
                own.push(s);
                &[1.0]
            }
            Relation::Equal => &[1.0, -1.0],
        };
        if wish {
            for &side in sides {
                let s = self.symbol(Kind::Error);
                row.add(s, side);
                own.push(s);
                self.costs.entry(cost).or_default().add(s, 1.0);
            }
        } else if e.relation == Relation::Equal {
            let s = self.symbol(Kind::Dummy);
            row.add(s, 1.0);
        }
        if row.constant < 0.0 {
            row.constant = -row.constant;
            row.cells.values_mut().for_each(|v| *v = -*v);
        }

        let outer = row.cells.keys().copied().find(|&s| self.kinds[s] == Kind::Outer);
        let subject = outer.or_else(|| own.into_iter().find(|&s| row.at(s) < 0.0));
        if let Some(s) = subject {
            row.solve_for(s);
            self.put(s, row);
            return true;
        }
        if row.cells.keys().all(|&s| self.kinds[s] == Kind::Dummy) {
            // It says nothing new, or something that contradicts the rest.
            return row.constant.abs() < 1e-4;
        }
        self.add_with_help(row)
    }

    /// Makes `s` one of those told by the others.
    fn put(&mut self, s: Symbol, row: Row) {
        for r in self.rows.values_mut().chain(self.costs.values_mut()) {
            r.substitute(s, &row);
        }
        self.rows.insert(s, row);
    }

    /// Finds a place to start from for a row that has none, by making it all as small as it
    /// goes: it can hold only if that is nothing.
    fn add_with_help(&mut self, row: Row) -> bool {
        let before = (self.rows.clone(), self.costs.clone());
        let help = self.symbol(Kind::Slack);
        self.rows.insert(help, row.clone());
        let mut goal = vec![row];
        self.minimize(&mut goal);
        let met = goal[0].constant.abs() < 1e-4;
        if met {
            if let Some(mut r) = self.rows.remove(&help) {
                if let Some(s) = r.cells.keys().copied().find(|&s| self.kinds[s] != Kind::Dummy) {
                    r.solve_for_from(help, s);
                    self.put(s, r);
                }
            }
            for r in self.rows.values_mut().chain(self.costs.values_mut()) {
                r.cells.remove(&help);
            }
        } else {
            (self.rows, self.costs) = before;
        }
        met
    }

    fn minimize(&mut self, goals: &mut [Row]) {
        for _ in 0..20_000 {
            // What lowers the first cost it touches; the lowest number, so as not to go round.
            let mut candidates: Vec<Symbol> = goals.iter().flat_map(|g| g.cells.iter().filter(|c| *c.1 < -NEAR).map(|c| *c.0)).collect();
            candidates.sort_unstable();
            candidates.dedup();
            let helps = |s: &Symbol| self.kinds[*s] != Kind::Dummy && goals.iter().map(|g| g.at(*s)).find(|c| c.abs() > NEAR).is_some_and(|c| c < 0.0);
            let Some(enter) = candidates.into_iter().find(helps) else { return };
            let limit = |(s, r): (&Symbol, &Row)| {
                let c = r.at(enter);
                (self.kinds[*s] != Kind::Outer && c < -NEAR).then(|| (-r.constant / c, *s))
            };
            let leave = self.rows.iter().filter_map(limit).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let Some((_, leave)) = leave else { return };
            let mut row = self.rows.remove(&leave).expect("it was found there");
            row.solve_for_from(leave, enter);
            goals.iter_mut().for_each(|g| g.substitute(enter, &row));
            self.put(enter, row);
        }
    }

    /// The best values there are for the unknowns.
    pub fn solve(&mut self) -> impl Fn(Var) -> f64 + '_ {
        let mut goals: Vec<Row> = std::mem::take(&mut self.costs).into_values().collect();
        self.minimize(&mut goals);
        |v| self.vars.get(&v).and_then(|s| self.rows.get(s)).map_or(0.0, |r| r.constant)
    }
}
impl Row {
    /// Turns `leave = row` into `enter = row`.
    fn solve_for_from(&mut self, leave: Symbol, enter: Symbol) {
        self.cells.insert(leave, -1.0);
        self.solve_for(enter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Relation::*;

    fn eq(terms: &[(Var, f64)], relation: Relation, right: f64, priority: f32) -> Equation {
        Equation { terms: terms.to_vec(), constant: -right, relation, priority }
    }

    #[test]
    fn required_equations_hold_and_wishes_yield() {
        let mut s = Solver::default();
        // Two boxes side by side in 300, the second twice as wide, 10 apart.
        assert!(s.add(&eq(&[(0, 1.0), (1, 1.0)], Equal, 290.0, REQUIRED)));
        assert!(s.add(&eq(&[(1, 1.0), (0, -2.0)], Equal, 0.0, REQUIRED)));
        // It would like 50, but may not be under 80.
        assert!(s.add(&eq(&[(0, 1.0)], Equal, 50.0, 999.0)));
        assert!(!s.add(&eq(&[(0, 1.0)], Equal, 5.0, REQUIRED)), "that contradicts the first two");
        let v = s.solve();
        assert!((v(0) - 290.0 / 3.0).abs() < 1e-6 && (v(1) - 580.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn a_higher_priority_beats_any_number_of_lower_ones() {
        let mut s = Solver::default();
        s.add(&eq(&[(0, 1.0)], Equal, 100.0, 251.0));
        for _ in 0..50 {
            s.add(&eq(&[(0, 1.0)], Equal, 10.0, 250.0));
        }
        s.add(&eq(&[(1, 1.0)], GreaterOrEqual, 20.0, REQUIRED));
        s.add(&eq(&[(1, 1.0)], Equal, 0.0, 50.0));
        s.add(&eq(&[(2, 1.0), (1, 1.0)], LessOrEqual, 30.0, REQUIRED));
        s.add(&eq(&[(2, 1.0)], GreaterOrEqual, 25.0, 750.0));
        let v = s.solve();
        assert_eq!((v(0).round(), v(1).round(), v(2).round()), (100.0, 20.0, 10.0));
    }

    /// Answers found another way: a chain of boxes where each must follow the last.
    #[test]
    fn long_chains_come_out_exact() {
        let mut s = Solver::default();
        let n = 200;
        s.add(&eq(&[(0, 1.0)], Equal, 0.0, REQUIRED));
        for i in 1..n {
            s.add(&eq(&[(i, 1.0), (i - 1, -1.0)], GreaterOrEqual, (i % 7) as f64, REQUIRED));
            s.add(&eq(&[(i, 1.0)], Equal, 0.0, 10.0 + (i % 5) as f32));
        }
        let v = s.solve();
        let mut at = 0.0;
        for i in 1..n {
            at += (i % 7) as f64;
            assert!((v(i) - at).abs() < 1e-6, "{i}: {} is not {at}", v(i));
        }
    }
}
