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
    div, point, prelude::*, px, quad, relative, rgb, rgba, size, transparent_black,
};

use crate::drop::{DropTarget, Hint, drop_target};
use crate::layout::{EdgePath, Layout, LayoutOptions, Rect, Vec2, layout};
use crate::motion::Motion;
use crate::tree::{DropMode, NodeId, Placement, Tree};

/// 押してからこれだけ動いたら、ドラッグとみなす
const DRAG_START: f32 = 4.;
/// 動かしても、ツリーがこれだけは画面に残る
const KEEP_VISIBLE: f32 = 48.;
/// 参考の線を、1 度にまとめて描く数
const REFERENCE_BATCH: usize = 64;
/// 循環の矢印の大きさ
const CYCLE_ARROW: f32 = 9.;
/// 強調する線があるとき、ほかの線はこの濃さにする
const DIMMED: f32 = 0.2;
/// 線に添える文字の大きさと、行の高さ
const LABEL_SIZE: Pixels = px(12.);
const LABEL_HEIGHT: Pixels = px(16.);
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
}

impl Default for TreeStyle {
    fn default() -> Self {
        Self {
            edge_color: rgb(0x80848e).into(),
            edge_width: px(1.5),
            cycle_color: rgb(0xed4245).into(),
            reference_color: rgba(0x00c2b84d).into(),
            reference_width: px(1.),
            label_color: rgb(0xffffff).into(),
            label_background: rgb(0x1e1f22).into(),
            accent: rgb(0x00a8fc).into(),
            padding: px(32.),
        }
    }
}

/// 線 1 本ごとの見た目。`None` のところは [`TreeStyle`] に従う
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EdgeLook {
    pub color: Option<Hsla>,
    pub width: Option<Pixels>,
    /// 親子の線を破線にする（循環の線は、いつも点線）
    pub dashed: bool,
    /// 線の途中に添える、短い文字
    pub label: Option<SharedString>,
}

/// ノードを描くときに渡すもの
pub struct NodeState<'a, T> {
    pub id: NodeId,
    pub value: &'a T,
    /// ドラッグされている
    pub dragging: bool,
    /// いま落とすと、このノードの子になる
    pub drop_parent: bool,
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

/// 次に配置したとき、どこを見せるか
#[derive(Debug, Clone, Copy)]
enum Show {
    Start,
    Node(NodeId),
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
pub struct TreeView<T: 'static> {
    tree: Tree<T>,
    render_node: RenderNode<T>,
    sizing: NodeSizing,
    options: LayoutOptions,
    style: TreeStyle,
    draggable: bool,
    references: Vec<(NodeId, NodeId)>,
    looks: HashMap<(NodeId, NodeId), EdgeLook>,
    focus: FocusHandle,

    layout: Layout,
    sizes: HashMap<NodeId, Vec2>,
    /// 構造か並べ方が変わり、配置を計算し直す必要がある
    dirty: bool,
    motion: Motion,
    animating: bool,
    bounds: Bounds<Pixels>,
    /// 利用者が動かした量
    pan: Vec2,
    show: Option<Show>,
    /// 次に現れるノードの出どころ
    emerge: Option<NodeId>,
    hovered: Option<NodeId>,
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
            focus: cx.focus_handle(),
            layout: Layout::default(),
            sizes: HashMap::new(),
            dirty: true,
            motion: Motion::default(),
            animating: false,
            bounds: Bounds::default(),
            pan: Vec2::default(),
            show: None,
            emerge: None,
            hovered: None,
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

    /// ノードをドラッグで置き直せるか（既定は `true`）。
    /// `false` なら、ノードの上をドラッグしても、表示する場所が動く
    pub fn draggable(mut self, draggable: bool) -> Self {
        self.draggable = draggable;
        self
    }

    /// 親子とは別の、参考のつながりを薄い線で重ねる。段や並びには影響せず、向きも示さない。
    /// ツリーにないノードへの線は描かないので、`update_tree` で一部だけを出すときも渡し直さなくてよい
    pub fn set_references(&mut self, references: Vec<(NodeId, NodeId)>, cx: &mut Context<Self>) {
        self.references = references;
        cx.notify();
    }

