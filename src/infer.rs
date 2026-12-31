//! つながりの一覧だけから、どれを親子とし、どれを循環とみなすかを推定する。
//!
//! 上位とみなす順は、根からたどって先に着くほう、循環の外から参照される数が多いほう、
//! 参照している数が多いほう、先に渡したほう。根のない循環では、参照している数がいちばん多いものを根の代わりにする。

use std::cmp::Reverse;
use std::collections::VecDeque;

/// つながり（参照元, 参照先）ごとに、親子とみなすなら `true`、循環を閉じるなら `false` を返す。
/// 重複はないものとする
pub(crate) fn infer_parents(count: usize, links: &[(usize, usize)]) -> Vec<bool> {
    let mut next = vec![Vec::new(); count];
    let mut previous = vec![Vec::new(); count];
    for &(from, to) in links.iter().filter(|(from, to)| from != to) {
        next[from].push(to);
        previous[to].push(from);
    }
    let group = groups(&next, &previous);

    // 循環の外から参照される数
    let mut outside = vec![0_usize; count];
    let mut has_outside = vec![false; count];
    for &(from, to) in links {
        if group[from] != group[to] {
            outside[to] += 1;
            has_outside[group[to]] = true;
        }
    }

    // 外から参照されないまとまりごとに、始まりを 1 つ選ぶ（循環していない根は、それ自身）
    let mut start: Vec<Option<usize>> = vec![None; count];
    for i in (0..count).filter(|&i| !has_outside[group[i]]) {
        let start = &mut start[group[i]];
        if start.is_none_or(|old| next[i].len() > next[old].len()) {
            *start = Some(i);
        }
    }
    let mut distance = vec![usize::MAX; count];
    let mut queue: VecDeque<usize> = start.into_iter().flatten().collect();
    queue.iter().for_each(|&i| distance[i] = 0);
    while let Some(i) = queue.pop_front() {
        for &to in &next[i] {
            if distance[to] == usize::MAX {
                distance[to] = distance[i] + 1;
                queue.push_back(to);
            }
        }
    }

    // 上位から下位へのつながりは、すべて親子にしても循環しない
    let key = |i: usize| (distance[i], Reverse(outside[i]), Reverse(next[i].len()), i);
    let mut kept: Vec<bool> = links
        .iter()
        .map(|&(from, to)| from != to && (group[from] != group[to] || key(from) < key(to)))
        .collect();
    // 下位から上位へのつながりは、本当に循環を閉じるものだけを外す
    let mut children = vec![Vec::new(); count];
    for (&(from, to), _) in links.iter().zip(&kept).filter(|(_, kept)| **kept) {
        children[from].push(to);
    }
    for (index, &(from, to)) in links.iter().enumerate() {
        if from != to && !kept[index] && !reaches(&children, &group, to, from) {
            kept[index] = true;
            children[from].push(to);
        }
    }
    kept
}

/// 同じ循環の中で、`from` から `to` に着くか
fn reaches(children: &[Vec<usize>], group: &[usize], from: usize, to: usize) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![from];
    while let Some(i) = stack.pop() {
        if i == to {
            return true;
        }
        if seen.insert(i) {
            stack.extend(children[i].iter().filter(|&&j| group[j] == group[to]));
        }
    }
    false
}

/// 互いにたどり着けるもの（循環）どうしに、同じ番号を付ける
pub(crate) fn groups(next: &[Vec<usize>], previous: &[Vec<usize>]) -> Vec<usize> {
    // 行きがけにたどり、終わった順に並べる
    let mut finished = Vec::with_capacity(next.len());
    let mut seen = vec![false; next.len()];
    for root in 0..next.len() {
        if std::mem::replace(&mut seen[root], true) {
            continue;
        }
        let mut stack = vec![(root, 0)];
        while let Some((i, step)) = stack.last_mut() {
            if let Some(&to) = next[*i].get(*step) {
                *step += 1;
                if !std::mem::replace(&mut seen[to], true) {
                    stack.push((to, 0));
                }
            } else {
                finished.push(*i);
                stack.pop();
            }
        }
    }
    // 終わったのが遅い順に、逆向きにたどる
    let mut group = vec![usize::MAX; next.len()];
    for &root in finished.iter().rev() {
        let mut stack = vec![root];
        while let Some(i) = stack.pop() {
            if group[i] == usize::MAX {
                group[i] = root;
                stack.extend(previous[i].iter().filter(|&&j| group[j] == usize::MAX));
            }
        }
    }
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 循環がなければ_すべて親子() {
        assert_eq!(infer_parents(3, &[(2, 1), (1, 0), (2, 0)]), [true; 3]);
        assert!(infer_parents(0, &[]).is_empty());
    }

    #[test]
    fn 根から先に着くほうが上位() {
        // 3 → 2 → 1 → 0 → 2（0 → 2 が循環を閉じる）
        let links = [(0, 2), (1, 0), (2, 1), (3, 2)];
        assert_eq!(infer_parents(4, &links), [false, true, true, true]);
    }

    #[test]
    fn 根がなければ_参照している数が多いほうが上位() {
        // 0 ⇄ 1。1 は 2 も参照する
        let links = [(0, 1), (1, 0), (1, 2)];
        assert_eq!(infer_parents(3, &links), [false, true, true]);
    }

    #[test]
    fn 自分への参照は循環() {
        assert_eq!(infer_parents(1, &[(0, 0)]), [false]);
    }

    #[test]
    fn 循環の中でも_循環を閉じないつながりは親子に残す() {
        // 0 → 1, 0 → 2, 1 → 3, 3 → 0。2 → 1 は順では逆向きでも循環を閉じない
        let links = [(0, 1), (0, 2), (1, 3), (3, 0), (2, 1), (3, 2)];
        let kept = infer_parents(4, &links);
        assert!(!kept[3]);
        assert_eq!(kept.iter().filter(|kept| !**kept).count(), 2);
    }
}
