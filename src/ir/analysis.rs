//! CFG and SSA analysis over the BB-form IR, shared by the verifier, the
//! optimization passes and the register allocator: one implementation of
//! each fact, so a consumer never re-derives dominance or control flow.
//!
//! Blocks are named by index (`BlockId.0`, which the verifier keeps equal
//! to the position in `Function::blocks`). Every walk is iterative: a
//! 100k-block chain must not overflow the stack. Results iterate in block
//! or instruction order, never hash order (XC-3).
//!
//! The services past the dominator tree have no non-test consumer until
//! mem2reg (B3) and the register allocator (F1a/R*) land; each carries a
//! narrow `allow(dead_code)` until then.

use super::types::*;

// An immediate-dominator tree, flattened to Euler-tour intervals so
// `a dominates b` (a is an ancestor of b, itself included) is one range
// check. Dominator *sets* would cost O(blocks^2) bits and words of work;
// a switch with 100k cases has ~200k blocks. `children` and `preorder`
// give the tree itself, for walks such as SSA renaming.
pub(crate) struct DomTree {
    tin: Vec<u32>,
    tout: Vec<u32>,
    children: Vec<Vec<usize>>,
    preorder: Vec<usize>,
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
    let mut preorder = Vec::new();
    let mut stack: Vec<(usize, bool)> = vec![(root, false)];
    while let Some((node, expanded)) = stack.pop() {
        if expanded {
            tout[node] = counter - 1;
            continue;
        }
        tin[node] = counter;
        counter += 1;
        preorder.push(node);
        stack.push((node, true));
        for &child in children[node].iter().rev() {
            stack.push((child, false));
        }
    }
    DomTree { tin, tout, children, preorder }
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

// ----- control flow -------------------------------------------------------

/// A function's control-flow graph, read off `Terminator::edges`. `succs`
/// has one entry per edge in edge order (a `condbr` whose arms meet lists
/// its target twice) and `preds` the matching entry per edge, sources
/// unreachable from `bb0` included. `rpo` is the reverse postorder of the
/// blocks reachable from `bb0`, which it starts with.
#[allow(dead_code)] // consumers: mem2reg (B3), the allocator (F1a)
pub(crate) struct Cfg {
    pub succs: Vec<Vec<usize>>,
    pub preds: Vec<Vec<usize>>,
    pub rpo: Vec<usize>,
    // each block's position in `rpo`; `u32::MAX` when unreachable
    rpo_num: Vec<u32>,
}

#[allow(dead_code)] // consumers: mem2reg (B3), the allocator (F1a)
impl Cfg {
    pub(crate) fn new(func: &Function) -> Self {
        let n = func.blocks.len();
        let succs: Vec<Vec<usize>> = func
            .blocks
            .iter()
            .map(|b| b.term.edges().map(|e| e.block.0 as usize).collect())
            .collect();
        let mut preds = vec![Vec::new(); n];
        for (b, targets) in succs.iter().enumerate() {
            for &t in targets {
                preds[t].push(b);
            }
        }
        // depth-first postorder from the entry, on an explicit stack
        let mut post = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut stack: Vec<(usize, usize)> = Vec::new();
        if n > 0 {
            seen[0] = true;
            stack.push((0, 0));
        }
        while let Some(top) = stack.last_mut() {
            let (b, next) = *top;
            if let Some(&s) = succs[b].get(next) {
                top.1 += 1;
                if !seen[s] {
                    seen[s] = true;
                    stack.push((s, 0));
                }
            } else {
                post.push(b);
                stack.pop();
            }
        }
        post.reverse();
        let mut rpo_num = vec![u32::MAX; n];
        for (i, &b) in post.iter().enumerate() {
            rpo_num[b] = i as u32;
        }
        Cfg { succs, preds, rpo: post, rpo_num }
    }

    pub(crate) fn len(&self) -> usize {
        self.succs.len()
    }

    pub(crate) fn reachable(&self, b: usize) -> bool {
        self.rpo_num[b] != u32::MAX
    }

    /// `b`'s position in `rpo`, if it is reachable.
    pub(crate) fn rpo_num(&self, b: usize) -> Option<usize> {
        self.reachable(b).then_some(self.rpo_num[b] as usize)
    }
}

/// The dominator tree of a `Cfg`'s reachable blocks (Lengauer-Tarjan).
/// Unreachable blocks have no immediate dominator, dominate nothing and are
/// dominated by nothing.
#[allow(dead_code)] // consumers: mem2reg (B3), the allocator (F1a)
pub(crate) struct Dominators {
    idom: Vec<Option<usize>>,
    tree: DomTree,
    reachable: Vec<bool>,
}

#[allow(dead_code)] // consumers: mem2reg (B3), the allocator (F1a)
impl Dominators {
    pub(crate) fn new(cfg: &Cfg) -> Self {
        let n = cfg.len();
        let reachable: Vec<bool> = (0..n).map(|b| cfg.reachable(b)).collect();
        if n == 0 {
            let tree = DomTree { tin: vec![], tout: vec![], children: vec![], preorder: vec![] };
            return Dominators { idom: vec![], tree, reachable };
        }
        let mut idom = immediate_dominators(0, &cfg.succs, &cfg.preds, &reachable);
        let tree = dom_tree(&idom, 0, &reachable);
        idom[0] = None;
        Dominators { idom, tree, reachable }
    }

    /// `b`'s immediate dominator; `None` for the entry and unreachable blocks.
    pub(crate) fn idom(&self, b: usize) -> Option<usize> {
        self.idom[b]
    }

