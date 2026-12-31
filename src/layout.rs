//! ノードの配置の計算。画面には依存しない。
//!
//! 1. 段を決める: 根が 0 段目、ほかはいちばん深い親の次の段
//! 2. 段をまたぐ線には、途中の段に通り道（幅のない仮のノード）を置く
//! 3. 段の中の並びを決める: 親ごとの子の並びを必ず守り、残りの自由は、親の近くに置くことに使う
//! 4. 並びと間隔を守りながら、つながる相手の真ん中に寄せる
//!
//! 計算の中では、段が進む向きを「奥行き」、段の中の並びの向きを「横」と呼ぶ。

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use crate::tree::{NodeId, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

impl std::ops::Add for Vec2 {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }
}

impl std::ops::Sub for Vec2 {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub origin: Vec2,
    pub size: Vec2,
}

impl Rect {
    pub fn from_center(center: Vec2, size: Vec2) -> Self {
        Self {
            origin: Vec2::new(center.x - size.x / 2., center.y - size.y / 2.),
            size,
        }
    }

    pub fn center(&self) -> Vec2 {
        Vec2::new(
            self.origin.x + self.size.x / 2.,
            self.origin.y + self.size.y / 2.,
        )
    }

    pub fn end(&self) -> Vec2 {
        self.origin + self.size
    }

    pub fn contains(&self, p: Vec2) -> bool {
        let end = self.end();
        p.x >= self.origin.x && p.x < end.x && p.y >= self.origin.y && p.y < end.y
    }
}

/// ツリーが伸びる向き
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    /// 親が上、子が下
    #[default]
    TopDown,
    /// 親が左、子が右
    LeftRight,
}

impl Direction {
    /// （横, 奥行き）と（x, y）を入れ替える。どちら向きの変換にも使える
    pub(crate) fn swap(self, v: Vec2) -> Vec2 {
        match self {
            Self::TopDown => v,
            Self::LeftRight => Vec2::new(v.y, v.x),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutOptions {
    pub direction: Direction,
    /// 同じ段の、隣のノードとの間
    pub node_gap: f32,
    /// 段と段の間
    pub layer_gap: f32,
    /// つながりのないノードを段に入れず、図の後ろに折り返して並べる。
    /// 段に入らないので、ドラッグで前後には置けない（子にはできる）
    pub wrap_isolated: bool,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            direction: Direction::default(),
            node_gap: 24.,
            layer_gap: 64.,
            wrap_isolated: false,
        }
    }
}

/// 親から子への線。点の間は、1 本目から順に、直線（段の中）と曲線（段の間）が交互に続く
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePath {
    pub parent: NodeId,
    pub child: NodeId,
    pub points: Vec<Vec2>,
}

/// 配置の結果。左上が (0, 0)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    pub nodes: HashMap<NodeId, Rect>,
    /// 段ごとの、並び順のノード
    pub layers: Vec<Vec<NodeId>>,
    pub edges: Vec<EdgePath>,
    pub size: Vec2,
}

/// 位置をならす回数
const ROUNDS: usize = 24;

/// 段の中に並ぶもの。`node` がないものは、段をまたぐ線の通り道
struct Slot {
    node: Option<NodeId>,
    layer: usize,
    /// 横の幅と、奥行き
    size: Vec2,
    /// 1 つ前の段でつながるもの
    above: Vec<usize>,
    /// 1 つ後の段でつながるもの。本物のノードでは、子の並び順
    below: Vec<usize>,
}

