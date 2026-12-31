//! ツリーを表示し、ドラッグ＆ドロップで並べ替えるビュー。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AvailableSpace, BorderStyle, Bounds, ContentMask, Context, CursorStyle,
    DispatchPhase, Element, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, KeyDownEvent,
    LayoutId, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, Render, ScrollEvent, SharedString, Size, Style, TextAlign, Window,
    div, fill, point, prelude::*, px, quad, relative, rgb, rgba, size, transparent_black,
};

use crate::drop::{DropTarget, Hint, drop_target};
use crate::hash::Map;
use crate::index::Index;
use crate::layout::{Cache, EdgePath, Layout, LayoutOptions, Rect, Vec2, layout_cached};
use crate::motion::Motion;
use crate::tree::{DropMode, NodeId, Placement, Tree};

/// 押してからこれだけ動いたら、ドラッグとみなす
const DRAG_START: f32 = 4.;
/// 動かしても、ツリーがこれだけは画面に残る
const KEEP_VISIBLE: f32 = 48.;
/// 親が図の後ろの側に来る線の付く位置を、真ん中からずらす量（ノードの幅や高さに対する割合）
const AGAINST_SHIFT: f32 = 0.25;
/// 位置から探すときに、線のいくつの区間をまとめて 1 つと数えるか
const RUN: usize = 4;
/// 画面でこれより小さい曲線は、直線で描く
const SMOOTH: f32 = 12.;
/// 見た目の同じ線を、1 度にまとめて描く数
const BATCH: usize = 64;
/// 循環の矢印の大きさ
const CYCLE_ARROW: f32 = 9.;
/// 強調する線があるとき、ほかの線はこの濃さにする
const DIMMED: f32 = 0.2;
/// 線に添える文字の大きさと、行の高さ
const LABEL_SIZE: Pixels = px(12.);
const LABEL_HEIGHT: Pixels = px(16.);
/// 拡大率の範囲
const MIN_ZOOM: f32 = 0.02;
const MAX_ZOOM: f32 = 3.;
/// ホイールで 1 ピクセル動かしたときの、拡大率の変わる割合
const ZOOM_SPEED: f32 = 0.003;
/// 縮めたときの、枠の見出しと、線に添える文字の、いちばん小さい倍率
const HEADER_ZOOM: f32 = 0.6;
const LABEL_ZOOM: f32 = 0.6;
/// ホイール 1 行分の移動
const WHEEL_LINE: Pixels = px(20.);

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

    fn target_at(&self, id: NodeId, cursor: Point<Pixels>, mode: DropMode) -> Option<DropTarget> {
        if !self.bounds.contains(&cursor) {
            return None;
        }
        drop_target(
            &self.tree,
            &self.layout,
            self.options.direction,
            (self.options.node_gap, self.options.layer_gap),
            id,
            self.to_view(cursor),
        )
        // 親を残したまま、根にはなれない
        .filter(|target| {
            mode == DropMode::Move
                || target.placement.parent.is_some()
                || self.tree.parents(id).is_empty()
        })
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.gesture = match self.node_at(event.position) {
            Some(id) => Gesture::Pressed {
                id,
                start: event.position,
            },
            None => Gesture::Panning {
                last: event.position,
            },
        };
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if matches!(self.gesture, Gesture::Idle) {
            let hovered = Some(event.position)
                .filter(|position| self.bounds.contains(position))
                .and_then(|position| self.node_at(position));
            if hovered != self.hovered {
                self.hovered = hovered;
                cx.notify();
            }
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            // ウィンドウの外などで離したことに、後から気づいた
            return self.cancel(cx);
        }
        let cursor = event.position;
        match self.gesture {
            Gesture::Pressed { id, start } => {
                let moved = cursor - start;
                if f32::from(moved.x).hypot(moved.y.into()) < DRAG_START {
                    return;
                }
                if !self.draggable || !self.homes.is_empty() {
                    self.gesture = Gesture::Panning { last: start };
                    return self.mouse_move(event, cx);
                }
                let Some(center) = self.motion.node(id) else {
                    return;
                };
                let grab = center - self.to_view(start);
                self.drag_to(id, grab, cursor, drop_mode(event.modifiers.control));
            }
            Gesture::Panning { last } => {
                let moved = cursor - last;
                self.pan = self.pan + Vec2::new(moved.x.into(), moved.y.into());
                self.clamp_pan();
                self.gesture = Gesture::Panning { last: cursor };
            }
            Gesture::Dragging { id, grab, .. } => {
                self.drag_to(id, grab, cursor, drop_mode(event.modifiers.control));
            }
            Gesture::Idle => {}
        }
        cx.notify();
    }

    fn drag_to(&mut self, id: NodeId, grab: Vec2, cursor: Point<Pixels>, mode: DropMode) {
        self.gesture = Gesture::Dragging {
            id,
            grab,
            cursor,
            mode,
            target: self.target_at(id, cursor, mode),
        };
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Gesture::Pressed { id, .. } = self.gesture {
            cx.emit(TreeEvent::Clicked(id));
        }
        if let Gesture::Dragging { id, grab, .. } = self.gesture {
            let mode = drop_mode(event.modifiers.control);
            self.drag_to(id, grab, event.position, mode);
            if let Gesture::Dragging {
                target: Some(DropTarget { placement, .. }),
                ..
            } = self.gesture
                && self.tree.place(id, placement, mode) == Ok(true)
            {
                self.dirty = true;
                cx.emit(TreeEvent::Moved {
                    id,
                    placement,
                    mode,
                });
            }
        }
        self.cancel(cx);
    }

    /// ドラッグなどを終える。離したノードは、その場所から行き先へ動く
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let (Gesture::Dragging { id, .. }, Some(center)) = (self.gesture, self.dragged_center())
        {
            self.motion.put(id, center);
        }
        self.gesture = Gesture::Idle;
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(WHEEL_LINE);
        if event.modifiers.control {
            let ratio = (f32::from(delta.y) * ZOOM_SPEED).exp();
            self.zoom_at(self.zoom * ratio, event.position);
            return cx.notify();
        }
        self.pan = self.pan + Vec2::new(delta.x.into(), delta.y.into());
        self.clamp_pan();
        self.refresh_target();
        cx.notify();
    }

    fn modifiers_changed(&mut self, event: &ModifiersChangedEvent, cx: &mut Context<Self>) {
        if let Gesture::Dragging { ref mut mode, .. } = self.gesture {
            *mode = drop_mode(event.modifiers.control);
            self.refresh_target();
            cx.notify();
        }
    }

    /// マウスが動かずに状況が変わったとき、落とす場所を決め直す
    fn refresh_target(&mut self) {
        if let Gesture::Dragging {
            id,
            grab,
            cursor,
            mode,
            ..
        } = self.gesture
        {
            self.drag_to(id, grab, cursor, mode);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && !matches!(self.gesture, Gesture::Idle) {
            self.cancel(cx);
            cx.stop_propagation();
        }
    }
}

