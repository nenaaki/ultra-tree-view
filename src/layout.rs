//! ノードの配置の計算。画面には依存しない。
//!
//! 1. 段を決める: 根が 0 段目、ほかはいちばん深い親の次の段
//! 2. 段をまたぐ線には、途中の段に通り道（幅のない仮のノード）を置く
//! 3. 段の中の並びを決める: 親ごとの子の並びを必ず守り、残りの自由は、親の近くに置くことに使う
//! 4. 並びと間隔を守りながら、つながる相手の真ん中に寄せる
//!
//! ノードを枠に入れるときは、枠ごとに 1〜4 をして、内側の枠を 1 つの大きなノードとして外側に並べる。
//! 枠の外とつながる線は、枠の端の口を通す。同じ枠の間の線は、同じ通り道にまとめる
//!
//! 計算の中では、段が進む向きを「奥行き」、段の中の並びの向きを「横」と呼ぶ。

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::hash::{BuildHasher, Hash};

use crate::hash::{Map, Set};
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
    /// 枠と中身の間
    pub frame_padding: f32,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            direction: Direction::default(),
            node_gap: 24.,
            layer_gap: 64.,
            wrap_isolated: false,
            frame_padding: 20.,
        }
    }
}

/// 親と子を結ぶ線。点は図の先頭の側から並び、その間は、1 本目から順に、直線（段の中）と曲線（段の間）が交互に続く
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePath {
    pub parent: NodeId,
    pub child: NodeId,
    pub points: Vec<Vec2>,
    /// 子のほうが図の先頭の側にあり、点が子から親へ並ぶ（枠を使ったときだけ起こる）
    pub reversed: bool,
}

/// 配置の結果。左上が (0, 0)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// 枠になったノードは、見出しの位置
    pub nodes: HashMap<NodeId, Rect>,
    /// 枠の全体。外側のものから並ぶ
    pub frames: Vec<(NodeId, Rect)>,
    /// 段ごとの、並び順のノード
    pub layers: Vec<Vec<NodeId>>,
    pub edges: Vec<EdgePath>,
    pub size: Vec2,
}

/// 位置をならす回数。通り道を含めた数が `SETTLED` を超えると、時間がかかりすぎないように減らす
const ROUNDS: usize = 24;
const SETTLED: usize = 20_000;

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

impl Slot {
    fn new(node: Option<NodeId>, layer: usize, size: Vec2) -> Self {
        Self {
            node,
            layer,
            size,
            above: Vec::new(),
            below: Vec::new(),
        }
    }
}

/// 横の位置と、奥行きの範囲。線がまっすぐ通る所
#[derive(Debug, Clone, Copy)]
struct Run {
    across: f32,
    start: f32,
    end: f32,
}

impl Run {
    /// `origin` は（横, 奥行き）
    fn moved(self, origin: Vec2) -> Self {
        Self {
            across: self.across + origin.x,
            start: self.start + origin.y,
            end: self.end + origin.y,
        }
    }
}

/// 1 つの枠の中（か、いちばん外）の線。`None` は、枠の外から入るか、外へ出ることを表す
type Link = (Option<NodeId>, Option<NodeId>);

/// 1 つの枠の中（か、いちばん外）の配置。大きさと位置は（横, 奥行き）
#[derive(Default)]
struct Level {
    /// 見出しと余白を含む大きさ
    size: Vec2,
    /// 並べたものの左上
    spots: Map<NodeId, Vec2>,
    /// 並べたものがある段の、始まりと終わり
    bands: Map<NodeId, (f32, f32)>,
    /// 線の通り道。枠の外とつながる線では、枠の端の口も含む
    runs: Map<Link, Vec<Run>>,
    layers: Vec<Vec<NodeId>>,
}

/// 1 つの枠の中の、並べるもの（通り道も含む）とそのつながり
struct Graph {
    /// 先に `linked` の順のノード、後に通り道
    slots: Vec<Slot>,
    /// 線ごとの、始まりから終わりまでに通るもの
    chains: Vec<(Link, Vec<usize>)>,
    /// ノードの最初の段と、最後の次の段。枠の外から入る口と、外へ出る口は、その前後に置く
    first: usize,
    last: usize,
    layer_count: usize,
}

impl Graph {
    fn new(linked: &[(NodeId, Vec2)], links: &[Link]) -> Self {
        let first = usize::from(links.iter().any(|(from, _)| from.is_none()));
        let depths = depths(linked, links);
        let count = depths.values().map(|depth| depth + 1).max().unwrap_or(0);
        let last = first + count;
        let layer_count = last + usize::from(links.iter().any(|(_, to)| to.is_none()));

        let nodes = linked
            .iter()
            .map(|&(id, size)| Slot::new(Some(id), first + depths[&id], size));
        let mut slots: Vec<Slot> = nodes.collect();
        let index: Map<NodeId, usize> = linked.iter().map(|(id, _)| *id).zip(0..).collect();
        let mut chains = Vec::new();
        for &(from, to) in links {
            let mut pass = |layer: usize| {
                slots.push(Slot::new(None, layer, Vec2::default()));
                slots.len() - 1
            };
            let start = from.map_or_else(|| pass(0), |id| index[&id]);
            let end = to.map_or_else(|| pass(last), |id| index[&id]);
            let mut chain = vec![start];
            for layer in slots[start].layer + 1..slots[end].layer {
                chain.push(slots.len());
                slots.push(Slot::new(None, layer, Vec2::default()));
            }
            chain.push(end);
            for pair in chain.windows(2) {
                slots[pair[0]].below.push(pair[1]);
                slots[pair[1]].above.push(pair[0]);
            }
            chains.push(((from, to), chain));
        }
        Self {
            slots,
            chains,
            first,
            last,
            layer_count,
        }
    }
}