/// ツリーを並べる。`size` はノードの大きさ（幅, 高さ）を返す
pub fn layout<T>(tree: &Tree<T>, size: impl Fn(NodeId) -> Vec2, options: &LayoutOptions) -> Layout {
    let direction = options.direction;
    let depths = depths(tree);
    let isolated: Vec<NodeId> = if options.wrap_isolated {
        let roots = tree.roots().iter().copied();
        roots.filter(|id| is_isolated(tree, *id)).collect()
    } else {
        Vec::new()
    };
    let linked: Vec<NodeId> = tree.ids().filter(|id| !isolated.contains(id)).collect();
    let layer_count = linked.iter().map(|id| depths[id] + 1).max().unwrap_or(0);

    let mut slots: Vec<Slot> = Vec::new();
    let mut index = HashMap::new();
    for &id in &linked {
        index.insert(id, slots.len());
        slots.push(Slot {
            node: Some(id),
            layer: depths[&id],
            size: direction.swap(size(id)),
            above: Vec::new(),
            below: Vec::new(),
        });
    }

    // 線ごとの、親から子までに通るもの
    let mut chains: Vec<Vec<usize>> = Vec::new();
    for parent in tree.ids() {
        for child in tree.children(parent) {
            let end = index[child];
            let mut chain = vec![index[&parent]];
            for layer in depths[&parent] + 1..depths[child] {
                chain.push(slots.len());
                slots.push(Slot {
                    node: None,
                    layer,
                    size: Vec2::default(),
                    above: Vec::new(),
                    below: Vec::new(),
                });
            }
            chain.push(end);
            for pair in chain.windows(2) {
                slots[pair[0]].below.push(pair[1]);
                slots[pair[1]].above.push(pair[0]);
            }
            chains.push(chain);
        }
    }

    let roots = tree
        .roots()
        .iter()
        .filter_map(|id| index.get(id).copied())
        .collect();
    let rows = order_rows(&slots, layer_count, roots);
    let mut across = place_across(&slots, &rows, options.node_gap);

    // 左端を 0 にそろえる
    let left = (0..slots.len())
        .map(|i| across[i] - slots[i].size.x / 2.)
        .fold(f32::INFINITY, f32::min);
    across.iter_mut().for_each(|x| *x -= left);
    let width = (0..slots.len())
        .map(|i| across[i] + slots[i].size.x / 2.)
        .fold(0., f32::max);

    // 段の始まりと厚み
    let mut bands: Vec<(f32, f32)> = Vec::new();
    let mut depth = 0.;
    for row in &rows {
        let thickness = row.iter().map(|&i| slots[i].size.y).fold(0., f32::max);
        bands.push((depth, thickness));
        depth += thickness + options.layer_gap;
    }

    let mut result = Layout {
        size: direction.swap(Vec2::new(width, (depth - options.layer_gap).max(0.))),
        layers: rows
            .iter()
            .map(|row| row.iter().filter_map(|&i| slots[i].node).collect())
            .collect(),
        ..Layout::default()
    };
    // 段の中では、奥行きの真ん中にそろえる
    let middle = |i: usize| {
        let (start, thickness) = bands[slots[i].layer];
        start + thickness / 2.
    };
    for (i, slot) in slots.iter().enumerate() {
        if let Some(id) = slot.node {
            let center = Vec2::new(across[i], middle(i));
            result.nodes.insert(
                id,
                Rect::from_center(direction.swap(center), direction.swap(slot.size)),
            );
        }
    }
    for chain in &chains {
        let mut points = Vec::with_capacity(chain.len() * 2);
        for (step, &i) in chain.iter().enumerate() {
            let (start, thickness) = bands[slots[i].layer];
            let half = slots[i].size.y / 2.;
            if step > 0 {
                points.push(Vec2::new(across[i], start));
            }
            if step == 0 {
                points.push(Vec2::new(across[i], middle(i) + half));
            } else if step == chain.len() - 1 {
                points.push(Vec2::new(across[i], middle(i) - half));
            }
            if step < chain.len() - 1 {
                points.push(Vec2::new(across[i], start + thickness));
            }
        }
        if let (Some(parent), Some(child)) =
            (slots[chain[0]].node, slots[chain[chain.len() - 1]].node)
        {
            result.edges.push(EdgePath {
                parent,
                child,
                points: points.into_iter().map(|p| direction.swap(p)).collect(),
            });
        }
    }
    wrap(&mut result, &isolated, size, options);
    result
}

fn is_isolated<T>(tree: &Tree<T>, id: NodeId) -> bool {
    tree.parents(id).is_empty()
        && tree.children(id).is_empty()
        && !tree.cycle_links().iter().any(|(a, b)| *a == id || *b == id)
}

