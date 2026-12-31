//! ツリーの構造。ノードは親も子もいくつでも持てる。
//!
//! 循環を閉じるつながりは、親子とは別に持つ（[`Tree::cycle_links`]）。段や並びには影響しない。
//!
//! 親ごとに子の並び順を持ち、親のないノード（根）にも並び順がある。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use crate::infer::{groups, infer_parents};
use crate::order::Order;

/// ノードの番号。[`Tree`] が振り、消しても使い回さない
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub(crate) u64);

/// [`Tree::link_all`] で、つなぐと循環するものの扱い
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnCycle {
    /// つながない
    Skip,
    /// 逆向きの親子にする（必ず循環しない）。自分へのつながりは、つながない
    Reverse,
    /// 循環を閉じるつながり（[`Tree::cycle_links`]）にする
    Connect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeError {
    /// その番号のノードがない
    NotFound(NodeId),
    /// つなぐと循環する（自分自身や、自分の子孫の下には入れられない）
    Cycle,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "ノード {} がありません", id.0),
            Self::Cycle => write!(f, "つなぐと循環します"),
        }
    }
}

impl std::error::Error for TreeError {}

/// ノードを置く場所。`parent` が `None` なら根の並びの中
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub parent: Option<NodeId>,
    /// このノードの前に置く。`None` なら最後
    pub before: Option<NodeId>,
}

/// すでに別の親があるノードを、新しい親の下に置くときの扱い
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropMode {
    /// いまの親をすべて外して移す
    #[default]
    Move,
    /// いまの親を残し、親を増やす
    Link,
}

/// [`Tree::connect`] でつないだ結果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    /// 親子になった
    Parent,
    /// 親子にすると循環するので、循環のつながりになった
    Cycle,
}

#[derive(Debug, Clone)]
struct Node<T> {
    value: T,
    parents: Vec<NodeId>,
    children: Vec<NodeId>,
}

/// 親も子も複数持てる、順序つきのツリー
#[derive(Debug, Clone)]
pub struct Tree<T> {
    nodes: BTreeMap<NodeId, Node<T>>,
    /// 親のないノード。並び順を持つ
    roots: Vec<NodeId>,
    /// 循環を閉じるつながり（参照元, 参照先）。参照先は、必ず参照元自身かその先祖
    cycles: Vec<(NodeId, NodeId)>,
    next: u64,
}

impl<T> Default for Tree<T> {
    fn default() -> Self {
        Self {
            nodes: BTreeMap::new(),
            roots: Vec::new(),
            cycles: Vec::new(),
            next: 0,
        }
    }
}

