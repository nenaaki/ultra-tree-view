//! ツリーを表示し、ドラッグ＆ドロップで並べ替えるビュー。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, ElementId, EventEmitter, FocusHandle,
    Focusable, Hsla, Pixels, Point, Render, SharedString, Size, Window, div, point, prelude::*, px,
    rgb, rgba, size,
};

use crate::drop::DropTarget;
use crate::hash::Map;
use crate::index::Index;
use crate::layout::{Cache, EdgePath, Layout, LayoutOptions, Rect, Vec2, layout_cached};
use crate::motion::Motion;
use crate::tree::{DropMode, NodeId, Placement, Tree};
use element::TreeElement;

mod element;
mod input;
mod paint;
#[cfg(test)]
mod tests;

/// 動かしても、ツリーがこれだけは画面に残る
const KEEP_VISIBLE: f32 = 48.;
/// 親が図の後ろの側に来る線の付く位置を、真ん中からずらす量（ノードの幅や高さに対する割合）
const AGAINST_SHIFT: f32 = 0.25;
/// 位置から探すときに、線のいくつの区間をまとめて 1 つと数えるか
const RUN: usize = 4;
/// 拡大率の範囲
const MIN_ZOOM: f32 = 0.02;
const MAX_ZOOM: f32 = 3.;
/// 縮めたときの、枠の見出しのいちばん小さい倍率
const HEADER_ZOOM: f32 = 0.6;

/// ノードの大きさの決め方
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NodeSizing {
    /// すべて同じ大きさ。はみ出した中身は切り取る
    Fixed(Size<Pixels>),
    /// 中身に合わせて、ノードごとに決める。幅が `max_width` を超える文字は折り返す
    Auto {
        min_width: Pixels,
        max_width: Pixels,
    },
}

impl Default for NodeSizing {
    fn default() -> Self {
        Self::Auto {
            min_width: px(0.),
            max_width: px(320.),
        }
    }
}

/// 線や目印の見た目
#[derive(Debug, Clone, PartialEq)]
pub struct TreeStyle {
    pub edge_color: Hsla,
    pub edge_width: Pixels,
    /// 強調するノードから見て、親へのつながり・子へのつながり・その両方の、線と相手の囲みの色
    pub parent_color: Hsla,
    pub child_color: Hsla,
    pub both_color: Hsla,
    /// 循環を閉じるつながりの、点線の色
    pub cycle_color: Hsla,
    /// 参考の線（[`TreeView::set_references`]）の色
    pub reference_color: Hsla,
    pub reference_width: Pixels,
    /// 線に添える文字の色と、その背景
    pub label_color: Hsla,
    pub label_background: Hsla,
    /// 落とす場所の目印の色
    pub accent: Hsla,
    /// ツリーの周りの余白
    pub padding: Pixels,
    /// 枠の背景。枠の線の色は [`TreeView::set_frame_colors`] で決め、なければ `edge_color`
    pub frame_background: Hsla,
    /// 拡大率がこれより小さいときは、ノードの中身を描かず、色の四角にする
    pub plain_zoom: f32,
}

impl Default for TreeStyle {
    fn default() -> Self {
        Self {
            edge_color: rgb(0x80848e).into(),
            edge_width: px(1.5),
            parent_color: rgb(0xff9f43).into(),
            child_color: rgb(0x4cc9f0).into(),
            both_color: rgb(0xc9a0ff).into(),
            cycle_color: rgb(0xed4245).into(),
            reference_color: rgba(0x00c2b84d).into(),
            reference_width: px(1.),
            label_color: rgb(0xffffff).into(),
            label_background: rgb(0x1e1f22).into(),
            accent: rgb(0x00a8fc).into(),
            padding: px(32.),
            frame_background: rgba(0xffffff08).into(),
            plain_zoom: 0.4,
        }
    }
}

/// 線の表すつながりの向き。いくつものつながりを 1 本に束ねるときは、親子と逆のものも入る
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EdgeFlow {
    /// 親から子へ
    #[default]
    Forward,
    /// 子から親へのものだけ。子のほうを親として見せる
    Backward,
    Both,
}

/// 強調しているもの。線をすべて調べるので、変わるまで取っておく
struct Emphasis {
    hovered: Option<NodeId>,
    highlighted: Option<NodeId>,
    id: Option<NodeId>,
    relatives: HashMap<NodeId, Relation>,
}

/// 強調しているノードから見た、つながる相手
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    Parent,
    Child,
    Both,
}

