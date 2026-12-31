//! 親も子も複数持てる、順序つきのツリーを表示する GPUI のライブラリ。
//!
//! - [`Tree`] … ノードとつながり。子の並び順と、根の並び順を持つ
//! - [`TreeView`] … ツリーを表示し、ドラッグ＆ドロップで並べ替える GPUI のビュー
//! - [`layout`] … 画面に依存しない、ノードの配置の計算
//!
//! 使い方は `examples/basic.rs` を参照。

mod drop;
mod infer;
mod layout;
mod motion;
mod tree;
mod view;

pub use layout::{Direction, EdgePath, Layout, LayoutOptions, Rect, Vec2, layout};
pub use tree::{DropMode, LinkKind, NodeId, Placement, Tree, TreeError};
pub use view::{EdgeLook, NodeSizing, NodeState, TreeEvent, TreeStyle, TreeView};
