//! 枠をその場で開閉するデモ。大きな図の速さも測れる。
//!
//! - `cargo run --release --example frames`
//! - `cargo run --release --example frames -- 50000 150000 --measure`（5 万ノード・15 万本で 1 コマの間隔を測って終わる）

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, Hsla, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use ultra_tree_view::{
    Direction, LayoutOptions, NodeId, NodeSizing, NodeState, OnCycle, Tree, TreeEvent, TreeView,
};

/// 1 つの枠に入れるものの数
const FAN: usize = 20;

#[derive(Clone)]
struct Item {
    title: String,
    /// 中身があり、開ける
    is_box: bool,
    color: u32,
}

struct Demo {
    view: Entity<TreeView<Item>>,
    /// すべてのノード。つながりは、末端のノードの間だけ
    all: Tree<Item>,
    homes: HashMap<NodeId, NodeId>,
    links: Vec<(NodeId, NodeId)>,
    open: HashSet<NodeId>,
    boxes: Vec<NodeId>,
    _events: Subscription,
}

impl Demo {
    fn new(count: usize, link_count: usize, cx: &mut Context<Self>) -> Self {
        let mut all = Tree::new();
        let mut homes = HashMap::new();
        let mut boxes = Vec::new();
        let mut leaves: Vec<NodeId> = Vec::new();
        let mut random = 1_u64;
        let mut below = move |end: usize| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            (random % end as u64) as usize
        };
        const COLORS: [u32; 5] = [0x5865f2, 0x57f287, 0xf0b232, 0xeb459e, 0x00a8fc];
        let item = |title, is_box, color| Item {
            title,
            is_box,
            color,
        };
        for i in 0..count {
            if i % (FAN * FAN) == 0 {
                let color = COLORS[boxes.len() % COLORS.len()];
                boxes.push(all.insert_root(item(format!("箱 {}", boxes.len() + 1), true, color)));
            }
            if i % FAN == 0 {
                let outer = i / (FAN * FAN) * (FAN + 1);
                let color = all.get(boxes[outer]).map_or(0, |item| item.color);
                let inner = all.insert_root(item(format!("箱 {}", boxes.len() + 1), true, color));
                homes.insert(inner, boxes[outer]);
                boxes.push(inner);
            }
            if let Some(&home) = boxes.last() {
                let leaf = all.insert_root(item(format!("ノード {}", i + 1), false, 0x80848e));
                homes.insert(leaf, home);
                leaves.push(leaf);
            }
        }
        // 多くは同じ箱の中で、ときどき遠くとつながる
        let links = (0..link_count).filter_map(|_| {
            let a = below(count);
            let b = if below(6) == 0 {
                below(count)
            } else {
                a + 1 + below(FAN / 2)
            };
            (b < count && a != b).then(|| (leaves[a.min(b)], leaves[a.max(b)]))
        });
        let links = links.collect();
        let view = cx.new(|cx| {
            TreeView::new(Tree::new(), card, cx)
                .sizing(NodeSizing::Fixed(size(px(140.), px(40.))))
                .plain_color(|item| rgb(item.color).into())
                .options(LayoutOptions {
                    direction: Direction::LeftRight,
                    node_gap: 14.,
                    layer_gap: 48.,
                    wrap_isolated: true,
                    ..LayoutOptions::default()
                })
        });
        let events = cx.subscribe(&view, |demo, _, event, cx| {
            if let TreeEvent::Clicked(id) = *event
                && demo.boxes.contains(&id)
            {
                demo.toggle(id, cx);
            }
        });
        let mut demo = Self {
            view,
            all,
            homes,
            links,
            open: HashSet::new(),
            boxes,
            _events: events,
        };
        demo.show(cx);
        demo
    }

    /// 開いている箱に応じて、出すノードと線を決める
    fn show(&mut self, cx: &mut Context<Self>) {
        // 閉じている、いちばん外側の箱。なければ自分
        let shown = |id: NodeId| {
            let mut shown = id;
            let mut at = id;
            while let Some(&home) = self.homes.get(&at) {
                if !self.open.contains(&home) {
                    shown = home;
                }
                at = home;
            }
            shown
        };
        let ids: Vec<NodeId> = self.all.ids().filter(|id| shown(*id) == *id).collect();
        // 番号は `all` のものを使う
        let mut tree = self.all.unlinked(ids);
        let mut known = HashSet::new();
        let links = self.links.iter().map(|&(a, b)| (shown(a), shown(b)));
        let links =
            links.filter(|&(a, b)| a != b && !known.contains(&(b, a)) && known.insert((a, b)));
        let links: Vec<(NodeId, NodeId)> = links.collect();
        // ほかの箱を通って戻るときは、逆向きにつなぐ
        tree.link_all(&links, OnCycle::Reverse)
            .expect("図にあるノードをつなぐ");
        let homes = self.homes.iter().map(|(a, b)| (*a, *b));
        let homes = homes.filter(|(id, _)| tree.contains(*id)).collect();
        let colors = self.boxes.iter().filter_map(|id| {
            let color: Hsla = rgb(self.all.get(*id)?.color).into();
            Some((*id, color))
        });
        let colors = colors.collect();
        self.view.update(cx, |view, cx| {
            view.update_tree(|old| *old = tree, cx);
            view.set_frames(homes, cx);
            view.set_frame_colors(colors, cx);
        });
    }

    fn toggle(&mut self, id: NodeId, cx: &mut Context<Self>) {
        if !self.open.remove(&id) {
            self.open.insert(id);
        }
        self.show(cx);
        self.view.update(cx, |view, cx| view.keep_still(id, cx));
    }

    fn open_all(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open.clear();
        if open {
            self.open.extend(&self.boxes);
        }
        self.show(cx);
        self.view.update(cx, |view, cx| view.zoom_to_fit(cx));
    }
}