/// 線 1 本ごとの見た目。`None` のところは [`TreeStyle`] に従う
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EdgeLook {
    /// ノードを強調している間は、親か子かの色（[`TreeStyle::parent_color`] など）が優先する
    pub color: Option<Hsla>,
    /// 1 本に束ねた線が、どちら向きのつながりを表すか。`reversed` の中のものは使わない
    pub flow: EdgeFlow,
    pub width: Option<Pixels>,
    /// 親子の線を破線にする（循環の線は、いつも点線）
    pub dashed: bool,
    /// 線の途中に添える、短い文字
    pub label: Option<SharedString>,
    /// 子のほうが図の先頭の側にあるとき（[`EdgePath::reversed`]）の見た目。
    /// `None` なら、実線と破線を入れ替える
    pub reversed: Option<Box<EdgeLook>>,
}

/// ノードを描くときに渡すもの
pub struct NodeState<'a, T> {
    pub id: NodeId,
    pub value: &'a T,
    /// ドラッグされている
    pub dragging: bool,
    /// いま落とすと、このノードの子になる
    pub drop_parent: bool,
    /// 中身のある枠の見出しになっている
    pub is_frame: bool,
    /// 拡大率。`rem` で決めた大きさ（`text_sm` や `p_2` など）には、もう掛かっている
    pub zoom: f32,
}

/// ビューから知らせること
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeEvent {
    Clicked(NodeId),
    /// ドラッグ＆ドロップで置き直した（[`TreeView::tree`] には反映済み）
    Moved {
        id: NodeId,
        placement: Placement,
        mode: DropMode,
    },
}

type RenderNode<T> = Rc<dyn Fn(NodeState<'_, T>, &mut Window, &mut App) -> AnyElement>;
type PlainColor<T> = Box<dyn Fn(&T) -> Hsla>;

/// 次に配置したとき、どこを見せるか
#[derive(Debug, Clone, Copy)]
enum Show {
    Start,
    Node(NodeId),
    /// 画面でのノードの位置を変えない
    Still(NodeId),
    /// 全体が収まるように縮める
    Fit,
}

/// マウスを押している間の状態
#[derive(Debug, Clone, Copy)]
enum Gesture {
    Idle,
    Pressed {
        id: NodeId,
        start: Point<Pixels>,
    },
    Panning {
        last: Point<Pixels>,
    },
    Dragging {
        id: NodeId,
        /// マウスから見た、ノードの真ん中
        grab: Vec2,
        cursor: Point<Pixels>,
        mode: DropMode,
        target: Option<DropTarget>,
    },
}

/// ツリーを表示するビュー。親の要素いっぱいに広がる。
///
/// - ノードをドラッグ: 真ん中に落とすと子に、端に落とすと前後に入る。Ctrl を押すと、いまの親を残してつなぐ
/// - ノードを指す: つながる線だけを濃く見せる
/// - Esc: ドラッグをやめる
/// - 何もない所をドラッグ・ホイール: 表示する場所を動かす
/// - Ctrl を押しながらホイール: 拡大・縮小する
pub struct TreeView<T: 'static> {
    tree: Tree<T>,
    render_node: RenderNode<T>,
    sizing: NodeSizing,
    options: LayoutOptions,
    style: TreeStyle,
    draggable: bool,
    references: Vec<(NodeId, NodeId)>,
    looks: HashMap<(NodeId, NodeId), EdgeLook>,
    /// ノードから、それを入れる枠
    homes: HashMap<NodeId, NodeId>,
    frame_colors: HashMap<NodeId, Hsla>,
    plain_color: Option<PlainColor<T>>,
    focus: FocusHandle,

    layout: Layout,
    /// 開閉で変わらない枠を、並べ直さないためのもの
    layout_cache: Cache,
    sizes: Map<NodeId, Vec2>,
    /// 構造か並べ方が変わり、配置を計算し直す必要がある
    dirty: bool,
    motion: Motion,
    animating: bool,
    /// 止まっている間だけ持つ、線（`layout.edges` の番号）とノード（`tree.ids` の順）の位置
    edge_index: Option<Index>,
    node_index: Option<(Index, Vec<NodeId>)>,
    bounds: Bounds<Pixels>,
    /// 利用者が動かした量（画面のピクセル）
    pan: Vec2,
    zoom: f32,
    /// 縮めても読めるように、大きめに描いた枠の見出し
    headers: Vec<(NodeId, Bounds<Pixels>)>,
    show: Option<Show>,
    /// 次に現れるノードの出どころ
    emerge: Option<NodeId>,
    hovered: Option<NodeId>,
    highlighted: Option<NodeId>,
    emphasis: Option<Emphasis>,
    gesture: Gesture,
}

impl<T: 'static> EventEmitter<TreeEvent> for TreeView<T> {}

