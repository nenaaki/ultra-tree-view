//! 線・枠・目印を描く。

use gpui::{
    App, BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, SharedString, TextAlign, Window,
    point, px, quad, size, transparent_black,
};

use super::{EdgeLook, Gesture, Relation, TreeView};
use crate::drop::Hint;
use crate::layout::{EdgePath, Rect, Vec2};
use crate::tree::NodeId;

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

/// 枠を、外側から描く
pub(super) fn paint_frames<T>(view: &TreeView<T>, window: &mut Window) {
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
pub(super) fn paint_relative<T>(
    view: &TreeView<T>,
    id: NodeId,
    relation: Relation,
    window: &mut Window,
) {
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
pub(super) fn paint_edges<T>(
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
pub(super) fn paint_label(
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
pub(super) fn paint_references<T>(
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
pub(super) fn paint_cycle<T>(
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
pub(super) fn paint_hint<T>(view: &TreeView<T>, window: &mut Window) {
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