fn drop_mode(control: bool) -> DropMode {
    if control {
        DropMode::Link
    } else {
        DropMode::Move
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
            .child(TreeElement {
                view: cx.entity(),
                cards: Vec::new(),
                plain: Vec::new(),
                dragged: self.dragged(),
            })
    }
}

/// ノードを測って置き、線と目印を描く要素
struct TreeElement<T: 'static> {
    view: Entity<TreeView<T>>,
    /// 中身を描くノードと、その拡大率
    cards: Vec<(NodeId, f32, AnyElement)>,
    /// 色だけを描くノード
    plain: Vec<(Bounds<Pixels>, Hsla)>,
    dragged: Option<NodeId>,
}

impl<T: 'static> Element for TreeElement<T> {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let now = cx.background_executor().now();
        let mut cards = self.view.update(cx, |view, cx| {
            // 中身に合わせるときは、測るためにすべて作る。固定なら、見えるものだけを後で作る
            let mut measured = HashMap::new();
            let sizes = match view.sizing {
                NodeSizing::Fixed(size) => view.dirty.then(|| {
                    let size = Vec2::new(size.width.into(), size.height.into());
                    view.tree.ids().map(|id| (id, size)).collect()
                }),
                NodeSizing::Auto { .. } => {
                    let ids: Vec<NodeId> = view.tree.ids().collect();
                    let cards = ids.into_iter().filter_map(|id| {
                        let (card, size) = view.card(id, None, 1., window, cx)?;
                        measured.insert(id, card);
                        Some((id, Vec2::new(size.width.into(), size.height.into())))
                    });
                    Some(cards.collect())
                }
            };
            view.arrange(sizes, bounds, now);
            if view.animating {
                window.request_animation_frame();
            }
            view.headers = view.big_headers();
            view.emphasize();
            let zoom = view.zoom;
            let simple = zoom < view.style.plain_zoom;
            let mut cards = Vec::new();
            for id in view.nodes_near(view.sight()) {
                if view.headers.iter().any(|(header, _)| *header == id) {
                    continue;
                }
                let Some(bounds) = view.visible_bounds(id) else {
                    continue;
                };
                if simple {
                    let color = match (&view.plain_color, view.tree.get(id)) {
                        (Some(color), Some(value)) => color(value),
                        _ => view.style.edge_color,
                    };
                    self.plain.push((bounds, color));
                    continue;
                }
                let card = if zoom == 1. {
                    measured.remove(&id)
                } else {
                    None
                };
                let card = card.or_else(|| {
                    let (card, _) = view.card(id, Some(bounds.size), zoom, window, cx)?;
                    Some(card)
                });
                if let Some(card) = card {
                    cards.push((id, zoom, bounds.origin, card));
                }
            }
            for (id, bounds) in &view.headers {
                if let Some((card, _)) = view.card(*id, Some(bounds.size), HEADER_ZOOM, window, cx)
                {
                    cards.push((*id, HEADER_ZOOM, bounds.origin, card));
                }
            }
            cards
        });

        // ドラッグ中のノードは、ほかのノードの上に描く
        cards.sort_by_key(|(id, ..)| self.dragged == Some(*id));
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            let rem = window.rem_size();
            for (id, zoom, origin, mut card) in cards {
                window.with_rem_size(Some(rem * zoom), |window| {
                    card.prepaint_at(origin, window, cx);
                });
                self.cards.push((id, zoom, card));
            }
            hitbox
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        // ノードの中の要素より先に登録し、中の要素がマウスの操作を先に受け取れるようにする
        self.listen(hitbox, window);
        if self.dragged.is_some() {
            window.set_window_cursor_style(CursorStyle::ClosedHand);
        }

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let view = self.view.read(cx);
            let emphasis = view.emphasis.as_ref();
            let emphasized = emphasis.and_then(|emphasis| emphasis.id);
            let visible = view.visible_edges();
            let strong = move |view: &TreeView<T>, a: NodeId, b: NodeId| {
                emphasized.is_none_or(|id| view.within(a, id) || view.within(b, id))
            };
            let mut labels = Vec::new();
            paint_frames(view, window);
            // 強調する線を、ほかの線の上に描く
            for pass in [false, true] {
                paint_references(view, |a, b| strong(view, a, b) == pass, pass, window);
                paint_edges(
                    view,
                    &visible,
                    |a, b| strong(view, a, b) == pass,
                    emphasized,
                    pass,
                    &mut labels,
                    window,
                );
            }
            if let Some(home) = self.dragged.and_then(|id| view.node_bounds(id)) {
                window.paint_quad(quad(
                    home,
                    px(6.),
                    transparent_black(),
                    px(1.),
                    view.style.edge_color,
                    BorderStyle::Dashed,
                ));
            }

            let (dragged, others): (Vec<_>, Vec<_>) = self
                .cards
                .iter_mut()
                .partition(|(id, ..)| self.dragged == Some(*id));
            for (bounds, color) in self.plain.drain(..) {
                window.paint_quad(fill(bounds, color));
            }
            let rem = window.rem_size();
            for (_, zoom, card) in others {
                window.with_rem_size(Some(rem * *zoom), |window| card.paint(window, cx));
            }
            let view = self.view.read(cx);
            let relatives = view
                .emphasis
                .iter()
                .flat_map(|emphasis| &emphasis.relatives);
            for (id, relation) in relatives {
                paint_relative(view, *id, *relation, window);
            }
            // ノードの裏に隠れると、別のノードから出た線に見えるので、上に重ねる
            for &(from, to) in view.tree.cycle_links() {
                let (look, strong) = (view.look(from, to), strong(view, from, to));
                let middle = paint_cycle(view, from, to, &look, strong, window);
                if strong && let (Some(middle), Some(label)) = (middle, look.label) {
                    labels.push((middle, label));
                }
            }
            paint_hint(view, window);
            let labels: Vec<_> = labels
                .into_iter()
                .map(|(center, label)| (view.to_window(center), label))
                .filter(|(center, _)| bounds.contains(center))
                .collect();
            let (color, background) = (view.style.label_color, view.style.label_background);
            // 縮めたときは、文字で線が埋まるので出さない
            let zoom = view.zoom.min(1.);
            if zoom >= LABEL_ZOOM {
                for (center, label) in labels {
                    paint_label(center, label, zoom, color, background, window, cx);
                }
            }
            for (_, zoom, card) in dragged {
                window.with_rem_size(Some(rem * *zoom), |window| card.paint(window, cx));
            }
        });
    }
}

