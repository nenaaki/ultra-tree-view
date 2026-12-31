//! 基本のデモ。`cargo run --example basic`

use gpui::{
    AnyElement, App, Bounds, Context, Entity, SharedString, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use ultra_tree_view::{
    Direction, DropMode, LayoutOptions, NodeId, NodeSizing, NodeState, Tree, TreeEvent, TreeView,
};

/// ノードの中身
struct Item {
    title: SharedString,
    note: SharedString,
}

fn item(title: &'static str, note: &'static str) -> Item {
    Item {
        title: title.into(),
        note: note.into(),
    }
}

const FIXED: NodeSizing = NodeSizing::Fixed(size(px(150.), px(56.)));
const AUTO: NodeSizing = NodeSizing::Auto {
    min_width: px(80.),
    max_width: px(220.),
};

struct Demo {
    tree: Entity<TreeView<Item>>,
    fixed: bool,
    message: SharedString,
    _events: Subscription,
}

impl Demo {
    fn new(cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeView::new(sample(), card, cx).sizing(AUTO));
        let events = cx.subscribe(&tree, |demo, tree, event, cx| {
            let tree = tree.read(cx).tree();
            let name = |id: NodeId| tree.get(id).map_or("?".into(), |item| item.title.clone());
            demo.message = match event {
                TreeEvent::Clicked(id) => format!("「{}」をクリックしました", name(*id)),
                TreeEvent::Moved {
                    id,
                    placement,
                    mode,
                } => {
                    let parent = placement.parent.map_or("いちばん上の段".into(), name);
                    let verb = match mode {
                        DropMode::Move => "移しました",
                        DropMode::Link => "つなぎました",
                    };
                    format!("「{}」を「{parent}」に{verb}", name(*id))
                }
            }
            .into();
            cx.notify();
        });
        Self {
            tree,
            fixed: false,
            message: "ノードをドラッグ: 真ん中で子に、端で前後に入る（Ctrl で親を増やす）".into(),
            _events: events,
        }
    }

    fn toggle_size(&mut self, cx: &mut Context<Self>) {
        self.fixed = !self.fixed;
        let sizing = if self.fixed { FIXED } else { AUTO };
        self.tree.update(cx, |tree, cx| tree.set_sizing(sizing, cx));
        cx.notify();
    }

    fn toggle_direction(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| {
            let options = tree.layout_options();
            let direction = match options.direction {
                Direction::TopDown => Direction::LeftRight,
                Direction::LeftRight => Direction::TopDown,
            };
            tree.reset_pan(cx);
            tree.set_options(
                LayoutOptions {
                    direction,
                    ..options
                },
                cx,
            );
        });
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(0x5865f2))
                .hover(|style| style.bg(rgb(0x4752c4)))
                .cursor_pointer()
                .child(label)
        };
        let size_label = if self.fixed {
            "サイズ: 固定"
        } else {
            "サイズ: 自由"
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
                    .bg(rgb(0x1e1f22))
                    .child(
                        button("size", size_label)
                            .on_click(cx.listener(|demo, _, _, cx| demo.toggle_size(cx))),
                    )
                    .child(
                        button("direction", "向きを変える")
                            .on_click(cx.listener(|demo, _, _, cx| demo.toggle_direction(cx))),
                    )
                    .child(self.message.clone()),
            )
            .child(div().flex_1().min_h_0().child(self.tree.clone()))
    }
}

/// ノード 1 つの見た目
fn card(state: NodeState<Item>, _: &mut Window, _: &mut App) -> AnyElement {
    div()
        .size_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(0x5865f2))
        .bg(rgb(if state.dragging { 0x404249 } else { 0x313338 }))
        .child(state.value.title.clone())
        .when(!state.value.note.is_empty(), |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(rgb(0xb5bac1))
                    .child(state.value.note.clone()),
            )
        })
        .into_any_element()
}

fn sample() -> Tree<Item> {
    build().expect("見本のつながりは循環しない")
}

fn build() -> Result<Tree<Item>, ultra_tree_view::TreeError> {
    let mut tree = Tree::new();
    let product = tree.insert_root(item("製品", "根はいくつでも置ける"));
    let research = tree.insert_root(item("研究", ""));
    let screen = tree.insert_child(product, item("画面", "見た目と操作"))?;
    let engine = tree.insert_child(product, item("描画エンジン", "製品と研究の両方の子"))?;
    tree.link(research, engine)?;
    let paper = tree.insert_child(research, item("論文", ""))?;
    tree.insert_child(screen, item("ボタン", ""))?;
    let animation = tree.insert_child(
        screen,
        item(
            "アニメーション",
            "画面・描画エンジン・論文の 3 つを親に持つノード。長い説明は折り返す",
        ),
    )?;
    tree.link(engine, animation)?;
    tree.link(paper, animation)?;
    tree.insert_child(engine, item("シェーダー", ""))?;
    let survey = tree.insert_child(paper, item("調査", ""))?;
    let report = tree.insert_child(survey, item("報告書", "段をまたぐ線は、間のノードをよける"))?;
    tree.link(research, report)?;
    // 循環を閉じるつながりは、赤い点線になる
    tree.connect(report, research)?;
    tree.connect(animation, screen)?;
    tree.connect(survey, survey)?;
    Ok(tree)
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1000.), px(640.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("ultra-tree-view".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| cx.new(Demo::new)).detach();
        cx.activate(true);
    });
}