/// `nodes` を、図の後ろに、奥行きの向きへ折り返しながら並べる
fn wrap(
    layout: &mut Layout,
    nodes: &[NodeId],
    size: impl Fn(NodeId) -> Vec2,
    options: &LayoutOptions,
) {
    let direction = options.direction;
    let cell = nodes.iter().map(|id| direction.swap(size(*id)));
    let cell = cell.fold(Vec2::default(), |a, b| {
        Vec2::new(a.x.max(b.x), a.y.max(b.y))
    });
    let gap = options.node_gap;
    let content = direction.swap(layout.size);
    // 図の奥行きに収まる数。図がないか浅いときは、縦横が同じくらいの数にする
    let fitting = (content.y + gap) / (cell.y + gap).max(1.);
    let count = fitting.max((nodes.len() as f32).sqrt().ceil()).max(1.) as usize;
    let start = if layout.nodes.is_empty() {
        0.
    } else {
        content.x + gap * 2.
    };
    let mut end = content;
    for (i, id) in nodes.iter().enumerate() {
        let (row, column) = ((i / count) as f32, (i % count) as f32);
        let center = Vec2::new(
            start + row * (cell.x + gap) + cell.x / 2.,
            column * (cell.y + gap) + cell.y / 2.,
        );
        let rect = Rect::from_center(direction.swap(center), size(*id));
        layout.nodes.insert(*id, rect);
        end.x = end.x.max(center.x + cell.x / 2.);
        end.y = end.y.max(center.y + cell.y / 2.);
    }
    layout.size = direction.swap(end);
}

/// 根からの、いちばん長い道のり
fn depths<T>(tree: &Tree<T>) -> HashMap<NodeId, usize> {
    let mut depths: HashMap<NodeId, usize> = HashMap::new();
    let mut waiting: HashMap<NodeId, usize> =
        tree.ids().map(|id| (id, tree.parents(id).len())).collect();
    let mut ready: Vec<NodeId> = tree.roots().to_vec();
    while let Some(id) = ready.pop() {
        let depth = *depths.entry(id).or_insert(0);
        for child in tree.children(id) {
            let known = depths.entry(*child).or_insert(0);
            *known = (*known).max(depth + 1);
            if let Some(count) = waiting.get_mut(child) {
                *count -= 1;
                if *count == 0 {
                    ready.push(*child);
                }
            }
        }
    }
    depths
}

/// 段ごとの並びを、上の段から順に決める
fn order_rows(slots: &[Slot], layer_count: usize, roots: Vec<usize>) -> Vec<Vec<usize>> {
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); layer_count];
    for (i, slot) in slots.iter().enumerate() {
        members[slot.layer].push(i);
    }
    let mut rank = vec![0.; slots.len()];
    let mut rows: Vec<Vec<usize>> = Vec::with_capacity(layer_count);
    for (layer, members) in members.iter().enumerate() {
        let row = if layer == 0 {
            roots.clone()
        } else {
            order_row(slots, &rows[layer - 1], members, &rank)
        };
        for (position, &i) in row.iter().enumerate() {
            rank[i] = position as f32;
        }
        rows.push(row);
    }
    rows
}

/// 並べるときの優先の度合い。小さいほど先
#[derive(PartialEq, Clone, Copy)]
struct Key {
    /// 親の位置の平均
    parents: f32,
    /// いちばん先の親と、その中での順番
    first: (usize, usize),
    slot: usize,
}

impl Eq for Key {}
impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        self.parents
            .total_cmp(&other.parents)
            .then(self.first.cmp(&other.first))
            .then(self.slot.cmp(&other.slot))
    }
}

/// 1 つの段を並べる。親ごとの子の並びを守り、その中では親の位置の順にする。
/// 親どうしで子の並びが食い違うときは、先に並ぶ親の並びを守る
fn order_row(slots: &[Slot], above: &[usize], members: &[usize], rank: &[f32]) -> Vec<usize> {
    let mut first: HashMap<usize, (usize, usize)> = HashMap::new();
    // 前後の約束（先 → 後）
    let mut after: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut waiting: HashMap<usize, usize> = members.iter().map(|&i| (i, 0)).collect();
    for (position, &parent) in above.iter().enumerate() {
        for (order, &child) in slots[parent].below.iter().enumerate() {
            first.entry(child).or_insert((position, order));
        }
        for pair in slots[parent].below.windows(2) {
            if !reaches(&after, pair[1], pair[0]) {
                after.entry(pair[0]).or_default().push(pair[1]);
                *waiting.entry(pair[1]).or_default() += 1;
            }
        }
    }

    let key = |i: usize| {
        let parents = &slots[i].above;
        Key {
            parents: parents.iter().map(|&p| rank[p]).sum::<f32>() / parents.len().max(1) as f32,
            first: first.get(&i).copied().unwrap_or_default(),
            slot: i,
        }
    };
    let mut ready: BinaryHeap<std::cmp::Reverse<Key>> = members
        .iter()
        .filter(|i| waiting[i] == 0)
        .map(|&i| std::cmp::Reverse(key(i)))
        .collect();
    let mut row = Vec::with_capacity(members.len());
    while let Some(std::cmp::Reverse(next)) = ready.pop() {
        row.push(next.slot);
        for &i in after.get(&next.slot).into_iter().flatten() {
            if let Some(count) = waiting.get_mut(&i) {
                *count -= 1;
                if *count == 0 {
                    ready.push(std::cmp::Reverse(key(i)));
                }
            }
        }
    }
    row
}

