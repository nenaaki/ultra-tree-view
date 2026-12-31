//! マウスとキーの操作。

use gpui::{
    Context, KeyDownEvent, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, Window, px,
};

use super::{Gesture, TreeEvent, TreeView};
use crate::drop::{DropTarget, drop_target};
use crate::layout::Vec2;
use crate::tree::{DropMode, NodeId};

/// 押してからこれだけ動いたら、ドラッグとみなす
const DRAG_START: f32 = 4.;
/// ホイールで 1 ピクセル動かしたときの、拡大率の変わる割合
const ZOOM_SPEED: f32 = 0.003;
/// ホイール 1 行分の移動
const WHEEL_LINE: Pixels = px(20.);

impl<T: 'static> TreeView<T> {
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

    pub(super) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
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

    pub(super) fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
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

    pub(super) fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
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

    pub(super) fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        cx: &mut Context<Self>,
    ) {
        if let Gesture::Dragging { ref mut mode, .. } = self.gesture {
            *mode = drop_mode(event.modifiers.control);
            self.refresh_target();
            cx.notify();
        }
    }

    /// マウスが動かずに状況が変わったとき、落とす場所を決め直す
    pub(super) fn refresh_target(&mut self) {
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

    pub(super) fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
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
