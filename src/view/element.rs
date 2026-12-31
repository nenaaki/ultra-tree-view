//! ノードを測って置き、描く順を決める要素。

use std::collections::HashMap;

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, CursorStyle, DispatchPhase, Element,
    ElementId, Entity, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollEvent, Style, Window,
    fill, px, quad, relative, transparent_black,
};

use super::paint::{
    paint_cycle, paint_edges, paint_frames, paint_hint, paint_label, paint_references,
    paint_relative,
};
use super::{Gesture, HEADER_ZOOM, NodeSizing, TreeView};
use crate::layout::Vec2;
use crate::tree::NodeId;

/// 線に添える文字を出す、いちばん小さい拡大率
const LABEL_ZOOM: f32 = 0.6;

/// ノードを測って置き、線と目印を描く要素
pub(super) struct TreeElement<T: 'static> {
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
    pub(super) fn new(view: Entity<TreeView<T>>, dragged: Option<NodeId>) -> Self {
        Self {
            view,
            cards: Vec::new(),
            plain: Vec::new(),
            dragged,
        }
    }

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