    /// Whether `a` dominates `b` (reflexively).
    pub(crate) fn dominates(&self, a: usize, b: usize) -> bool {
        self.reachable[a] && self.reachable[b] && self.tree.dominates(a, b)
    }

    /// The blocks `b` immediately dominates, in block order.
    pub(crate) fn children(&self, b: usize) -> &[usize] {
        &self.tree.children[b]
    }

    /// The reachable blocks in a preorder of the dominator tree: every block
    /// after its dominators.
    pub(crate) fn preorder(&self) -> &[usize] {
        &self.tree.preorder
    }

    /// Each block's dominance frontier, sorted: the blocks `y` where `x`
    /// dominates a predecessor of `y` but does not strictly dominate `y`
    /// (Cooper, Harvey and Kennedy's walk up from each join's predecessors).
    /// The total size can be quadratic in the block count on ladder-shaped
    /// CFGs, though it stays linear on structured code.
    pub(crate) fn frontiers(&self, cfg: &Cfg) -> Vec<Vec<usize>> {
        let mut df: Vec<Vec<usize>> = vec![Vec::new(); cfg.len()];
        for b in 0..cfg.len() {
            let preds = cfg.preds[b].iter().filter(|&&p| self.reachable[p]);
            // the entry is also entered from outside the function, so one
            // incoming edge already makes it a join
            let outside = usize::from(b == 0);
            if !self.reachable[b] || preds.clone().count() + outside < 2 {
                continue;
            }
            for &p in preds {
                let mut runner = Some(p);
                while runner.is_some() && runner != self.idom[b] {
                    let r = runner.expect("checked above");
                    if df[r].last() != Some(&b) {
                        df[r].push(b);
                    }
                    runner = self.idom[r];
                }
            }
        }
        df
    }
}

/// The iterated dominance frontier of `blocks` under `df` (from
/// `Dominators::frontiers`), sorted: where SSA construction places a join
/// for a value defined in those blocks.
#[allow(dead_code)] // consumer: mem2reg (B3)
pub(crate) fn iterated_frontier(
    df: &[Vec<usize>],
    blocks: impl IntoIterator<Item = usize>,
) -> Vec<usize> {
    let mut queued = vec![false; df.len()];
    let mut in_idf = vec![false; df.len()];
    let mut work: Vec<usize> = Vec::new();
    for b in blocks {
        if !queued[b] {
            queued[b] = true;
            work.push(b);
        }
    }
    let mut idf = Vec::new();
    while let Some(b) = work.pop() {
        for &y in &df[b] {
            if !in_idf[y] {
                in_idf[y] = true;
                idf.push(y);
                if !queued[y] {
                    queued[y] = true;
                    work.push(y);
                }
            }
        }
    }
    idf.sort_unstable();
    idf
}

/// Each block's loop nesting depth: how many natural loops contain it.
/// A natural loop is a header `h` with the back edges `p -> h` where `h`
/// dominates `p`, and holds every block that reaches such a `p` without
/// passing `h`. An irreducible cycle has no dominating header, so it has no
/// back edge and adds no depth: its blocks count only the natural loops
/// around them (0 for a lone irreducible cycle). Unreachable blocks are 0.
#[allow(dead_code)] // consumer: the allocator's spill weights (F1a/R*)
pub(crate) fn loop_depth(cfg: &Cfg, doms: &Dominators) -> Vec<u32> {
    let n = cfg.len();
    let mut depth = vec![0u32; n];
    // the last header whose loop already counted each block
    let mut seen_by = vec![usize::MAX; n];
    for h in 0..n {
        let mut stack: Vec<usize> = cfg.preds[h]
            .iter()
            .copied()
            .filter(|&p| doms.dominates(h, p))
            .collect();
        if stack.is_empty() {
            continue;
        }
        seen_by[h] = h;
        depth[h] += 1;
        while let Some(b) = stack.pop() {
            if seen_by[b] == h {
                continue;
            }
            seen_by[b] = h;
            depth[b] += 1;
            stack.extend(
                cfg.preds[b]
                    .iter()
                    .copied()
                    .filter(|&p| cfg.reachable(p) && seen_by[p] != h),
            );
        }
    }
    depth
}

// ----- registers ------------------------------------------------------------

/// One past the highest register a function defines or uses: the first id
/// a pass may hand out fresh.
#[allow(dead_code)] // consumer: mem2reg (B3)
pub(crate) fn reg_bound(func: &Function) -> u32 {
    let mut bound = 0;
    let mut see = |v: &Value| {
        if let Value::Reg(r) = v {
            bound = bound.max(r.0 + 1);
        }
    };
    for block in &func.blocks {
        for param in &block.params {
            see(&Value::Reg(param.reg));
        }
        for inst in &block.insts {
            if let Some(dst) = inst.dst() {
                see(&Value::Reg(dst));
            }
            inst.kind.uses().for_each(&mut see);
        }
        block.term.uses().for_each(&mut see);
    }
    bound
}

/// Where in its block a register is defined or used.
#[allow(dead_code)] // consumer: mem2reg (B3)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum At {
    Param(usize),
    Inst(usize),
    Term,
}

/// Where a register is defined (a block parameter or an instruction) or
/// used (an instruction or the terminator, edge arguments included).
#[allow(dead_code)] // consumer: mem2reg (B3)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Site {
    pub block: usize,
    pub at: At,
}

/// Every register's definition and uses (one use per operand occurrence,
/// in block and operand order). A snapshot: passes that rewrite operands
/// rebuild it, or finish with one `Subst::apply`.
#[allow(dead_code)] // consumer: mem2reg (B3)
pub(crate) struct DefUse {
    defs: Vec<Option<Site>>,
    uses: Vec<Vec<Site>>,
}