impl<T: 'static> TreeElement<T> {
    fn listen(&self, hitbox: &Hitbox, window: &mut Window) {
        let (view, area) = (self.view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && area.is_hovered(window)
            {
                view.update(cx, |view, cx| view.mouse_down(event, window, cx));
                cx.stop_propagation();
            }
        });
        // 動かすのと離すのは、ビューの外でも受け取る
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                view.update(cx, |view, cx| view.mouse_move(event, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                view.update(cx, |view, cx| {
                    if !matches!(view.gesture, Gesture::Idle) {
                        view.mouse_up(event, cx);
                    }
                });
            }
        });
        let (view, area) = (self.view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && area.should_handle_scroll(window) {
                view.update(cx, |view, cx| view.scroll(event, cx));
                cx.stop_propagation();
            }
        });
    }
}

/// 枠を、外側から描く
fn paint_frames<T>(view: &TreeView<T>, window: &mut Window) {
    for (id, _) in &view.layout.frames {
        let Some(rect) = view.motion.frame(*id) else {
            continue;
        };
        let bounds = view.to_bounds(rect);
        if bounds.intersects(&view.bounds) {
            let color = view.frame_colors.get(id).copied();
            window.paint_quad(quad(
                bounds,
                px(6.),
                view.style.frame_background,
                px(1.),
                color.unwrap_or(view.style.edge_color),
                BorderStyle::Solid,
            ));
        }
    }
}

/// 強調しているノードの相手を、親か子かの色で囲む
fn paint_relative<T>(view: &TreeView<T>, id: NodeId, relation: Relation, window: &mut Window) {
    let header = view.headers.iter().find(|(header, _)| *header == id);
    let bounds = header.map(|(_, bounds)| *bounds);
    let Some(bounds) = bounds.or_else(|| view.visible_bounds(id)) else {
        return;
    };
    window.paint_quad(quad(
        bounds.dilate(px(1.)),
        px(6.).min(bounds.size.height / 4.),
        transparent_black(),
        px(2.),
        view.relation_color(relation),
        BorderStyle::Solid,
    ));
}

/// 線の色・太さ・破線
type Stroke = (Hsla, Pixels, bool);

/// 親子の線を描き、添える文字と位置を `labels` に足す。見た目の同じ線は、まとめて描く
fn paint_edges<T>(
    view: &TreeView<T>,
    edges: &[&EdgePath],
    pick: impl Fn(NodeId, NodeId) -> bool,
    emphasized: Option<NodeId>,
    strong: bool,
    labels: &mut Vec<(Vec2, SharedString)>,
    window: &mut Window,
) {
    let mut groups: Vec<(Stroke, Vec<Vec<Vec2>>)> = Vec::new();
    for &edge in edges {
        if !pick(edge.parent, edge.child) {
            continue;
        }
        let Some(points) = view.edge_points(edge) else {
            continue;
        };
        let points: Vec<Vec2> = points.collect();
        let look = view.edge_look(edge);
        if strong && let Some(label) = look.label {
            labels.push((label_position(&points), label));
        }
        let relative = emphasized.and_then(|id| view.relative(id, edge.parent, edge.child));
        let color = match relative {
            Some((_, relation)) => Some(view.relation_color(relation)),
            None => look.color,
        };
        let key = (
            color.unwrap_or(view.style.edge_color),
            look.width.unwrap_or(view.style.edge_width),
            look.dashed,
        );
        match groups.iter_mut().find(|(other, _)| *other == key) {
            Some((_, edges)) => edges.push(points),
            None => groups.push((key, vec![points])),
        }
    }
    for ((color, width, dashed), edges) in groups {
        for edges in edges.chunks(if dashed { 1 } else { BATCH }) {
            let mut path = PathBuilder::stroke(view.stroke(width));
            if dashed {
                path = path.dash_array(&[px(5.), px(4.)]);
            }
            for points in edges {
                trace_edge(view, points, &mut path);
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, shade(color, strong));
            }
        }
    }
}

