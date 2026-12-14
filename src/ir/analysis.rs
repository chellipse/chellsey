//! CFG and SSA analysis over the BB-form IR, shared by the verifier, the
//! optimization passes and the register allocator: one implementation of
//! each fact, so a consumer never re-derives dominance or control flow.

// An immediate-dominator tree, flattened to Euler-tour intervals so
// `a dominates b` (a is an ancestor of b, itself included) is one range
// check. Dominator *sets* would cost O(blocks^2) bits and words of work;
// a switch with 100k cases has ~200k blocks.
pub(crate) struct DomTree {
    tin: Vec<u32>,
    tout: Vec<u32>,
}

impl DomTree {
    pub(crate) fn dominates(&self, a: usize, b: usize) -> bool {
        self.tin[a] <= self.tin[b] && self.tin[b] <= self.tout[a]
    }
}

pub(crate) fn dom_tree(idom: &[Option<usize>], root: usize, include: &[bool]) -> DomTree {
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); idom.len()];
    for (b, parent) in idom.iter().enumerate() {
        if let Some(p) = parent
            && b != root
            && include[b]
        {
            children[*p].push(b);
        }
    }
    let mut tin = vec![0u32; idom.len()];
    let mut tout = vec![0u32; idom.len()];
    let mut counter = 0u32;
    let mut stack: Vec<(usize, bool)> = vec![(root, false)];
    while let Some((node, expanded)) = stack.pop() {
        if expanded {
            tout[node] = counter - 1;
            continue;
        }
        tin[node] = counter;
        counter += 1;
        stack.push((node, true));
        for &child in children[node].iter().rev() {
            stack.push((child, false));
        }
    }
    DomTree { tin, tout }
}

// Immediate dominators by the Lengauer-Tarjan semidominator algorithm:
// near-linear on arbitrary CFGs including irreducible loops (MIR-STR-3),
// and — unlike a finger walk up immediate-dominator chains — unfazed by a
// 100k-deep dispatch chain. Nodes are numbered 1..=N in DFS order from
// `entry` (0 = the null vertex); `semi`/`label`/`anc`/`bucket` are indexed
// by that numbering.
pub(crate) fn immediate_dominators(
    entry: usize,
    succs: &[Vec<usize>],
    preds: &[Vec<usize>],
    include: &[bool],
) -> Vec<Option<usize>> {
    // Iterative DFS numbering.
    let mut number = vec![0usize; succs.len()];
    let mut vertex: Vec<usize> = vec![usize::MAX];
    let mut parent: Vec<usize> = vec![0];
    number[entry] = 1;
    vertex.push(entry);
    parent.push(0);
    let mut stack: Vec<(usize, usize)> = vec![(entry, 0)];
    while let Some(&(node, idx)) = stack.last() {
        if idx < succs[node].len() {
            stack.last_mut().expect("stack top").1 += 1;
            let succ = succs[node][idx];
            if include[succ] && number[succ] == 0 {
                number[succ] = vertex.len();
                vertex.push(succ);
                parent.push(number[node]);
                stack.push((succ, 0));
            }
        } else {
            stack.pop();
        }
    }
    let n = vertex.len() - 1;
    let mut semi: Vec<usize> = (0..=n).collect();
    let mut label: Vec<usize> = (0..=n).collect();
    let mut anc = vec![0usize; n + 1];
    let mut idom_num = vec![0usize; n + 1];
    let mut bucket: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
    let mut path: Vec<usize> = Vec::new();

    // The label of `v`: the vertex on the path from `v` to its DFS-tree
    // root (through `anc` links) with the smallest semidominator number,
    // path-compressing as it goes.
    fn eval(
        v: usize,
        anc: &mut [usize],
        label: &mut [usize],
        semi: &[usize],
        path: &mut Vec<usize>,
    ) -> usize {
        path.clear();
        let mut cur = v;
        loop {
            path.push(cur);
            if anc[cur] == 0 {
                break;
            }
            cur = anc[cur];
        }
        let root = *path.last().expect("path nonempty");
        for i in (0..path.len() - 1).rev() {
            let (node, par) = (path[i], path[i + 1]);
            if semi[label[par]] < semi[label[node]] {
                label[node] = label[par];
            }
            anc[node] = root;
        }
        label[v]
    }

    for w in (2..=n).rev() {
        // semidominator of w: the smallest semidominator among its
        // predecessors' eval labels
        for &p in &preds[vertex[w]] {
            if number[p] == 0 {
                continue;
            }
            let u = eval(number[p], &mut anc, &mut label, &semi, &mut path);
            if semi[u] < semi[w] {
                semi[w] = semi[u];
            }
        }
        bucket[semi[w]].push(w);
        anc[w] = parent[w];
        // settle the bucket of w's DFS parent
        let p = parent[w];
        while let Some(v) = bucket[p].pop() {
            let u = eval(v, &mut anc, &mut label, &semi, &mut path);
            idom_num[v] = if semi[u] < semi[v] { u } else { p };
        }
    }
    idom_num[1] = 1;
    for i in 2..=n {
        if idom_num[i] != semi[i] {
            idom_num[i] = idom_num[idom_num[i]];
        }
    }
    let mut idom = vec![None; succs.len()];
    for num in 1..=n {
        idom[vertex[num]] = Some(vertex[idom_num[num]]);
    }
    idom
}