#[allow(dead_code)] // consumer: mem2reg (B3)
impl DefUse {
    pub(crate) fn new(func: &Function) -> Self {
        let bound = reg_bound(func) as usize;
        let mut defs = vec![None; bound];
        let mut uses = vec![Vec::new(); bound];
        for (b, block) in func.blocks.iter().enumerate() {
            for (k, param) in block.params.iter().enumerate() {
                defs[param.reg.0 as usize] = Some(Site { block: b, at: At::Param(k) });
            }
            for (i, inst) in block.insts.iter().enumerate() {
                let site = Site { block: b, at: At::Inst(i) };
                if let Some(dst) = inst.dst() {
                    defs[dst.0 as usize] = Some(site);
                }
                for v in inst.kind.uses() {
                    if let Value::Reg(r) = v {
                        uses[r.0 as usize].push(site);
                    }
                }
            }
            for v in block.term.uses() {
                if let Value::Reg(r) = v {
                    uses[r.0 as usize].push(Site { block: b, at: At::Term });
                }
            }
        }
        DefUse { defs, uses }
    }

    pub(crate) fn def(&self, r: RegId) -> Option<Site> {
        self.defs.get(r.0 as usize).copied().flatten()
    }

    pub(crate) fn uses(&self, r: RegId) -> &[Site] {
        self.uses.get(r.0 as usize).map_or(&[], Vec::as_slice)
    }
}

/// Pending register replacements ("replace all uses of `%r` with `v`"),
/// applied to a whole function in one sweep. Chains resolve to their end
/// with path compression; a replacement that would close a cycle panics.
/// Applying rewrites operands only: removing the replaced definitions is
/// the caller's job.
#[allow(dead_code)] // consumer: mem2reg (B3)
#[derive(Default)]
pub(crate) struct Subst {
    map: Vec<Option<Value>>,
}

#[allow(dead_code)] // consumer: mem2reg (B3)
impl Subst {
    pub(crate) fn replace(&mut self, reg: RegId, with: Value) {
        let to = self.resolve(with);
        assert!(
            to != Value::Reg(reg),
            "substitution of {reg} closes a cycle"
        );
        let i = reg.0 as usize;
        if i >= self.map.len() {
            self.map.resize(i + 1, None);
        }
        self.map[i] = Some(to);
    }

    /// What `v` stands for once every replacement is applied.
    pub(crate) fn resolve(&mut self, v: Value) -> Value {
        let mut path = Vec::new();
        let mut cur = v;
        while let Value::Reg(r) = cur
            && let Some(Some(next)) = self.map.get(r.0 as usize)
        {
            path.push(r);
            cur = *next;
        }
        for r in path {
            self.map[r.0 as usize] = Some(cur);
        }
        cur
    }

    pub(crate) fn apply(&mut self, func: &mut Function) {
        for block in &mut func.blocks {
            for inst in &mut block.insts {
                for v in inst.kind.uses_mut() {
                    *v = self.resolve(*v);
                }
            }
            for v in block.term.uses_mut() {
                *v = self.resolve(*v);
            }
        }
    }
}

// ----- edits ----------------------------------------------------------------

/// Delete the blocks unreachable from `bb0` and renumber the rest densely,
/// keeping their order. Whether anything was removed.
#[allow(dead_code)] // consumer: mem2reg (B3)
pub(crate) fn remove_unreachable(func: &mut Function) -> bool {
    let cfg = Cfg::new(func);
    if cfg.rpo.len() == func.blocks.len() {
        return false;
    }
    let mut new_id = vec![None; func.blocks.len()];
    let mut next = 0;
    let mut changed = false;
    for (b, id) in new_id.iter_mut().enumerate() {
        if cfg.reachable(b) {
            *id = Some(BlockId(next));
            next += 1;
        } else if func.is_addr_taken(BlockId(b as u32)) {
            let block = &func.blocks[b];
            if !block.params.is_empty()
                || !block.insts.is_empty()
                || !matches!(block.term, Terminator::Ret(None))
            {
                changed = true;
            }
            *id = Some(BlockId(next));
            next += 1;
        } else {
            changed = true;
        }
    }
    if !changed {
        return false;
    }
    let blocks = std::mem::take(&mut func.blocks);
    for (b, mut block) in blocks.into_iter().enumerate() {
        let Some(id) = new_id[b] else {
            continue;
        };
        block.id = id;
        if !cfg.reachable(b) {
            block.params.clear();
            block.insts.clear();
            block.term = Terminator::Ret(None);
        } else {
            for inst in &mut block.insts {
                if let InstKind::BlockAddr { block: target, .. } = &mut inst.kind {
                    *target = new_id[target.0 as usize].expect("an addressed block survives");
                }
            }
            for edge in block.term.edges_mut() {
                edge.block = new_id[edge.block.0 as usize].expect("a reachable block's successor");
            }
        }
        func.blocks.push(block);
    }
    for (_, block) in &mut func.label_blocks {
        *block = new_id[block.0 as usize].expect("an addressed block survives");
    }
    true
}

/// Renumber registers densely from `%0`, in order of definition (block,
/// then its parameters before its instructions).
#[allow(dead_code)] // consumers: mem2reg (B3), before frame layout
pub(crate) fn renumber_regs(func: &mut Function) {
    let mut new_id: Vec<Option<RegId>> = vec![None; reg_bound(func) as usize];
    let mut next = 0;
    for block in &func.blocks {
        let params = block.params.iter().map(|p| p.reg);
        for dst in params.chain(block.insts.iter().filter_map(Inst::dst)) {
            new_id[dst.0 as usize] = Some(RegId(next));
            next += 1;
        }
    }
    let rename = |v: &mut Value| {
        if let Value::Reg(r) = v {
            *r = new_id[r.0 as usize].expect("every used register is defined");
        }
    };
    for block in &mut func.blocks {
        for param in &mut block.params {
            param.reg = new_id[param.reg.0 as usize].expect("renamed above");
        }
        for inst in &mut block.insts {
            if let Some(dst) = inst.kind.dst_mut() {
                *dst = new_id[dst.0 as usize].expect("renamed above");
            }
            inst.kind.uses_mut().for_each(rename);
        }
        block.term.uses_mut().for_each(rename);
    }
}