impl<T: 'static> Focusable for TreeView<T> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<T: 'static> TreeView<T> {
    /// `render_node` は、ノード 1 つの見た目を返す。
    /// 大きさが固定のときは、返す要素を `size_full()` にすると枠いっぱいになる
    pub fn new(
        tree: Tree<T>,
        render_node: impl Fn(NodeState<'_, T>, &mut Window, &mut App) -> AnyElement + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            tree,
            render_node: Rc::new(render_node),
            sizing: NodeSizing::default(),
            options: LayoutOptions::default(),
            style: TreeStyle::default(),
            draggable: true,
            references: Vec::new(),
            looks: HashMap::new(),
            homes: HashMap::new(),
            frame_colors: HashMap::new(),
            plain_color: None,
            focus: cx.focus_handle(),
            layout: Layout::default(),
            layout_cache: Cache::default(),
            sizes: Map::default(),
            dirty: true,
            motion: Motion::default(),
            animating: false,
            edge_index: None,
            node_index: None,
            bounds: Bounds::default(),
            pan: Vec2::default(),
            zoom: 1.,
            headers: Vec::new(),
            show: None,
            emerge: None,
            hovered: None,
            highlighted: None,
            emphasis: None,
            gesture: Gesture::Idle,
        }
    }

    pub fn sizing(mut self, sizing: NodeSizing) -> Self {
        self.sizing = sizing;
        self
    }

    pub fn options(mut self, options: LayoutOptions) -> Self {
        self.options = options;
        self
    }

    pub fn style(mut self, style: TreeStyle) -> Self {
        self.style = style;
        self
    }

    /// 縮めて中身を描かないとき（[`TreeStyle::plain_zoom`]）の、ノードの色
    pub fn plain_color(mut self, color: impl Fn(&T) -> Hsla + 'static) -> Self {
        self.plain_color = Some(Box::new(color));
        self
    }

    /// ノードをドラッグで置き直せるか（既定は `true`）。枠があるときは置き直せない。
    /// `false` なら、ノードの上をドラッグしても、表示する場所が動く
    pub fn draggable(mut self, draggable: bool) -> Self {
        self.draggable = draggable;
        self
    }

    /// 親子とは別の、参考のつながりを薄い線で重ねる。段や並びには影響せず、向きも示さない。
    /// ツリーにないノードへの線は描かないので、`update_tree` で一部だけを出すときも渡し直さなくてよい
    pub fn set_references(&mut self, references: Vec<(NodeId, NodeId)>, cx: &mut Context<Self>) {
        self.references = references;
        self.emphasis = None;
        cx.notify();
    }

    /// ノードを枠に入れる。`homes` は、ノードから、それを入れる枠への対応で、前に決めたものは消える。
    /// 枠もツリーのノードで、入れ子にできる。枠のノードは見出しになり、中身は枠から広がって現れる。
    /// 枠と、その中身の間の線は描かない
    pub fn set_frames(&mut self, homes: HashMap<NodeId, NodeId>, cx: &mut Context<Self>) {
        self.homes = homes;
        self.emphasis = None;
        self.dirty = true;
        self.gesture = Gesture::Idle;
        cx.notify();
    }

    /// 枠の線の色を決める
    pub fn set_frame_colors(&mut self, colors: HashMap<NodeId, Hsla>, cx: &mut Context<Self>) {
        self.frame_colors = colors;
        cx.notify();
    }

    /// どのノードも指していないとき、このノード（枠なら、その中身も）につながる線を濃く見せる
    pub fn highlight(&mut self, id: Option<NodeId>, cx: &mut Context<Self>) {
        self.highlighted = id;
        cx.notify();
    }

    /// 線（参照元, 参照先）ごとの見た目を決める。循環の点線にも効く。前に決めたものは消える
    pub fn set_edge_looks(
        &mut self,
        looks: HashMap<(NodeId, NodeId), EdgeLook>,
        cx: &mut Context<Self>,
    ) {
        self.looks = looks;
        self.emphasis = None;
        self.edge_index = None;
        cx.notify();
    }

    /// 次の配置で新しく現れるノードを、`id` のいまの位置から広がるように見せる
    pub fn emerge_from(&mut self, id: NodeId, cx: &mut Context<Self>) {
        self.emerge = Some(id);
        cx.notify();
    }

    pub fn tree(&self) -> &Tree<T> {
        &self.tree
    }

    /// ツリーを書き換える。配置は新しい位置へ動く
    pub fn update_tree<R>(
        &mut self,
        change: impl FnOnce(&mut Tree<T>) -> R,
        cx: &mut Context<Self>,
    ) -> R {
        let result = change(&mut self.tree);
        self.dirty = true;
        match self.gesture {
            Gesture::Pressed { id, .. } | Gesture::Dragging { id, .. }
                if !self.tree.contains(id) =>
            {
                self.gesture = Gesture::Idle;
            }
            // 前の構造で決めた場所には落とさない（次にマウスが動いたら決め直す）
            Gesture::Dragging { ref mut target, .. } => *target = None,
            _ => {}
        }
        cx.notify();
        result
    }

    pub fn set_sizing(&mut self, sizing: NodeSizing, cx: &mut Context<Self>) {
        self.sizing = sizing;
        self.dirty = true;
        cx.notify();
    }