fn card(state: NodeState<Item>, _: &mut Window, _: &mut App) -> AnyElement {
    let item = state.value;
    let mark = match (item.is_box, state.is_frame) {
        (false, _) => "",
        (_, true) => "▾ ",
        _ => "▸ ",
    };
    div()
        .size_full()
        .px_2()
        .flex()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(rgb(item.color))
        .bg(rgb(0x313338))
        .child(div().truncate().child(format!("{mark}{}", item.title)))
        .into_any_element()
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(0x404249))
                .child(id)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x2b2d31))
            .text_color(rgb(0xffffff))
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .child(
                        button("全部開く")
                            .on_click(cx.listener(|demo, _, _, cx| demo.open_all(true, cx))),
                    )
                    .child(
                        button("全部閉じる")
                            .on_click(cx.listener(|demo, _, _, cx| demo.open_all(false, cx))),
                    )
                    .child(
                        button("全体を収める").on_click(cx.listener(|demo, _, _, cx| {
                            demo.view.update(cx, |view, cx| view.zoom_to_fit(cx));
                        })),
                    )
                    .child("箱を押すと開閉。Ctrl＋ホイールで拡大・縮小"),
            )
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}

/// 1 つの場面で測ること
struct Scene {
    name: &'static str,
    prepare: fn(&mut Demo, &mut Context<Demo>),
    zoom: Option<f32>,
}

const SCENES: [Scene; 6] = [
    Scene {
        name: "全部開き、縮めて全体を出す（動いている間）",
        prepare: |demo, cx| demo.open_all(true, cx),
        zoom: None,
    },
    Scene {
        name: "全体を出したまま描き直す",
        prepare: |_, _| {},
        zoom: None,
    },
    Scene {
        name: "半分の大きさ",
        prepare: |_, _| {},
        zoom: Some(0.5),
    },
    Scene {
        name: "元の大きさ",
        prepare: |_, _| {},
        zoom: Some(1.),
    },
    Scene {
        name: "元の大きさで、箱の線を濃く見せる",
        prepare: |demo, cx| {
            let id = demo.boxes.first().copied();
            demo.view.update(cx, |view, cx| view.highlight(id, cx));
        },
        zoom: None,
    },
    Scene {
        name: "元の大きさで、箱を 1 つ閉じる（動いている間）",
        prepare: |demo, cx| {
            if let Some(&id) = demo.boxes.get(1) {
                demo.toggle(id, cx);
            }
        },
        zoom: None,
    },
];

/// 場面ごとに `FRAMES` 回描き直し、間隔を出す
fn measure(
    demo: Entity<Demo>,
    scene: usize,
    mut times: Vec<Duration>,
    last: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    const FRAMES: usize = 60;
    let now = Instant::now();
    if times.is_empty() {
        let Some(scene) = SCENES.get(scene) else {
            return cx.quit();
        };
        demo.update(cx, |demo, cx| {
            (scene.prepare)(demo, cx);
            if let Some(zoom) = scene.zoom {
                demo.view.update(cx, |view, cx| view.set_zoom(zoom, cx));
            }
        });
    }
    times.push(now - last);
    let mut next = scene;
    if times.len() > FRAMES {
        // 最初の 1 回は、前の場面の間隔
        let mut sorted = times.split_off(1);
        let first = sorted[0];
        sorted.sort();
        println!(
            "{}: 最初の 1 コマ {} ms・中央 {:.1?}・遅いほうから 5% {:.1?}",
            SCENES[scene].name,
            first.as_millis(),
            sorted[sorted.len() / 2],
            sorted[sorted.len() * 95 / 100],
        );
        times = Vec::new();
        next += 1;
    }
    demo.update(cx, |demo, cx| demo.view.update(cx, |_, cx| cx.notify()));
    window.on_next_frame(move |window, cx| measure(demo, next, times, now, window, cx));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut numbers = args.iter().filter_map(|arg| arg.parse().ok());
    let count = numbers.next().unwrap_or(400);
    let link_count = numbers.next().unwrap_or(count);
    let measuring = args.iter().any(|arg| arg == "--measure");
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(760.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("ultra-tree-view: 枠".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            let demo = cx.new(|cx| Demo::new(count, link_count, cx));
            if measuring {
                let demo = demo.clone();
                window.on_next_frame(move |window, cx| {
                    measure(demo, 0, Vec::new(), Instant::now(), window, cx);
                });
            }
            demo
        })
        .detach();
        cx.activate(true);
    });
}
