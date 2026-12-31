use super::*;
use gpui::{Entity, Modifiers, MouseButton, ScrollEvent, TestAppContext, VisualTestContext};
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
fn 落とすと並びが変わり_離した場所から滑らかに動く(cx: &mut TestAppContext) {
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