/// 前後の約束をたどって、`from` から `to` に着くか
fn reaches(after: &HashMap<usize, Vec<usize>>, from: usize, to: usize) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![from];
    while let Some(i) = stack.pop() {
        if i == to {
            return true;
        }
        if seen.insert(i) {
            stack.extend(after.get(&i).into_iter().flatten());
        }
    }
    false
}

/// 横の位置（真ん中）を決める
fn place_across(slots: &[Slot], rows: &[Vec<usize>], gap: f32) -> Vec<f32> {
    let mut across = vec![0.; slots.len()];
    // 段の先頭からの、詰めて並べたときの位置
    let mut packed = vec![0.; slots.len()];
    for row in rows {
        let mut x = 0.;
        for &i in row {
            packed[i] = x + slots[i].size.x / 2.;
            across[i] = packed[i];
            x += slots[i].size.x + gap;
        }
    }

    let settle = |across: &mut [f32], row: &[usize], up: bool, down: bool| {
        let wanted: Vec<f32> = row
            .iter()
            .map(|&i| {
                let above = slots[i].above.iter().filter(|_| up);
                let below = slots[i].below.iter().filter(|_| down);
                let (sum, count) = above
                    .chain(below)
                    .fold((0., 0), |(sum, count), &j| (sum + across[j], count + 1));
                let center = if count == 0 {
                    across[i]
                } else {
                    sum / count as f32
                };
                center - packed[i]
            })
            .collect();
        for (&i, shift) in row.iter().zip(non_decreasing(&wanted)) {
            across[i] = packed[i] + shift;
        }
    };
    for _ in 0..ROUNDS {
        rows.iter()
            .for_each(|row| settle(&mut across, row, true, false));
        rows.iter()
            .rev()
            .for_each(|row| settle(&mut across, row, false, true));
    }
    // 仕上げに、上下の両方とのつりあいをとる
    for _ in 0..ROUNDS {
        rows.iter()
            .for_each(|row| settle(&mut across, row, true, true));
        rows.iter()
            .rev()
            .for_each(|row| settle(&mut across, row, true, true));
    }
    across
}