    pub fn layout_options(&self) -> LayoutOptions {
        self.options
    }

    pub fn set_options(&mut self, options: LayoutOptions, cx: &mut Context<Self>) {
        self.options = options;
        self.dirty = true;
        cx.notify();
    }

    /// 画面でのノードの位置（ウィンドウの座標。動いている途中なら、いまの位置）
    pub fn node_bounds(&self, id: NodeId) -> Option<Bounds<Pixels>> {
        let size = *self.sizes.get(&id)?;
        let center = self.motion.node(id)?;
        Some(self.to_bounds(Rect::from_center(center, size)))
    }

    /// ノードが動いている途中か
    pub fn is_animating(&self) -> bool {
        self.animating
    }

    /// ノードがなるべく真ん中に来るように、表示する場所を動かす。
    /// ツリーの端のノードは端に寄り、全体が収まる向きには動かさない
    pub fn reveal(&mut self, id: NodeId, cx: &mut Context<Self>) {
        self.show = Some(Show::Node(id));
        cx.notify();
    }

    /// 次の配置で、画面でのノードの位置を変えない。枠を開閉するとき、押したものが動かないようにする
    pub fn keep_still(&mut self, id: NodeId, cx: &mut Context<Self>) {
        self.show = Some(Show::Still(id));
        cx.notify();
    }

    /// 全体が収まるように縮める（拡大はしない）
    pub fn zoom_to_fit(&mut self, cx: &mut Context<Self>) {
        self.show = Some(Show::Fit);
        cx.notify();
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// ビューの真ん中を動かさずに、拡大率を変える（1 が元の大きさ）
    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom_at(zoom, self.bounds.center());
        cx.notify();
    }

    /// 表示する場所を、最初の位置に戻す
    pub fn reset_pan(&mut self, cx: &mut Context<Self>) {
        self.show = Some(Show::Start);
        cx.notify();
    }

    /// 配置の (0, 0) を置く、ビューの中の位置（`pan` は含まない）。
    /// 並びの向きは真ん中に、段の向きは端にそろえる。並びの向きに収まらないときは、先頭から見せる
    fn base(&self) -> Vec2 {
        let (direction, padding) = (self.options.direction, f32::from(self.style.padding));
        let content = direction.swap(self.content());
        let viewport = direction.swap(self.viewport());
        direction.swap(Vec2::new(
            ((viewport.x - content.x) / 2.).max(padding),
            padding,
        ))
    }

    fn viewport(&self) -> Vec2 {
        Vec2::new(
            self.bounds.size.width.into(),
            self.bounds.size.height.into(),
        )
    }

    /// 画面での、図の大きさ
    fn content(&self) -> Vec2 {
        scaled(self.layout.size, self.zoom)
    }

    /// 配置の位置を、ウィンドウの座標にする
    fn to_window(&self, v: Vec2) -> Point<Pixels> {
        let v = scaled(v, self.zoom) + self.base() + self.pan;
        self.bounds.origin + point(px(v.x), px(v.y))
    }

    fn to_bounds(&self, rect: Rect) -> Bounds<Pixels> {
        let size = scaled(rect.size, self.zoom);
        Bounds {
            origin: self.to_window(rect.origin),
            size: gpui::size(px(size.x), px(size.y)),
        }
    }

    fn to_view(&self, p: Point<Pixels>) -> Vec2 {
        let p = p - self.bounds.origin;
        let p = Vec2::new(p.x.into(), p.y.into()) - self.base() - self.pan;
        scaled(p, 1. / self.zoom)
    }

    /// 描く直前に、ノードの大きさをもとに配置し直し、動きを進める。`sizes` は、変わらなければ `None`
    fn arrange(&mut self, sizes: Option<Map<NodeId, Vec2>>, bounds: Bounds<Pixels>, now: Instant) {
        let first = self.sizes.is_empty();
        self.bounds = bounds;
        let old_offset = self.base() + self.pan;

        let sizes = sizes.filter(|sizes| self.dirty || *sizes != self.sizes);
        let changed = sizes.is_some();
        let old_sizes = match sizes {
            Some(sizes) => {
                self.layout = layout_cached(
                    &self.tree,
                    &self.homes,
                    |id| sizes[&id],
                    &self.options,
                    &mut self.layout_cache,
                );
                self.dirty = false;
                std::mem::replace(&mut self.sizes, sizes)
            }
            None => Map::default(),
        };
        let show = self.show.take();
        let kept = matches!(show, None | Some(Show::Fit));
        if let Some(show) = show {
            self.show(show, old_offset);
        }
        self.clamp_pan();
        if !first && (changed || !kept) && !matches!(show, Some(Show::Fit)) {
            // 見える位置を保ち、そこから新しい位置へ動かす
            let moved = old_offset - self.base() - self.pan;
            self.motion.displace(scaled(moved, 1. / self.zoom));
        }
        if changed {
            self.aim(&old_sizes);
        }
        if changed {
            self.emphasis = None;
        }
        self.animating = self.motion.step(now);
        if changed || self.animating {
            self.edge_index = None;
            self.node_index = None;
        }
        if !self.animating {
            self.index();
        }
    }

