//! ドラッグ中のマウスの位置から、落とす場所を決める計算。

use crate::layout::{Direction, Layout, Rect, Vec2};
use crate::tree::{NodeId, Placement, Tree};

/// ノードの両端の、前後に入れる範囲の割合。残りの真ん中は、子にする範囲
const SIDE: f32 = 0.25;
/// ノードの外で、いちばん近いノードの隣とみなす距離
const REACH: f32 = 160.;

/// 落とす場所と、その見せ方
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DropTarget {
    pub placement: Placement,
    pub hint: Hint,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Hint {
    /// このノードの子にする
    Into(NodeId),
    /// ここに入れる（両端の点）
    Line(Vec2, Vec2),
}

/// `point`（配置の座標）に `dragged` を落とすと、どこに入るか。入れられない場所なら `None`
pub(crate) fn drop_target<T>(
    tree: &Tree<T>,
    layout: &Layout,
    direction: Direction,
    gaps: (f32, f32),
    dragged: NodeId,
    point: Vec2,
) -> Option<DropTarget> {
    let (node_gap, layer_gap) = gaps;
    // 横（並びの向き）を x、奥行きを y にそろえて考える
    let turned = |id: NodeId| {
        let rect = layout.nodes[&id];
        Rect {
            origin: direction.swap(rect.origin),
            size: direction.swap(rect.size),
        }
    };
    let at = direction.swap(point);

    let over = layout
        .nodes
        .keys()
        .copied()
        .find(|id| turned(*id).contains(at));
    let (near, after) = match over {
        Some(id) if id == dragged => return None,
        Some(id) => {
            let rect = turned(id);
            let ratio = (at.x - rect.origin.x) / rect.size.x;
            if (SIDE..1. - SIDE).contains(&ratio) {
                let placement = Placement {
                    parent: Some(id),
                    before: None,
                };
                tree.can_place(dragged, placement).ok()?;
                return Some(DropTarget {
                    placement,
                    hint: Hint::Into(id),
                });
            }
            (id, ratio >= 0.5)
        }
        None => {
            // その高さの段の、いちばん近いノードの隣
            let distance = |id: NodeId| {
                let rect = turned(id);
                (rect.origin.x - at.x).max(at.x - rect.end().x).max(0.)
            };
            let layer = layout.layers.iter().find(|layer| {
                let start = layer.iter().map(|id| turned(*id).origin.y);
                let end = layer.iter().map(|id| turned(*id).end().y);
                at.y >= start.fold(f32::INFINITY, f32::min) - layer_gap / 2.
                    && at.y < end.fold(f32::NEG_INFINITY, f32::max) + layer_gap / 2.
            })?;
            let near = layer
                .iter()
                .copied()
                .filter(|id| *id != dragged)
                .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
                .filter(|id| distance(*id) <= REACH)?;
            (near, at.x > turned(near).center().x)
        }
    };

    let parent = shared_parent(tree, dragged, near, |parent| {
        (turned(parent).center().x - at.x).abs()
    })?;
    let siblings = tree.siblings(parent);
    let before = if after {
        siblings
            .iter()
            .skip_while(|id| **id != near)
            .skip(1)
            .copied()
            .find(|id| *id != dragged)
    } else {
        Some(near)
    };
    let placement = Placement { parent, before };
    tree.can_place(dragged, placement).ok()?;

    let rect = turned(near);
    let x = if after {
        rect.end().x + node_gap / 2.
    } else {
        rect.origin.x - node_gap / 2.
    };
    Some(DropTarget {
        placement,
        hint: Hint::Line(
            direction.swap(Vec2::new(x, rect.origin.y)),
            direction.swap(Vec2::new(x, rect.end().y)),
        ),
    })
}

/// `near` の隣に入れるときの親。根の並びなら `Some(None)`、入れられる親がなければ `None`。
/// いまの親と同じなら並べ替えになるので優先し、ほかはマウスに近い親を選ぶ
fn shared_parent<T>(
    tree: &Tree<T>,
    dragged: NodeId,
    near: NodeId,
    distance: impl Fn(NodeId) -> f32,
) -> Option<Option<NodeId>> {
    let parents = tree.parents(near);
    if parents.is_empty() {
        return Some(None);
    }
    parents
        .iter()
        .copied()
        .filter(|parent| !tree.is_same_or_ancestor(dragged, *parent))
        .min_by(|a, b| {
            let key = |id: NodeId| (!tree.parents(dragged).contains(&id), distance(id));
            let (a, b) = (key(*a), key(*b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        })
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{LayoutOptions, layout};

    struct Sample {
        tree: Tree<()>,
        a: NodeId,
        b: NodeId,
        x: NodeId,
        y: NodeId,
        z: NodeId,
    }

    /// a: [x, y]、b: [y, z]
    fn sample() -> Sample {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_root(());
        let x = tree.insert_child(a, ()).unwrap();
        let y = tree.insert_child(a, ()).unwrap();
        tree.link(b, y).unwrap();
        let z = tree.insert_child(b, ()).unwrap();
        Sample {
            tree,
            a,
            b,
            x,
            y,
            z,
        }
    }

    /// `over` の幅の `ratio` の位置に `dragged` を落とす
    fn drop_on(
        sample: &Sample,
        direction: Direction,
        dragged: NodeId,
        over: NodeId,
        ratio: f32,
    ) -> Option<DropTarget> {
        let options = LayoutOptions {
            direction,
            ..LayoutOptions::default()
        };
        let layout = layout(&sample.tree, |_| Vec2::new(100., 40.), &options);
        let rect = layout.nodes[&over];
        let mut point = rect.center();
        match direction {
            Direction::TopDown => point.x = rect.origin.x + rect.size.x * ratio,
            Direction::LeftRight => point.y = rect.origin.y + rect.size.y * ratio,
        }
        drop_target(&sample.tree, &layout, direction, (24., 64.), dragged, point)
    }

    #[test]
    fn 真ん中は子に_端は前後に入る() {
        let s = sample();
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let into = drop_on(&s, direction, s.x, s.z, 0.5).unwrap();
            assert_eq!(into.hint, Hint::Into(s.z));
            assert_eq!(into.placement.parent, Some(s.z));
            let before = drop_on(&s, direction, s.x, s.z, 0.1).unwrap();
            assert_eq!(
                before.placement,
                Placement {
                    parent: Some(s.b),
                    before: Some(s.z)
                }
            );
            let after = drop_on(&s, direction, s.x, s.z, 0.9).unwrap();
            assert_eq!(after.placement.before, None);
            // 根の隣
            let root = drop_on(&s, direction, s.x, s.b, 0.1).unwrap();
            assert_eq!(
                root.placement,
                Placement {
                    parent: None,
                    before: Some(s.b)
                }
            );
        }
    }

    #[test]
    fn 親が複数あるノードの隣では_いまの親を優先する() {
        let s = sample();
        let from_a = drop_on(&s, Direction::TopDown, s.x, s.y, 0.9).unwrap();
        assert_eq!(from_a.placement.parent, Some(s.a));
        let from_b = drop_on(&s, Direction::TopDown, s.z, s.y, 0.1).unwrap();
        assert_eq!(from_b.placement.parent, Some(s.b));
        assert_eq!(from_b.placement.before, Some(s.y));
    }

    #[test]
    fn 自分と子孫には落とせない() {
        let s = sample();
        assert_eq!(drop_on(&s, Direction::TopDown, s.a, s.a, 0.5), None);
        assert_eq!(drop_on(&s, Direction::TopDown, s.a, s.x, 0.5), None);
        assert_eq!(drop_on(&s, Direction::TopDown, s.a, s.x, 0.1), None);
    }

    #[test]
    fn 外では近いノードの隣_遠ければなし() {
        let s = sample();
        assert!(drop_on(&s, Direction::TopDown, s.x, s.z, 1.5).is_some());
        assert_eq!(drop_on(&s, Direction::TopDown, s.x, s.z, 9.), None);
    }
}