    /// 線（参照元, 参照先）ごとの見た目を決める。循環の点線にも効く。前に決めたものは消える
    pub fn set_edge_looks(
        &mut self,
        looks: HashMap<(NodeId, NodeId), EdgeLook>,
        cx: &mut Context<Self>,
    ) {
        self.looks = looks;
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

    /// 表示する場所を、最初の位置に戻す
    pub fn reset_pan(&mut self, cx: &mut Context<Self>) {
        self.show = Some(Show::Start);
        cx.notify();
    }

    /// 配置の (0, 0) を置く、ビューの中の位置（`pan` は含まない）。
    /// 並びの向きは真ん中に、段の向きは端にそろえる。並びの向きに収まらないときは、先頭から見せる
    fn base(&self, viewport: Size<Pixels>) -> Vec2 {
        let direction = self.options.direction;
        let viewport = direction.swap(Vec2::new(viewport.width.into(), viewport.height.into()));
        let content = direction.swap(self.layout.size);
        direction.swap(Vec2::new(
            ((viewport.x - content.x) / 2.).max(self.style.padding.into()),
            self.style.padding.into(),
        ))
    }

    /// ビューの中の位置を、ウィンドウの座標にする
    fn to_window(&self, v: Vec2) -> Point<Pixels> {
        self.bounds.origin + point(px(v.x + self.pan.x), px(v.y + self.pan.y))
    }

    fn to_bounds(&self, rect: Rect) -> Bounds<Pixels> {
        Bounds {
            origin: self.to_window(rect.origin),
            size: size(px(rect.size.x), px(rect.size.y)),
        }
    }

    fn to_view(&self, p: Point<Pixels>) -> Vec2 {
        let p = p - self.bounds.origin;
        Vec2::new(p.x.into(), p.y.into()) - self.pan
    }

    /// 描く直前に、測った大きさをもとに配置し直し、動きを進める
    fn arrange(&mut self, sizes: HashMap<NodeId, Vec2>, bounds: Bounds<Pixels>, now: Instant) {
        let first = self.sizes.is_empty();
        let resized = bounds.size != self.bounds.size;
        if resized && !first {
            // ウィンドウの大きさが変わっただけのときは、ついてくるように見せず、すぐに合わせる
            let delta = self.base(bounds.size) - self.base(self.bounds.size);
            self.motion.shift(delta);
        }
        self.bounds = bounds;

        if self.dirty || sizes != self.sizes {
            self.layout = layout(&self.tree, |id| sizes[&id], &self.options);
            self.sizes = sizes;
            self.dirty = false;
            let base = self.base(bounds.size);
            let targets = self
                .layout
                .nodes
                .iter()
                .map(|(id, rect)| (*id, rect.center() + base))
                .collect();
            let (tree, emerge) = (&self.tree, self.emerge.take());
            self.motion.aim_nodes(&targets, |id| {
                emerge.or_else(|| tree.parents(id).first().copied())
            });
            // 両端はノードについていくので、途中だけを動かす
            let bends = self.layout.edges.iter().map(|edge| {
                let inner = &edge.points[2..edge.points.len() - 2];
                (
                    (edge.parent, edge.child),
                    inner.iter().map(|p| *p + base).collect(),
                )
            });
            self.motion.aim_bends(bends.collect());
        }
        let old_pan = self.pan;
        let show = self.show.take();
        if let Some(Show::Start) = show {
            self.pan = Vec2::default();
        }
        if let Some(Show::Node(id)) = show
            && let Some(rect) = self.layout.nodes.get(&id)
        {
            let base = self.base(bounds.size);
            let center = rect.center() + base;
            let padding = f32::from(self.style.padding);
            // 真ん中に寄せるが、ツリーの外の余白が余計に見えるほどは動かさない
            let pan = |center: f32, base: f32, content: f32, viewport: Pixels| {
                let viewport = f32::from(viewport);
                let (low, high) = (viewport - padding - base - content, padding - base);
                if low < high {
                    (viewport / 2. - center).clamp(low, high)
                } else {
                    0.
                }
            };
            let content = self.layout.size;
            self.pan = Vec2::new(
                pan(center.x, base.x, content.x, bounds.size.width),
                pan(center.y, base.y, content.y, bounds.size.height),
            );
        }
        self.clamp_pan();
        if show.is_some() && !first {
            // 見える位置を保ち、そこから新しい位置へ動かす
            self.motion.displace(old_pan - self.pan);
        }
        self.animating = self.motion.step(now);
    }

    fn clamp_pan(&mut self) {
        let base = self.base(self.bounds.size);
        let clamp = |pan: f32, base: f32, content: f32, viewport: Pixels| {
            let low = KEEP_VISIBLE - base - content;
            let high = f32::from(viewport) - KEEP_VISIBLE - base;
            pan.clamp(low.min(0.), high.max(0.))
        };
        let (content, viewport) = (self.layout.size, self.bounds.size);
        self.pan = Vec2::new(
            clamp(self.pan.x, base.x, content.x, viewport.width),
            clamp(self.pan.y, base.y, content.y, viewport.height),
        );
    }

    /// いまの線の形（ビューの中の位置）。両端は、動いている途中のノードにつける
    fn edge_points(&self, edge: &EdgePath) -> Option<Vec<Vec2>> {
        let offset = |id: NodeId| Some(self.motion.node(id)? - self.layout.nodes[&id].center());
        let (parent, child) = (offset(edge.parent)?, offset(edge.child)?);
        let (start, end) = (&edge.points[..2], &edge.points[edge.points.len() - 2..]);
        Some(
            start
                .iter()
                .map(|p| *p + parent)
                .chain(self.motion.bends(edge.parent, edge.child))
                .chain(end.iter().map(|p| *p + child))
                .collect(),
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

    /// 線の一部でも、ビューの中に見えそうか
    fn in_sight(&self, points: &[Vec2]) -> bool {
        let range = |pick: fn(&Vec2) -> f32| {
            points
                .iter()
                .map(pick)
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), v| {
                    (low.min(v), high.max(v))
                })
        };
        let ((left, right), (top, bottom)) = (range(|p| p.x), range(|p| p.y));
        let (start, end) = (
            self.to_view(self.bounds.origin),
            self.to_view(self.bounds.bottom_right()),
        );
        right >= start.x && left <= end.x && bottom >= start.y && top <= end.y
    }

    fn node_at(&self, position: Point<Pixels>) -> Option<NodeId> {
        // 重なっているときは、後から描いた（上に見える）ほう
        self.tree.ids().filter(|id| self.hit(*id, position)).last()
    }

    fn hit(&self, id: NodeId, position: Point<Pixels>) -> bool {
        self.node_bounds(id)
            .is_some_and(|bounds| bounds.contains(&position))
    }

    /// 指しているノードに、つながる線があれば、そのノード
    fn emphasized(&self) -> Option<NodeId> {
        self.hovered.filter(|id| {
            let mut links = self.tree.cycle_links().iter().chain(&self.references);
            !self.tree.parents(*id).is_empty()
                || !self.tree.children(*id).is_empty()
                || links.any(|(a, b)| a == id || b == id)
        })
    }

    fn look(&self, from: NodeId, to: NodeId) -> EdgeLook {
        self.looks.get(&(from, to)).cloned().unwrap_or_default()
    }

    fn dragged(&self) -> Option<NodeId> {
        match self.gesture {
            Gesture::Dragging { id, .. } => Some(id),
            _ => None,
        }
    }

    /// ノードを描く要素を作る
    fn card(&self, id: NodeId, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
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
        };
        let content = (self.render_node)(state, window, cx);
        let frame = div()
            .id(ElementId::NamedInteger("ultra-tree-node".into(), id.0))
            .when(dragging, |frame| frame.opacity(0.85));
        let frame = match self.sizing {
            NodeSizing::Fixed(size) => frame.w(size.width).h(size.height).overflow_hidden(),
            NodeSizing::Auto {
                min_width,
                max_width,
            } => frame.min_w(min_width).max_w(max_width),
        };
        Some(frame.child(content).into_any_element())
    }