    /// 動きが止まったら、位置から探せるようにする
    fn index(&mut self) {
        if self.edge_index.is_none() {
            let mut runs = Vec::new();
            let mut points = Vec::new();
            for (edge, i) in self.layout.edges.iter().zip(0..) {
                points.clear();
                points.extend(self.edge_points(edge).into_iter().flatten());
                // 点が多いので、いくつかの区間をまとめて囲む
                for start in (0..points.len().saturating_sub(1)).step_by(RUN) {
                    let end = (start + RUN).min(points.len() - 1);
                    let (low, high) = extent(points[start..=end].iter().copied());
                    runs.push((low, high, i));
                }
            }
            self.edge_index = Some(Index::new(runs.into_iter()));
        }
        if self.node_index.is_none() {
            let ids: Vec<NodeId> = self.tree.ids().collect();
            let areas = ids.iter().zip(0..).filter_map(|(id, i)| {
                let rect = Rect::from_center(self.motion.node(*id)?, *self.sizes.get(id)?);
                Some((rect.origin, rect.end(), i))
            });
            self.node_index = Some((Index::new(areas), ids));
        }
    }

    /// 見えそうな線
    fn visible_edges(&self) -> Vec<&EdgePath> {
        match &self.edge_index {
            Some(index) => {
                let found = index.find(self.sight()).into_iter();
                found.map(|i| &self.layout.edges[i as usize]).collect()
            }
            None => {
                let edges = self.layout.edges.iter();
                let seen = |edge: &&EdgePath| {
                    let points = self.edge_points(edge);
                    points.is_some_and(|points| self.touches_sight(points))
                };
                edges.filter(seen).collect()
            }
        }
    }

    /// `area` に触れそうなノードを、`tree.ids` の順に返す
    fn nodes_near(&self, area: Rect) -> Vec<NodeId> {
        match (&self.node_index, self.dragged()) {
            (Some((index, ids)), None) => {
                let found = index.find(area).into_iter();
                found.map(|i| ids[i as usize]).collect()
            }
            // ドラッグ中のノードは、配置の位置にない
            _ => self.tree.ids().collect(),
        }
    }

    /// ビューに見えている範囲。線の太さの分だけ広げる
    fn sight(&self) -> Rect {
        let margin = Vec2::new(8., 8.);
        let margin = scaled(margin, 1. / self.zoom);
        let start = self.to_view(self.bounds.origin) - margin;
        let end = self.to_view(self.bounds.bottom_right()) + margin;
        Rect {
            origin: start,
            size: end - start,
        }
    }

    fn show(&mut self, show: Show, old_offset: Vec2) {
        let target = |view: &Self, id| {
            let rect: &Rect = view.layout.nodes.get(&id)?;
            Some(scaled(rect.center(), view.zoom))
        };
        match show {
            Show::Start => self.pan = Vec2::default(),
            Show::Fit => {
                let room = |viewport: f32, content: f32| {
                    (viewport - f32::from(self.style.padding) * 2.) / content.max(1.)
                };
                let (viewport, content) = (self.viewport(), self.layout.size);
                let zoom = room(viewport.x, content.x).min(room(viewport.y, content.y));
                self.zoom = zoom.clamp(MIN_ZOOM, 1.);
                self.pan = Vec2::default();
            }
            Show::Still(id) => {
                if let (Some(center), Some(old)) = (target(self, id), self.motion.node(id)) {
                    self.pan = scaled(old, self.zoom) + old_offset - self.base() - center;
                }
            }
            Show::Node(id) => {
                let Some(center) = target(self, id) else {
                    return;
                };
                let padding = f32::from(self.style.padding);
                // 真ん中に寄せるが、ツリーの外の余白が余計に見えるほどは動かさない
                let pan = |center: f32, base: f32, content: f32, viewport: f32| {
                    let (low, high) = (viewport - padding - base - content, padding - base);
                    if low < high {
                        (viewport / 2. - base - center).clamp(low, high)
                    } else {
                        0.
                    }
                };
                let (base, content, viewport) = (self.base(), self.content(), self.viewport());
                self.pan = Vec2::new(
                    pan(center.x, base.x, content.x, viewport.x),
                    pan(center.y, base.y, content.y, viewport.y),
                );
            }
        }
    }