/// Drop the slots no instruction names and renumber the rest densely,
/// keeping their order; the first `params` slots (the parameters, which the
/// prologue writes) always stay, as `$0..$params`.
#[allow(dead_code)] // consumer: mem2reg (B3)
pub(crate) fn compact_slots(func: &mut Function, params: usize) {
    let mut used = vec![false; func.slots.len()];
    used[..params].fill(true);
    for inst in func.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(s) = inst.kind.slot() {
            used[s.0 as usize] = true;
        }
    }
    let mut new_id = vec![None; func.slots.len()];
    let mut slots = Vec::new();
    for (i, slot) in func.slots.iter().enumerate() {
        if used[i] {
            new_id[i] = Some(SlotId(slots.len() as u32));
            slots.push(*slot);
        }
    }
    func.slots = slots;
    for inst in func.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        if let Some(s) = inst.kind.slot_mut() {
            *s = new_id[s.0 as usize].expect("a named slot is kept");
        }
    }
}

/// Point edge `edge` (in `Terminator::edges` order) of block `block` at
/// `to`, arguments included.
#[allow(dead_code)] // consumers: the CFG passes (B5/B6)
pub(crate) fn retarget(func: &mut Function, block: usize, edge: usize, to: BlockCall) {
    let slot = func.blocks[block]
        .term
        .edges_mut()
        .nth(edge)
        .expect("the block has that edge");
    *slot = to;
}

/// Split each critical edge (from a block with several edges to one with
/// several incoming edges) that `split` selects: a new block, appended,
/// takes over the edge's target and arguments, and the edge branches to it
/// instead. Returns how many edges were split.
#[allow(dead_code)] // consumers: SSA destruction in the backend (B1, R*)
pub(crate) fn split_critical_edges(
    func: &mut Function,
    mut split: impl FnMut(&BlockCall) -> bool,
) -> usize {
    let mut incoming = vec![0usize; func.blocks.len()];
    for edge in func.blocks.iter().flat_map(|b| b.term.edges()) {
        incoming[edge.block.0 as usize] += 1;
    }
    let mut added = Vec::new();
    let first_new = func.blocks.len();
    for block in &mut func.blocks {
        if block.term.edges().count() < 2 {
            continue;
        }
        for edge in block.term.edges_mut() {
            if incoming[edge.block.0 as usize] < 2 || !split(edge) {
                continue;
            }
            let id = BlockId((first_new + added.len()) as u32);
            let target = std::mem::replace(edge, BlockCall::new(id));
            added.push(Block {
                params: vec![],
                id,
                insts: Vec::new(),
                term: Terminator::Br(target),
            });
        }
    }
    let count = added.len();
    func.blocks.extend(added);
    count
}

/// A builder for hand-written test functions, for this module's tests and
/// later pass tests: `Builder::new` starts `@f` with its parameter slots and
/// an empty `bb0`; `block` appends a block, `at` selects the block that
/// instructions and terminators go to, and `finish` wraps the function in a
/// one-function `Program` whose `Display` is the `--dump=ir` text.
#[cfg(test)]
pub(crate) mod build {
    use crate::diagnostic::Span;
    use crate::ir::*;
    use crate::types::Id;

    pub(crate) fn r(n: u32) -> Value {
        Value::Reg(RegId(n))
    }

    pub(crate) struct Builder {
        sig: Signature,
        func: Function,
        cur: usize,
    }

    // helpers for later pass tests too, so not every one is used here
    #[allow(dead_code)]
    impl Builder {
        pub(crate) fn new(params: &[AbiParam], ret: Option<AbiParam>) -> Self {
            let sig = Signature { params: params.to_vec(), ret, variadic: false };
            let slots = params.iter().map(|p| Slot::from(p.ty())).collect();
            let func = Function {
                id: FuncId::from_index(0),
                slots,
                blocks: Vec::new(),
                label_blocks: Vec::new(),
                span: Span { start: 0, end: 0, src: 0 },
            };
            let mut b = Builder { sig, func, cur: 0 };
            b.block();
            b
        }

        pub(crate) fn slot(&mut self, ty: Type) -> SlotId {
            self.func.slots.push(Slot::from(ty));
            SlotId(self.func.slots.len() as u32 - 1)
        }

        // a new block, `ret void` until given a terminator
        pub(crate) fn block(&mut self) -> BlockId {
            let id = BlockId(self.func.blocks.len() as u32);
            self.func.blocks.push(Block {
                params: vec![],
                id,
                insts: Vec::new(),
                term: Terminator::Ret(None),
            });
            id
        }

        pub(crate) fn at(&mut self, b: BlockId) -> &mut Self {
            self.cur = b.0 as usize;
            self
        }

        pub(crate) fn inst(&mut self, kind: InstKind) -> &mut Self {
            let span = self.func.span.clone();
            self.func.blocks[self.cur]
                .insts
                .push(Inst { fenv_access: false, kind, span });
            self
        }

        pub(crate) fn add(&mut self, dst: u32, lhs: Value, rhs: Value) -> &mut Self {
            let (op, ty, flags) = (IBinOp::Add, Type::I64, UbFlags::default());
            self.inst(InstKind::IBin { dst: RegId(dst), op, lhs, rhs, ty, flags })
        }

