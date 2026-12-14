//! CFG liveness and closed, whole-value intervals for the backend.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

use crate::ir::{Function, RegId, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveInterval {
    pub reg: RegId,
    pub first: usize,
    pub last: usize,
}

/// Visit the entry's reachable subgraph in reverse postorder. An explicit
/// DFS stack avoids recursion on long switch chains.
pub fn reverse_postorder(successors: &[Vec<usize>]) -> Vec<usize> {
    if successors.is_empty() {
        return Vec::new();
    }
    let mut postorder = Vec::new();
    let mut seen = vec![false; successors.len()];
    let mut stack = vec![(0, successors[0].iter())];
    seen[0] = true;
    while let Some((block, edges)) = stack.last_mut() {
        if let Some(&next) = edges.next() {
            if !seen[next] {
                seen[next] = true;
                stack.push((next, successors[next].iter()));
            }
        } else {
            postorder.push(*block);
            stack.pop();
        }
    }
    postorder.reverse();
    postorder
}

#[derive(Default)]
struct BlockLiveness {
    defs: HashSet<RegId>,
    live_in: HashSet<RegId>,
    live_out: HashSet<RegId>,
}

fn registers<'a>(values: impl Iterator<Item = &'a Value>) -> impl Iterator<Item = RegId> {
    values.filter_map(|value| match value {
        Value::Reg(reg) => Some(*reg),
        _ => None,
    })
}

/// Construct enclosing intervals for a verified function. A use and a def
/// at the same instruction overlap: selection can read an input anywhere
/// in the instruction's expansion. Dead defs still occupy their write
/// point. Unreachable definitions span the entire numbering so their
/// emitted code can retain distinct homes without affecting reachable
/// dataflow.
pub fn live_intervals(func: &Function) -> Vec<LiveInterval> {
    let successors: Vec<Vec<_>> = func
        .blocks
        .iter()
        .map(|block| {
            block
                .term
                .edges()
                .map(|edge| edge.block.0 as usize)
                .collect()
        })
        .collect();
    let order = reverse_postorder(&successors);
    let n = func.blocks.len();
    let mut preds = vec![Vec::new(); n];
    let mut states: Vec<BlockLiveness> = (0..n).map(|_| BlockLiveness::default()).collect();
    let mut queued = vec![false; n];
    for &b in &order {
        let block = &func.blocks[b];
        let state = &mut states[b];
        for inst in &block.insts {
            state
                .live_in
                .extend(registers(inst.kind.uses()).filter(|reg| !state.defs.contains(reg)));
            state.defs.extend(inst.dst());
        }
        state
            .live_in
            .extend(registers(block.term.uses()).filter(|reg| !state.defs.contains(reg)));
        for &succ in &successors[b] {
            preds[succ].push(b);
        }
        queued[b] = true;
    }

    // Initialize live-in with upward-exposed uses, then propagate successor
    // live-ins to a fixed point, stopping each value at its local definition.
    let mut worklist: VecDeque<_> = order.iter().rev().copied().collect();
    while let Some(b) = worklist.pop_front() {
        queued[b] = false;
        let out: HashSet<_> = successors[b]
            .iter()
            .flat_map(|&succ| states[succ].live_in.iter().copied())
            .collect();
        let state = &mut states[b];
        let old_len = state.live_in.len();
        state.live_in.extend(out.difference(&state.defs).copied());
        state.live_out = out;
        if state.live_in.len() != old_len {
            for &pred in &preds[b] {
                if !queued[pred] {
                    worklist.push_back(pred);
                    queued[pred] = true;
                }
            }
        }
    }

    let mut intervals = HashMap::new();
    let mut touch = |reg, point| {
        let range = intervals
            .entry(reg)
            .or_insert(LiveInterval { reg, first: point, last: point });
        range.first = range.first.min(point);
        range.last = range.last.max(point);
    };
    let mut reachable = vec![false; n];
    let mut point = 0;
    for b in order {
        reachable[b] = true;
        let block = &func.blocks[b];
        for &reg in &states[b].live_in {
            touch(reg, point);
        }
        for inst in &block.insts {
            point += 1;
            for reg in registers(inst.kind.uses()).chain(inst.dst()) {
                touch(reg, point);
            }
        }
        point += 1;
        for reg in registers(block.term.uses()).chain(states[b].live_out.iter().copied()) {
            touch(reg, point);
        }
        point += 1;
    }
    for (b, block) in func.blocks.iter().enumerate() {
        if !reachable[b] {
            for reg in block.insts.iter().filter_map(|inst| inst.dst()) {
                touch(reg, 0);
                touch(reg, usize::MAX);
            }
        }
    }
    let mut intervals: Vec<_> = intervals.into_values().collect();
    intervals.sort_unstable_by_key(|range| (range.first, range.reg.0));
    intervals
}

