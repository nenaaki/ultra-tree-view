//! ノードと線を、いまの位置から新しい位置へ滑らかに動かす。
//!
//! ばね（行き過ぎない強さ）で動かすので、動いている途中で行き先が変わっても、速さが途切れない。

use std::time::Instant;

use gpui::{SpringConfig, SpringState};

use crate::hash::Map;
use crate::layout::{Rect, Vec2};
use crate::tree::NodeId;

/// 0.3 秒ほどで落ち着く、臨界減衰のばね
const SPRING: SpringConfig = SpringConfig::new(400., 40., 1.);
/// 止まったとみなす、行き先との差（ピクセル）
const EPSILON: f32 = 0.1;

#[derive(Debug, Clone, Copy)]
struct Moving {
    x: SpringState,
    y: SpringState,
    target: Vec2,
}

impl Moving {
    fn at(position: Vec2, target: Vec2) -> Self {
        let still = |position| SpringState {
            position,
            velocity: 0.,
        };
        Self {
            x: still(position.x),
            y: still(position.y),
            target,
        }
    }

    fn position(&self) -> Vec2 {
        Vec2::new(self.x.position, self.y.position)
    }

    fn step(&mut self, seconds: f32) {
        // 大きな図でも、開閉で動くのは一部なので、止まっているものは計算しない
        if self.position() == self.target && self.x.velocity == 0. && self.y.velocity == 0. {
            return;
        }
        self.x = SPRING.step(self.x, self.target.x, seconds);
        self.y = SPRING.step(self.y, self.target.y, seconds);
        if self.settled() {
            *self = Self::at(self.target, self.target);
        }
    }

    fn settled(&self) -> bool {
        SPRING.is_settled(self.x, self.target.x, EPSILON)
            && SPRING.is_settled(self.y, self.target.y, EPSILON)
    }
}

type Edge = (NodeId, NodeId);

#[derive(Default)]
pub(crate) struct Motion {
    /// ノードの真ん中
    nodes: Map<NodeId, Moving>,
    /// 段をまたぐ線の、途中の通り道
    bends: Map<Edge, Vec<Moving>>,
    /// 枠の、左上と右下
    frames: Map<NodeId, [Moving; 2]>,
    /// 止まっていないものがあるかもしれない
    active: bool,
    last: Option<Instant>,
}

impl Motion {
    /// ノードの行き先を決める。新しいノードは `appear` の返す位置（なければ行き先）から現れる
    pub fn aim_nodes(
        &mut self,
        targets: &Map<NodeId, Vec2>,
        appear: impl Fn(NodeId) -> Option<NodeId>,
    ) {
        self.active = true;
        let old = std::mem::take(&mut self.nodes);
        for (&id, &target) in targets {
            let moving = match old.get(&id) {
                Some(moving) => Moving { target, ..*moving },
                None => {
                    let from = appear(id).and_then(|from| old.get(&from));
                    Moving::at(from.map_or(target, Moving::position), target)
                }
            };
            self.nodes.insert(id, moving);
        }
    }

    /// 線の途中の行き先を決める。通る段の数が変わった線は、新しい形から始める
    pub fn aim_bends(&mut self, targets: Map<Edge, Vec<Vec2>>) {
        let old = std::mem::take(&mut self.bends);
        for (edge, targets) in targets {
            let bends = match old.get(&edge) {
                Some(bends) if bends.len() == targets.len() => bends
                    .iter()
                    .zip(targets)
                    .map(|(bend, target)| Moving { target, ..*bend })
                    .collect(),
                _ => targets.into_iter().map(|t| Moving::at(t, t)).collect(),
            };
            self.bends.insert(edge, bends);
        }
    }

