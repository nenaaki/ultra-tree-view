//! 四角を、位置から素早く探す。動かないものを 1 度に並べ、後から足すことはしない。

use crate::layout::{Rect, Vec2};

/// 1 つにまとめる数
const FAN: usize = 16;

/// 左上と右下
#[derive(Debug, Clone, Copy)]
struct Area {
    low: Vec2,
    high: Vec2,
}

impl Area {
    fn union(self, other: Self) -> Self {
        Self {
            low: Vec2::new(self.low.x.min(other.low.x), self.low.y.min(other.low.y)),
            high: Vec2::new(self.high.x.max(other.high.x), self.high.y.max(other.high.y)),
        }
    }

    fn touches(self, other: Self) -> bool {
        self.low.x <= other.high.x
            && other.low.x <= self.high.x
            && self.low.y <= other.high.y
            && other.low.y <= self.high.y
    }
}

/// 近くのものを `FAN` 個ずつまとめた木
pub(crate) struct Index {
    items: Vec<(Area, u32)>,
    /// 下の段から順に、まとめたものを囲む四角
    levels: Vec<Vec<Area>>,
}

impl Index {
    /// `items` は、囲む点と番号。同じ番号がいくつあってもよい
    pub fn new(items: impl Iterator<Item = (Vec2, Vec2, u32)>) -> Self {
        let mut items: Vec<(Area, u32)> = items
            .map(|(a, b, id)| {
                let area = Area { low: a, high: a }.union(Area { low: b, high: b });
                (area, id)
            })
            .collect();
        // 縦の帯に分け、帯の中を上から並べると、近くのものが続く
        let groups = items.len().div_ceil(FAN);
        let strip = ((groups as f32).sqrt().ceil() as usize * FAN).max(1);
        items.sort_unstable_by(|(a, _), (b, _)| {
            (a.low.x + a.high.x).total_cmp(&(b.low.x + b.high.x))
        });
        for strip in items.chunks_mut(strip) {
            strip.sort_unstable_by(|(a, _), (b, _)| {
                (a.low.y + a.high.y).total_cmp(&(b.low.y + b.high.y))
            });
        }
        let union = |areas: &mut dyn Iterator<Item = Area>| areas.reduce(Area::union);
        let mut levels: Vec<Vec<Area>> = Vec::new();
        let mut level: Vec<Area> = items
            .chunks(FAN)
            .filter_map(|chunk| union(&mut chunk.iter().map(|(area, _)| *area)))
            .collect();
        while level.len() > 1 {
            let next = level
                .chunks(FAN)
                .filter_map(|chunk| union(&mut chunk.iter().copied()))
                .collect();
            levels.push(std::mem::replace(&mut level, next));
        }
        levels.push(level);
        Self { items, levels }
    }

    /// `area` に触れるものの番号を、重複なしで小さい順に返す
    pub fn find(&self, area: Rect) -> Vec<u32> {
        let area = Area {
            low: area.origin,
            high: area.end(),
        };
        let mut found = Vec::new();
        let top = self.levels.len() - 1;
        let mut stack: Vec<(usize, usize)> =
            (0..self.levels[top].len()).map(|i| (top, i)).collect();
        while let Some((level, i)) = stack.pop() {
            if !self.levels[level][i].touches(area) {
                continue;
            }
            let inner = i * FAN..(i + 1) * FAN;
            if level > 0 {
                let end = inner.end.min(self.levels[level - 1].len());
                stack.extend((inner.start..end).map(|i| (level - 1, i)));
            } else {
                let end = inner.end.min(self.items.len());
                let items = self.items[inner.start..end].iter();
                found.extend(items.filter(|(a, _)| a.touches(area)).map(|(_, id)| *id));
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 触れるものを_もれなく小さい順に探す() {
        let mut seed = 9_u64;
        let mut random = |end: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 10_000) as f32 / 10_000. * end
        };
        for count in [0, 1, 16, 17, 700] {
            let items: Vec<(Vec2, Vec2, u32)> = (0..count)
                .map(|i| {
                    let a = Vec2::new(random(1000.), random(1000.));
                    // 細長いものも混ぜ、番号は 2 つずつ同じにする
                    let b = a + Vec2::new(random(400.) - 200., random(40.) - 20.);
                    (a, b, i / 2)
                })
                .collect();
            let index = Index::new(items.iter().copied());
            for _ in 0..50 {
                let area = Rect {
                    origin: Vec2::new(random(1000.), random(1000.)),
                    size: Vec2::new(random(200.), random(200.)),
                };
                let (low, high) = (area.origin, area.end());
                let mut expected: Vec<u32> = items
                    .iter()
                    .filter(|(a, b, _)| {
                        a.x.min(b.x) <= high.x
                            && a.x.max(b.x) >= low.x
                            && a.y.min(b.y) <= high.y
                            && a.y.max(b.y) >= low.y
                    })
                    .map(|(.., id)| *id)
                    .collect();
                expected.dedup();
                assert_eq!(index.find(area), expected);
            }
        }
    }
}