/// 前の配置の、枠ごとの結果
#[derive(Default)]
pub(crate) struct Cache {
    levels: Map<Option<NodeId>, Known>,
}

struct Known {
    input: Input,
    sizes: Sizes,
    level: Level,
    /// 段ごとの並び（通り道も含む番号）
    rows: Vec<Vec<usize>>,
}

/// 並び順を決めるもの。[`arrange`] は、これと [`Sizes`] だけから配置を決める
#[derive(PartialEq)]
struct Input {
    members: Vec<NodeId>,
    links: Vec<Link>,
    /// `members` の順に、つながりがなく、図の後ろに置くか
    isolated: Vec<bool>,
    /// `members` のうちの根を、並べる順に
    roots: Vec<NodeId>,
    options: LayoutOptions,
}

/// 並び順には効かず、位置だけを変えるもの
#[derive(PartialEq)]
struct Sizes {
    /// `members` の順に、大きさ（横, 奥行き）
    nodes: Vec<Vec2>,
    /// `members` の順に、枠か
    frames: Vec<bool>,
    /// 見出しの大きさ（幅, 高さ）
    header: Option<Vec2>,
}

/// ノードごとの、いちばん外の枠から自分までの道筋
struct Paths(Map<NodeId, Vec<NodeId>>);

impl Paths {
    fn new<T, S: BuildHasher>(tree: &Tree<T>, homes: &HashMap<NodeId, NodeId, S>) -> Self {
        Self(tree.ids().map(|id| (id, path(tree, homes, id))).collect())
    }

    fn of(&self, id: NodeId) -> &[NodeId] {
        &self.0[&id]
    }

    /// `id` への道筋の `depth` 番目を並べる枠
    fn level_at(&self, id: NodeId, depth: usize) -> Option<NodeId> {
        depth.checked_sub(1).map(|i| self.of(id)[i])
    }

    /// `id` を並べる枠
    fn frame_of(&self, id: NodeId) -> Option<NodeId> {
        self.level_at(id, self.of(id).len() - 1)
    }
}

/// 線を、枠の入れ子に沿ってどう通すか
struct Route {
    parent: NodeId,
    child: NodeId,
    /// 図の上では、参照先から参照元へ向かう
    reversed: bool,
    /// 両端が分かれる深さ
    meet: usize,
}

impl Route {
    /// 図の上での始まりと終わり
    fn ends(&self) -> (NodeId, NodeId) {
        if self.reversed {
            (self.child, self.parent)
        } else {
            (self.parent, self.child)
        }
    }

    /// 両端が分かれる所の、親の側と子の側
    fn fork(&self, paths: &Paths) -> (NodeId, NodeId) {
        (
            paths.of(self.parent)[self.meet],
            paths.of(self.child)[self.meet],
        )
    }
}

/// ツリーを並べる。`size` はノードの大きさ（幅, 高さ）を返す
pub fn layout<T>(tree: &Tree<T>, size: impl Fn(NodeId) -> Vec2, options: &LayoutOptions) -> Layout {
    layout_framed(tree, &HashMap::new(), size, options)
}

/// ノードを枠に入れて、ツリーを並べる。
///
/// `homes` は、ノードから、それを入れる枠への対応。枠もツリーのノードで、入れ子にできる。
/// 枠のノードは見出しになり、枠の左上に置く。枠とその中身の間の線は描かない。
///
/// 枠どうしは、ノードの間に循環がなくても互いにつながることがある。そのときは本数の多い向きに並べ、
/// 逆向きの線は [`EdgePath::reversed`] にする
pub fn layout_framed<T>(
    tree: &Tree<T>,
    homes: &HashMap<NodeId, NodeId>,
    size: impl Fn(NodeId) -> Vec2,
    options: &LayoutOptions,
) -> Layout {
    layout_cached(tree, homes, size, options, &mut Cache::default())
}

/// [`layout_framed`] と同じ結果を、中身の変わらない枠では `cache` にある前の結果を使って求める
pub(crate) fn layout_cached<T, S: BuildHasher>(
    tree: &Tree<T>,
    homes: &HashMap<NodeId, NodeId, S>,
    size: impl Fn(NodeId) -> Vec2,
    options: &LayoutOptions,
    cache: &mut Cache,
) -> Layout {
    let paths = Paths::new(tree, homes);
    let routes = find_routes(tree, &paths);
    let frames = arrange_frames(tree, &paths, &routes, &size, options, cache);
    let (mut layout, origins) = place(&frames, &cache.levels, &size, options.direction);
    let tracer = Tracer {
        paths: &paths,
        levels: &cache.levels,
        origins,
        direction: options.direction,
    };
    let edges = routes.iter().map(|route| EdgePath {
        parent: route.parent,
        child: route.child,
        points: tracer.trace(route, &size),
        reversed: route.reversed,
    });
    layout.edges = edges.collect();
    layout
}