        pub(crate) fn load(&mut self, dst: u32, slot: SlotId) -> &mut Self {
            let ty = self.func.slots[slot.0 as usize].ty;
            self.inst(InstKind::Load { dst: RegId(dst), slot, ty, signed: true })
        }

        pub(crate) fn store(&mut self, slot: SlotId, val: Value) -> &mut Self {
            let ty = self.func.slots[slot.0 as usize].ty;
            self.inst(InstKind::Store { slot, val, ty })
        }

        pub(crate) fn term(&mut self, term: Terminator) -> &mut Self {
            self.func.blocks[self.cur].term = term;
            self
        }

        pub(crate) fn br(&mut self, to: BlockId) -> &mut Self {
            self.term(Terminator::br(to))
        }

        pub(crate) fn cond_br(
            &mut self,
            cond: Value,
            then_bb: BlockId,
            else_bb: BlockId,
        ) -> &mut Self {
            self.term(Terminator::cond_br(cond, then_bb, else_bb))
        }

        pub(crate) fn ret(&mut self, v: Option<Value>) -> &mut Self {
            self.term(Terminator::Ret(v))
        }

        // a parameter of the current block
        pub(crate) fn param(&mut self, reg: u32, ty: Type) -> &mut Self {
            let param = BlockParam { reg: RegId(reg), ty };
            self.func.blocks[self.cur].params.push(param);
            self
        }

        pub(crate) fn jump(&mut self, to: BlockId, args: Vec<Value>) -> &mut Self {
            self.term(Terminator::Br(BlockCall { block: to, args }))
        }

        pub(crate) fn finish(self) -> Program {
            let mut decls = IdTable::new();
            decls.push(FuncDecl {
                name: "f".into(),
                sig: self.sig,
                linkage: Linkage::External,
                weak: false,
                visibility: crate::types::Visibility::Default,
                emission: Default::default(),
                returns_twice: false,
                always_inline: false,
                no_inline: false,
                inline: Default::default(),
            });
            Program {
                decls,
                globals: IdTable::new(),
                funcs: vec![self.func],
                file_asm: vec![],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::build::{Builder, r};
    use super::*;
    use std::time::{Duration, Instant};

    fn b(n: u32) -> BlockId {
        BlockId(n)
    }

    // header bb1, latches bb2 (condbr back) and bb3, exit bb4, dead bb5
    fn loop_program() -> Program {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let blocks: Vec<BlockId> = (1..=5).map(|_| f.block()).collect();
        let [h, l1, l2, exit, dead] = blocks[..] else {
            unreachable!()
        };
        f.load(0, SlotId(0)).br(h);
        f.at(h).cond_br(r(0), l1, exit);
        f.at(l1).cond_br(r(0), l2, h);
        f.at(l2).br(h);
        f.at(exit).ret(Some(r(0)));
        f.at(dead).br(h);
        f.finish()
    }

    #[test]
    fn cfg_dominators_frontiers_and_loop_depth() {
        let prog = loop_program();
        let cfg = Cfg::new(&prog.funcs[0]);
        assert_eq!(
            cfg.succs,
            vec![vec![1], vec![2, 4], vec![3, 1], vec![1], vec![], vec![1]]
        );
        assert_eq!(cfg.preds[1], vec![0, 2, 3, 5]);
        assert_eq!(cfg.rpo, vec![0, 1, 4, 2, 3]);
        assert!(!cfg.reachable(5));
        assert_eq!(cfg.rpo_num(4), Some(2));
        let doms = Dominators::new(&cfg);
        let idoms: Vec<_> = (0..6).map(|x| doms.idom(x)).collect();
        assert_eq!(idoms, vec![None, Some(0), Some(1), Some(2), Some(1), None]);
        assert!(doms.dominates(1, 3) && !doms.dominates(2, 4) && !doms.dominates(5, 5));
        assert_eq!(doms.children(1), &[2, 4]);
        assert_eq!(doms.preorder(), &[0, 1, 2, 3, 4]);
        let df = doms.frontiers(&cfg);
        assert_eq!(df, vec![vec![], vec![1], vec![1], vec![1], vec![], vec![]]);
        assert_eq!(iterated_frontier(&df, [3]), vec![1]);
        assert_eq!(loop_depth(&cfg, &doms), vec![0, 1, 1, 1, 0, 0]);
    }

    #[test]
    fn irreducible_cycle_has_no_loop_depth() {
        // bb1 and bb2 form a cycle entered at both: neither dominates the other
        let mut f = Builder::new(&[], None);
        let (one, two, three) = (f.block(), f.block(), f.block());
        f.cond_br(Value::Const(1), one, two);
        f.at(one).br(two);
        f.at(two).cond_br(Value::Const(1), one, three);
        let prog = f.finish();
        let cfg = Cfg::new(&prog.funcs[0]);
        let doms = Dominators::new(&cfg);
        assert_eq!(doms.idom(1), Some(0));
        assert_eq!(doms.idom(2), Some(0));
        assert_eq!(loop_depth(&cfg, &doms), vec![0, 0, 0, 0]);
    }

    #[test]
    fn remove_unreachable_renumbers_in_order() {
        let mut prog = loop_program();
        // make bb2 dead too: the header's back edge from bb2 disappears
        prog.funcs[0].blocks[1].term = Terminator::cond_br(r(0), b(3), b(4));
        assert!(remove_unreachable(&mut prog.funcs[0]));
        assert!(!remove_unreachable(&mut prog.funcs[0]));
        assert_eq!(
            prog.to_string(),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    br bb1\n\
             bb1:\n    condbr %0, bb2, bb3\nbb2:\n    br bb1\nbb3:\n    ret %0\n}\n"
        );
    }

    #[test]
    fn def_use_and_substitution() {
        let mut f = Builder::new(&[], Some(AbiParam::i64()));
        f.add(0, Value::Const(1), Value::Const(2))
            .add(1, r(0), r(0))
            .add(2, r(1), Value::Const(3))
            .ret(Some(r(2)));
        let mut prog = f.finish();
        let func = &mut prog.funcs[0];
        assert_eq!(reg_bound(func), 3);
        let du = DefUse::new(func);
        let at = |at| Site { block: 0, at };
        assert_eq!(du.def(RegId(1)), Some(at(At::Inst(1))));
        assert_eq!(du.uses(RegId(0)), &[at(At::Inst(1)), at(At::Inst(1))]);
        assert_eq!(du.uses(RegId(2)), &[at(At::Term)]);
        assert_eq!(du.def(RegId(9)), None);
        assert!(du.uses(RegId(9)).is_empty());

        let mut subst = Subst::default();
        subst.replace(RegId(1), r(0));
        subst.replace(RegId(0), Value::Const(7));
        assert_eq!(subst.resolve(r(1)), Value::Const(7));
        subst.apply(func);
        let text = prog.to_string();
        assert!(
            text.contains("%1 = add i64 7, 7\n    %2 = add i64 7, 3\n    ret %2"),
            "{text}"
        );
    }

    // block parameters define registers: DefUse, reg_bound and renumbering
    // see them, and edge arguments are terminator uses
    #[test]
    fn block_parameters_are_definitions() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (head, exit) = (f.block(), f.block());
        f.load(10, SlotId(0))
            .jump(head, vec![r(10), Value::Const(0)]);
        f.at(head)
            .param(20, Type::I64)
            .param(21, Type::I64)
            .add(22, r(20), r(21))
            .term(Terminator::CondBr {
                cond: r(22),
                then_bb: BlockCall { block: head, args: vec![r(21), r(22)] },
                else_bb: BlockCall::new(exit),
            });
        f.at(exit).ret(Some(r(20)));
        let mut prog = f.finish();
        let func = &mut prog.funcs[0];
        assert_eq!(reg_bound(func), 23);
        let du = DefUse::new(func);
        assert_eq!(du.def(RegId(21)), Some(Site { block: 1, at: At::Param(1) }));
        let in_head = |at| Site { block: 1, at };
        assert_eq!(
            du.uses(RegId(21)),
            &[in_head(At::Inst(0)), in_head(At::Term)]
        );
        renumber_regs(func);
        assert_eq!(
            prog.to_string(),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    br bb1(%0, 0)\n\
             bb1(%1: i64, %2: i64):\n    %3 = add i64 %1, %2\n    condbr %3, bb1(%2, %3), bb2\n\
             bb2:\n    ret %1\n}\n"
        );
    }