impl<T> Tree<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// ノードの中身と、つながり（参照元, 参照先。`values` の中の番号）の一覧から作る。循環があってもよい。
    ///
    /// 循環では、根からたどって先に着くほうを上位とみなし、下位から上位へ戻るつながりを
    /// [`Tree::cycle_links`] に入れる。あくまで推定なので、違うときは [`Tree::promote`] で入れ替える。
    /// 子の並びは `links` の順、根の並びは `values` の順になる。
    pub fn from_links(
        values: impl IntoIterator<Item = T>,
        links: &[(usize, usize)],
    ) -> Result<(Self, Vec<NodeId>), TreeError> {
        let mut tree = Self::new();
        let ids: Vec<NodeId> = values.into_iter().map(|v| tree.insert_root(v)).collect();
        let mut seen = HashSet::new();
        let mut unique = Vec::with_capacity(links.len());
        for &(from, to) in links {
            for index in [from, to] {
                if index >= ids.len() {
                    return Err(TreeError::NotFound(NodeId(index as u64)));
                }
            }
            if seen.insert((from, to)) {
                unique.push((from, to));
            }
        }
        for (&(from, to), is_parent) in unique.iter().zip(infer_parents(ids.len(), &unique)) {
            let (from, to) = (ids[from], ids[to]);
            if is_parent {
                tree.node_mut(from).children.push(to);
                tree.node_mut(to).parents.push(from);
            } else {
                tree.cycles.push((from, to));
            }
        }
        let nodes = &tree.nodes;
        tree.roots.retain(|id| nodes[id].parents.is_empty());
        Ok((tree, ids))
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    /// すべてのノード（作った順）
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.keys().copied()
    }

    pub fn get(&self, id: NodeId) -> Option<&T> {
        self.nodes.get(&id).map(|node| &node.value)
    }

    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut T> {
        self.nodes.get_mut(&id).map(|node| &mut node.value)
    }

    /// 親のないノード（並び順）
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    /// 子（並び順）
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.nodes.get(&id).map_or(&[], |node| &node.children)
    }

    /// 親（つないだ順）
    pub fn parents(&self, id: NodeId) -> &[NodeId] {
        self.nodes.get(&id).map_or(&[], |node| &node.parents)
    }

    /// 循環を閉じるつながり（参照元, 参照先）。親子には含まれない
    pub fn cycle_links(&self) -> &[(NodeId, NodeId)] {
        &self.cycles
    }

    /// `parent` の子の並び。`None` なら根の並び
    pub fn siblings(&self, parent: Option<NodeId>) -> &[NodeId] {
        parent.map_or(&self.roots, |parent| self.children(parent))
    }

    /// 根の最後にノードを足す
    pub fn insert_root(&mut self, value: T) -> NodeId {
        let id = NodeId(self.next);
        self.next += 1;
        self.nodes.insert(
            id,
            Node {
                value,
                parents: Vec::new(),
                children: Vec::new(),
            },
        );
        self.roots.push(id);
        id
    }

    /// `parent` の子の最後にノードを足す
    pub fn insert_child(&mut self, parent: NodeId, value: T) -> Result<NodeId, TreeError> {
        self.check(parent)?;
        let id = self.insert_root(value);
        self.link(parent, id)?;
        Ok(id)
    }

    /// `child` の親に `parent` を加える（子の最後に入る）。すでに親子なら何もしない
    pub fn link(&mut self, parent: NodeId, child: NodeId) -> Result<(), TreeError> {
        self.check(parent)?;
        self.check(child)?;
        if self.children(parent).contains(&child) {
            return Ok(());
        }
        let placement = Placement {
            parent: Some(parent),
            before: None,
        };
        self.place(child, placement, DropMode::Link).map(|_| ())
    }

    /// `from` から `to` へつなぐ。親子にすると循環するときは、循環のつながりにする
    pub fn connect(&mut self, from: NodeId, to: NodeId) -> Result<LinkKind, TreeError> {
        match self.link(from, to) {
            Ok(()) => Ok(LinkKind::Parent),
            Err(TreeError::Cycle) => {
                if !self.cycles.contains(&(from, to)) {
                    self.cycles.push((from, to));
                }
                Ok(LinkKind::Cycle)
            }
            Err(error) => Err(error),
        }
    }

    /// つながり（親, 子）をまとめて足し、つなぐと循環するものを返す。
    ///
    /// 結果は [`Tree::link`] を前から順に呼ぶのと同じで、本数が多いときはずっと速い
    pub fn link_all(
        &mut self,
        links: &[(NodeId, NodeId)],
        on_cycle: OnCycle,
    ) -> Result<Vec<(NodeId, NodeId)>, TreeError> {
        for &(parent, child) in links {
            self.check(parent)?;
            self.check(child)?;
        }
        let ids: Vec<NodeId> = self.ids().collect();
        let index: HashMap<NodeId, usize> = ids.iter().copied().zip(0..).collect();
        let mut known: HashSet<(usize, usize)> = HashSet::new();
        let (mut next, mut previous) = (vec![Vec::new(); ids.len()], vec![Vec::new(); ids.len()]);
        let old = ids.iter().zip(0..);
        let old = old.flat_map(|(id, i)| self.children(*id).iter().map(move |child| (i, child)));
        let old: Vec<(usize, usize)> = old.map(|(i, child)| (i, index[child])).collect();
        let new: Vec<(usize, usize)> = links.iter().map(|(a, b)| (index[a], index[b])).collect();
        known.extend(&old);
        for &(from, to) in old.iter().chain(&new) {
            next[from].push(to);
            previous[to].push(from);
        }
        // すべて足しても互いにたどり着けないものの間では、循環しない
        let group = groups(&next, &previous);
        let inside = old.iter().copied().filter(|(a, b)| group[*a] == group[*b]);
        let mut order = Order::new(ids.len(), inside);
        let mut cycles: HashSet<(NodeId, NodeId)> = self.cycles.iter().copied().collect();
        let mut closing = Vec::new();
        for (from, to) in new {
            if known.contains(&(from, to)) {
                continue;
            }
            let link = (ids[from], ids[to]);
            let (from, to) = if group[from] != group[to] || order.insert(from, to) {
                (from, to)
            } else {
                closing.push(link);
                if on_cycle == OnCycle::Connect && cycles.insert(link) {
                    self.cycles.push(link);
                }
                // `to` から `from` へはもう着くので、逆向きを足しても並びは変わらない
                if on_cycle != OnCycle::Reverse || from == to || known.contains(&(to, from)) {
                    continue;
                }
                (to, from)
            };
            known.insert((from, to));
            self.node_mut(ids[from]).children.push(ids[to]);
            self.node_mut(ids[to]).parents.push(ids[from]);
        }
        let nodes = &self.nodes;
        self.roots.retain(|id| nodes[id].parents.is_empty());
        Ok(closing)
    }

    /// 循環のつながり `from` → `to` を親子に変え、上位と下位を入れ替える。
    /// 代わりに、`to` の子孫から `from` への親子が、循環のつながりになる。
    /// `from` → `to` が循環のつながりでなければ、何もせず `false` を返す
    pub fn promote(&mut self, from: NodeId, to: NodeId) -> Result<bool, TreeError> {
        self.check(from)?;
        self.check(to)?;
        if !self.cycles.contains(&(from, to)) {
            return Ok(false);
        }
        if from == to {
            return Err(TreeError::Cycle);
        }
        for parent in self.parents(from).to_vec() {
            if self.is_same_or_ancestor(to, parent) {
                self.detach(parent, from);
                self.cycles.push((parent, from));
            }
        }
        if self.parents(from).is_empty() {
            // 入れ替わりに根になるときは、`to` のいた所に入る
            let index = self.roots.iter().position(|root| *root == to);
            let index = index.unwrap_or(self.roots.len());
            self.roots.insert(index, from);
        }
        self.settle_cycles();
        Ok(true)
    }

    /// つながり（親子でも循環でも）を外す。親がなくなったノードは、根の最後に入る。
    /// 循環でなくなったつながりは、親子になる
    pub fn unlink(&mut self, parent: NodeId, child: NodeId) -> Result<(), TreeError> {
        self.check(parent)?;
        self.check(child)?;
        self.cycles.retain(|link| *link != (parent, child));
        if self.children(parent).contains(&child) {
            self.detach(parent, child);
            if self.parents(child).is_empty() {
                self.roots.push(child);
            }
            self.settle_cycles();
        }
        Ok(())
    }

    /// ノードを消す。ほかに親のない子は、根の最後に入る
    pub fn remove(&mut self, id: NodeId) -> Option<T> {
        self.cycles.retain(|(from, to)| *from != id && *to != id);
        for child in self.children(id).to_vec() {
            self.unlink(id, child).ok()?;
        }
        for parent in self.parents(id).to_vec() {
            self.detach(parent, id);
        }
        self.roots.retain(|root| *root != id);
        let node = self.nodes.remove(&id);
        self.settle_cycles();
        node.map(|node| node.value)
    }

    /// 先祖すべて（自分は含まない）
    pub fn ancestors(&self, id: NodeId) -> HashSet<NodeId> {
        reach(id, |id| self.parents(id))
    }

    /// 子孫すべて（自分は含まない）
    pub fn descendants(&self, id: NodeId) -> HashSet<NodeId> {
        reach(id, |id| self.children(id))
    }

    /// `keep` が `true` のノードと、その間のつながりだけを残した写し。番号と並びは変わらない。
    /// 残った親がないノードは、根の後ろに入る
    pub fn subset(&self, keep: impl Fn(NodeId) -> bool) -> Self
    where
        T: Clone,
    {
        let mut tree = self.clone();
        tree.nodes.retain(|id, _| keep(*id));
        for node in tree.nodes.values_mut() {
            node.parents.retain(|id| keep(*id));
            node.children.retain(|id| keep(*id));
        }
        tree.roots.retain(|id| keep(*id));
        for (id, node) in &tree.nodes {
            if node.parents.is_empty() && !self.parents(*id).is_empty() {
                tree.roots.push(*id);
            }
        }
        tree.cycles.retain(|(from, to)| keep(*from) && keep(*to));
        tree.settle_cycles();
        tree
    }

    /// `ids` のノードだけを、つながりのない根として並べた写し。番号と中身は変わらない。
    /// まとめて表示するときなど、別のつながりを付け直すのに使う
    pub fn unlinked(&self, ids: impl IntoIterator<Item = NodeId>) -> Self
    where
        T: Clone,
    {
        let mut tree = Self {
            next: self.next,
            ..Self::default()
        };
        for id in ids {
            if let Some(value) = self.get(id)
                && !tree.contains(id)
            {
                let node = Node {
                    value: value.clone(),
                    parents: Vec::new(),
                    children: Vec::new(),
                };
                tree.nodes.insert(id, node);
                tree.roots.push(id);
            }
        }
        tree
    }

    /// `ancestor` が `id` 自身か、その先祖か
    pub fn is_same_or_ancestor(&self, ancestor: NodeId, id: NodeId) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            if next == ancestor {
                return true;
            }
            if seen.insert(next) {
                stack.extend(self.parents(next));
            }
        }
        false
    }

    /// `id` を `placement` に置けるか
    pub fn can_place(&self, id: NodeId, placement: Placement) -> Result<(), TreeError> {
        self.check(id)?;
        if let Some(before) = placement.before {
            self.check(before)?;
        }
        if let Some(parent) = placement.parent {
            self.check(parent)?;
            if self.is_same_or_ancestor(id, parent) {
                return Err(TreeError::Cycle);
            }
        }
        Ok(())
    }

    /// ノードを置き直す。つながりか並びが変わったら `true` を返す。
    ///
    /// すでに `placement.parent` の子なら、並びだけを変える（ほかの親は、どちらの `mode` でも残る）。
    /// 根へは [`DropMode::Move`] でだけ移せる（親を残したまま根にはなれないので、`Link` では何もしない）。
    /// 並べ替えたか `before` を指定したときは、同じ兄弟を持つほかの親の中でも、並びが食い違わないようにそろえる。
    pub fn place(
        &mut self,
        id: NodeId,
        placement: Placement,
        mode: DropMode,
    ) -> Result<bool, TreeError> {
        self.can_place(id, placement)?;
        let Placement { parent, before } = placement;
        if before == Some(id) {
            return Ok(false);
        }
        let already = self.siblings(parent).contains(&id);
        if parent.is_none() && !already && mode == DropMode::Link {
            return Ok(false);
        }
        let old = self.siblings(parent).to_vec();

        if !already {
            if mode == DropMode::Move {
                for old_parent in self.parents(id).to_vec() {
                    self.detach(old_parent, id);
                }
            }
            self.roots.retain(|root| *root != id);
            if let Some(parent) = parent {
                self.node_mut(id).parents.push(parent);
            }
        }
        let siblings = match parent {
            Some(parent) => &mut self.node_mut(parent).children,
            None => &mut self.roots,
        };
        siblings.retain(|sibling| *sibling != id);
        let index = before
            .and_then(|before| siblings.iter().position(|sibling| *sibling == before))
            .unwrap_or(siblings.len());
        siblings.insert(index, id);

        let siblings = siblings.clone();
        let changed = siblings != old;
        // 親を足して最後に入れただけなら、ほかの親の並びには触れない
        if changed && (already || before.is_some()) {
            for other in self.parents(id).to_vec() {
                if Some(other) != parent {
                    let children = &mut self.node_mut(other).children;
                    follow_order(children, id, &siblings);
                }
            }
        }
        if !already {
            self.settle_cycles();
        }
        Ok(changed)
    }

    fn check(&self, id: NodeId) -> Result<(), TreeError> {
        if self.contains(id) {
            Ok(())
        } else {
            Err(TreeError::NotFound(id))
        }
    }

    /// あることを確かめたノードを返す
    fn node_mut(&mut self, id: NodeId) -> &mut Node<T> {
        self.nodes.get_mut(&id).expect("ノードはあるはず")
    }

    /// 循環を閉じなくなったつながりを、親子に変える（子の最後に入る）
    fn settle_cycles(&mut self) {
        for (from, to) in std::mem::take(&mut self.cycles) {
            if self.is_same_or_ancestor(to, from) {
                self.cycles.push((from, to));
            } else {
                self.node_mut(from).children.push(to);
                self.node_mut(to).parents.push(from);
                self.roots.retain(|root| *root != to);
            }
        }
    }

    /// つながりだけを外す（根に入れるかは呼ぶ側が決める）
    fn detach(&mut self, parent: NodeId, child: NodeId) {
        self.node_mut(parent).children.retain(|id| *id != child);
        self.node_mut(child).parents.retain(|id| *id != parent);
    }
}