    /// 枠の行き先を決める。新しい枠は `appear` の返す所（なければ行き先）から広がる
    pub fn aim_frames(
        &mut self,
        targets: &[(NodeId, Rect)],
        appear: impl Fn(&Self, NodeId) -> Option<Rect>,
    ) {
        self.active = true;
        let mut frames = Map::default();
        for (id, rect) in targets {
            let corners = [rect.origin, rect.end()];
            let moving = match self.frames.get(id) {
                Some([a, b]) => [
                    Moving {
                        target: corners[0],
                        ..*a
                    },
                    Moving {
                        target: corners[1],
                        ..*b
                    },
                ],
                None => {
                    let from = appear(self, *id).unwrap_or(*rect);
                    [
                        Moving::at(from.origin, corners[0]),
                        Moving::at(from.end(), corners[1]),
                    ]
                }
            };
            frames.insert(*id, moving);
        }
        self.frames = frames;
    }

    pub fn frame(&self, id: NodeId) -> Option<Rect> {
        let [origin, end] = self.frames.get(&id)?;
        let origin = origin.position();
        Some(Rect {
            origin,
            size: end.position() - origin,
        })
    }

    pub fn node(&self, id: NodeId) -> Option<Vec2> {
        self.nodes.get(&id).map(Moving::position)
    }

    pub fn bends(&self, parent: NodeId, child: NodeId) -> impl Iterator<Item = Vec2> + '_ {
        self.bends
            .get(&(parent, child))
            .into_iter()
            .flatten()
            .map(Moving::position)
    }

    /// ノードをいますぐ `position` に置く（そこから行き先へ動く）
    pub fn put(&mut self, id: NodeId, position: Vec2) {
        if let Some(moving) = self.nodes.get_mut(&id) {
            *moving = Moving::at(position, moving.target);
            self.active = true;
        }
    }

    /// 行き先を変えずに、いまの位置だけをずらす
    pub fn displace(&mut self, delta: Vec2) {
        self.active = true;
        self.all().for_each(|moving| {
            moving.x.position += delta.x;
            moving.y.position += delta.y;
        });
    }

    /// `now` まで進める。まだ動いていれば `true`
    pub fn step(&mut self, now: Instant) -> bool {
        if !self.active {
            return false;
        }
        let seconds = self
            .last
            .map_or(0., |last| now.saturating_duration_since(last).as_secs_f32());
        self.all().for_each(|moving| moving.step(seconds));
        let moving = self.all().any(|moving| !moving.settled());
        // 止まっている間の時間は、次に動き出すときに数えない
        self.last = moving.then_some(now);
        self.active = moving;
        moving
    }

    fn all(&mut self) -> impl Iterator<Item = &mut Moving> {
        self.nodes
            .values_mut()
            .chain(self.bends.values_mut().flatten())
            .chain(self.frames.values_mut().flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ID: NodeId = NodeId(1);

    fn aim(motion: &mut Motion, x: f32) {
        motion.aim_nodes(&[(ID, Vec2::new(x, 0.))].into_iter().collect(), |_| None);
    }

    #[test]
    fn 滑らかに動いて_行き過ぎずに止まる() {
        let mut motion = Motion::default();
        let mut now = Instant::now();
        aim(&mut motion, 0.);
        assert!(!motion.step(now));
        aim(&mut motion, 100.);
        // 止まっていた時間は数えない
        now += Duration::from_secs(5);
        assert!(motion.step(now));
        let mut last = 0.;
        let mut frames = 0;
        loop {
            now += Duration::from_millis(16);
            let moving = motion.step(now);
            let x = motion.node(ID).unwrap().x;
            assert!(x >= last && x <= 100.);
            assert!(x - last < 20., "1 コマで飛びすぎ: {}", x - last);
            last = x;
            frames += 1;
            if !moving {
                break;
            }
        }
        assert_eq!(last, 100.);
        assert!((15..60).contains(&frames), "{frames}");
    }

    #[test]
    fn 途中で行き先が変わっても_飛ばない() {
        let mut motion = Motion::default();
        let mut now = Instant::now();
        aim(&mut motion, 0.);
        aim(&mut motion, 100.);
        motion.step(now);
        now += Duration::from_millis(80);
        motion.step(now);
        let before = motion.node(ID).unwrap().x;
        aim(&mut motion, -100.);
        assert_eq!(motion.node(ID).unwrap().x, before);
        // 速さが残っているので、すぐには引き返さない
        now += Duration::from_millis(4);
        motion.step(now);
        assert!(motion.node(ID).unwrap().x > before);
    }
}