/// 描く線と、その向きを決める。枠と、その中身の間の線は描かない
fn find_routes<T>(tree: &Tree<T>, paths: &Paths) -> Vec<Route> {
    let mut routes = Vec::new();
    for parent in tree.ids() {
        for &child in tree.children(parent) {
            let (a, b) = (paths.of(parent), paths.of(child));
            let meet = a.iter().zip(b).take_while(|(a, b)| a == b).count();
            if meet < a.len() && meet < b.len() {
                routes.push(Route {
                    parent,
                    child,
                    reversed: false,
                    meet,
                });
            }
        }
    }
    let backward = backward(routes.iter().map(|route| {
        let level = paths.level_at(route.parent, route.meet);
        (level, route.fork(paths))
    }));
    for route in &mut routes {
        route.reversed = backward.contains(&route.fork(paths));
    }
    routes
}

/// 枠ごとの中の線と、つながりのあるもの（枠も含む）
fn split_links(routes: &[Route], paths: &Paths) -> (Map<Option<NodeId>, Vec<Link>>, Set<NodeId>) {
    let mut links: Map<Option<NodeId>, Vec<Link>> = Map::default();
    let mut known = Set::default();
    let mut busy = Set::default();
    for route in routes {
        let (from, to) = route.ends();
        let (a, b, meet) = (paths.of(from), paths.of(to), route.meet);
        let mut add = |level: Option<NodeId>, link: Link| {
            if known.insert((level, link)) {
                links.entry(level).or_default().push(link);
            }
        };
        add(paths.level_at(from, meet), (Some(a[meet]), Some(b[meet])));
        for depth in meet + 1..a.len() {
            add(Some(a[depth - 1]), (Some(a[depth]), None));
        }
        for depth in meet + 1..b.len() {
            add(Some(b[depth - 1]), (None, Some(b[depth])));
        }
        busy.extend(a[meet..].iter().chain(&b[meet..]));
    }
    (links, busy)
}

/// すべての枠の中を並べて `cache` に入れ、枠を内側から順に返す
fn arrange_frames<T>(
    tree: &Tree<T>,
    paths: &Paths,
    routes: &[Route],
    size: impl Fn(NodeId) -> Vec2,
    options: &LayoutOptions,
    cache: &mut Cache,
) -> Vec<NodeId> {
    let mut members: Map<Option<NodeId>, Vec<NodeId>> = Map::default();
    for id in tree.ids() {
        members.entry(paths.frame_of(id)).or_default().push(id);
    }
    let (mut links, mut busy) = split_links(routes, paths);
    for &(a, b) in tree.cycle_links() {
        busy.extend(paths.of(a).iter().chain(paths.of(b)));
    }
    let root_order: Map<NodeId, usize> = tree.roots().iter().copied().zip(0..).collect();

    // 外側の枠の大きさは、内側の枠の大きさで決まる
    let mut frames: Vec<NodeId> = members.keys().flatten().copied().collect();
    frames.sort_by_key(|id| (std::cmp::Reverse(paths.of(*id).len()), *id));
    let mut old = std::mem::take(&mut cache.levels);
    for frame in frames.iter().copied().map(Some).chain([None]) {
        let members = members.remove(&frame).unwrap_or_default();
        let inner = |id: NodeId| cache.levels.get(&Some(id)).map(|known| known.level.size);
        let sizes = Sizes {
            nodes: members
                .iter()
                .map(|&id| inner(id).unwrap_or_else(|| options.direction.swap(size(id))))
                .collect(),
            frames: members.iter().map(|&id| inner(id).is_some()).collect(),
            header: frame.map(&size),
        };
        // 根の並びは、この中での前後だけが効く
        let mut roots = members.clone();
        roots.retain(|id| root_order.contains_key(id));
        roots.sort_by_key(|id| root_order[id]);
        let input = Input {
            isolated: members
                .iter()
                .map(|id| options.wrap_isolated && !busy.contains(id))
                .collect(),
            roots,
            links: links.remove(&frame).unwrap_or_default(),
            members,
            options: *options,
        };
        let old = old.remove(&frame).filter(|old| old.input == input);
        let known = match old {
            Some(old) if old.sizes == sizes => old,
            old => {
                // 大きさだけが変わったのなら、並び順は変わらない
                let (level, rows) = arrange(&input, &sizes, old.map(|old| old.rows));
                Known {
                    input,
                    sizes,
                    level,
                    rows,
                }
            }
        };
        cache.levels.insert(frame, known);
    }
    frames
}

/// 外側の枠から順に、ノードと枠の位置を決める。枠の中の左上（横, 奥行き）も返す。
/// `frames` は、内側から順に並んだ枠
fn place(
    frames: &[NodeId],
    levels: &Map<Option<NodeId>, Known>,
    size: impl Fn(NodeId) -> Vec2,
    direction: Direction,
) -> (Layout, Map<Option<NodeId>, Vec2>) {
    let mut origins: Map<Option<NodeId>, Vec2> = Map::default();
    origins.insert(None, Vec2::default());
    let mut layout = Layout {
        size: direction.swap(levels[&None].level.size),
        ..Layout::default()
    };
    let outer_first = frames.iter().rev().copied().map(Some);
    for frame in [None].into_iter().chain(outer_first) {
        let Known { input, level, .. } = &levels[&frame];
        let origin = origins[&frame];
        layout.layers.extend(level.layers.iter().cloned());
        for &id in &input.members {
            let spot = origin + level.spots[&id];
            let rect = Rect {
                origin: direction.swap(spot),
                size: size(id),
            };
            layout.nodes.insert(id, rect);
            if let Some(inner) = levels.get(&Some(id)) {
                origins.insert(Some(id), spot);
                let rect = Rect {
                    size: direction.swap(inner.level.size),
                    ..rect
                };
                layout.frames.push((id, rect));
            }
        }
    }
    (layout, origins)
}