    /// ノードを描く位置（ウィンドウの座標）。ビューの外なら `None`
    fn visible_origin(&self, id: NodeId) -> Option<Point<Pixels>> {
        let center = if self.dragged() == Some(id) {
            self.dragged_center()
        } else {
            self.motion.node(id)
        }?;
        let bounds = self.to_bounds(Rect::from_center(center, *self.sizes.get(&id)?));
        bounds.intersects(&self.bounds).then_some(bounds.origin)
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
            self.to_view(cursor) - self.base(self.bounds.size),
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
                if !self.draggable {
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
                dragged: self.dragged(),
            })
    }
}

/// ノードを測って置き、線と目印を描く要素
struct TreeElement<T: 'static> {
    view: Entity<TreeView<T>>,
    cards: Vec<(NodeId, AnyElement)>,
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
        let space = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
        let now = cx.background_executor().now();
        let mut cards = self.view.update(cx, |view, cx| {
            let ids: Vec<NodeId> = view.tree.ids().collect();
            // 中身に合わせるときは、測るためにすべて作る。固定なら、見えるものだけを後で作る
            let mut measured = Vec::new();
            let sizes = match view.sizing {
                NodeSizing::Fixed(size) => {
                    let size = Vec2::new(size.width.into(), size.height.into());
                    ids.iter().map(|id| (*id, size)).collect()
                }
                NodeSizing::Auto { .. } => {
                    for id in &ids {
                        if let Some(mut card) = view.card(*id, window, cx) {
                            let size = card.layout_as_root(space, window, cx);
                            let size = Vec2::new(size.width.into(), size.height.into());
                            measured.push((*id, size, card));
                        }
                    }
                    measured.iter().map(|(id, size, _)| (*id, *size)).collect()
                }
            };
            view.arrange(sizes, bounds, now);
            if view.animating {
                window.request_animation_frame();
            }
            if matches!(view.sizing, NodeSizing::Auto { .. }) {
                return measured
                    .into_iter()
                    .filter_map(|(id, _, card)| Some((id, view.visible_origin(id)?, card)))
                    .collect();
            }
            let mut cards = Vec::new();
            for id in ids {
                if let Some(origin) = view.visible_origin(id)
                    && let Some(mut card) = view.card(id, window, cx)
                {
                    card.layout_as_root(space, window, cx);
                    cards.push((id, origin, card));
                }
            }
            cards
        });

        // ドラッグ中のノードは、ほかのノードの上に描く
        cards.sort_by_key(|(id, ..)| self.dragged == Some(*id));
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            for (id, origin, mut card) in cards {
                card.prepaint_at(origin, window, cx);
                self.cards.push((id, card));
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
            let emphasized = view.emphasized();
            let strong = |a: NodeId, b: NodeId| emphasized.is_none_or(|id| id == a || id == b);
            let mut labels = Vec::new();
            // 強調する線を、ほかの線の上に描く
            for pass in [false, true] {
                paint_references(view, |a, b| strong(a, b) == pass, pass, window);
                for edge in &view.layout.edges {
                    if strong(edge.parent, edge.child) == pass
                        && let Some(points) = view.edge_points(edge)
                        && view.in_sight(&points)
                    {
                        let look = view.look(edge.parent, edge.child);
                        paint_edge(view, &points, &look, pass, window);
                        if pass && let Some(label) = look.label {
                            labels.push((label_position(&points), label));
                        }
                    }
                }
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
                .partition(|(id, _)| self.dragged == Some(*id));
            for (_, card) in others {
                card.paint(window, cx);
            }
            // ノードの裏に隠れると、別のノードから出た線に見えるので、上に重ねる
            let view = self.view.read(cx);
            for &(from, to) in view.tree.cycle_links() {
                let (look, strong) = (view.look(from, to), strong(from, to));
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
            for (center, label) in labels {
                paint_label(center, label, color, background, window, cx);
            }
            for (_, card) in dragged {
                card.paint(window, cx);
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

/// 線を描く。点の間は、直線と曲線が交互に続く
fn paint_edge<T>(
    view: &TreeView<T>,
    points: &[Vec2],
    look: &EdgeLook,
    strong: bool,
    window: &mut Window,
) {
    let direction = view.options.direction;
    let mut path = PathBuilder::stroke(look.width.unwrap_or(view.style.edge_width));
    if look.dashed {
        path = path.dash_array(&[px(5.), px(4.)]);
    }
    path.move_to(view.to_window(points[0]));
    for (i, pair) in points.windows(2).enumerate() {
        let end = view.to_window(pair[1]);
        if i % 2 == 0 {
            path.line_to(end);
        } else {
            // 段の向きにまっすぐ出て、まっすぐ入る
            let (a, b) = (direction.swap(pair[0]), direction.swap(pair[1]));
            let middle = (a.y + b.y) / 2.;
            let control = |x: f32| view.to_window(direction.swap(Vec2::new(x, middle)));
            path.cubic_bezier_to(end, control(a.x), control(b.x));
        }
    }
    if let Ok(path) = path.build() {
        let color = look.color.unwrap_or(view.style.edge_color);
        window.paint_path(path, shade(color, strong));
    }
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
        .shape_line(label, LABEL_SIZE, &[run], None);
    let area = Bounds::centered_at(center, size(line.width() + px(8.), LABEL_HEIGHT));
    window.paint_quad(quad(
        area,
        LABEL_HEIGHT / 2.,
        background,
        px(0.),
        transparent_black(),
        BorderStyle::Solid,
    ));
    let origin = area.origin + point(px(4.), px(0.));
    // 文字を描けなくても、線は見えるので続ける
    let _ = line.paint(origin, LABEL_HEIGHT, TextAlign::Left, None, window, cx);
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
    for curves in curves.chunks(REFERENCE_BATCH) {
        let mut path = PathBuilder::stroke(view.style.reference_width);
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
    let width = look.width.unwrap_or(view.style.edge_width);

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
            let base = view.base(view.bounds.size);
            let (start, end) = (start + base, end + base);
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
}