    /// 新しい配置を、動きの行き先にする。`old` は、前からあるノードの大きさ
    fn aim(&mut self, old: &Map<NodeId, Vec2>) {
        // 新しいノードは、前からある外側の枠か、親から現れる
        let outer = |id: NodeId| {
            let mut frame = self.homes.get(&id);
            for _ in 0..self.homes.len() {
                match frame {
                    Some(id) if !old.contains_key(id) => frame = self.homes.get(id),
                    _ => break,
                }
            }
            frame.copied()
        };
        let frames = &self.layout.frames;
        self.motion.aim_frames(frames, |motion, id| {
            let from = if old.contains_key(&id) {
                id
            } else {
                outer(id)?
            };
            Some(Rect::from_center(motion.node(from)?, *old.get(&from)?))
        });
        let nodes = self.layout.nodes.iter();
        let targets = nodes.map(|(id, rect)| (*id, rect.center())).collect();
        let (tree, emerge) = (&self.tree, self.emerge.take());
        self.motion.aim_nodes(&targets, |id| {
            emerge
                .or_else(|| outer(id))
                .or_else(|| tree.parents(id).first().copied())
        });
        // 両端はノードについていくので、途中だけを動かす
        let bends = self.layout.edges.iter().map(|edge| {
            let inner = &edge.points[2..edge.points.len() - 2];
            ((edge.parent, edge.child), inner.to_vec())
        });
        self.motion.aim_bends(bends.collect());
    }

    fn clamp_pan(&mut self) {
        let clamp = |pan: f32, base: f32, content: f32, viewport: f32| {
            let low = KEEP_VISIBLE - base - content;
            let high = viewport - KEEP_VISIBLE - base;
            pan.clamp(low.min(0.), high.max(0.))
        };
        let (base, content, viewport) = (self.base(), self.content(), self.viewport());
        self.pan = Vec2::new(
            clamp(self.pan.x, base.x, content.x, viewport.x),
            clamp(self.pan.y, base.y, content.y, viewport.y),
        );
    }

    /// `at`（ウィンドウの座標）に見えているものを動かさずに、拡大率を変える
    fn zoom_at(&mut self, zoom: f32, at: Point<Pixels>) {
        let fixed = self.to_view(at);
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let moved = at - self.to_window(fixed);
        self.pan = self.pan + Vec2::new(moved.x.into(), moved.y.into());
        self.clamp_pan();
        self.refresh_target();
    }

    /// いまの線の形（ビューの中の位置）。両端は、動いている途中のノードにつける
    /// `id` から見た、線（参照元, 参照先）の相手と、それが親か子か。`id` の線でなければ `None`
    fn relative(&self, id: NodeId, from: NodeId, to: NodeId) -> Option<(NodeId, Relation)> {
        let (is_from, is_to) = (self.within(from, id), self.within(to, id));
        // 枠の中どうしの線は、親でも子でもない
        if is_from == is_to {
            return None;
        }
        let flow = self
            .looks
            .get(&(from, to))
            .map_or(EdgeFlow::Forward, |look| look.flow);
        let relation = match flow {
            EdgeFlow::Both => Relation::Both,
            EdgeFlow::Forward if is_to => Relation::Parent,
            EdgeFlow::Backward if is_from => Relation::Parent,
            _ => Relation::Child,
        };
        Some((if is_from { to } else { from }, relation))
    }

    /// `id` と親子や循環でつながる相手
    fn relatives(&self, id: NodeId) -> HashMap<NodeId, Relation> {
        let edges = self
            .layout
            .edges
            .iter()
            .map(|edge| (edge.parent, edge.child));
        let mut relatives = HashMap::new();
        for (from, to) in edges.chain(self.tree.cycle_links().iter().copied()) {
            if let Some((other, relation)) = self.relative(id, from, to) {
                let known = relatives.entry(other).or_insert(relation);
                if *known != relation {
                    *known = Relation::Both;
                }
            }
        }
        relatives
    }

    fn relation_color(&self, relation: Relation) -> Hsla {
        match relation {
            Relation::Parent => self.style.parent_color,
            Relation::Child => self.style.child_color,
            Relation::Both => self.style.both_color,
        }
    }

    fn edge_points<'a>(&'a self, edge: &'a EdgePath) -> Option<impl Iterator<Item = Vec2> + 'a> {
        // 親が図の後ろの側に来る線は、ふつうの線と付く位置を分ける
        let flow = self
            .looks
            .get(&(edge.parent, edge.child))
            .map_or(EdgeFlow::Forward, |look| look.flow);
        let against = match flow {
            EdgeFlow::Forward => edge.reversed,
            EdgeFlow::Backward => !edge.reversed,
            EdgeFlow::Both => false,
        };
        let direction = self.options.direction;
        let offset = |id: NodeId| {
            let rect = self.layout.nodes[&id];
            let shift = if against {
                direction.swap(rect.size).x * AGAINST_SHIFT
            } else {
                0.
            };
            let shift = direction.swap(Vec2::new(shift, 0.));
            Some(self.motion.node(id)? - rect.center() + shift)
        };
        let (parent, child) = (offset(edge.parent)?, offset(edge.child)?);
        let (first, last) = if edge.reversed {
            (child, parent)
        } else {
            (parent, child)
        };
        let (start, end) = (&edge.points[..2], &edge.points[edge.points.len() - 2..]);
        Some(
            start
                .iter()
                .map(move |p| *p + first)
                .chain(self.motion.bends(edge.parent, edge.child))
                .chain(end.iter().map(move |p| *p + last)),
        )
    }