/// 枠ごとの配置をつないで、線の通る点を求める
struct Tracer<'a> {
    paths: &'a Paths,
    levels: &'a Map<Option<NodeId>, Known>,
    /// 枠の中の左上（横, 奥行き）
    origins: Map<Option<NodeId>, Vec2>,
    direction: Direction,
}

impl Tracer<'_> {
    fn level(&self, frame: Option<NodeId>) -> (&Level, Vec2) {
        (&self.levels[&frame].level, self.origins[&frame])
    }

    /// ノードの入口（始まりの端）か出口（終わりの端）の、横の位置と奥行き。枠なら、その端の真ん中
    fn gate(&self, id: NodeId, exit: bool, size: impl Fn(NodeId) -> Vec2) -> (f32, f32) {
        let (level, origin) = self.level(self.paths.frame_of(id));
        let spot = origin + level.spots[&id];
        let size = match self.levels.get(&Some(id)) {
            Some(known) => known.level.size,
            None => self.direction.swap(size(id)),
        };
        let depth = if exit { size.y } else { 0. };
        (spot.x + size.x / 2., spot.y + depth)
    }

    fn trace(&self, route: &Route, size: impl Fn(NodeId) -> Vec2) -> Vec<Vec2> {
        let (from, to) = route.ends();
        let (a, b, meet) = (self.paths.of(from), self.paths.of(to), route.meet);
        let mut runs: Vec<Run> = Vec::new();
        // 内側から外へ出る。枠の口は、外の段の終わりまで 1 本につなぐ
        let (mut across, mut start) = self.gate(from, true, &size);
        for depth in (meet..a.len()).rev() {
            let (level, origin) = self.level(self.paths.level_at(from, depth));
            let end = origin.y + level.bands[&a[depth]].1;
            runs.push(Run { across, start, end });
            let link = if depth == meet {
                (Some(a[meet]), Some(b[meet]))
            } else {
                (Some(a[depth]), None)
            };
            runs.extend(level.runs[&link].iter().map(|run| run.moved(origin)));
            if depth > meet
                && let Some(port) = runs.pop()
            {
                (across, start) = (port.across, port.start);
            }
        }
        // 入る側は、終わりから逆にたどる
        let mut tail: Vec<Run> = Vec::new();
        let (mut across, mut end) = self.gate(to, false, &size);
        for depth in (meet..b.len()).rev() {
            let (level, origin) = self.level(self.paths.level_at(to, depth));
            let start = origin.y + level.bands[&b[depth]].0;
            tail.push(Run { across, start, end });
            if depth > meet {
                let inner = level.runs[&(None, Some(b[depth]))].iter().rev();
                tail.extend(inner.map(|run| run.moved(origin)));
                if let Some(port) = tail.pop() {
                    (across, end) = (port.across, port.end);
                }
            }
        }
        runs.extend(tail.into_iter().rev());
        let points = runs.iter().flat_map(|run| {
            [
                self.direction.swap(Vec2::new(run.across, run.start)),
                self.direction.swap(Vec2::new(run.across, run.end)),
            ]
        });
        points.collect()
    }
}

/// いちばん外の枠から、`id` 自身まで。枠の入れ子が輪になっていたら、枠に入れない
fn path<T, S: BuildHasher>(
    tree: &Tree<T>,
    homes: &HashMap<NodeId, NodeId, S>,
    id: NodeId,
) -> Vec<NodeId> {
    let mut path = vec![id];
    let mut last = id;
    while let Some(&frame) = homes.get(&last).filter(|frame| tree.contains(**frame)) {
        if path.contains(&frame) {
            return vec![id];
        }
        path.push(frame);
        last = frame;
    }
    path.reverse();
    path
}

/// 枠ごとに、並べたものの間の向きを、循環しないように決める。
/// 本数の多い向きを優先し、逆に描くつながりを返す
fn backward(
    links: impl Iterator<Item = (Option<NodeId>, (NodeId, NodeId))>,
) -> Set<(NodeId, NodeId)> {
    // 枠ごとの、組の本数（渡した順）
    let mut counts: Map<(NodeId, NodeId), usize> = Map::default();
    let mut levels: BTreeMap<Option<NodeId>, Vec<(NodeId, NodeId)>> = BTreeMap::new();
    for (level, (a, b)) in links {
        if !counts.contains_key(&(a, b)) && !counts.contains_key(&(b, a)) {
            levels.entry(level).or_default().push((a, b));
        }
        *counts.entry((a, b)).or_default() += 1;
    }
    let count = |a, b| counts.get(&(a, b)).copied().unwrap_or(0);
    let mut backward = Set::default();
    for mut pairs in levels.into_values() {
        for pair in &mut pairs {
            if count(pair.1, pair.0) > count(pair.0, pair.1) {
                *pair = (pair.1, pair.0);
            }
        }
        if has_cycle(&pairs) {
            // 多いものから決め、循環するものは逆にする
            pairs.sort_by_key(|&(a, b)| std::cmp::Reverse(count(a, b) + count(b, a)));
            let mut after: Map<NodeId, Vec<NodeId>> = Map::default();
            for pair in &mut pairs {
                if reaches(&after, pair.1, pair.0) {
                    *pair = (pair.1, pair.0);
                }
                after.entry(pair.0).or_default().push(pair.1);
            }
        }
        backward.extend(
            pairs
                .into_iter()
                .map(|(a, b)| (b, a))
                .filter(|pair| counts.contains_key(pair)),
        );
    }
    backward
}