    #[test]
    #[should_panic(expected = "closes a cycle")]
    fn substitution_cycle_panics() {
        let mut subst = Subst::default();
        subst.replace(RegId(1), r(0));
        subst.replace(RegId(0), r(1));
    }

    #[test]
    fn renumber_registers_and_compact_slots() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        f.slot(Type::I32); // never named: compacted away
        let used = f.slot(Type::I64);
        f.load(9, SlotId(0))
            .add(5, r(9), Value::Const(1))
            .store(used, r(5));
        let next = f.block();
        f.br(next).at(next).load(7, used).ret(Some(r(7)));
        let mut prog = f.finish();
        renumber_regs(&mut prog.funcs[0]);
        compact_slots(&mut prog.funcs[0], 1);
        assert_eq!(
            prog.to_string(),
            "fn @f(i64) -> i64 {\n    $0: i64\n    $1: i64\nbb0:\n    %0 = load i64 $0\n    \
             %1 = add i64 %0, 1\n    store i64 %1, $1\n    br bb1\n\
             bb1:\n    %2 = load i64 $1\n    ret %2\n}\n"
        );
    }

    #[test]
    fn split_only_selected_critical_edges() {
        let mut f = Builder::new(&[], None);
        let (one, two, three) = (f.block(), f.block(), f.block());
        f.term(Terminator::CondBr {
            cond: Value::Const(1),
            then_bb: BlockCall { block: two, args: vec![Value::Const(4)] },
            else_bb: BlockCall::new(one),
        });
        f.at(one).cond_br(Value::Const(0), two, three);
        let mut prog = f.finish();
        let func = &mut prog.funcs[0];
        assert_eq!(split_critical_edges(func, |e| !e.args.is_empty()), 1);
        assert_eq!(split_critical_edges(func, |_| true), 1);
        assert_eq!(split_critical_edges(func, |_| true), 0);
        retarget(
            func,
            1,
            1,
            BlockCall { block: two, args: vec![Value::Const(5)] },
        );
        assert_eq!(
            prog.to_string(),
            "fn @f() -> void {\nbb0:\n    condbr 1, bb4, bb1\nbb1:\n    condbr 0, bb5, bb2(5)\n\
             bb2:\n    ret void\nbb3:\n    ret void\nbb4:\n    br bb2(4)\nbb5:\n    br bb2\n}\n"
        );
    }

    // A switch has one edge per case plus its default, several of them
    // possibly to one block: every service sees each edge separately.
    #[test]
    fn switch_edges_reach_every_service() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (one, two) = (f.block(), f.block());
        f.load(0, SlotId(0)).term(Terminator::Switch {
            scrut: r(0),
            ty: Type::I64,
            signed: true,
            cases: vec![
                (1, 1, BlockCall { block: one, args: vec![r(0)] }),
                (2, 3, BlockCall::new(one)),
                (7, 7, BlockCall::new(two)),
            ],
            default: BlockCall::new(two),
        });
        f.at(one).ret(Some(r(0)));
        f.at(two).ret(Some(Value::Const(0)));
        let mut prog = f.finish();
        let func = &mut prog.funcs[0];
        let cfg = Cfg::new(func);
        assert_eq!(cfg.succs[0], vec![1, 1, 2, 2]);
        assert_eq!(
            (cfg.preds[1].clone(), cfg.preds[2].clone()),
            (vec![0, 0], vec![0, 0])
        );
        let doms = Dominators::new(&cfg);
        assert_eq!((doms.idom(1), doms.idom(2)), (Some(0), Some(0)));
        assert!(doms.frontiers(&cfg).iter().all(Vec::is_empty));
        assert_eq!(DefUse::new(func).uses(RegId(0)).len(), 3);

        let mut subst = Subst::default();
        subst.replace(RegId(0), Value::Const(9));
        subst.apply(func);
        assert_eq!(split_critical_edges(func, |e| !e.args.is_empty()), 1);
        assert_eq!(split_critical_edges(func, |_| true), 3);
        retarget(func, 0, 3, BlockCall::new(one));
        assert!(remove_unreachable(func));
        assert_eq!(
            prog.to_string(),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    \
             switch si64 9, default bb1, 1 -> bb3, 2..3 -> bb4, 7 -> bb5\n\
             bb1:\n    ret 9\nbb2:\n    ret 0\nbb3:\n    br bb1(9)\nbb4:\n    br bb1\n\
             bb5:\n    br bb2\n}\n"
        );
    }

    fn chain(n: usize) -> Function {
        let blocks = (0..n)
            .map(|i| {
                let term = if i + 1 < n {
                    Terminator::br(b(i as u32 + 1))
                } else {
                    Terminator::Ret(None)
                };
                Block { params: vec![], id: b(i as u32), insts: Vec::new(), term }
            })
            .collect();
        let span = crate::diagnostic::Span { start: 0, end: 0, src: 0 };
        Function {
            id: crate::types::Id::from_index(0),
            slots: vec![],
            blocks,
            label_blocks: Vec::new(),
            span,
        }
    }

    #[test]
    fn deep_chain_needs_no_recursion() {
        let func = chain(200_000);
        let cfg = Cfg::new(&func);
        assert_eq!(cfg.rpo.len(), 200_000);
        assert!(cfg.rpo.iter().enumerate().all(|(i, &x)| i == x));
        let doms = Dominators::new(&cfg);
        assert_eq!(doms.idom(199_999), Some(199_998));
        assert!(doms.dominates(0, 199_999));
        assert!(doms.frontiers(&cfg).iter().all(Vec::is_empty));
        assert!(loop_depth(&cfg, &doms).iter().all(|&d| d == 0));
    }

    // The ladder a_0..a_n / b_0..b_n (a_i -> a_{i+1}, a_i -> b_i, b_i -> b_{i+1})
    // is the classic quadratic case for dominance frontiers: every b_k has
    // idom a_0, so DF(a_i) = {b_i..b_n}. It bounds the cost of materializing
    // frontiers, now that a big switch is one block rather than a chain.
    #[test]
    fn dominance_frontiers_on_a_ladder_stay_fast() {
        let n = 2000usize;
        let (a, bb) = (|i: usize| b(i as u32), |i: usize| b((n + 1 + i) as u32));
        let mut blocks = Vec::new();
        for i in 0..=n {
            let term = if i < n {
                Terminator::cond_br(Value::Const(1), a(i + 1), bb(i))
            } else {
                Terminator::br(bb(n))
            };
            blocks.push(Block { params: vec![], id: a(i), insts: Vec::new(), term });
        }
        for i in 0..=n {
            let term = if i < n {
                Terminator::br(bb(i + 1))
            } else {
                Terminator::Ret(None)
            };
            blocks.push(Block { params: vec![], id: bb(i), insts: Vec::new(), term });
        }
        let mut func = chain(0);
        func.blocks = blocks;
        let start = Instant::now();
        let cfg = Cfg::new(&func);
        let doms = Dominators::new(&cfg);
        let df = doms.frontiers(&cfg);
        let idf = iterated_frontier(&df, [a(1).0 as usize]);
        let elapsed = start.elapsed();
        eprintln!("ladder of {n} rungs: frontiers in {elapsed:?}");
        assert!(elapsed < Duration::from_secs(30), "took {elapsed:?}");
        assert_eq!(df[a(1).0 as usize].len(), n);
        assert_eq!(df.iter().map(Vec::len).sum::<usize>(), n * (n + 1) / 2 + n);
        assert_eq!(idf, (1..=n).map(|i| bb(i).0 as usize).collect::<Vec<_>>());
    }

    struct XorShift(u64);

    impl XorShift {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    fn random_function(rng: &mut XorShift, n: usize) -> Function {
        let mut func = chain(0);
        for i in 0..n {
            let term = match rng.below(6) {
                0 => Terminator::Ret(None),
                1 | 2 => Terminator::br(b(rng.below(n) as u32)),
                5 => Terminator::Switch {
                    scrut: Value::Const(0),
                    ty: Type::I64,
                    signed: true,
                    cases: (0..1 + rng.below(4) as i128)
                        .map(|v| (v, v, BlockCall::new(b(rng.below(n) as u32))))
                        .collect(),
                    default: BlockCall::new(b(rng.below(n) as u32)),
                },
                _ => Terminator::cond_br(
                    Value::Const(1),
                    b(rng.below(n) as u32),
                    b(rng.below(n) as u32),
                ),
            };
            func.blocks
                .push(Block { params: vec![], id: b(i as u32), insts: Vec::new(), term });
        }
        func
    }

    // Dominator sets by the textbook iterative dataflow, as bitmasks.
    fn naive_dominators(cfg: &Cfg) -> Vec<u64> {
        let n = cfg.len();
        let mut dom: Vec<u64> = (0..n).map(|x| if x == 0 { 1 } else { u64::MAX }).collect();
        let mut changed = true;
        while changed {
            changed = false;
            for x in (1..n).filter(|&x| cfg.reachable(x)) {
                let meet = cfg.preds[x]
                    .iter()
                    .filter(|&&p| cfg.reachable(p))
                    .fold(u64::MAX, |m, &p| m & dom[p]);
                let new = meet | 1 << x;
                if new != dom[x] {
                    dom[x] = new;
                    changed = true;
                }
            }
        }
        dom
    }

    // Lengauer-Tarjan and everything built on it against brute force, on
    // random CFGs: irreducible cycles, self-loops, duplicate edges, edges
    // back into the entry and unreachable components all occur.
    #[test]
    fn analyses_match_brute_force_on_random_cfgs() {
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        let (mut irreducible, mut with_dead) = (0, 0);
        for _ in 0..10_000 {
            let n = 1 + rng.below(30);
            let mut func = random_function(&mut rng, n);
            let cfg = Cfg::new(&func);
            let doms = Dominators::new(&cfg);
            let dom = naive_dominators(&cfg);
            let reach: Vec<usize> = (0..n).filter(|&x| cfg.reachable(x)).collect();
            with_dead += usize::from(reach.len() < n);
            // a retreating edge (against reverse postorder) into a block that
            // does not dominate its source closes an irreducible cycle
            irreducible += usize::from(reach.iter().any(|&u| {
                cfg.succs[u]
                    .iter()
                    .any(|&v| cfg.rpo_num(v) <= cfg.rpo_num(u) && !doms.dominates(v, u))
            }));
            let mut sorted_rpo = cfg.rpo.clone();
            sorted_rpo.sort_unstable();
            assert_eq!(sorted_rpo, reach);
            assert_eq!(cfg.rpo[0], 0);
            assert_eq!(doms.preorder().len(), reach.len());
            for &y in &reach {
                for &x in &reach {
                    let naive = dom[y] >> x & 1 == 1;
                    assert_eq!(doms.dominates(x, y), naive, "{x} dom {y}");
                    if naive {
                        assert!(cfg.rpo_num(x) <= cfg.rpo_num(y));
                    }
                }
                // the immediate dominator is the strict dominator with the most dominators
                let idom = reach
                    .iter()
                    .copied()
                    .filter(|&x| x != y && dom[y] >> x & 1 == 1)
                    .max_by_key(|&x| dom[x].count_ones());
                assert_eq!(doms.idom(y), idom, "idom of {y}");
            }
            let df = doms.frontiers(&cfg);
            for &x in &reach {
                let strict = |y: usize| x != y && doms.dominates(x, y);
                let want: Vec<usize> = reach
                    .iter()
                    .copied()
                    .filter(|&y| cfg.preds[y].iter().any(|&p| doms.dominates(x, p)) && !strict(y))
                    .collect();
                assert_eq!(df[x], want, "DF({x})");
            }
            // the iterated frontier is the closure of DF over the set
            let defs: Vec<usize> = reach
                .iter()
                .copied()
                .filter(|_| rng.below(3) == 0)
                .collect();
            let mut closure: Vec<usize> = Vec::new();
            loop {
                let mut next: Vec<usize> = defs
                    .iter()
                    .chain(&closure)
                    .flat_map(|&d| df[d].clone())
                    .collect();
                next.sort_unstable();
                next.dedup();
                if next == closure {
                    break;
                }
                closure = next;
            }
            assert_eq!(iterated_frontier(&df, defs.iter().copied()), closure);
            // loop depth: count the headers h whose natural loop holds x,
            // found by forward search from x to a latch avoiding h
            let depth = loop_depth(&cfg, &doms);
            for &x in &reach {
                let count = reach
                    .iter()
                    .filter(|&&h| {
                        let latches: Vec<usize> = cfg.preds[h]
                            .iter()
                            .copied()
                            .filter(|&p| doms.dominates(h, p))
                            .collect();
                        if latches.is_empty() {
                            return false;
                        }
                        if x == h {
                            return true;
                        }
                        let mut seen = vec![false; n];
                        let mut stack = vec![x];
                        while let Some(v) = stack.pop() {
                            if v == h || std::mem::replace(&mut seen[v], true) {
                                continue;
                            }
                            if latches.contains(&v) {
                                return true;
                            }
                            stack.extend(&cfg.succs[v]);
                        }
                        false
                    })
                    .count();
                assert_eq!(depth[x], count as u32, "depth of {x}");
            }
            // removing the unreachable blocks keeps the reachable graph
            let old_succs = cfg.succs.clone();
            remove_unreachable(&mut func);
            let after = Cfg::new(&func);
            assert_eq!(after.len(), reach.len());
            assert_eq!(after.rpo.len(), reach.len());
            for (new, &old) in reach.iter().enumerate() {
                let mapped: Vec<usize> = old_succs[old]
                    .iter()
                    .map(|s| reach.binary_search(s).expect("kept"))
                    .collect();
                assert_eq!(after.succs[new], mapped);
            }
        }
        assert!(
            irreducible > 500 && with_dead > 500,
            "{irreducible} {with_dead}"
        );
    }
}
