//! 上位から下位への並びを保ちながら、循環しないつながりだけを足していく。

use std::collections::HashSet;

/// 互いに循環しない並び（Pearce と Kelly の方法）。
/// 並びに合うつながりはすぐに足せ、合わないときも、間にあるものだけを調べる
pub(crate) struct Order {
    next: Vec<Vec<usize>>,
    previous: Vec<Vec<usize>>,
    place: Vec<usize>,
}

impl Order {
    /// `links` は循環しないものとする
    pub fn new(count: usize, links: impl Iterator<Item = (usize, usize)>) -> Self {
        let mut order = Self {
            next: vec![Vec::new(); count],
            previous: vec![Vec::new(); count],
            place: vec![0; count],
        };
        for (from, to) in links {
            order.next[from].push(to);
            order.previous[to].push(from);
        }
        let mut waiting: Vec<usize> = order.previous.iter().map(Vec::len).collect();
        let mut ready: Vec<usize> = (0..count).rev().filter(|&i| waiting[i] == 0).collect();
        let mut place = 0;
        while let Some(i) = ready.pop() {
            order.place[i] = place;
            place += 1;
            for &to in &order.next[i] {
                waiting[to] -= 1;
                if waiting[to] == 0 {
                    ready.push(to);
                }
            }
        }
        order
    }

    /// つながりを足す。循環するなら、足さずに `false` を返す
    pub fn insert(&mut self, from: usize, to: usize) -> bool {
        if from == to {
            return false;
        }
        let (low, high) = (self.place[to], self.place[from]);
        if low < high {
            let after = self.reach(&self.next, to, |place| place <= high);
            if after.contains(&from) {
                return false;
            }
            let before = self.reach(&self.previous, from, |place| place >= low);
            // 使っていた場所を分け合い、`from` の側を先にする
            let sorted = |mut group: Vec<usize>| {
                group.sort_unstable_by_key(|&i| self.place[i]);
                group
            };
            let moved = [sorted(before), sorted(after)].concat();
            let mut places: Vec<usize> = moved.iter().map(|&i| self.place[i]).collect();
            places.sort_unstable();
            for (i, place) in moved.into_iter().zip(places) {
                self.place[i] = place;
            }
        }
        self.next[from].push(to);
        self.previous[to].push(from);
        true
    }

    /// `start` から、`within` に合う場所だけを通って着くもの（自分も含む）
    fn reach(
        &self,
        links: &[Vec<usize>],
        start: usize,
        within: impl Fn(usize) -> bool,
    ) -> Vec<usize> {
        let mut seen = HashSet::from([start]);
        let mut found = vec![start];
        let mut at = 0;
        while let Some(&i) = found.get(at) {
            at += 1;
            for &next in &links[i] {
                if within(self.place[next]) && seen.insert(next) {
                    found.push(next);
                }
            }
        }
        found
    }
}