fn has_cycle(pairs: &[(NodeId, NodeId)]) -> bool {
    let mut after: Map<NodeId, Vec<NodeId>> = Map::default();
    let mut waiting: Map<NodeId, usize> = Map::default();
    for &(a, b) in pairs {
        after.entry(a).or_default().push(b);
        waiting.entry(a).or_default();
        *waiting.entry(b).or_default() += 1;
    }
    let mut left = waiting.len();
    let ready = waiting.iter().filter(|(_, count)| **count == 0);
    let mut ready: Vec<NodeId> = ready.map(|(id, _)| *id).collect();
    while let Some(id) = ready.pop() {
        left -= 1;
        for next in after.get(&id).into_iter().flatten() {
            if let Some(count) = waiting.get_mut(next) {
                *count -= 1;
                if *count == 0 {
                    ready.push(*next);
                }
            }
        }
    }
    left > 0
}

/// 1 つの枠の中（か、いちばん外）を並べる。`links` は循環しない
fn arrange(
    input: &Input,
    sizes: &Sizes,
    rows: Option<Vec<Vec<usize>>>,
) -> (Level, Vec<Vec<usize>>) {
    let options = &input.options;
    let mut linked: Vec<(NodeId, Vec2)> = Vec::new();
    let mut isolated: Vec<(NodeId, Vec2)> = Vec::new();
    let mut isolated_frames: Vec<(NodeId, Vec2)> = Vec::new();
    for (i, (&id, &size)) in input.members.iter().zip(&sizes.nodes).enumerate() {
        let group = match (input.isolated[i], sizes.frames[i]) {
            (false, _) => &mut linked,
            (true, false) => &mut isolated,
            (true, true) => &mut isolated_frames,
        };
        group.push((id, size));
    }

    let graph = Graph::new(&linked, &input.links);
    let slots = &graph.slots;
    let rows = rows.unwrap_or_else(|| {
        // 深い枠の中では、ほかの枠に親があるものも、最初の段に来る。根の後に並べる
        let place: Map<NodeId, usize> = input.roots.iter().copied().zip(0..).collect();
        let mut roots: Vec<usize> = (0..linked.len()).collect();
        roots.retain(|&i| slots[i].layer == graph.first);
        roots.sort_by_key(|&i| (place.get(&linked[i].0).copied().unwrap_or(usize::MAX), i));
        order_rows(slots, graph.layer_count, graph.first, &roots)
    });
    let mut across = place_across(slots, &rows, options.node_gap);

    // 左端を 0 にそろえる
    let left = (0..slots.len())
        .map(|i| across[i] - slots[i].size.x / 2.)
        .fold(f32::INFINITY, f32::min);
    across.iter_mut().for_each(|x| *x -= left);
    let width = (0..slots.len())
        .map(|i| across[i] + slots[i].size.x / 2.)
        .fold(0., f32::max);

    // 段の始まりと厚み。枠の口との間は、線が曲がれるだけあればよい
    let mut bands: Vec<(f32, f32)> = Vec::new();
    let mut depth = 0.;
    for (layer, row) in rows.iter().enumerate() {
        if layer > 0 {
            let port = layer == graph.first && graph.first > 0 || layer == graph.last;
            depth += options.layer_gap * if port { 0.5 } else { 1. };
        }
        let thickness = row.iter().map(|&i| slots[i].size.y).fold(0., f32::max);
        bands.push((depth, thickness));
        depth += thickness;
    }

    let mut level = Level {
        size: Vec2::new(width, depth),
        layers: rows
            .iter()
            .map(|row| row.iter().filter_map(|&i| slots[i].node).collect())
            .filter(|row: &Vec<NodeId>| !row.is_empty())
            .collect(),
        ..Level::default()
    };
    // 段の中では、奥行きの真ん中にそろえる
    for (i, slot) in slots.iter().enumerate() {
        if let Some(id) = slot.node {
            let (start, thickness) = bands[slot.layer];
            let center = Vec2::new(across[i], start + thickness / 2.);
            let spot = Rect::from_center(center, slot.size).origin;
            level.spots.insert(id, spot);
            level.bands.insert(id, (start, start + thickness));
        }
    }
    for (link, chain) in &graph.chains {
        let passes = chain.iter().filter(|&&i| slots[i].node.is_none());
        let runs = passes.map(|&i| {
            let (start, thickness) = bands[slots[i].layer];
            Run {
                across: across[i],
                start,
                end: start + thickness,
            }
        });
        level.runs.insert(*link, runs.collect());
    }
    wrap(&mut level, &isolated, options.node_gap);
    for (id, size) in isolated_frames {
        stack(&mut level, id, size, options.node_gap * 2.);
    }
    if let Some(header) = sizes.header {
        enclose(&mut level, header, options);
    }
    (level, rows)
}

/// `nodes` を、図の後ろに、奥行きの向きへ折り返しながら並べる
fn wrap(level: &mut Level, nodes: &[(NodeId, Vec2)], gap: f32) {
    let cell = nodes.iter().map(|(_, size)| *size);
    let cell = cell.fold(Vec2::default(), |a, b| {
        Vec2::new(a.x.max(b.x), a.y.max(b.y))
    });
    let content = level.size;
    // 図の奥行きに収まる数。図がないか浅いときは、縦横が同じくらいの数にする
    let fitting = (content.y + gap) / (cell.y + gap).max(1.);
    let count = fitting.max((nodes.len() as f32).sqrt().ceil()).max(1.) as usize;
    let start = if level.spots.is_empty() {
        0.
    } else {
        content.x + gap * 2.
    };
    let mut end = content;
    for (i, (id, size)) in nodes.iter().enumerate() {
        let (row, column) = ((i / count) as f32, (i % count) as f32);
        let center = Vec2::new(
            start + row * (cell.x + gap) + cell.x / 2.,
            column * (cell.y + gap) + cell.y / 2.,
        );
        level
            .spots
            .insert(*id, Rect::from_center(center, *size).origin);
        end.x = end.x.max(center.x + cell.x / 2.);
        end.y = end.y.max(center.y + cell.y / 2.);
    }
    level.size = end;
}