/// 減らない並びのうち、`values` との差の 2 乗の合計がいちばん小さいもの。
/// 詰めた位置からのずれに使うと、並びと間隔を守ったまま、望みの位置にいちばん近づく
fn non_decreasing(values: &[f32]) -> Vec<f32> {
    let mut blocks: Vec<(f32, usize)> = Vec::new();
    for &value in values {
        let mut block = (value, 1);
        while let Some(&(mean, count)) = blocks.last()
            && mean > block.0
        {
            blocks.pop();
            let total = count + block.1;
            block = (
                (mean * count as f32 + block.0 * block.1 as f32) / total as f32,
                total,
            );
        }
        blocks.push(block);
    }
    blocks
        .into_iter()
        .flat_map(|(mean, count)| std::iter::repeat_n(mean, count))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{DropMode, Placement};

    const SIZE: Vec2 = Vec2::new(100., 40.);

    fn arrange<T>(tree: &Tree<T>) -> Layout {
        layout(tree, |_| SIZE, &LayoutOptions::default())
    }

    /// 親ごとの子の並びが、同じ段の中で守られているか
    fn assert_ordered<T>(tree: &Tree<T>, layout: &Layout) {
        for parent in tree.ids() {
            for layer in &layout.layers {
                let expected: Vec<_> = tree
                    .children(parent)
                    .iter()
                    .filter(|id| layer.contains(id))
                    .collect();
                let actual: Vec<_> = layer
                    .iter()
                    .filter(|id| tree.children(parent).contains(id))
                    .collect();
                assert_eq!(expected, actual);
            }
        }
    }

    fn assert_apart(layout: &Layout, gap: f32) {
        for layer in &layout.layers {
            for pair in layer.windows(2) {
                let (a, b) = (layout.nodes[&pair[0]], layout.nodes[&pair[1]]);
                assert!(b.origin.x - a.end().x >= gap - 0.05, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn 空のツリー() {
        assert_eq!(arrange(&Tree::<()>::new()), Layout::default());
    }

    #[test]
    fn 親は子の真ん中に来る() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let x = tree.insert_child(a, ()).unwrap();
        let y = tree.insert_child(a, ()).unwrap();
        let result = arrange(&tree);
        let center = |id| result.nodes[&id].center().x;
        assert!((center(a) - (center(x) + center(y)) / 2.).abs() < 0.1);
        assert_eq!(result.nodes[&x].origin.y, 40. + 64.);
        assert_eq!(result.size.y, 40. + 64. + 40.);
        assert_ordered(&tree, &result);
    }

    #[test]
    fn 共有の子は_両方の親の並びを守る() {
        // a: [a1, s]、b: [b1, s] → どちらでも s は最後
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_root(());
        let a1 = tree.insert_child(a, ()).unwrap();
        let s = tree.insert_child(a, ()).unwrap();
        let b1 = tree.insert_child(b, ()).unwrap();
        tree.link(b, s).unwrap();
        let result = arrange(&tree);
        assert_eq!(result.layers[1], [a1, b1, s]);
        assert_ordered(&tree, &result);
        assert_apart(&result, 24.);
    }

    #[test]
    fn 食い違う並びは_先の親を守る() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_root(());
        let x = tree.insert_child(a, ()).unwrap();
        let y = tree.insert_child(a, ()).unwrap();
        tree.link(b, y).unwrap();
        tree.link(b, x).unwrap();
        assert_eq!(arrange(&tree).layers[1], [x, y]);
    }

    #[test]
    fn 段をまたぐ線は_間のノードをよける() {
        // a → m → s と、a → s。a の子の並びは [m, s]
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let m = tree.insert_child(a, ()).unwrap();
        let s = tree.insert_child(a, ()).unwrap();
        tree.link(m, s).unwrap();
        let result = arrange(&tree);
        assert_eq!(result.layers, [vec![a], vec![m], vec![s]]);
        let edge = result
            .edges
            .iter()
            .find(|edge| edge.parent == a && edge.child == s)
            .unwrap();
        // 直線・曲線・直線・曲線・直線
        assert_eq!(edge.points.len(), 6);
        assert!(edge.points[2].x >= result.nodes[&m].end().x + 23.9);
    }

    #[test]
    fn 大きさが違っても重ならず_向きも変えられる() {
        let mut tree = Tree::new();
        let a = tree.insert_root(Vec2::new(300., 30.));
        let b = tree.insert_root(Vec2::new(50., 120.));
        for i in 0..5 {
            let size = Vec2::new(40. + 30. * i as f32, 20. + 10. * i as f32);
            let child = tree.insert_child(a, size).unwrap();
            if i % 2 == 0 {
                tree.link(b, child).unwrap();
            }
        }
        let size = |id| *tree.get(id).unwrap();
        let down = layout(&tree, size, &LayoutOptions::default());
        assert_apart(&down, 24.);
        assert_ordered(&tree, &down);
        let right = layout(
            &tree,
            size,
            &LayoutOptions {
                direction: Direction::LeftRight,
                ..LayoutOptions::default()
            },
        );
        for (id, rect) in &right.nodes {
            assert_eq!(rect.size, size(*id));
            assert!(rect.origin.x > -0.01 && rect.end().x < right.size.x + 0.01);
            assert!(rect.origin.y > -0.01 && rect.end().y < right.size.y + 0.01);
        }
        for pair in right.layers[1].windows(2) {
            let (a, b) = (right.nodes[&pair[0]], right.nodes[&pair[1]]);
            assert!(b.origin.y - a.end().y > 23.9);
        }
    }

    #[test]
    fn 循環のつながりは_配置を変えない() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_child(a, ()).unwrap();
        let c = tree.insert_child(b, ()).unwrap();
        let before = arrange(&tree);
        tree.connect(c, a).unwrap();
        tree.connect(b, b).unwrap();
        assert_eq!(arrange(&tree), before);
    }

    /// 決まった種から作る乱数（試すたびに同じ結果になるように）
    fn random(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 11) as usize
    }

    #[test]
    fn でたらめに動かしても_壊れない() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        let mut tree = Tree::new();
        let ids: Vec<_> = (0..40).map(|_| tree.insert_root(())).collect();
        for step in 0..600 {
            let id = ids[random(&mut seed) % ids.len()];
            let parent =
                (!random(&mut seed).is_multiple_of(8)).then(|| ids[random(&mut seed) % ids.len()]);
            let siblings = tree.siblings(parent);
            let before = siblings
                .get(random(&mut seed) % (siblings.len() + 1))
                .copied();
            let mode = if random(&mut seed).is_multiple_of(2) {
                DropMode::Move
            } else {
                DropMode::Link
            };
            let _ = tree.place(id, Placement { parent, before }, mode);
            let other = ids[random(&mut seed) % ids.len()];
            match random(&mut seed) % 6 {
                0 | 1 => drop(tree.connect(id, other)),
                2 => drop(tree.unlink(id, other)),
                3 => {
                    if let Some(&(from, to)) = tree.cycle_links().first() {
                        let _ = tree.promote(from, to);
                    }
                }
                _ => {}
            }
            for &(from, to) in tree.cycle_links() {
                assert!(tree.is_same_or_ancestor(to, from));
                assert!(!tree.children(from).contains(&to));
            }
            for id in tree.ids() {
                assert_eq!(tree.parents(id).is_empty(), tree.roots().contains(&id));
                for child in tree.children(id) {
                    assert!(tree.parents(*child).contains(&id));
                }
            }
            if step % 20 == 0 {
                let result = arrange(&tree);
                assert_eq!(result.layers.iter().map(Vec::len).sum::<usize>(), 40);
                assert_eq!(result.layers[0], tree.roots());
                assert_apart(&result, 24.);
            }
        }
    }

    #[test]
    fn でたらめなつながりからでも_循環のない親子を作る() {
        let mut seed = 0x1234_5678_9abc_def1;
        for round in 0..200 {
            let count = 2 + round % 15;
            let mut links: Vec<_> = (0..round % 40)
                .map(|_| (random(&mut seed) % count, random(&mut seed) % count))
                .collect();
            let (tree, ids) = Tree::from_links(0..count, &links).unwrap();
            for &(from, to) in tree.cycle_links() {
                assert!(tree.is_same_or_ancestor(to, from));
            }
            // つながりは 1 本も失わず、すべてのノードが並ぶ
            links.sort();
            links.dedup();
            let parents: usize = ids.iter().map(|id| tree.children(*id).len()).sum();
            assert_eq!(parents + tree.cycle_links().len(), links.len());
            let result = arrange(&tree);
            assert_eq!(result.layers.iter().map(Vec::len).sum::<usize>(), count);
            // 親は必ず上の段にある
            for edge in &result.edges {
                assert!(result.nodes[&edge.parent].origin.y < result.nodes[&edge.child].origin.y);
            }
        }
    }

    #[test]
    fn つながりのないノードは_図の後ろに折り返せる() {
        let mut tree = Tree::new();
        let lone: Vec<_> = (0..5).map(|_| tree.insert_root(())).collect();
        let a = tree.insert_root(());
        let b = tree.insert_child(a, ()).unwrap();
        // 自分への循環だけでも、つながりがあるとみなす
        let own = tree.insert_root(());
        tree.connect(own, own).unwrap();
        let options = LayoutOptions {
            direction: Direction::LeftRight,
            node_gap: 10.,
            layer_gap: 40.,
            wrap_isolated: true,
        };
        let result = layout(&tree, |_| Vec2::new(100., 20.), &options);
        assert_eq!(result.layers, [vec![a, own], vec![b]]);
        let bottom = [a, b, own].map(|id| result.nodes[&id].end().y);
        let bottom = bottom.into_iter().fold(0., f32::max);
        // 1 行に 3 つずつ、渡した順に左から
        let origins: Vec<_> = lone.iter().map(|id| result.nodes[id].origin).collect();
        let top = bottom + 20.;
        let expected = [(0., 0.), (110., 0.), (220., 0.), (0., 30.), (110., 30.)];
        assert_eq!(
            origins,
            expected.map(|(x, y)| Vec2::new(x, top + y)).to_vec()
        );
        assert_eq!(result.size, Vec2::new(320., top + 50.));
    }
}