/// Assign slot indices in one size/alignment class. Intervals arrive in
/// start order. Strict expiration protects inputs and outputs of the same
/// instruction, including multi-step call and x87 expansions.
pub(super) fn pack_slots(intervals: Vec<LiveInterval>) -> (Vec<(RegId, usize)>, usize) {
    let mut active: BinaryHeap<Reverse<(usize, usize)>> = BinaryHeap::new();
    let mut free = Vec::new();
    let mut count = 0;
    let mut homes = Vec::with_capacity(intervals.len());
    for range in intervals {
        while let Some(&Reverse((last, slot))) = active.peek() {
            if last >= range.first {
                break;
            }
            active.pop();
            free.push(slot);
        }
        let slot = free.pop().unwrap_or_else(|| {
            let slot = count;
            count += 1;
            slot
        });
        homes.push((range.reg, slot));
        active.push(Reverse((range.last, slot)));
    }
    (homes, count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Span;
    use crate::ir::{Block, BlockId, FuncId, IBinOp, Inst, InstKind, Terminator, Type, UbFlags};
    use crate::types::Id;

    fn reg(id: u32) -> Value {
        Value::Reg(RegId(id))
    }

    fn def(id: u32, lhs: Value) -> Inst {
        Inst {
            kind: InstKind::IBin {
                dst: RegId(id),
                op: IBinOp::Add,
                lhs,
                rhs: Value::Const(1),
                ty: Type::I64,
                flags: UbFlags::default(),
            },
            span: Span { start: 0, end: 0, src: 0 },
        }
    }

    fn intervals(blocks: Vec<(Vec<Inst>, Terminator)>) -> Vec<LiveInterval> {
        let func = Function {
            id: FuncId::from_index(0),
            slots: vec![],
            blocks: blocks
                .into_iter()
                .enumerate()
                .map(|(b, (insts, term))| Block { id: BlockId(b as u32), insts, term })
                .collect(),
            span: Span { start: 0, end: 0, src: 0 },
        };
        live_intervals(&func)
    }

    fn range(id: u32, first: usize, last: usize) -> LiveInterval {
        LiveInterval { reg: RegId(id), first, last }
    }

    #[test]
    fn straight_line_sparse_ids_and_dead_def() {
        let got = intervals(vec![(
            vec![
                def(30, Value::Const(0)),
                def(4, reg(30)),
                def(u32::MAX, reg(4)),
            ],
            Terminator::Ret(Some(reg(4))),
        )]);
        assert_eq!(
            got,
            [range(30, 1, 2), range(4, 2, 4), range(u32::MAX, 3, 3)]
        );
    }

    #[test]
    fn diamond_extends_live_through_values_but_not_arm_locals() {
        let got = intervals(vec![
            (
                vec![def(0, Value::Const(1))],
                Terminator::cond_br(reg(0), BlockId(1), BlockId(2)),
            ),
            (vec![def(1, Value::Const(2))], Terminator::br(BlockId(3))),
            (vec![def(2, Value::Const(3))], Terminator::br(BlockId(3))),
            (vec![], Terminator::Ret(Some(reg(0)))),
        ]);
        assert_eq!(got, [range(0, 1, 10), range(2, 4, 4), range(1, 7, 7)]);
    }

    #[test]
    fn loop_carries_value_after_its_textually_last_use() {
        let got = intervals(vec![
            (vec![def(0, Value::Const(1))], Terminator::br(BlockId(1))),
            (
                vec![def(1, reg(0))],
                Terminator::cond_br(reg(1), BlockId(2), BlockId(3)),
            ),
            (vec![def(2, Value::Const(9))], Terminator::br(BlockId(1))),
            (vec![], Terminator::Ret(Some(reg(1)))),
        ]);
        assert_eq!(got, [range(0, 1, 10), range(1, 4, 7), range(2, 9, 9)]);
    }

    #[test]
    fn irreducible_loop_reaches_fixed_point() {
        let got = intervals(vec![
            (
                vec![def(0, Value::Const(1))],
                Terminator::cond_br(reg(0), BlockId(1), BlockId(2)),
            ),
            (vec![def(1, reg(0))], Terminator::br(BlockId(2))),
            (
                vec![def(2, Value::Const(2))],
                Terminator::cond_br(reg(2), BlockId(1), BlockId(3)),
            ),
            (vec![], Terminator::Ret(None)),
        ]);
        assert_eq!(got, [range(0, 1, 8), range(1, 4, 4), range(2, 7, 8)]);
    }

    #[test]
    fn unreachable_defs_keep_distinct_homes_without_extending_reachable_values() {
        let got = intervals(vec![
            (vec![def(0, Value::Const(1))], Terminator::Ret(Some(reg(0)))),
            (
                vec![def(1, reg(0)), def(2, reg(1))],
                Terminator::Ret(Some(reg(2))),
            ),
        ]);
        assert_eq!(
            got,
            [
                range(1, 0, usize::MAX),
                range(2, 0, usize::MAX),
                range(0, 1, 2)
            ]
        );
    }

    #[test]
    fn slots_reuse_only_after_a_closed_interval_ends() {
        let (homes, count) = pack_slots(vec![range(0, 1, 3), range(1, 3, 4), range(2, 4, 5)]);
        assert_eq!(homes, [(RegId(0), 0), (RegId(1), 1), (RegId(2), 0)]);
        assert_eq!(count, 2);
    }
}