/// つながりのない枠を、図の後ろに置く
fn stack(level: &mut Level, id: NodeId, size: Vec2, gap: f32) {
    let start = if level.spots.is_empty() {
        0.
    } else {
        level.size.x + gap
    };
    level.spots.insert(id, Vec2::new(start, 0.));
    level.size = Vec2::new(start + size.x, level.size.y.max(size.y));
}

/// 見出しと余白をつける。`header` は見出しの大きさ（幅, 高さ）
fn enclose(level: &mut Level, header: Vec2, options: &LayoutOptions) {
    let (direction, padding) = (options.direction, options.frame_padding);
    let content = direction.swap(level.size);
    level.size = direction.swap(Vec2::new(
        header.x.max(content.x + padding * 2.),
        header.y + content.y + padding * 2.,
    ));
    let shift = direction.swap(Vec2::new(padding, header.y + padding));
    for spot in level.spots.values_mut() {
        *spot = *spot + shift;
    }
    for (start, end) in level.bands.values_mut() {
        *start += shift.y;
        *end += shift.y;
    }
    for run in level.runs.values_mut().flatten() {
        *run = run.moved(shift);
    }
}

/// 先頭からの、いちばん長い道のり
fn depths(members: &[(NodeId, Vec2)], links: &[Link]) -> Map<NodeId, usize> {
    let mut depths: Map<NodeId, usize> = members.iter().map(|(id, _)| (*id, 0)).collect();
    let mut waiting = depths.clone();
    let mut after: Map<NodeId, Vec<NodeId>> = Map::default();
    for link in links {
        if let (Some(from), Some(to)) = *link {
            after.entry(from).or_default().push(to);
            *waiting.entry(to).or_default() += 1;
        }
    }
    let mut ready: Vec<NodeId> = members.iter().map(|(id, _)| *id).collect();
    ready.retain(|id| waiting[id] == 0);
    while let Some(id) = ready.pop() {
        let depth = depths[&id];
        for next in after.get(&id).into_iter().flatten() {
            let known = depths.entry(*next).or_default();
            *known = (*known).max(depth + 1);
            if let Some(count) = waiting.get_mut(next) {
                *count -= 1;
                if *count == 0 {
                    ready.push(*next);
                }
            }
        }
    }
    depths
}

