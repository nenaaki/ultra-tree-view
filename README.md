# ultra-tree-view

親も子も複数持てる、順序つきのツリーを表示する Windows 用の Rust ライブラリです。描画には [GPUI](https://gpui.rs) 0.3.0 を使います。依存関係のように、1 つのものが複数の親を持つ構造を見せるのに向いています。

## 動かす

```powershell
cargo run --example basic
cargo run --example frames # 枠の開閉と、拡大・縮小
```

### ビルドに必要なもの

`x86_64-pc-windows-gnu` で確かめています。

| もの | 何のために要るか |
|---|---|
| Rust 1.100（`rust-toolchain.toml` で固定） | gpui 0.3.0 が、Rust 1.97 では未安定の機能を使うため |
| [WinLibs](https://winlibs.com)（MinGW-w64 の gcc 一式） | リンクと、gpui のマニフェストの埋め込み（`windres`） |
| Windows SDK（デスクトップ C++ x64） | gpui がシェーダーを `fxc.exe` でコンパイルするため |

## 組み込む

```toml
[dependencies]
ultra-tree-view = { git = "https://github.com/nenaaki/ultra-tree-view" }
gpui = { version = "0.3.0", default-features = false }
gpui_platform = "0.3.0" # ウィンドウを開くアプリの側で使う
```

## 使い方

```rust
let mut tree = Tree::new();
let a = tree.insert_root("A");
let b = tree.insert_root("B");
let x = tree.insert_child(a, "X")?;
tree.link(b, x)?; // X の親は A と B
tree.connect(x, a)?; // 循環するので、赤い点線になる

let view = cx.new(|cx| {
    TreeView::new(tree, |node, _, _| div().p_2().child(*node.value).into_any_element(), cx)
        .sizing(NodeSizing::Fixed(size(px(150.), px(56.))))
});
```

| `NodeSizing` | 大きさ |
|---|---|
| `Fixed(size)` | すべて同じ。はみ出した中身は切り取る |
| `Auto { min_width, max_width }`（既定） | 中身に合わせて、ノードごとに決まる。測るため毎回すべてのノードを作るので、多いときは `Fixed` が速い |

`TreeView::set_edge_looks` は、線ごとの太さ・色・添える文字を決めます。いくつものつながりを 1 本に束ねるときは、`EdgeLook::flow` に向きを入れると、親と子の色分けと、線の付く位置に使います。`TreeView::emerge_from` は、新しいノードが指定したノードの位置から広がるように見せます。`LayoutOptions::wrap_isolated` は、つながりのないノードを図の後ろに折り返して並べます。

`TreeView::set_references` は、親子とは別の参考のつながりを、向きのない薄い線で重ねます。配置には影響しません。

### 枠

`TreeView::set_frames` は、ノードを枠に入れます。枠もツリーのノードで、入れ子にできます。枠のノードは見出しになり、左上に置かれます。

- どの枠を開くかは、使う側が決めます。閉じた枠の中身はツリーに入れず、開いたら `update_tree` で足して `set_frames` に渡します（`examples/frames.rs`）。`keep_still` を呼ぶと、押した見出しが画面の上で動きません
- 枠どうしが互いにつながるときは、本数の多い向きに並べます。逆向きの線は、実線なら破線にします（`EdgeLook::reversed` で変えられます）
- 枠があるときは、ドラッグで置き直せません

### 拡大・縮小

`set_zoom` と `zoom_to_fit` で変えます。ノードの中身のうち、`text_sm` や `p_2` のように `rem` で決めた大きさは自動で変わります。`px` で決めた大きさには `NodeState::zoom` を掛けてください。縮めたときは中身を描かず、色の四角（`TreeView::plain_color`）と枠の見出しだけにします。

伸びる向き（上から下・左から右）と間隔は `LayoutOptions`、線の色などは `TreeStyle` で変えます。置き直しとクリックは `TreeEvent` で知らせます。

## 操作

| 操作 | 結果 |
|---|---|
| ノードの真ん中に落とす | その子の最後に入る |
| ノードの端や隣に落とす | その前後に入る |
| Ctrl を押しながら落とす | いまの親を残し、親を増やす |
| ノードを指す | つながる線だけを濃く見せ、線と相手を親（橙）と子（水色）で色分けする |
| Esc | ドラッグをやめる |
| 何もない所をドラッグ・ホイール | 表示する場所を動かす |
| Ctrl を押しながらホイール | 指している所を中心に、拡大・縮小する |

Ctrl なしで別の親へ落とすと、**いまの親はすべて外れます**。同じ親の中での並べ替えなら、ほかの親は残ります。

## 並び順

- 親ごとの子の並びを必ず守って配置します。線の交差を減らすために並びを変えることはしません
- 親どうしで並びが食い違うときは、先に並ぶ親に合わせます

## 循環

循環を閉じるつながりは、親子にも段の計算にも入れず、参照先へ向かう**赤い点線の矢印**で重ねて描きます（色は `TreeStyle::cycle_color`）。

- `Tree::from_links` は、つながりの一覧からまとめて作ります。循環では、次の順で上位を**推定**します
  1. 根からたどって先に着くほう
  2. 循環の外から参照される数が多いほう
  3. 参照している数が多いほう
  4. 先に渡したほう
- 根のない循環では、参照している数がいちばん多いものを根の代わりにします
- `Tree::link_all` は、あるツリーにつながりをまとめて足します。結果は 1 本ずつ `link` するのと同じで、本数が多いときはずっと速くなります。循環するものの扱いは `OnCycle` で選びます
- `Tree::connect` は 1 本ずつつなぎます。推定はせず、先につないだほうを親子とします
- 推定が違うときは、`Tree::promote` で上位と下位を入れ替えます
- 移動や削除で循環でなくなった点線は、ふつうの親子の線に変わります

## まだないもの

- 画面から循環の上位と下位を入れ替える操作（いまは `Tree::promote` だけ）
- 元に戻す
- 枠があるときの置き直し

## 構成

| ファイル | 中身 |
|---|---|
| `src/tree.rs` | ノードとつながり |
| `src/infer.rs` | 循環の上位の推定 |
| `src/layout.rs` | 配置の計算（画面に依存しない） |
| `src/order.rs` | 循環しないかを素早く確かめる並び |
| `src/hash.rs` | ノードの番号をキーにする速い表 |
| `src/index.rs` | 見えるものを位置から探す索引 |
| `src/drop.rs` | 落とす場所の判定 |
| `src/motion.rs` | アニメーション |
| `src/view.rs` | GPUI のビュー（公開する操作と、画面での位置） |
| `src/view/input.rs` | マウスとキーの操作 |
| `src/view/element.rs` | ノードを測って置き、描く順を決める要素 |
| `src/view/paint.rs` | 線・枠・目印を描く |
| `examples/basic.rs` | デモ |
| `examples/frames.rs` | 枠のデモと、大きな図の速さの計測（`-- 50000 150000 --measure`） |

## ライセンス

MIT — [LICENSE](LICENSE) を参照。