/// 線をたどる。点の間は、直線と曲線が交互に続く。見えない所は飛ばし、
/// 縮めて見分けられない曲がりは直線にする（大きな図では、線の形を作るのにいちばん時間がかかる）
fn trace_edge<T>(view: &TreeView<T>, points: &[Vec2], path: &mut PathBuilder) {
    let direction = view.options.direction;
    // いま筆のある点
    let mut pen = None;
    for (i, pair) in points.windows(2).enumerate() {
        if !view.in_sight(pair) {
            continue;
        }
        let far = |a: Vec2, b: Vec2, limit: f32| {
            let moved = b - a;
            moved.x.abs().max(moved.y.abs()) * view.zoom >= limit
        };
        if pen.is_none_or(|pen| far(pen, pair[0], 0.01)) {
            path.move_to(view.to_window(pair[0]));
        }
        let (a, b) = (direction.swap(pair[0]), direction.swap(pair[1]));
        if i % 2 == 0 || (b.x - a.x).abs() * view.zoom < 1. || !far(pair[0], pair[1], SMOOTH) {
            path.line_to(view.to_window(pair[1]));
        } else {
            // 段の向きにまっすぐ出て、まっすぐ入る
            let middle = (a.y + b.y) / 2.;
            let control = |x: f32| view.to_window(direction.swap(Vec2::new(x, middle)));
            path.cubic_bezier_to(view.to_window(pair[1]), control(a.x), control(b.x));
        }
        pen = Some(pair[1]);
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

fn shade(color: Hsla, strong: bool) -> Hsla {
    if strong { color } else { color.opacity(DIMMED) }
}

/// 線に添える文字の位置。段をまたぐ線は、ほかの線と重ならない、途中の段の通り道に置く。
/// 隣の段への線は、曲線の真ん中に置く
fn label_position(points: &[Vec2]) -> Vec2 {
    let last = points.len() - 1;
    let (a, b) = if last > 3 {
        (points[last - 3], points[last - 2])
    } else {
        (points[1], points[2])
    };
    Vec2::new((a.x + b.x) / 2., (a.y + b.y) / 2.)
}

/// 線に添える文字を、`center` を真ん中にして描く
fn paint_label(
    center: Point<Pixels>,
    label: SharedString,
    zoom: f32,
    color: Hsla,
    background: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let mut style = window.text_style();
    style.color = color;
    let run = style.to_run(label.len());
    let line = window
        .text_system()
        .shape_line(label, LABEL_SIZE * zoom, &[run], None);
    let height = LABEL_HEIGHT * zoom;
    let area = Bounds::centered_at(center, size(line.width() + px(8.), height));
    window.paint_quad(quad(
        area,
        height / 2.,
        background,
        px(0.),
        transparent_black(),
        BorderStyle::Solid,
    ));
    let origin = area.origin + point(px(4.), px(0.));
    // 文字を描けなくても、線は見えるので続ける
    let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
}

/// 参考の線を、親子の線とノードの裏に描く。数が多いので、いくつかずつまとめる
fn paint_references<T>(
    view: &TreeView<T>,
    pick: impl Fn(NodeId, NodeId) -> bool,
    strong: bool,
    window: &mut Window,
) {
    let curves: Vec<_> = view
        .references
        .iter()
        .filter(|(a, b)| pick(*a, *b))
        .filter_map(|(a, b)| view.reference_curve(*a, *b))
        .filter(|curve| view.in_sight(curve))
        .collect();
    for curves in curves.chunks(BATCH) {
        let mut path = PathBuilder::stroke(view.stroke(view.style.reference_width));
        for curve in curves {
            let [start, out, into, end] = curve.map(|p| view.to_window(p));
            path.move_to(start);
            path.cubic_bezier_to(end, out, into);
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, shade(view.style.reference_color, strong));
        }
    }
}

/// 循環を閉じるつながりを、点線と矢印で描く。
/// 親子の線と重ならないよう、ノードの横から出て、外側を回って参照先の横に入る。
/// 線の真ん中（ビューの中の位置）を返す
fn paint_cycle<T>(
    view: &TreeView<T>,
    from: NodeId,
    to: NodeId,
    look: &EdgeLook,
    strong: bool,
    window: &mut Window,
) -> Option<Vec2> {
    let direction = view.options.direction;
    // 横の端の、奥行きの `ratio` の位置。出る所と入る所をずらし、自分への参照も輪に見せる
    let side = |id: NodeId, ratio: f32| {
        let center = direction.swap(view.motion.node(id)?);
        let size = direction.swap(*view.sizes.get(&id)?);
        Some(Vec2::new(
            center.x + size.x / 2.,
            center.y + size.y * (ratio - 0.5),
        ))
    };
    let (start, end) = (side(from, 0.7)?, side(to, 0.3)?);
    // 遠いものほど外側を回り、入れ子の循環が重ならないようにする
    let outside = start.x.max(end.x) + 20. + (start.y - end.y).abs() * 0.15;
    let at = |x: f32, y: f32| view.to_window(direction.swap(Vec2::new(x, y)));
    let color = shade(look.color.unwrap_or(view.style.cycle_color), strong);
    let width = view.stroke(look.width.unwrap_or(view.style.edge_width));

    let tip = end.x + CYCLE_ARROW;
    let mut path = PathBuilder::stroke(width).dash_array(&[px(5.), px(4.)]);
    path.move_to(at(start.x, start.y));
    path.cubic_bezier_to(at(tip, end.y), at(outside, start.y), at(outside, end.y));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    let half = CYCLE_ARROW / 2.;
    let mut arrow = PathBuilder::fill();
    arrow.move_to(at(end.x, end.y));
    arrow.line_to(at(tip, end.y - half));
    arrow.line_to(at(tip, end.y + half));
    arrow.close();
    if let Ok(arrow) = arrow.build() {
        window.paint_path(arrow, color);
    }
    let middle = (start.x + tip + 6. * outside) / 8.;
    Some(direction.swap(Vec2::new(middle, (start.y + end.y) / 2.)))
}

/// 落とす場所の目印を描く。どの親に入るかも、枠と線で示す
fn paint_hint<T>(view: &TreeView<T>, window: &mut Window) {
    let Gesture::Dragging {
        target: Some(target),
        ..
    } = view.gesture
    else {
        return;
    };
    let accent = view.style.accent;
    let frame = |id: NodeId, window: &mut Window| {
        if let Some(bounds) = view.node_bounds(id) {
            window.paint_quad(quad(
                bounds.dilate(px(3.)),
                px(8.),
                transparent_black(),
                px(2.),
                accent,
                BorderStyle::Solid,
            ));
        }
    };
    match target.hint {
        Hint::Into(id) => frame(id, window),
        Hint::Line(start, end) => {
            if let Some(parent) = target.placement.parent {
                frame(parent, window);
                if let Some(points) = parent_link(view, parent, start, end) {
                    paint_link(view, points, window);
                }
            }
            let bar = Rect {
                origin: start - Vec2::new(1.5, 1.5),
                size: end - start + Vec2::new(3., 3.),
            };
            window.paint_quad(quad(
                view.to_bounds(bar),
                px(1.5),
                accent,
                px(0.),
                transparent_black(),
                BorderStyle::Solid,
            ));
        }
    }
}

/// 親の端から、入れる場所の始まりまで
fn parent_link<T>(
    view: &TreeView<T>,
    parent: NodeId,
    start: Vec2,
    end: Vec2,
) -> Option<(Vec2, Vec2)> {
    let direction = view.options.direction;
    let half = direction.swap(*view.sizes.get(&parent)?).y / 2.;
    let center = direction.swap(view.motion.node(parent)?);
    let top = direction.swap(start).y.min(direction.swap(end).y);
    let from = Vec2::new(center.x, center.y + half);
    Some((from, Vec2::new(direction.swap(start).x, top)))
}

fn paint_link<T>(view: &TreeView<T>, (from, to): (Vec2, Vec2), window: &mut Window) {
    let direction = view.options.direction;
    let at = |x: f32, y: f32| view.to_window(direction.swap(Vec2::new(x, y)));
    let middle = (from.y + to.y) / 2.;
    let mut path = PathBuilder::stroke(px(2.)).dash_array(&[px(5.), px(4.)]);
    path.move_to(at(from.x, from.y));
    path.cubic_bezier_to(at(to.x, to.y), at(from.x, middle), at(to.x, middle));
    if let Ok(path) = path.build() {
        window.paint_path(path, view.style.accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::time::Duration;

    struct Sample {
        view: Entity<TreeView<Size<Pixels>>>,
        a: NodeId,
        b: NodeId,
        x: NodeId,
        y: NodeId,
        z: NodeId,
        events: Rc<RefCell<Vec<TreeEvent>>>,
    }

    /// a: [x, y]、b: [z]。大きさは値のとおり
    fn open(sizing: NodeSizing, cx: &mut TestAppContext) -> (Sample, &mut VisualTestContext) {
        let mut tree = Tree::new();
        let node = |w: f32, h: f32| size(px(w), px(h));
        let a = tree.insert_root(node(100., 40.));
        let b = tree.insert_root(node(180., 60.));
        let x = tree.insert_child(a, node(100., 40.)).unwrap();
        let y = tree.insert_child(a, node(60., 80.)).unwrap();
        let z = tree.insert_child(b, node(100., 40.)).unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| {
            TreeView::new(
                tree,
                |state: NodeState<Size<Pixels>>, _, _| {
                    div()
                        .w(state.value.width)
                        .h(state.value.height)
                        .into_any_element()
                },
                cx,
            )
            .sizing(sizing)
        });
        let events: Rc<RefCell<Vec<TreeEvent>>> = Rc::default();
        let log = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event, _| log.borrow_mut().push(*event))
                .detach();
        });
        let sample = Sample {
            view,
            a,
            b,
            x,
            y,
            z,
            events,
        };
        (sample, cx)
    }

    impl Sample {
        fn bounds(&self, id: NodeId, cx: &mut VisualTestContext) -> Bounds<Pixels> {
            self.view
                .read_with(cx, |view, _| view.node_bounds(id).unwrap())
        }

        fn children(&self, id: NodeId, cx: &mut VisualTestContext) -> Vec<NodeId> {
            self.view
                .read_with(cx, |view, _| view.tree().children(id).to_vec())
        }

        /// ノードをつかんで、`over` の幅の `ratio` の位置まで動かす（まだ離さない）
        fn drag(
            &self,
            id: NodeId,
            over: NodeId,
            ratio: f32,
            modifiers: Modifiers,
            cx: &mut VisualTestContext,
        ) -> Point<Pixels> {
            let start = self.bounds(id, cx).center();
            let over = self.bounds(over, cx);
            let end = point(over.origin.x + over.size.width * ratio, over.center().y);
            cx.simulate_mouse_down(start, MouseButton::Left, modifiers);
            cx.simulate_mouse_move(start + point(px(10.), px(0.)), MouseButton::Left, modifiers);
            cx.simulate_mouse_move(end, MouseButton::Left, modifiers);
            end
        }

        /// 1 コマ進めて描く
        fn frame(&self, cx: &mut VisualTestContext) {
            cx.executor().advance_clock(Duration::from_millis(16));
            self.view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
    }

    fn auto() -> NodeSizing {
        NodeSizing::default()
    }

    #[gpui::test]
    fn 自由サイズは中身に_固定サイズは設定に合う(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        assert_eq!(sample.bounds(sample.b, cx).size, size(px(180.), px(60.)));
        assert_eq!(sample.bounds(sample.y, cx).size, size(px(60.), px(80.)));
        let fixed = size(px(120.), px(50.));
        sample.view.update(cx, |view, cx| {
            view.set_sizing(NodeSizing::Fixed(fixed), cx);
        });
        cx.run_until_parked();
        for id in [sample.a, sample.b, sample.x, sample.y, sample.z] {
            assert_eq!(sample.bounds(id, cx).size, fixed);
        }
    }

    #[gpui::test]
    fn 落とすと並びが変わり_離した場所から滑らかに動く(
        cx: &mut TestAppContext,
    ) {
        let (sample, cx) = open(auto(), cx);
        let end = sample.drag(sample.y, sample.x, 0.1, Modifiers::none(), cx);
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        assert_eq!(sample.children(sample.a, cx), [sample.y, sample.x]);
        assert_eq!(
            *sample.events.borrow(),
            [TreeEvent::Moved {
                id: sample.y,
                placement: Placement {
                    parent: Some(sample.a),
                    before: Some(sample.x)
                },
                mode: DropMode::Move
            }]
        );
        // 離した直後は、マウスの下にある
        let mut last = sample.bounds(sample.y, cx).center();
        assert!((last - end).magnitude() < 1., "{last:?} {end:?}");
        let mut frames = 0;
        while sample.view.read_with(cx, |view, _| view.is_animating()) {
            sample.frame(cx);
            let next = sample.bounds(sample.y, cx).center();
            assert!((next - last).magnitude() < 40.);
            last = next;
            frames += 1;
            assert!(frames < 100, "止まらない");
        }
        assert!(frames > 10, "{frames}");
        let (x, y) = (sample.bounds(sample.x, cx), sample.bounds(sample.y, cx));
        assert!(y.right() < x.left());
    }

    #[gpui::test]
    fn 真ん中に落とすと子になり_ctrlなら親が増える(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let end = sample.drag(sample.x, sample.b, 0.5, Modifiers::control(), cx);
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::control());
        assert_eq!(sample.children(sample.a, cx), [sample.x, sample.y]);
        assert_eq!(sample.children(sample.b, cx), [sample.z, sample.x]);
        for _ in 0..100 {
            sample.frame(cx);
        }
        let end = sample.drag(sample.y, sample.b, 0.5, Modifiers::none(), cx);
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        assert_eq!(sample.children(sample.a, cx), [sample.x]);
        assert_eq!(
            sample.children(sample.b, cx),
            [sample.z, sample.x, sample.y]
        );
    }

    #[gpui::test]
    fn escでやめ_動かさずに離すとクリック(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let end = sample.drag(sample.x, sample.b, 0.5, Modifiers::none(), cx);
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        assert_eq!(sample.children(sample.a, cx), [sample.x, sample.y]);
        assert!(sample.events.borrow().is_empty());
        for _ in 0..100 {
            sample.frame(cx);
        }
        let center = sample.bounds(sample.z, cx).center();
        cx.simulate_click(center, Modifiers::none());
        assert_eq!(*sample.events.borrow(), [TreeEvent::Clicked(sample.z)]);
    }

    #[gpui::test]
    fn ドラッグを止めると_全体が動く(cx: &mut TestAppContext) {
        let (sample, cx) = open(NodeSizing::Fixed(size(px(100.), px(40.))), cx);
        sample.view.update(cx, |view, _| view.draggable = false);
        let before = sample.bounds(sample.a, cx).origin;
        let start = sample.bounds(sample.x, cx).center();
        let moved = point(px(30.), px(20.));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(start + moved, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(start + moved, MouseButton::Left, Modifiers::none());
        assert_eq!(sample.bounds(sample.a, cx).origin, before + moved);
        assert!(sample.events.borrow().is_empty());
    }

    #[gpui::test]
    fn 指したノードが見える(cx: &mut TestAppContext) {
        let (sample, cx) = open(NodeSizing::default(), cx);
        // 収まっているときは動かない
        let before = sample.bounds(sample.z, cx);
        sample.view.update(cx, |view, cx| view.reveal(sample.z, cx));
        cx.run_until_parked();
        assert_eq!(sample.bounds(sample.z, cx), before);
        // 収まらないときは、ノードが余白を残して見える
        cx.simulate_resize(size(px(200.), px(150.)));
        for id in [sample.z, sample.x] {
            sample.view.update(cx, |view, cx| view.reveal(id, cx));
            for _ in 0..100 {
                sample.frame(cx);
            }
            let area = sample.view.read_with(cx, |view, _| view.bounds);
            let node = sample.bounds(id, cx);
            assert_eq!(node.intersect(&area), node);
        }
    }

    #[gpui::test]
    fn 指したノードのつながりを強調する(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let center = sample.bounds(sample.a, cx).center();
        cx.simulate_mouse_move(center, None, Modifiers::none());
        let emphasized =
            |cx: &mut VisualTestContext| sample.view.read_with(cx, |view, _| view.emphasized());
        assert_eq!(emphasized(cx), Some(sample.a));
        // つながりがなければ、強調しない
        sample.view.update(cx, |view, cx| {
            view.update_tree(|tree| *tree = tree.unlinked([sample.a, sample.b]), cx);
        });
        assert_eq!(emphasized(cx), None);
    }

    #[gpui::test]
    fn 開いたノードの位置から_新しいノードが広がる(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let from = sample.bounds(sample.b, cx).center();
        let new = sample.view.update(cx, |view, cx| {
            view.emerge_from(sample.b, cx);
            view.reset_pan(cx);
            view.update_tree(
                |tree| {
                    tree.remove(sample.b);
                    tree.insert_child(sample.a, size(px(50.), px(20.))).unwrap()
                },
                cx,
            )
        });
        cx.run_until_parked();
        let start = sample.bounds(new, cx).center();
        assert!((start - from).magnitude() < 1., "{start:?} {from:?}");
        for _ in 0..100 {
            sample.frame(cx);
        }
        assert!((sample.bounds(new, cx).center() - from).magnitude() > 20.);
    }

    #[gpui::test]
    fn 参考の線は_配置を変えず_ノードの端を結ぶ(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let ids = [sample.a, sample.b, sample.x, sample.y, sample.z];
        let before = ids.map(|id| sample.bounds(id, cx));
        sample.view.update(cx, |view, cx| {
            // 逆向き・同じ段・いまのツリーにないノード
            let references = vec![(sample.z, sample.a), (sample.x, sample.z)];
            view.set_references([references, vec![(sample.a, NodeId(99))]].concat(), cx);
        });
        cx.run_until_parked();
        assert_eq!(ids.map(|id| sample.bounds(id, cx)), before);
        let [a, _, x, _, z] = before;
        sample.view.read_with(cx, |view, _| {
            let ends = |from, to| {
                let [start, _, _, end] = view.reference_curve(from, to).unwrap();
                (view.to_window(start), view.to_window(end))
            };
            assert_eq!(
                ends(sample.z, sample.a),
                (a.bottom_center(), z.top_center())
            );
            let (start, end) = ends(sample.x, sample.z);
            assert_eq!((start, end), (x.bottom_center(), z.bottom_center()));
            assert!(view.reference_curve(sample.a, NodeId(99)).is_none());
        });
    }

    #[gpui::test]
    fn 何もない所をドラッグすると_全体が動く(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let before = sample.bounds(sample.a, cx).origin;
        let start = point(px(5.), px(5.));
        let moved = point(px(30.), px(20.));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(start + moved, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(start + moved, MouseButton::Left, Modifiers::none());
        assert_eq!(sample.bounds(sample.a, cx).origin, before + moved);
        assert_eq!(sample.view.read_with(cx, |view, _| view.tree().len()), 5);
    }

    #[gpui::test]
    fn 枠を開いても_押したものは動かず_中身は枠から広がる(
        cx: &mut TestAppContext,
    ) {
        let (sample, cx) = open(auto(), cx);
        let (a, b, x) = (sample.a, sample.b, sample.x);
        let before = sample.bounds(b, cx);
        let new = sample.view.update(cx, |view, cx| {
            let ids = view.update_tree(
                |tree| [(); 3].map(|()| tree.insert_root(size(px(100.), px(40.)))),
                cx,
            );
            view.set_frames(ids.map(|id| (id, b)).into(), cx);
            view.keep_still(b, cx);
            ids
        });
        cx.run_until_parked();
        // 開いた直後は、枠も中身も、押したものの所にある
        assert_eq!(sample.bounds(b, cx).origin, before.origin);
        assert_eq!(sample.bounds(new[0], cx).center(), before.center());
        for _ in 0..90 {
            sample.frame(cx);
        }
        let after = sample.bounds(b, cx);
        assert!((after.origin.x - before.origin.x).abs() < px(0.5));
        assert!((after.origin.y - before.origin.y).abs() < px(0.5));
        for id in new {
            assert!(sample.bounds(id, cx).origin.y >= after.bottom());
        }
        // 閉じても、残ったノードは残る
        sample.view.update(cx, |view, cx| {
            view.update_tree(|tree| new.map(|id| tree.remove(id)), cx);
            view.set_frames(HashMap::new(), cx);
        });
        for _ in 0..90 {
            sample.frame(cx);
        }
        assert!(sample.bounds(x, cx).origin.y > sample.bounds(a, cx).origin.y);
    }

    #[gpui::test]
    fn ホイールで縮めても_指している所は動かない(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let before = sample.bounds(sample.x, cx);
        cx.simulate_event(ScrollEvent {
            position: before.origin,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100.))),
            modifiers: Modifiers::control(),
            ..Default::default()
        });
        let after = sample.bounds(sample.x, cx);
        let zoom = sample.view.read_with(cx, |view, _| view.zoom());
        assert!((0.7..0.8).contains(&zoom));
        assert!((after.origin.x - before.origin.x).abs() < px(0.5));
        assert!((after.origin.y - before.origin.y).abs() < px(0.5));
        assert!((after.size.width - before.size.width * zoom).abs() < px(0.5));

        sample.view.update(cx, |view, cx| view.set_zoom(3., cx));
        sample.view.update(cx, |view, cx| view.zoom_to_fit(cx));
        cx.run_until_parked();
        let window = sample.view.read_with(cx, |view, _| view.bounds);
        for id in [sample.a, sample.b, sample.x, sample.y, sample.z] {
            let bounds = sample.bounds(id, cx);
            assert!(window.contains(&bounds.origin) && window.contains(&bounds.bottom_right()));
        }
    }

    #[gpui::test]
    fn 枠があるときは_置き直さない(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let (a, b, z) = (sample.a, sample.b, sample.z);
        sample.view.update(cx, |view, cx| {
            view.set_frames(HashMap::from([(z, b)]), cx);
        });
        cx.run_until_parked();
        let end = sample.drag(sample.x, z, 0.5, Modifiers::default(), cx);
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        assert_eq!(sample.children(a, cx), [sample.x, sample.y]);
        assert!(sample.events.borrow().is_empty());
    }

    #[gpui::test]
    fn つながる相手を_親と子に分ける(cx: &mut TestAppContext) {
        let (sample, cx) = open(auto(), cx);
        let (a, b, x, y, z) = (sample.a, sample.b, sample.x, sample.y, sample.z);
        sample.view.update(cx, |view, cx| {
            view.update_tree(|tree| tree.link(x, z).unwrap(), cx);
            let look = |flow| EdgeLook {
                flow,
                ..EdgeLook::default()
            };
            let looks = [
                ((b, z), look(EdgeFlow::Backward)),
                ((a, y), look(EdgeFlow::Both)),
            ];
            view.set_edge_looks(looks.into(), cx);
        });
        cx.run_until_parked();
        sample.view.read_with(cx, |view, _| {
            use Relation::{Both, Child, Parent};
            assert_eq!(view.relatives(x), [(a, Parent), (z, Child)].into());
            // 束ねた線では、図の上の親子と逆のものを、逆に数える
            assert_eq!(view.relatives(z), [(x, Parent), (b, Child)].into());
            assert_eq!(view.relatives(a), [(x, Child), (y, Both)].into());

            // 逆のものだけ、付く位置が真ん中からずれる
            let shift = |parent, child| {
                let edges = &view.layout.edges;
                let edge = edges
                    .iter()
                    .find(|e| (e.parent, e.child) == (parent, child));
                let mut points = view.edge_points(edge.unwrap()).unwrap();
                points.next().unwrap().x - view.motion.node(parent).unwrap().x
            };
            assert!(shift(a, x).abs() < 0.1);
            assert!((shift(b, z) - 180. * AGAINST_SHIFT).abs() < 0.1);
        });

        // 枠の中どうしの線は、枠の親でも子でもない
        sample.view.update(cx, |view, cx| {
            view.set_frames([(x, y), (z, y)].into(), cx);
        });
        cx.run_until_parked();
        sample.view.read_with(cx, |view, _| {
            let relatives = view.relatives(y);
            assert_eq!(relatives.len(), 2);
            assert!(relatives.contains_key(&a) && relatives.contains_key(&b));
        });
    }

    #[gpui::test]
    fn 止まっているときに探した線とノードは_すべて調べたのと同じ(
        cx: &mut TestAppContext,
    ) {
        let (sample, cx) = open(auto(), cx);
        sample.view.update(cx, |view, cx| {
            view.update_tree(
                |tree| {
                    let ids: Vec<NodeId> = (0..300)
                        .map(|_| tree.insert_root(size(px(80.), px(30.))))
                        .collect();
                    let links: Vec<_> = (0..500)
                        .map(|i| (ids[i * 7 % 300], ids[(i * 13 + 5) % 300]))
                        .collect();
                    tree.link_all(&links, crate::OnCycle::Skip).unwrap();
                },
                cx,
            );
        });
        for _ in 0..120 {
            sample.frame(cx);
        }
        for zoom in [1., 0.3, 0.05] {
            sample.view.update(cx, |view, cx| view.set_zoom(zoom, cx));
            for step in 0..6 {
                cx.simulate_event(ScrollEvent {
                    position: point(px(300.), px(200.)),
                    delta: gpui::ScrollDelta::Pixels(point(px(-150.), px(-60. * step as f32))),
                    ..Default::default()
                });
                sample.view.update(cx, |view, _| {
                    let look = |view: &TreeView<_>| {
                        let edges = view.visible_edges().into_iter();
                        // 索引は、曲がり角の内側を通るだけの線を省く
                        let edges = edges.filter(|edge| {
                            let points: Vec<Vec2> = view.edge_points(edge).unwrap().collect();
                            points.windows(2).any(|pair| view.in_sight(pair))
                        });
                        let edges: Vec<_> = edges.map(|edge| (edge.parent, edge.child)).collect();
                        let nodes = view.nodes_near(view.sight()).into_iter();
                        let nodes: Vec<_> = nodes
                            .filter(|id| view.visible_bounds(*id).is_some())
                            .collect();
                        (edges, nodes)
                    };
                    let found = look(view);
                    let (edges, nodes) = (view.edge_index.take(), view.node_index.take());
                    assert!(edges.is_some() && nodes.is_some());
                    assert_eq!(found, look(view));
                    (view.edge_index, view.node_index) = (edges, nodes);
                });
            }
        }
    }
}