/// 段ごとの並びを、上の段から順に決める。`roots` は、`first` の段の先頭のものの並び順
fn order_rows(
    slots: &[Slot],
    layer_count: usize,
    first: usize,
    roots: &[usize],
) -> Vec<Vec<usize>> {
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); layer_count];
    for (i, slot) in slots.iter().enumerate() {
        members[slot.layer].push(i);
    }
    if first > 0 {
        // 入口は、行き先の段と並びの順にそろえる
        let place: Map<usize, usize> = roots.iter().copied().zip(0..).collect();
        members[0].sort_by_key(|&i| {
            let mut to = slots[i].below[0];
            while slots[to].node.is_none() {
                to = slots[to].below[0];
            }
            (slots[to].layer, place.get(&to).copied().unwrap_or(to), i)
        });
    }
    let mut rank = vec![0.; slots.len()];
    let mut rows: Vec<Vec<usize>> = Vec::with_capacity(layer_count);
    for (layer, members) in members.iter().enumerate() {
        let row = if layer == 0 {
            if first == 0 {
                roots.to_vec()
            } else {
                members.clone()
            }
        } else {
            let fixed = if layer == first { roots } else { &[] };
            order_row(slots, &rows[layer - 1], members, &rank, fixed)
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
/// `fixed` は、親のないものどうしの並び
fn order_row(
    slots: &[Slot],
    above: &[usize],
    members: &[usize],
    rank: &[f32],
    fixed: &[usize],
) -> Vec<usize> {
    let mut first: Map<usize, (usize, usize)> = Map::default();
    // 前後の約束（先 → 後）
    let mut after: Map<usize, Vec<usize>> = Map::default();
    let mut waiting: Map<usize, usize> = members.iter().map(|&i| (i, 0)).collect();
    for pair in fixed.windows(2) {
        after.entry(pair[0]).or_default().push(pair[1]);
        *waiting.entry(pair[1]).or_default() += 1;
    }
    let fixed: Map<usize, usize> = fixed.iter().copied().zip(0..).collect();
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
            parents: if parents.is_empty() {
                fixed.get(&i).map_or(0., |&position| position as f32)
            } else {
                parents.iter().map(|&p| rank[p]).sum::<f32>() / parents.len() as f32
            },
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
fn reaches<K: Copy + Eq + Hash>(after: &Map<K, Vec<K>>, from: K, to: K) -> bool {
    let mut seen = Set::default();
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
    // 何度もならすので、段の順に詰め直して、続けて読めるようにする
    let order: Vec<usize> = rows.iter().flatten().copied().collect();
    let mut place = vec![0; slots.len()];
    for (position, &i) in order.iter().enumerate() {
        place[i] = position;
    }
    // 前後の段のつながる先を、まとめて 1 本に並べる（`above` の後に `below`）
    let mut near: Vec<usize> = Vec::new();
    let mut ends: Vec<(usize, usize, usize)> = Vec::with_capacity(order.len());
    for &i in &order {
        let start = near.len();
        near.extend(slots[i].above.iter().map(|&j| place[j]));
        let middle = near.len();
        near.extend(slots[i].below.iter().map(|&j| place[j]));
        ends.push((start, middle, near.len()));
    }

    // 段の先頭からの、詰めて並べたときの位置
    let mut packed = Vec::with_capacity(order.len());
    for row in rows {
        let mut x = 0.;
        for &i in row {
            packed.push(x + slots[i].size.x / 2.);
            x += slots[i].size.x + gap;
        }
    }
    let mut across = packed.clone();
    let mut start = 0;
    let ranges = rows.iter().map(|row| {
        start += row.len();
        start - row.len()..start
    });
    let ranges: Vec<std::ops::Range<usize>> = ranges.collect();

    let mut wanted = Vec::new();
    let mut settle = |across: &mut [f32], row: &std::ops::Range<usize>, up: bool, down: bool| {
        wanted.clear();
        wanted.extend(row.clone().map(|i| {
            let (start, middle, end) = ends[i];
            let near = &near[if up { start } else { middle }..if down { end } else { middle }];
            let center = if near.is_empty() {
                across[i]
            } else {
                near.iter().map(|&j| across[j]).sum::<f32>() / near.len() as f32
            };
            center - packed[i]
        }));
        for (i, shift) in row.clone().zip(non_decreasing(&wanted)) {
            across[i] = packed[i] + shift;
        }
    };
    let rounds = (ROUNDS * SETTLED / slots.len().max(1)).clamp(4, ROUNDS);
    for _ in 0..rounds {
        ranges
            .iter()
            .for_each(|row| settle(&mut across, row, true, false));
        ranges
            .iter()
            .rev()
            .for_each(|row| settle(&mut across, row, false, true));
    }
    // 仕上げに、上下の両方とのつりあいをとる
    for _ in 0..rounds {
        ranges
            .iter()
            .for_each(|row| settle(&mut across, row, true, true));
        ranges
            .iter()
            .rev()
            .for_each(|row| settle(&mut across, row, true, true));
    }
    place.into_iter().map(|position| across[position]).collect()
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
            ..LayoutOptions::default()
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

    struct Random(u64);

    impl Random {
        fn below(&mut self, end: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % end as u64) as usize
        }
    }

    /// 枠の中身は枠の中に収まり、並べたものは重ならず、線は両端のノードにつく
    fn check_frames(tree: &Tree<()>, homes: &HashMap<NodeId, NodeId>, options: &LayoutOptions) {
        let direction = options.direction;
        let result = layout_framed(tree, homes, |_| Vec2::new(100., 40.), options);
        assert_eq!(result.nodes.len(), tree.len());
        let frames: HashMap<NodeId, Rect> = result.frames.iter().copied().collect();
        let outer = |id: NodeId| frames.get(&id).copied().unwrap_or(result.nodes[&id]);
        let mut groups: HashMap<Option<NodeId>, Vec<NodeId>> = HashMap::new();
        for id in tree.ids() {
            let home = homes.get(&id).copied();
            groups.entry(home).or_default().push(id);
            if let Some(home) = home {
                let (inner, frame) = (outer(id), frames[&home]);
                assert!(inner.origin.x >= frame.origin.x - 0.1);
                assert!(inner.origin.y >= result.nodes[&home].end().y - 0.1);
                assert!(inner.end().x <= frame.end().x + 0.1);
                assert!(inner.end().y <= frame.end().y + 0.1);
            }
        }
        for group in groups.values() {
            for (i, a) in group.iter().enumerate() {
                for b in &group[i + 1..] {
                    let (a, b) = (outer(*a), outer(*b));
                    let apart = a.end().x <= b.origin.x + 0.1
                        || b.end().x <= a.origin.x + 0.1
                        || a.end().y <= b.origin.y + 0.1
                        || b.end().y <= a.origin.y + 0.1;
                    assert!(apart, "{a:?} {b:?}");
                }
            }
        }
        for edge in &result.edges {
            let points: Vec<Vec2> = edge.points.iter().map(|p| direction.swap(*p)).collect();
            assert!(points.len() >= 4 && points.len().is_multiple_of(2));
            // 戻らずに、奥行きの向きへ進む
            assert!(points.windows(2).all(|p| p[0].y <= p[1].y + 0.1));
            let (from, to) = if edge.reversed {
                (edge.child, edge.parent)
            } else {
                (edge.parent, edge.child)
            };
            let start = direction.swap(outer(from).end());
            let end = direction.swap(outer(to).origin);
            assert!((points[0].y - start.y).abs() < 0.1);
            assert!((points[points.len() - 1].y - end.y).abs() < 0.1);
        }
    }

    #[test]
    fn 枠の中に並べ_外への線は枠の端を通る() {
        let mut tree = Tree::new();
        let [f, g, a, b, c, d] = [(); 6].map(|()| tree.insert_root(()));
        tree.link(a, b).unwrap();
        tree.link(b, c).unwrap();
        tree.link(a, d).unwrap();
        let homes = HashMap::from([(a, f), (b, f), (c, g)]);
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let options = LayoutOptions {
                direction,
                ..LayoutOptions::default()
            };
            check_frames(&tree, &homes, &options);
            let result = layout_framed(&tree, &homes, |_| Vec2::new(100., 40.), &options);
            assert_eq!(result.edges.len(), 3);
            assert!(result.edges.iter().all(|edge| !edge.reversed));
            assert_eq!(result.nodes[&f].origin, result.frames[0].1.origin);
        }
    }

    #[test]
    fn 枠どうしが互いにつながるときは_少ない向きを逆に描く() {
        let mut tree = Tree::new();
        let [f, g, a, b, c, x, y] = [(); 7].map(|()| tree.insert_root(()));
        // f → g が 2 本、g → f が 1 本
        tree.link(a, x).unwrap();
        tree.link(b, x).unwrap();
        tree.link(y, c).unwrap();
        let homes = HashMap::from([(a, f), (b, f), (c, f), (x, g), (y, g)]);
        let options = LayoutOptions::default();
        check_frames(&tree, &homes, &options);
        let result = layout_framed(&tree, &homes, |_| Vec2::new(100., 40.), &options);
        for edge in &result.edges {
            assert_eq!(edge.reversed, edge.parent == y);
        }
    }

    #[test]
    fn でたらめに枠へ入れても_壊れない() {
        let mut random = Random(7);
        for round in 0..60 {
            let (tree, homes) = framed(&mut random, 40, 60);
            let options = LayoutOptions {
                direction: [Direction::TopDown, Direction::LeftRight][round % 2],
                wrap_isolated: round % 3 == 0,
                ..LayoutOptions::default()
            };
            check_frames(&tree, &homes, &options);
        }
    }

    /// `count` 個のノードを、2 段の枠に入れる。線は `links` 本
    fn framed(
        random: &mut Random,
        count: usize,
        links: usize,
    ) -> (Tree<()>, HashMap<NodeId, NodeId>) {
        let mut tree = Tree::new();
        let groups = (count as f32).sqrt() as usize;
        let outer: Vec<NodeId> = (0..groups / 8 + 1).map(|_| tree.insert_root(())).collect();
        let inner: Vec<NodeId> = (0..groups).map(|_| tree.insert_root(())).collect();
        let nodes: Vec<NodeId> = (0..count).map(|_| tree.insert_root(())).collect();
        let mut homes = HashMap::new();
        for id in &inner {
            homes.insert(*id, outer[random.below(outer.len())]);
        }
        for (i, id) in nodes.iter().enumerate() {
            homes.insert(*id, inner[i * groups / count]);
        }
        // 使わなかった枠は、ただのノードとして残る
        for _ in 0..links {
            let a = random.below(count);
            // 多くは同じ枠の中でつながる
            let b = if random.below(5) == 0 {
                random.below(count)
            } else {
                (a + 1 + random.below(count / groups + 1)).min(count - 1)
            };
            if a != b {
                let _ = tree.link(nodes[a], nodes[b]);
            }
        }
        (tree, homes)
    }

    /// `cargo test --release 一万 -- --ignored --nocapture`
    #[test]
    #[ignore = "配置にかかる時間を測る"]
    fn 一万ノードの配置にかかる時間() {
        let (tree, homes) = framed(&mut Random(1), 10_000, 12_000);
        let options = LayoutOptions {
            wrap_isolated: true,
            ..LayoutOptions::default()
        };
        for (name, homes) in [("枠あり", &homes), ("枠なし", &HashMap::new())] {
            let start = std::time::Instant::now();
            let result = layout_framed(&tree, homes, |_| Vec2::new(100., 40.), &options);
            println!(
                "{name}: {} ノード・{} 本を {:?}",
                result.nodes.len(),
                result.edges.len(),
                start.elapsed()
            );
        }
    }

    #[test]
    fn 前の結果を使っても_はじめから並べたのと同じ() {
        let mut random = Random(11);
        let (all, homes) = framed(&mut random, 120, 200);
        let mut frames: Vec<NodeId> = homes.values().copied().collect();
        frames.sort();
        frames.dedup();
        let mut closed: Vec<NodeId> = Vec::new();
        let mut cache = Cache::default();
        for round in 0..80 {
            // 枠を 1 つ開閉し、閉じた枠の中のものは、その枠に束ねる
            let frame = frames[random.below(frames.len())];
            match closed.iter().position(|id| *id == frame) {
                Some(i) => drop(closed.remove(i)),
                None => closed.push(frame),
            }
            let shown = |id: NodeId| {
                let (mut shown, mut at) = (id, id);
                while let Some(&home) = homes.get(&at) {
                    if closed.contains(&home) {
                        shown = home;
                    }
                    at = home;
                }
                shown
            };
            let mut tree = all.unlinked(all.ids().filter(|id| shown(*id) == *id));
            for from in all.ids() {
                for &to in all.children(from) {
                    let (from, to) = (shown(from), shown(to));
                    if from != to {
                        let _ = tree.link(from, to);
                    }
                }
            }
            let homes = homes.iter().filter(|(id, _)| tree.contains(**id));
            let homes: HashMap<NodeId, NodeId> = homes.map(|(a, b)| (*a, *b)).collect();
            let options = LayoutOptions {
                wrap_isolated: true,
                node_gap: if round < 60 { 10. } else { 14. },
                ..LayoutOptions::default()
            };
            // 大きさも、ときどき変える
            let size = |id: NodeId| Vec2::new(100. + ((id.0 + round / 9) % 3) as f32 * 20., 40.);
            let cached = layout_cached(&tree, &homes, size, &options, &mut cache);
            assert_eq!(cached, layout_framed(&tree, &homes, size, &options));
        }
    }
}