/// `next` をたどって着くものすべて
fn reach<'a>(id: NodeId, next: impl Fn(NodeId) -> &'a [NodeId]) -> HashSet<NodeId> {
    let mut found = HashSet::new();
    let mut stack = next(id).to_vec();
    while let Some(id) = stack.pop() {
        if found.insert(id) {
            stack.extend(next(id));
        }
    }
    found
}

/// `children` の中の `id` を、`order` と前後が食い違わない位置へ動かす
fn follow_order(children: &mut Vec<NodeId>, id: NodeId, order: &[NodeId]) {
    let Some(at) = order.iter().position(|other| *other == id) else {
        return;
    };
    let Some(current) = children.iter().position(|child| *child == id) else {
        return;
    };
    children.remove(current);
    let after_last = children
        .iter()
        .rposition(|child| order[..at].contains(child))
        .map_or(0, |index| index + 1);
    let before_first = children
        .iter()
        .position(|child| order[at + 1..].contains(child))
        .unwrap_or(children.len());
    // いまの位置で食い違わなければ動かさない
    let index = if after_last <= before_first {
        current.clamp(after_last, before_first)
    } else {
        after_last
    };
    children.insert(index, id);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(parent: Option<NodeId>, before: Option<NodeId>) -> Placement {
        Placement { parent, before }
    }

    #[test]
    fn 親も子も複数持てる() {
        let mut tree = Tree::new();
        let a = tree.insert_root("a");
        let b = tree.insert_root("b");
        let x = tree.insert_child(a, "x").unwrap();
        let y = tree.insert_child(a, "y").unwrap();
        tree.link(b, x).unwrap();
        tree.link(b, x).unwrap();
        assert_eq!(tree.children(a), [x, y]);
        assert_eq!(tree.children(b), [x]);
        assert_eq!(tree.parents(x), [a, b]);
        assert_eq!(tree.roots(), [a, b]);
    }

    #[test]
    fn 循環は作れない() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_child(a, ()).unwrap();
        let c = tree.insert_child(b, ()).unwrap();
        assert_eq!(tree.link(c, a), Err(TreeError::Cycle));
        assert_eq!(tree.link(a, a), Err(TreeError::Cycle));
        assert_eq!(
            tree.place(a, at(Some(c), None), DropMode::Move),
            Err(TreeError::Cycle)
        );
        assert_eq!(tree.roots(), [a]);
    }

    #[test]
    fn 循環は親子と別に持つ() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_child(a, ()).unwrap();
        let c = tree.insert_child(b, ()).unwrap();
        assert_eq!(tree.connect(c, a), Ok(LinkKind::Cycle));
        assert_eq!(tree.connect(c, a), Ok(LinkKind::Cycle));
        assert_eq!(tree.connect(b, b), Ok(LinkKind::Cycle));
        assert_eq!(tree.connect(a, c), Ok(LinkKind::Parent));
        assert_eq!(tree.cycle_links(), [(c, a), (b, b)]);
        assert_eq!(tree.roots(), [a]);
        assert!(tree.parents(a).is_empty());
        tree.unlink(c, a).unwrap();
        assert_eq!(tree.cycle_links(), [(b, b)]);
        tree.remove(b);
        assert!(tree.cycle_links().is_empty());
    }

    #[test]
    fn 循環でなくなったら_親子になる() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_child(a, ()).unwrap();
        tree.connect(b, a).unwrap();
        tree.unlink(a, b).unwrap();
        assert!(tree.cycle_links().is_empty());
        assert_eq!(tree.roots(), [b]);
        assert_eq!(tree.children(b), [a]);
    }

    #[test]
    fn 上位と下位を入れ替えられる() {
        // a → b → c → a
        let (mut tree, ids) = Tree::from_links(0..3, &[(0, 1), (1, 2), (2, 0)]).unwrap();
        let [a, b, c] = ids[..] else { panic!() };
        assert_eq!(tree.cycle_links(), [(c, a)]);
        assert_eq!(tree.promote(a, b), Ok(false));
        assert_eq!(tree.promote(c, a), Ok(true));
        assert_eq!(tree.cycle_links(), [(b, c)]);
        assert_eq!(tree.roots(), [c]);
        assert_eq!(tree.children(c), [a]);
    }

    #[test]
    fn 一覧から作ると_並びは渡した順() {
        let links = [(1, 3), (1, 2), (0, 2), (1, 3), (3, 1)];
        let (tree, ids) = Tree::from_links(0..4, &links).unwrap();
        assert_eq!(tree.roots(), [ids[0], ids[1]]);
        assert_eq!(tree.children(ids[1]), [ids[3], ids[2]]);
        assert_eq!(tree.parents(ids[2]), [ids[1], ids[0]]);
        assert_eq!(tree.cycle_links(), [(ids[3], ids[1])]);
        assert!(Tree::from_links(0..1, &[(0, 1)]).is_err());
    }

    #[test]
    fn 一部だけを取り出せる() {
        // 0 → 1 → 2、3 → 2、2 → 0（循環）
        let links = [(0, 1), (1, 2), (3, 2), (2, 0)];
        let mut tree = Tree::new();
        let ids: Vec<_> = (0..4).map(|i| tree.insert_root(i)).collect();
        for (from, to) in links {
            tree.connect(ids[from], ids[to]).unwrap();
        }
        assert_eq!(tree.descendants(ids[0]), HashSet::from([ids[1], ids[2]]));
        assert_eq!(
            tree.ancestors(ids[2]),
            HashSet::from([ids[0], ids[1], ids[3]])
        );
        let part = tree.subset(|id| id != ids[3]);
        assert_eq!(part.roots(), [ids[0]]);
        assert_eq!(part.parents(ids[2]), [ids[1]]);
        assert_eq!(part.cycle_links(), [(ids[2], ids[0])]);
        let part = tree.subset(|id| id != ids[1]);
        assert_eq!(part.roots(), [ids[3]]);
        assert_eq!(part.children(ids[2]), [ids[0]]);
        assert!(part.cycle_links().is_empty());
    }

    #[test]
    fn つながりのない写しは_番号と渡した順を保つ() {
        let (tree, ids) = Tree::from_links(0..3, &[(0, 1), (1, 2)]).unwrap();
        let mut part = tree.unlinked([ids[2], ids[0], ids[2], NodeId(99)]);
        assert_eq!(part.roots(), [ids[2], ids[0]]);
        assert_eq!(part.get(ids[2]), Some(&2));
        assert_eq!(part.connect(ids[2], ids[0]), Ok(LinkKind::Parent));
        // 新しい番号は、写す前のものと重ならない
        assert!(!tree.contains(part.insert_root(9)));
    }

    #[test]
    fn 並べ替えではほかの親が残る() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_root(());
        let x = tree.insert_child(a, ()).unwrap();
        let y = tree.insert_child(a, ()).unwrap();
        tree.link(b, y).unwrap();
        assert_eq!(
            tree.place(y, at(Some(a), Some(x)), DropMode::Move),
            Ok(true)
        );
        assert_eq!(tree.children(a), [y, x]);
        assert_eq!(tree.parents(y), [a, b]);
        // 同じ場所に置いても変わらない
        assert_eq!(
            tree.place(y, at(Some(a), Some(x)), DropMode::Move),
            Ok(false)
        );
        assert_eq!(
            tree.place(y, at(Some(a), Some(y)), DropMode::Move),
            Ok(false)
        );
    }

    #[test]
    fn 移すと元の親から外れ_つなぐと残る() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_root(());
        let c = tree.insert_root(());
        let x = tree.insert_child(a, ()).unwrap();
        tree.place(x, at(Some(b), None), DropMode::Link).unwrap();
        assert_eq!(tree.parents(x), [a, b]);
        tree.place(x, at(Some(c), None), DropMode::Move).unwrap();
        assert_eq!(tree.parents(x), [c]);
        assert!(tree.children(a).is_empty() && tree.children(b).is_empty());
    }

    #[test]
    fn 根との出入り() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let x = tree.insert_child(a, ()).unwrap();
        assert_eq!(tree.place(x, at(None, Some(a)), DropMode::Link), Ok(false));
        assert_eq!(tree.place(x, at(None, Some(a)), DropMode::Move), Ok(true));
        assert_eq!(tree.roots(), [x, a]);
        assert!(tree.parents(x).is_empty());
        tree.place(a, at(Some(x), None), DropMode::Link).unwrap();
        assert_eq!(tree.roots(), [x]);
    }

    #[test]
    fn 並べ替えると_ほかの親の中の並びもそろう() {
        let mut tree = Tree::new();
        let a = tree.insert_root(());
        let b = tree.insert_root(());
        let x = tree.insert_child(a, ()).unwrap();
        let y = tree.insert_child(a, ()).unwrap();
        tree.link(b, x).unwrap();
        let z = tree.insert_child(b, ()).unwrap();
        tree.link(b, y).unwrap();
        tree.place(y, at(Some(a), Some(x)), DropMode::Move).unwrap();
        assert_eq!(tree.children(a), [y, x]);
        assert_eq!(tree.children(b), [y, x, z]);
    }

    #[test]
    fn 消すと_ほかに親のない子は根になる() {
        let mut tree = Tree::new();
        let a = tree.insert_root("a");
        let b = tree.insert_root("b");
        let x = tree.insert_child(a, "x").unwrap();
        let y = tree.insert_child(a, "y").unwrap();
        tree.link(b, x).unwrap();
        assert_eq!(tree.remove(a), Some("a"));
        assert_eq!(tree.roots(), [b, y]);
        assert_eq!(tree.parents(x), [b]);
        assert_eq!(tree.remove(a), None);
    }

    #[test]
    fn まとめてつないでも_1_本ずつと同じになる() {
        let mut seed = 3_u64;
        let mut random = |end: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % end as u64) as usize
        };
        for round in 0..300 {
            let mut one = Tree::new();
            let ids: Vec<NodeId> = (0..12).map(|i| one.insert_root(i)).collect();
            let mut links = |count: usize| -> Vec<(NodeId, NodeId)> {
                let pairs = (0..count).map(|_| (ids[random(12)], ids[random(12)]));
                pairs.collect()
            };
            // 前からあるつながりと循環
            for (from, to) in links(8) {
                one.connect(from, to).unwrap();
            }
            let mut all = one.unlinked(ids.iter().copied());
            for &id in &ids {
                for &child in one.children(id) {
                    all.link(id, child).unwrap();
                }
            }
            all.cycles = one.cycles.clone();
            let on_cycle = [OnCycle::Skip, OnCycle::Reverse, OnCycle::Connect][round % 3];
            let mut closing = Vec::new();
            let links = links(20);
            for &(from, to) in &links {
                if one.link(from, to).is_err() {
                    closing.push((from, to));
                    match on_cycle {
                        OnCycle::Skip => {}
                        OnCycle::Reverse => {
                            assert_eq!(one.link(to, from).is_err(), from == to);
                        }
                        OnCycle::Connect => {
                            one.connect(from, to).unwrap();
                        }
                    }
                }
            }
            assert_eq!(all.link_all(&links, on_cycle).unwrap(), closing);
            assert_eq!(all.roots(), one.roots());
            assert_eq!(all.cycle_links(), one.cycle_links());
            for &id in &ids {
                assert_eq!(all.children(id), one.children(id));
            }
        }
    }
}