    /// 参考の線の形（ビューの中の位置）: 始まり、曲げる点 2 つ、終わり。
    /// 段の違うノードは向かい合う端を、同じ段のノードは段の後ろ側の端を結ぶ
    fn reference_curve(&self, a: NodeId, b: NodeId) -> Option<[Vec2; 4]> {
        let direction = self.options.direction;
        // 並びの向きの真ん中と、段の向きの両端
        let node = |id: NodeId| {
            let center = direction.swap(self.motion.node(id)?);
            let half = direction.swap(*self.sizes.get(&id)?).y / 2.;
            Some((center.x, center.y - half, center.y + half))
        };
        let (a, b) = (node(a)?, node(b)?);
        let (first, second) = if a.1 <= b.1 { (a, b) } else { (b, a) };
        let (start, end, out, into) = if first.2 < second.1 {
            let middle = (first.2 + second.1) / 2.;
            (first.2, second.1, middle, middle)
        } else {
            let out = first.2.max(second.2) + 16. + ((first.0 - second.0).abs() * 0.1).min(48.);
            (first.2, second.2, out, out)
        };
        Some(
            [
                (first.0, start),
                (first.0, out),
                (second.0, into),
                (second.0, end),
            ]
            .map(|(x, y)| direction.swap(Vec2::new(x, y))),
        )
    }

    /// 縮めたときの線の太さ。見えなくなるほどは細くしない
    fn stroke(&self, width: Pixels) -> Pixels {
        width * self.zoom.clamp(0.4, 1.)
    }

    /// 線の一部でも、ビューの中に見えそうか
    fn in_sight(&self, points: &[Vec2]) -> bool {
        self.touches_sight(points.iter().copied())
    }

    fn touches_sight(&self, points: impl Iterator<Item = Vec2>) -> bool {
        let (low, high) = extent(points);
        let (start, end) = (
            self.to_view(self.bounds.origin),
            self.to_view(self.bounds.bottom_right()),
        );
        high.x >= start.x && low.x <= end.x && high.y >= start.y && low.y <= end.y
    }

    fn node_at(&self, position: Point<Pixels>) -> Option<NodeId> {
        let header = |(_, bounds): &&(NodeId, Bounds<Pixels>)| bounds.contains(&position);
        if let Some((id, _)) = self.headers.iter().find(header) {
            return Some(*id);
        }
        // 重なっているときは、後から描いた（上に見える）ほう
        let point = Rect {
            origin: self.to_view(position),
            size: Vec2::default(),
        };
        let nodes = self.nodes_near(point).into_iter();
        nodes.rev().find(|id| self.hit(*id, position))
    }

    fn hit(&self, id: NodeId, position: Point<Pixels>) -> bool {
        self.node_bounds(id)
            .is_some_and(|bounds| bounds.contains(&position))
    }

    /// 濃く見せる線の、つながる先。指しているノードに線がなければ、`highlighted` を使う
    fn emphasized(&self) -> Option<NodeId> {
        let linked = |id: &NodeId| {
            let edges = self
                .layout
                .edges
                .iter()
                .map(|edge| (edge.parent, edge.child));
            let others = self.tree.cycle_links().iter().chain(&self.references);
            edges
                .chain(others.copied())
                .any(|(a, b)| self.within(a, *id) || self.within(b, *id))
        };
        let hovered = self.hovered.filter(linked);
        hovered.or_else(|| self.highlighted.filter(linked))
    }

    /// 指しているものなどが変わっていれば、強調するものを決め直す
    fn emphasize(&mut self) {
        let key = (self.hovered, self.highlighted);
        let known = self.emphasis.as_ref();
        if known.is_none_or(|known| (known.hovered, known.highlighted) != key) {
            let id = self.emphasized();
            self.emphasis = Some(Emphasis {
                hovered: self.hovered,
                highlighted: self.highlighted,
                id,
                relatives: id.map_or_else(HashMap::new, |id| self.relatives(id)),
            });
        }
    }

