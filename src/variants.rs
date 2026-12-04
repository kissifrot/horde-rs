//! Rows are drawn once per admitted iteration. A new deck belongs to each run.
use std::collections::BTreeMap;

pub(crate) type Row = BTreeMap<String, String>;

pub(crate) fn validate(rows: &[Row]) -> Result<(), String> {
    if let Some(first) = rows.first() {
        for (index, row) in rows.iter().enumerate().skip(1) {
            if row.keys().ne(first.keys()) {
                return Err(format!(
                    "variants[{}] must have the same columns as variants[0]",
                    index
                ));
            }
        }
    }
    Ok(())
}

pub(crate) struct Deck {
    order: Vec<usize>,
    next: usize,
}

impl Deck {
    pub(crate) fn new(count: usize) -> Self {
        Self {
            order: (0..count).collect(),
            next: count,
        }
    }

    pub(crate) fn draw(&mut self) -> usize {
        if self.next == self.order.len() {
            fastrand::shuffle(&mut self.order);
            self.next = 0;
        }
        let index = self.order[self.next];
        self.next += 1;
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_cycle_visits_every_row() {
        let mut deck = Deck::new(4);
        for _ in 0..10 {
            let mut cycle = (0..4).map(|_| deck.draw()).collect::<Vec<_>>();
            cycle.sort_unstable();
            assert_eq!(cycle, [0, 1, 2, 3]);
        }
    }
}
