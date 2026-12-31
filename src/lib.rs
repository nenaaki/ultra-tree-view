//! 親も子も複数持てる、順序つきのツリーを表示する GPUI のライブラリ。
//!
//! - [`Tree`] … ノードとつながり。子の並び順と、根の並び順を持つ
//! - [`TreeView`] … ツリーを表示し、ドラッグ＆ドロップで並べ替える GPUI のビュー
//! - [`layout`] … 画面に依存しない、ノードの配置の計算。[`layout_framed`] は枠に入れて並べる
//!
//! 使い方は `examples/basic.rs` と、枠は `examples/frames.rs` を参照。

mod drop;
mod hash;
mod index;
mod infer;
mod layout;
mod motion;
mod order;
mod tree;
mod view;

pub use layout::{Direction, EdgePath, Layout, LayoutOptions, Rect, Vec2, layout, layout_framed};
pub use tree::{DropMode, LinkKind, NodeId, OnCycle, Placement, Tree, TreeError};
pub use view::{EdgeFlow, EdgeLook, NodeSizing, NodeState, TreeEvent, TreeStyle, TreeView};