    /// 縮めても読める大きさの、枠の見出し。外側の枠を優先し、重なるものは出さない
    fn big_headers(&self) -> Vec<(NodeId, Bounds<Pixels>)> {
        let mut headers: Vec<(NodeId, Bounds<Pixels>)> = Vec::new();
        if self.zoom >= HEADER_ZOOM {
            return headers;
        }
        for (id, _) in &self.layout.frames {
            let (Some(rect), Some(size)) = (self.motion.frame(*id), self.sizes.get(id)) else {
                continue;
            };
            let frame = self.to_bounds(rect);
            let size = scaled(*size, HEADER_ZOOM);
            let header = Bounds {
                origin: frame.origin,
                size: gpui::size(px(size.x).min(frame.size.width), px(size.y)),
            };
            let fits =
                header.size.width >= px(size.x / 2.) && header.size.height <= frame.size.height;
            if fits
                && header.intersects(&self.bounds)
                && headers.iter().all(|(_, other)| !other.intersects(&header))
            {
                headers.push((*id, header));
            }
        }
        headers
    }

    /// `id` が `outer` 自身か、その枠の中にあるか
    fn within(&self, id: NodeId, outer: NodeId) -> bool {
        let mut id = Some(id);
        for _ in 0..=self.homes.len() {
            match id {
                Some(inner) if inner == outer => return true,
                Some(inner) => id = self.homes.get(&inner).copied(),
                None => break,
            }
        }
        false
    }

    fn look(&self, from: NodeId, to: NodeId) -> EdgeLook {
        self.looks.get(&(from, to)).cloned().unwrap_or_default()
    }

    fn edge_look(&self, edge: &EdgePath) -> EdgeLook {
        let look = self.look(edge.parent, edge.child);
        match look.reversed {
            _ if !edge.reversed => look,
            Some(reversed) => *reversed,
            None => EdgeLook {
                dashed: !look.dashed,
                ..look
            },
        }
    }

    fn dragged(&self) -> Option<NodeId> {
        match self.gesture {
            Gesture::Dragging { id, .. } => Some(id),
            _ => None,
        }
    }

    /// ノードを描く要素を作る
    /// ノードを描く要素を作り、大きさを決める。`exact` は画面での大きさ。なければ中身に合わせる
    fn card(
        &self,
        id: NodeId,
        exact: Option<Size<Pixels>>,
        zoom: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(AnyElement, Size<Pixels>)> {
        let (dragging, drop_parent) = match self.gesture {
            Gesture::Dragging {
                id: dragged,
                target,
                ..
            } => (
                dragged == id,
                target.and_then(|t| t.placement.parent) == Some(id),
            ),
            _ => (false, false),
        };
        let state = NodeState {
            id,
            value: self.tree.get(id)?,
            dragging,
            drop_parent,
            is_frame: self.motion.frame(id).is_some(),
            zoom,
        };
        let content = (self.render_node)(state, window, cx);
        let frame = div()
            .id(ElementId::NamedInteger("ultra-tree-node".into(), id.0))
            .when(dragging, |frame| frame.opacity(0.85));
        let frame = match (exact, self.sizing) {
            (Some(size), _) | (None, NodeSizing::Fixed(size)) => {
                frame.w(size.width).h(size.height).overflow_hidden()
            }
            (
                None,
                NodeSizing::Auto {
                    min_width,
                    max_width,
                },
            ) => frame.min_w(min_width).max_w(max_width),
        };
        let mut card = frame.child(content).into_any_element();
        let space = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
        let rem = window.rem_size() * zoom;
        let size = window.with_rem_size(Some(rem), |window| card.layout_as_root(space, window, cx));
        Some((card, size))
    }

    /// ノードを描く位置（ウィンドウの座標）。ビューの外なら `None`
    fn visible_bounds(&self, id: NodeId) -> Option<Bounds<Pixels>> {
        let center = if self.dragged() == Some(id) {
            self.dragged_center()
        } else {
            self.motion.node(id)
        }?;
        let bounds = self.to_bounds(Rect::from_center(center, *self.sizes.get(&id)?));
        bounds.intersects(&self.bounds).then_some(bounds)
    }

    /// ドラッグ中のノードの真ん中（ビューの中の位置）
    fn dragged_center(&self) -> Option<Vec2> {
        match self.gesture {
            Gesture::Dragging { grab, cursor, .. } => Some(self.to_view(cursor) + grab),
            _ => None,
        }
    }
}

impl<T: 'static> Render for TreeView<T> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event, _, cx| view.key_down(event, cx)))
            .on_modifiers_changed(
                cx.listener(|view, event, _, cx| view.modifiers_changed(event, cx)),
            )
            .child(TreeElement::new(cx.entity(), self.dragged()))
    }
}

/// 点をすべて囲む四角の、左上と右下
fn extent(points: impl Iterator<Item = Vec2>) -> (Vec2, Vec2) {
    let far = Vec2::new(f32::INFINITY, f32::INFINITY);
    points.fold((far, scaled(far, -1.)), |(low, high), p| {
        (
            Vec2::new(low.x.min(p.x), low.y.min(p.y)),
            Vec2::new(high.x.max(p.x), high.y.max(p.y)),
        )
    })
}

fn scaled(v: Vec2, ratio: f32) -> Vec2 {
    Vec2::new(v.x * ratio, v.y * ratio)
}
