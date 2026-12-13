//! Independent structural and control-flow verifier for BB-form IR (XC-2,
//! MIR-STR-1/2/3).
//!
//! Checks block numbering, CFG edge bounds, single-definition SSA, parameter
//! and slot typing, scalar memory legality, call/return void contracts, and
//! control-flow availability: every register use in a reachable block must be
//! defined strictly earlier along every path from entry (equivalent to
//! dominance under SSA, computed directly on the CFG including irreducible
//! graphs — MIR-STR-3).

use std::collections::{HashMap, VecDeque};

use super::types::*;

pub fn verify(program: &Program) -> Result<(), String> {
    let mut defined: IdMap<FuncId, ()> = IdMap::new();
    for func in &program.funcs {
        let Some(decl) = program.decls.get(func.id) else {
            return Err(format!(
                "function references nonexistent declaration {}",
                func.id
            ));
        };
        if defined.insert(func.id, ()).is_some() {
            return Err(format!("function @{} defined more than once", decl.name));
        }
        verify_fn(&program.decls, decl, func).map_err(|e| format!("in @{}: {e}", decl.name))?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct DefSite {
    block: usize,
    inst: usize,
}

// Coarse value shape tracked per defined register so call arguments and
// returns can be verified against `Signature` without C typing.
#[derive(Clone, Copy)]
enum ValShape {
    IntPtr(usize),
    Float(Type),
}

impl ValShape {
    fn of_type(ty: Type) -> Result<Self, String> {
        if ty.is_float() {
            Ok(Self::Float(ty))
        } else if matches!(ty, Type::Void | Type::Agg { .. }) {
            Err(format!("non-scalar value type {ty}"))
        } else {
            Ok(Self::IntPtr(ty.size()))
        }
    }

    fn fits(self, target: Type) -> bool {
        if target.is_agg() || matches!(target, Type::Void) {
            return false;
        }
        match self {
            Self::Float(ty) => target.is_float() && ty == target,
            Self::IntPtr(bytes) => !target.is_float() && bytes <= target.size(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct BitSet {
    words: Vec<u64>,
}

impl BitSet {
    fn empty(len: usize) -> Self {
        Self { words: vec![0; len.div_ceil(64)] }
    }

    fn insert(&mut self, idx: usize) {
        self.words[idx / 64] |= 1u64 << (idx % 64);
    }

    fn contains(&self, idx: usize) -> bool {
        (self.words[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    fn intersect_with(&mut self, other: &Self) {
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a &= *b;
        }
    }
}

fn verify_fn(
    decls: &IdTable<FuncId, FuncDecl>,
    decl: &FuncDecl,
    func: &Function,
) -> Result<(), String> {
    if func.blocks.is_empty() {
        return Err("function has no blocks".into());
    }
    let params = &decl.sig.params;
    if func.slots.len() < params.len() {
        return Err(format!(
            "{} parameters but only {} stack slots",
            params.len(),
            func.slots.len()
        ));
    }
    for (i, param) in params.iter().enumerate() {
        let param_ty = param.ty();
        if func.slots[i] != param_ty {
            return Err(format!(
                "parameter {i} has type {param_ty} but stack slot ${i} has type {}",
                func.slots[i]
            ));
        }
    }

    let n = func.blocks.len();
    // Pass 1: validate block indexing, branch targets, instruction structure,
    // and single-definition SSA (recording each register's def site and shape).
    let mut def_site: HashMap<u32, DefSite> = HashMap::new();
    let mut def_shape: HashMap<u32, ValShape> = HashMap::new();
    for (i, block) in func.blocks.iter().enumerate() {
        if block.id.0 as usize != i {
            return Err(format!("block {} is stored at index {i}", block.id));
        }
        for (k, inst) in block.insts.iter().enumerate() {
            if let Some(dst) = inst.dst()
                && def_site
                    .insert(dst, DefSite { block: i, inst: k })
                    .is_some()
            {
                return Err(format!("register %{dst} defined more than once"));
            }
            if let Some((dst, shape)) = verify_inst_contract(decls, func, &inst.kind)? {
                def_shape.insert(dst, shape);
            }
        }
        if let Terminator::Ret(Some(_)) = &block.term
            && decl.sig.ret.is_none()
        {
            return Err(format!("{} returns a value from a void function", block.id));
        }
        for bb in term_targets(&block.term) {
            if bb.0 as usize >= n {
                return Err(format!("{} branches to nonexistent {bb}", block.id));
            }
        }
    }

    // Pass 2: compute entry reachability and block dominators on the CFG.
    let (reachable, dom) = compute_dominators(&func.blocks);

    // Pass 3: verify every register use is defined, available along every
    // control-flow path from entry, and type-compatible on calls and returns.
    for (i, block) in func.blocks.iter().enumerate() {
        for (k, inst) in block.insts.iter().enumerate() {
            for v in inst_uses(&inst.kind) {
                check_availability(v, i, Some(k), &def_site, &reachable, &dom)?;
            }
            if let InstKind::Call { callee, args, .. } = &inst.kind {
                let callee_decl = &decls[*callee];
                for (arg_idx, (arg, param)) in args.iter().zip(&callee_decl.sig.params).enumerate()
                {
                    check_value_param(
                        arg,
                        *param,
                        &def_shape,
                        &format!("argument {arg_idx} of call to @{}", callee_decl.name),
                    )?;
                }
            }
        }
        for v in term_uses(&block.term) {
            check_availability(v, i, None, &def_site, &reachable, &dom)?;
        }
        if let (Terminator::Ret(Some(v)), Some(ret)) = (&block.term, decl.sig.ret) {
            check_value_param(v, ret, &def_shape, "return value")?;
        }
    }
    Ok(())
}

fn verify_inst_contract(
    decls: &IdTable<FuncId, FuncDecl>,
    func: &Function,
    kind: &InstKind,
) -> Result<Option<(u32, ValShape)>, String> {
    if let Some(s) = inst_slot(kind)
        && s.0 as usize >= func.slots.len()
    {
        return Err(format!("access to nonexistent stack slot {s}"));
    }
    match kind {
        InstKind::IBin { dst, ty, .. } => {
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid integer operand type {ty}"));
            }
            Ok(Some((*dst, ValShape::of_type(*ty)?)))
        }
        InstKind::ICmp { dst, ty, .. } => {
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid integer operand type {ty}"));
            }
            Ok(Some((*dst, ValShape::IntPtr(1))))
        }
        InstKind::Convert { dst, kind, .. } => {
            let bytes = match kind {
                CastKind::Sext8 | CastKind::Zext8 => 1,
                CastKind::Sext16 | CastKind::Zext16 => 2,
                CastKind::Sext32 | CastKind::Zext32 => 4,
            };
            Ok(Some((*dst, ValShape::IntPtr(bytes))))
        }
        InstKind::Load { dst, slot, ty, .. } => {
            if func.slots[slot.0 as usize].is_agg() {
                return Err(format!("scalar access to aggregate slot {slot}"));
            }
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid scalar memory access type {ty}"));
            }
            Ok(Some((*dst, ValShape::of_type(*ty)?)))
        }
        InstKind::Store { slot, ty, .. } => {
            if func.slots[slot.0 as usize].is_agg() {
                return Err(format!("scalar access to aggregate slot {slot}"));
            }
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid scalar memory access type {ty}"));
            }
            Ok(None)
        }
        InstKind::SlotAddr { dst, .. } => Ok(Some((*dst, ValShape::IntPtr(Type::Ptr.size())))),
        InstKind::LoadPtr { dst, ty, .. } => {
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid scalar memory access type {ty}"));
            }
            Ok(Some((*dst, ValShape::of_type(*ty)?)))
        }
        InstKind::StorePtr { ty, .. } => {
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid scalar memory access type {ty}"));
            }
            Ok(None)
        }
        InstKind::Call { dst, callee, args } => {
            let Some(callee_decl) = decls.get(*callee) else {
                return Err(format!("call to nonexistent declaration {callee}"));
            };
            if args.len() != callee_decl.sig.params.len() {
                return Err(format!(
                    "call to @{} expects {} argument(s), got {}",
                    callee_decl.name,
                    callee_decl.sig.params.len(),
                    args.len()
                ));
            }
            match (dst, callee_decl.sig.ret) {
                (None, None) => Ok(None),
                (Some(dst), Some(ret)) => Ok(Some((*dst, ValShape::of_type(ret.ty())?))),
                _ => Err("call result does not match its return type".into()),
            }
        }
    }
}

fn check_value_param(
    v: &Value,
    param: AbiParam,
    def_shape: &HashMap<u32, ValShape>,
    ctx: &str,
) -> Result<(), String> {
    let target = param.ty();
    if target.is_agg() {
        return Err(format!("{ctx} has non-scalar parameter type {target}"));
    }
    match *v {
        Value::Const(_) if target.is_float() => {
            Err(format!("{ctx}: integer constant passed for {target}"))
        }
        Value::FConst(_) if !target.is_float() => {
            Err(format!("{ctx}: float constant passed for {target}"))
        }
        Value::Reg(r) => {
            let shape = def_shape[&r];
            if !shape.fits(target) {
                return Err(format!("{ctx}: register %{r} does not match {target}"));
            }
            Ok(())
        }
        Value::Const(_) | Value::FConst(_) => Ok(()),
    }
}

/// Reachability from entry (`bb0`) and iterative dominator bitsets over
/// reachable blocks. Iterative intersection works on arbitrary CFGs, including
/// irreducible loops (MIR-STR-3).
fn compute_dominators(blocks: &[Block]) -> (Vec<bool>, Vec<BitSet>) {
    let n = blocks.len();
    let mut reachable = vec![false; n];
    let mut worklist = VecDeque::new();
    reachable[0] = true;
    worklist.push_back(0usize);
    while let Some(b) = worklist.pop_front() {
        for target in term_targets(&blocks[b].term) {
            let t = target.0 as usize;
            if !reachable[t] {
                reachable[t] = true;
                worklist.push_back(t);
            }
        }
    }

    // Only reachable predecessors lie on paths from entry.
    let mut preds = vec![Vec::new(); n];
    for (b, block) in blocks.iter().enumerate() {
        if !reachable[b] {
            continue;
        }
        for target in term_targets(&block.term) {
            preds[target.0 as usize].push(b);
        }
    }

    let mut all_reachable = BitSet::empty(n);
    for (b, &is_reach) in reachable.iter().enumerate() {
        if is_reach {
            all_reachable.insert(b);
        }
    }

    let mut dom = vec![BitSet::empty(n); n];
    dom[0].insert(0);
    for b in 1..n {
        if reachable[b] {
            dom[b] = all_reachable.clone();
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for b in 1..n {
            if !reachable[b] {
                continue;
            }
            let mut next = dom[preds[b][0]].clone();
            for &p in &preds[b][1..] {
                next.intersect_with(&dom[p]);
            }
            next.insert(b);
            if next != dom[b] {
                dom[b] = next;
                changed = true;
            }
        }
    }

    (reachable, dom)
}

fn check_availability(
    v: &Value,
    use_block: usize,
    use_inst: Option<usize>,
    def_site: &HashMap<u32, DefSite>,
    reachable: &[bool],
    dom: &[BitSet],
) -> Result<(), String> {
    let Value::Reg(n) = *v else {
        return Ok(());
    };
    let Some(&def) = def_site.get(&n) else {
        return Err(format!("use of undefined register %{n}"));
    };
    if def.block == use_block {
        if let Some(use_idx) = use_inst {
            if def.inst == use_idx {
                return Err(format!(
                    "register %{n} used by its own definition in bb{use_block}"
                ));
            }
            if def.inst > use_idx {
                return Err(format!(
                    "register %{n} used before its definition in bb{use_block}"
                ));
            }
        }
        return Ok(());
    }
    if reachable[use_block] && !dom[use_block].contains(def.block) {
        return Err(format!(
            "register %{n} used in bb{use_block} is not available on all paths from entry (defined in bb{})",
            def.block
        ));
    }
    Ok(())
}

// Exhaustive over `InstKind` so any new instruction teaches the verifier its uses.
fn inst_uses(kind: &InstKind) -> Vec<&Value> {
    match kind {
        InstKind::IBin { lhs, rhs, .. } | InstKind::ICmp { lhs, rhs, .. } => vec![lhs, rhs],
        InstKind::Convert { val, .. }
        | InstKind::Store { val, .. }
        | InstKind::LoadPtr { addr: val, .. } => vec![val],
        InstKind::StorePtr { addr, val, .. } => vec![addr, val],
        InstKind::Load { .. } | InstKind::SlotAddr { .. } => vec![],
        InstKind::Call { args, .. } => args.iter().collect(),
    }
}

// Exhaustive over `InstKind` so any new slot-touching instruction is checked.
fn inst_slot(kind: &InstKind) -> Option<SlotId> {
    match kind {
        InstKind::Load { slot, .. }
        | InstKind::Store { slot, .. }
        | InstKind::SlotAddr { slot, .. } => Some(*slot),
        InstKind::IBin { .. }
        | InstKind::ICmp { .. }
        | InstKind::Convert { .. }
        | InstKind::LoadPtr { .. }
        | InstKind::StorePtr { .. }
        | InstKind::Call { .. } => None,
    }
}

fn term_uses(term: &Terminator) -> Vec<&Value> {
    match term {
        Terminator::Ret(v) => v.iter().collect(),
        Terminator::Br(_) => vec![],
        Terminator::CondBr { cond, .. } => vec![cond],
    }
}

fn term_targets(term: &Terminator) -> Vec<BlockId> {
    match term {
        Terminator::Ret(_) => vec![],
        Terminator::Br(bb) => vec![*bb],
        Terminator::CondBr { then_bb, else_bb, .. } => vec![*then_bb, *else_bb],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Span;
    use crate::types::Id;

    fn span() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    fn ibin(dst: u32, lhs: Value, rhs: Value) -> Inst {
        let kind = InstKind::IBin {
            dst,
            op: IBinOp::Add,
            lhs,
            rhs,
            ty: Type::I32,
            flags: UbFlags::default(),
        };
        Inst { kind, span: span() }
    }

    fn func(slots: Vec<Type>, blocks: Vec<Block>) -> Program {
        let mut decls = IdTable::new();
        let id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::signed(NarrowInt::I32)) },
        });
        let f = Function { id, slots, blocks, span: span() };
        Program { decls, funcs: vec![f], data: vec![] }
    }

    #[test]
    fn accepts_well_formed() {
        let block = Block {
            id: BlockId(0),
            insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
            term: Terminator::Ret(Some(Value::Reg(0))),
        };
        assert!(verify(&func(vec![], vec![block])).is_ok());
    }

    #[test]
    fn rejects_empty_function() {
        assert!(verify(&func(vec![], vec![])).is_err());
    }

    #[test]
    fn rejects_dangling_branch_target() {
        let block = Block {
            id: BlockId(0),
            insts: vec![],
            term: Terminator::Br(BlockId(7)),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn rejects_undefined_register_use() {
        let block = Block {
            id: BlockId(0),
            insts: vec![],
            term: Terminator::Ret(Some(Value::Reg(3))),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn rejects_double_definition() {
        let block = Block {
            id: BlockId(0),
            insts: vec![
                ibin(0, Value::Const(1), Value::Const(2)),
                ibin(0, Value::Const(3), Value::Const(4)),
            ],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn accepts_slot_load_store() {
        let insts = vec![
            Inst {
                kind: InstKind::Store { slot: SlotId(0), val: Value::Const(7), ty: Type::I32 },
                span: span(),
            },
            Inst {
                kind: InstKind::Load { dst: 0, slot: SlotId(0), ty: Type::I32, signed: true },
                span: span(),
            },
        ];
        let block = Block {
            id: BlockId(0),
            insts,
            term: Terminator::Ret(Some(Value::Reg(0))),
        };
        assert!(verify(&func(vec![Type::I32], vec![block])).is_ok());
    }

    #[test]
    fn rejects_out_of_range_slot() {
        let inst = Inst {
            kind: InstKind::Store { slot: SlotId(1), val: Value::Const(7), ty: Type::I32 },
            span: span(),
        };
        let block = Block { id: BlockId(0), insts: vec![inst], term: Terminator::Ret(None) };
        assert!(verify(&func(vec![Type::I32], vec![block])).is_err());
    }

    #[test]
    fn rejects_use_before_def_in_same_block() {
        let block = Block {
            id: BlockId(0),
            insts: vec![
                ibin(1, Value::Reg(0), Value::Const(1)),
                ibin(0, Value::Const(2), Value::Const(3)),
            ],
            term: Terminator::Ret(Some(Value::Reg(1))),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn rejects_self_referential_instruction() {
        let block = Block {
            id: BlockId(0),
            insts: vec![ibin(0, Value::Reg(0), Value::Const(1))],
            term: Terminator::Ret(Some(Value::Reg(0))),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn accepts_dominating_def_across_diamond() {
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::CondBr {
                    cond: Value::Reg(0),
                    then_bb: BlockId(1),
                    else_bb: BlockId(2),
                },
            },
            Block {
                id: BlockId(1),
                insts: vec![ibin(1, Value::Reg(0), Value::Const(3))],
                term: Terminator::Br(BlockId(3)),
            },
            Block {
                id: BlockId(2),
                insts: vec![ibin(2, Value::Reg(0), Value::Const(4))],
                term: Terminator::Br(BlockId(3)),
            },
            Block {
                id: BlockId(3),
                insts: vec![ibin(3, Value::Reg(0), Value::Const(5))],
                term: Terminator::Ret(Some(Value::Reg(3))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_ok());
    }

    #[test]
    fn rejects_use_across_sibling_branches() {
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::Const(1),
                    then_bb: BlockId(1),
                    else_bb: BlockId(2),
                },
            },
            Block {
                id: BlockId(1),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Ret(Some(Value::Reg(0))),
            },
            Block {
                id: BlockId(2),
                insts: vec![ibin(1, Value::Reg(0), Value::Const(3))],
                term: Terminator::Ret(Some(Value::Reg(1))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_use_at_join_defined_only_on_one_branch() {
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::Const(1),
                    then_bb: BlockId(1),
                    else_bb: BlockId(2),
                },
            },
            Block {
                id: BlockId(1),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Br(BlockId(3)),
            },
            Block {
                id: BlockId(2),
                insts: vec![],
                term: Terminator::Br(BlockId(3)),
            },
            Block {
                id: BlockId(3),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Reg(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_use_in_loop_header_defined_in_body() {
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Br(BlockId(1)),
            },
            Block {
                id: BlockId(1),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::Reg(0),
                    then_bb: BlockId(2),
                    else_bb: BlockId(3),
                },
            },
            Block {
                id: BlockId(2),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Br(BlockId(1)),
            },
            Block {
                id: BlockId(3),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn accepts_dominating_def_across_irreducible_loop() {
        // bb0 enters both bb1 and bb2, which mutually branch to each other.
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::CondBr {
                    cond: Value::Reg(0),
                    then_bb: BlockId(1),
                    else_bb: BlockId(2),
                },
            },
            Block {
                id: BlockId(1),
                insts: vec![ibin(1, Value::Reg(0), Value::Const(10))],
                term: Terminator::CondBr {
                    cond: Value::Reg(1),
                    then_bb: BlockId(2),
                    else_bb: BlockId(3),
                },
            },
            Block {
                id: BlockId(2),
                insts: vec![ibin(2, Value::Reg(0), Value::Const(20))],
                term: Terminator::CondBr {
                    cond: Value::Reg(2),
                    then_bb: BlockId(1),
                    else_bb: BlockId(3),
                },
            },
            Block {
                id: BlockId(3),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Reg(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_ok());
    }

    #[test]
    fn rejects_non_dominating_def_in_irreducible_loop() {
        // bb0 -> {bb1, bb2}, bb1 <-> bb2: %1 defined in bb1 is not available on bb0 -> bb2.
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::Const(1),
                    then_bb: BlockId(1),
                    else_bb: BlockId(2),
                },
            },
            Block {
                id: BlockId(1),
                insts: vec![ibin(1, Value::Const(1), Value::Const(2))],
                term: Terminator::Br(BlockId(2)),
            },
            Block {
                id: BlockId(2),
                insts: vec![ibin(2, Value::Reg(1), Value::Const(3))],
                term: Terminator::CondBr {
                    cond: Value::Reg(2),
                    then_bb: BlockId(1),
                    else_bb: BlockId(3),
                },
            },
            Block {
                id: BlockId(3),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_reachable_use_of_def_in_unreachable_block() {
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Reg(0))),
            },
            Block {
                id: BlockId(1),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Ret(Some(Value::Reg(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_use_before_def_inside_unreachable_block() {
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            },
            Block {
                id: BlockId(1),
                insts: vec![
                    ibin(1, Value::Reg(0), Value::Const(1)),
                    ibin(0, Value::Const(2), Value::Const(3)),
                ],
                term: Terminator::Ret(Some(Value::Reg(1))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn accepts_unreachable_block_using_entry_def() {
        let blocks = vec![
            Block {
                id: BlockId(0),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Ret(Some(Value::Reg(0))),
            },
            Block {
                id: BlockId(1),
                insts: vec![ibin(1, Value::Reg(0), Value::Const(3))],
                term: Terminator::Ret(Some(Value::Reg(1))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_ok());
    }

    #[test]
    fn rejects_param_slot_type_mismatch_and_invalid_scalar_access() {
        let mut decls = IdTable::new();
        let id = decls.push(FuncDecl {
            name: "bad_param".into(),
            sig: Signature { params: vec![AbiParam::signed(NarrowInt::I32)], ret: None },
        });
        let f = Function {
            id,
            slots: vec![Type::I64],
            blocks: vec![Block { id: BlockId(0), insts: vec![], term: Terminator::Ret(None) }],
            span: span(),
        };
        assert!(verify(&Program { decls, funcs: vec![f], data: vec![] }).is_err());

        let bad_load = Inst {
            kind: InstKind::LoadPtr {
                dst: 0,
                addr: Value::Const(0),
                ty: Type::Void,
                signed: false,
            },
            span: span(),
        };
        let block = Block {
            id: BlockId(0),
            insts: vec![bad_load],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn rejects_malformed_calls_and_declarations() {
        let mut decls = IdTable::new();
        let ext = decls.push(FuncDecl {
            name: "ext".into(),
            sig: Signature {
                params: vec![
                    AbiParam::signed(NarrowInt::I8),
                    AbiParam::signed(NarrowInt::I32),
                ],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
            },
        });
        let void_ext = decls.push(FuncDecl {
            name: "vext".into(),
            sig: Signature { params: vec![], ret: None },
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::signed(NarrowInt::I32)) },
        });

        // Nonexistent callee declaration.
        let missing = FuncId::from_index(42);
        let bad_callee = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst {
                        kind: InstKind::Call { dst: None, callee: missing, args: vec![] },
                        span: span(),
                    }],
                    term: Terminator::Ret(Some(Value::Const(0))),
                }],
                span: span(),
            }],
            data: vec![],
        };
        assert!(verify(&bad_callee).is_err());

        // Wrong argument count.
        let wrong_arity = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst {
                        kind: InstKind::Call {
                            dst: Some(0),
                            callee: ext,
                            args: vec![Value::Const(1)],
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(Some(Value::Reg(0))),
                }],
                span: span(),
            }],
            data: vec![],
        };
        assert!(verify(&wrong_arity).is_err());

        // Void call defining a destination register.
        let void_with_dst = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst {
                        kind: InstKind::Call { dst: Some(0), callee: void_ext, args: vec![] },
                        span: span(),
                    }],
                    term: Terminator::Ret(Some(Value::Const(0))),
                }],
                span: span(),
            }],
            data: vec![],
        };
        assert!(verify(&void_with_dst).is_err());

        // Passing an un-narrowed i64 register to an i8 parameter.
        let wide_to_narrow = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![Type::I64],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![
                        Inst {
                            kind: InstKind::Load {
                                dst: 0,
                                slot: SlotId(0),
                                ty: Type::I64,
                                signed: true,
                            },
                            span: span(),
                        },
                        Inst {
                            kind: InstKind::Call {
                                dst: Some(1),
                                callee: ext,
                                args: vec![Value::Reg(0), Value::Const(2)],
                            },
                            span: span(),
                        },
                    ],
                    term: Terminator::Ret(Some(Value::Reg(1))),
                }],
                span: span(),
            }],
            data: vec![],
        };
        assert!(verify(&wide_to_narrow).is_err());

        // Passing a float constant to an integer parameter.
        let float_to_int = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst {
                        kind: InstKind::Call {
                            dst: Some(0),
                            callee: ext,
                            args: vec![Value::FConst(2.0), Value::Const(2)],
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(Some(Value::Reg(0))),
                }],
                span: span(),
            }],
            data: vec![],
        };
        assert!(verify(&float_to_int).is_err());

        // Duplicate function definition for the same FuncId.
        let dup_def = Program {
            decls,
            funcs: vec![
                Function {
                    id: f_id,
                    slots: vec![],
                    blocks: vec![Block {
                        id: BlockId(0),
                        insts: vec![],
                        term: Terminator::Ret(Some(Value::Const(0))),
                    }],
                    span: span(),
                },
                Function {
                    id: f_id,
                    slots: vec![],
                    blocks: vec![Block {
                        id: BlockId(0),
                        insts: vec![],
                        term: Terminator::Ret(Some(Value::Const(1))),
                    }],
                    span: span(),
                },
            ],
            data: vec![],
        };
        assert!(verify(&dup_def).is_err());
    }

    fn expect_err(prog: &Program, needle: &str) {
        let e = verify(prog).expect_err("expected verifier error");
        assert!(e.contains(needle), "expected {needle:?} in {e:?}");
    }

    fn inst(kind: InstKind) -> Inst {
        Inst { kind, span: span() }
    }

    fn load(dst: u32, slot: u32, ty: Type) -> Inst {
        inst(InstKind::Load { dst, slot: SlotId(slot), ty, signed: true })
    }

    fn call_inst(dst: Option<u32>, callee: FuncId, args: Vec<Value>) -> Inst {
        inst(InstKind::Call { dst, callee, args })
    }

    fn blk(id: u32, insts: Vec<Inst>, term: Terminator) -> Block {
        Block { id: BlockId(id), insts, term }
    }

    fn i32_ret() -> Option<AbiParam> {
        Some(AbiParam::signed(NarrowInt::I32))
    }

    fn custom(
        params: Vec<AbiParam>,
        ret: Option<AbiParam>,
        slots: Vec<Type>,
        blocks: Vec<Block>,
    ) -> Program {
        let mut decls = IdTable::new();
        let id = decls.push(FuncDecl { name: "f".into(), sig: Signature { params, ret } });
        Program {
            decls,
            funcs: vec![Function { id, slots, blocks, span: span() }],
            data: vec![],
        }
    }

    fn ext_prog(
        ext_params: Vec<AbiParam>,
        ext_ret: Option<AbiParam>,
        f_ret: Option<AbiParam>,
        f_slots: Vec<Type>,
        make_blocks: impl FnOnce(FuncId) -> Vec<Block>,
    ) -> Program {
        let mut decls = IdTable::new();
        let ext = decls.push(FuncDecl {
            name: "ext".into(),
            sig: Signature { params: ext_params, ret: ext_ret },
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: f_ret },
        });
        let blocks = make_blocks(ext);
        Program {
            decls,
            funcs: vec![Function { id: f_id, slots: f_slots, blocks, span: span() }],
            data: vec![],
        }
    }

    #[test]
    fn accepts_loop_branch_and_call() {
        let prog = ext_prog(
            vec![AbiParam::signed(NarrowInt::I32)],
            i32_ret(),
            i32_ret(),
            vec![Type::I32],
            |ext| {
                vec![
                    blk(
                        0,
                        vec![
                            load(0, 0, Type::I32),
                            call_inst(Some(1), ext, vec![Value::Reg(0)]),
                        ],
                        Terminator::Br(BlockId(1)),
                    ),
                    blk(
                        1,
                        vec![inst(InstKind::ICmp {
                            dst: 2,
                            pred: IPred::Ne,
                            lhs: Value::Reg(1),
                            rhs: Value::Const(0),
                            ty: Type::I32,
                        })],
                        Terminator::CondBr {
                            cond: Value::Reg(2),
                            then_bb: BlockId(2),
                            else_bb: BlockId(3),
                        },
                    ),
                    blk(
                        2,
                        vec![ibin(3, Value::Reg(1), Value::Const(1))],
                        Terminator::Br(BlockId(1)),
                    ),
                    blk(3, vec![], Terminator::Ret(Some(Value::Reg(1)))),
                ]
            },
        );
        assert!(verify(&prog).is_ok(), "loop+branch+call should verify");
    }

    #[test]
    fn rejects_nonexistent_function_decl() {
        let mut prog = func(
            vec![],
            vec![blk(0, vec![], Terminator::Ret(Some(Value::Const(0))))],
        );
        prog.funcs[0].id = FuncId::from_index(99);
        expect_err(&prog, "function references nonexistent declaration f99");
    }

    #[test]
    fn rejects_too_few_slots_for_params() {
        let prog = custom(
            vec![AbiParam::signed(NarrowInt::I32)],
            None,
            vec![],
            vec![blk(0, vec![], Terminator::Ret(None))],
        );
        expect_err(&prog, "1 parameters but only 0 stack slots");
    }

    #[test]
    fn rejects_block_id_index_mismatch() {
        let prog = func(
            vec![],
            vec![blk(1, vec![], Terminator::Ret(Some(Value::Const(0))))],
        );
        expect_err(&prog, "block bb1 is stored at index 0");
    }

    #[test]
    fn rejects_ibin_and_icmp_invalid_operand_types() {
        let void_ibin = func(
            vec![],
            vec![blk(
                0,
                vec![inst(InstKind::IBin {
                    dst: 0,
                    op: IBinOp::Add,
                    lhs: Value::Const(1),
                    rhs: Value::Const(2),
                    ty: Type::Void,
                    flags: UbFlags::default(),
                })],
                Terminator::Ret(None),
            )],
        );
        expect_err(&void_ibin, "invalid integer operand type void");
        let agg_icmp = func(
            vec![],
            vec![blk(
                0,
                vec![inst(InstKind::ICmp {
                    dst: 0,
                    pred: IPred::Eq,
                    lhs: Value::Const(1),
                    rhs: Value::Const(2),
                    ty: Type::Agg { size: 4, align: 4 },
                })],
                Terminator::Ret(None),
            )],
        );
        expect_err(&agg_icmp, "invalid integer operand type agg(4, align 4)");
    }

    #[test]
    fn rejects_scalar_access_to_aggregate_slot() {
        let agg = Type::Agg { size: 4, align: 4 };
        let load_prog = func(
            vec![agg],
            vec![blk(0, vec![load(0, 0, Type::I32)], Terminator::Ret(None))],
        );
        expect_err(&load_prog, "scalar access to aggregate slot $0");
        let store_prog = func(
            vec![agg],
            vec![blk(
                0,
                vec![inst(InstKind::Store {
                    slot: SlotId(0),
                    val: Value::Const(1),
                    ty: Type::I32,
                })],
                Terminator::Ret(None),
            )],
        );
        expect_err(&store_prog, "scalar access to aggregate slot $0");
    }

    #[test]
    fn rejects_invalid_scalar_memory_access_types() {
        let void_load = func(
            vec![Type::I32],
            vec![blk(0, vec![load(0, 0, Type::Void)], Terminator::Ret(None))],
        );
        expect_err(&void_load, "invalid scalar memory access type void");
        let agg_store = func(
            vec![Type::I32],
            vec![blk(
                0,
                vec![inst(InstKind::Store {
                    slot: SlotId(0),
                    val: Value::Const(1),
                    ty: Type::Agg { size: 4, align: 4 },
                })],
                Terminator::Ret(None),
            )],
        );
        expect_err(
            &agg_store,
            "invalid scalar memory access type agg(4, align 4)",
        );
        let agg_load_ptr = func(
            vec![],
            vec![blk(
                0,
                vec![inst(InstKind::LoadPtr {
                    dst: 0,
                    addr: Value::Const(0),
                    ty: Type::Agg { size: 4, align: 4 },
                    signed: false,
                })],
                Terminator::Ret(None),
            )],
        );
        expect_err(
            &agg_load_ptr,
            "invalid scalar memory access type agg(4, align 4)",
        );
        let void_store_ptr = func(
            vec![],
            vec![blk(
                0,
                vec![inst(InstKind::StorePtr {
                    addr: Value::Const(0),
                    val: Value::Const(1),
                    ty: Type::Void,
                })],
                Terminator::Ret(None),
            )],
        );
        expect_err(&void_store_ptr, "invalid scalar memory access type void");
    }

    #[test]
    fn rejects_dangling_condbr_target() {
        let prog = func(
            vec![],
            vec![blk(
                0,
                vec![],
                Terminator::CondBr {
                    cond: Value::Const(1),
                    then_bb: BlockId(0),
                    else_bb: BlockId(7),
                },
            )],
        );
        expect_err(&prog, "bb0 branches to nonexistent bb7");
    }

    #[test]
    fn rejects_ret_value_in_void_function() {
        let prog = custom(
            vec![],
            None,
            vec![],
            vec![blk(0, vec![], Terminator::Ret(Some(Value::Const(0))))],
        );
        expect_err(&prog, "bb0 returns a value from a void function");
    }

    #[test]
    fn rejects_nonvoid_call_missing_dst() {
        let prog = ext_prog(vec![], i32_ret(), i32_ret(), vec![], |ext| {
            vec![blk(
                0,
                vec![call_inst(None, ext, vec![])],
                Terminator::Ret(Some(Value::Const(0))),
            )]
        });
        expect_err(&prog, "call result does not match its return type");
    }

    #[test]
    fn rejects_call_int_const_for_float_param() {
        let prog = ext_prog(
            vec![AbiParam::wide(Type::F64).unwrap()],
            None,
            i32_ret(),
            vec![],
            |ext| {
                vec![blk(
                    0,
                    vec![call_inst(None, ext, vec![Value::Const(1)])],
                    Terminator::Ret(Some(Value::Const(0))),
                )]
            },
        );
        expect_err(
            &prog,
            "argument 0 of call to @ext: integer constant passed for f64",
        );
    }

    #[test]
    fn rejects_call_agg_param() {
        let prog = ext_prog(
            vec![AbiParam::wide(Type::Agg { size: 4, align: 4 }).unwrap()],
            None,
            i32_ret(),
            vec![],
            |ext| {
                vec![blk(
                    0,
                    vec![call_inst(None, ext, vec![Value::Const(1)])],
                    Terminator::Ret(Some(Value::Const(0))),
                )]
            },
        );
        expect_err(
            &prog,
            "argument 0 of call to @ext has non-scalar parameter type agg(4, align 4)",
        );
    }

    #[test]
    fn rejects_call_float_reg_for_int_param() {
        let prog = ext_prog(
            vec![AbiParam::signed(NarrowInt::I32)],
            None,
            i32_ret(),
            vec![Type::F64],
            |ext| {
                vec![blk(
                    0,
                    vec![
                        load(0, 0, Type::F64),
                        call_inst(None, ext, vec![Value::Reg(0)]),
                    ],
                    Terminator::Ret(Some(Value::Const(0))),
                )]
            },
        );
        expect_err(
            &prog,
            "argument 0 of call to @ext: register %0 does not match i32",
        );
    }

    #[test]
    fn rejects_call_arg_undefined_reg() {
        let prog = ext_prog(
            vec![AbiParam::signed(NarrowInt::I32)],
            i32_ret(),
            i32_ret(),
            vec![],
            |ext| {
                vec![blk(
                    0,
                    vec![call_inst(Some(0), ext, vec![Value::Reg(9)])],
                    Terminator::Ret(Some(Value::Reg(0))),
                )]
            },
        );
        expect_err(&prog, "use of undefined register %9");
    }

    #[test]
    fn rejects_slotaddr_out_of_range_slot() {
        let prog = func(
            vec![],
            vec![blk(
                0,
                vec![inst(InstKind::SlotAddr { dst: 0, slot: SlotId(9) })],
                Terminator::Ret(None),
            )],
        );
        expect_err(&prog, "access to nonexistent stack slot $9");
    }

    #[test]
    fn rejects_condbr_cond_undefined_reg() {
        let prog = func(
            vec![],
            vec![blk(
                0,
                vec![],
                Terminator::CondBr {
                    cond: Value::Reg(9),
                    then_bb: BlockId(0),
                    else_bb: BlockId(0),
                },
            )],
        );
        expect_err(&prog, "use of undefined register %9");
    }

    #[test]
    fn rejects_return_value_type_mismatches() {
        let int_for_float = custom(
            vec![],
            AbiParam::wide(Type::F64),
            vec![],
            vec![blk(0, vec![], Terminator::Ret(Some(Value::Const(1))))],
        );
        expect_err(
            &int_for_float,
            "return value: integer constant passed for f64",
        );
        let float_for_int = func(
            vec![],
            vec![blk(0, vec![], Terminator::Ret(Some(Value::FConst(1.0))))],
        );
        expect_err(
            &float_for_int,
            "return value: float constant passed for i32",
        );
        let wide_reg = func(
            vec![Type::I64],
            vec![blk(
                0,
                vec![load(0, 0, Type::I64)],
                Terminator::Ret(Some(Value::Reg(0))),
            )],
        );
        expect_err(&wide_reg, "return value: register %0 does not match i32");
        let agg_ret = custom(
            vec![],
            AbiParam::wide(Type::Agg { size: 4, align: 4 }),
            vec![],
            vec![blk(0, vec![], Terminator::Ret(Some(Value::Const(1))))],
        );
        expect_err(
            &agg_ret,
            "return value has non-scalar parameter type agg(4, align 4)",
        );
    }

    #[test]
    #[ignore = "verifier gap: Ret(None) in a non-void function is accepted (src/ir/verify.rs return check covers only Ret(Some))"]
    fn gap_ret_none_in_nonvoid_function() {
        let prog = func(vec![], vec![blk(0, vec![], Terminator::Ret(None))]);
        expect_err(
            &prog,
            "bb0 returns without a value from a non-void function",
        );
    }

    #[test]
    #[ignore = "verifier gap: entry block bb0 may have predecessors (src/ir/verify.rs compute_dominators seeds dom[0] unconditionally)"]
    fn gap_entry_block_has_predecessor() {
        let prog = func(
            vec![],
            vec![
                blk(0, vec![], Terminator::Br(BlockId(1))),
                blk(1, vec![], Terminator::Br(BlockId(0))),
            ],
        );
        expect_err(&prog, "entry block bb0 has predecessors");
    }

    #[test]
    #[ignore = "verifier gap: IBin with a float ty is accepted, only Void/Agg are rejected (src/ir/verify.rs IBin arm)"]
    fn gap_ibin_float_ty() {
        let prog = func(
            vec![],
            vec![blk(
                0,
                vec![inst(InstKind::IBin {
                    dst: 0,
                    op: IBinOp::Add,
                    lhs: Value::FConst(1.0),
                    rhs: Value::FConst(2.0),
                    ty: Type::F64,
                    flags: UbFlags::default(),
                })],
                Terminator::Ret(Some(Value::Const(0))),
            )],
        );
        expect_err(&prog, "invalid integer operand type f64");
    }

    #[test]
    #[ignore = "verifier gap: Load ty is not checked against the slot ty (src/ir/verify.rs Load arm)"]
    fn gap_load_ty_mismatches_slot_ty() {
        let prog = func(
            vec![Type::I64],
            vec![blk(
                0,
                vec![load(0, 0, Type::I8)],
                Terminator::Ret(Some(Value::Reg(0))),
            )],
        );
        expect_err(&prog, "load of slot $0 has type i8 but slot has type i64");
    }

    #[test]
    #[ignore = "verifier gap: Store value shape/ty are not checked against the slot (src/ir/verify.rs Store arm)"]
    fn gap_store_fconst_to_i32_slot() {
        let prog = func(
            vec![Type::I32],
            vec![blk(
                0,
                vec![inst(InstKind::Store {
                    slot: SlotId(0),
                    val: Value::FConst(1.5),
                    ty: Type::I32,
                })],
                Terminator::Ret(Some(Value::Const(0))),
            )],
        );
        expect_err(&prog, "stored value: float constant passed for i32");
    }

    #[test]
    #[ignore = "verifier gap: CondBr cond shape is not checked (src/ir/verify.rs term_uses/check_value_param never applied to CondBr)"]
    fn gap_condbr_float_cond() {
        let prog = func(
            vec![Type::F64],
            vec![
                blk(
                    0,
                    vec![load(0, 0, Type::F64)],
                    Terminator::CondBr {
                        cond: Value::Reg(0),
                        then_bb: BlockId(1),
                        else_bb: BlockId(1),
                    },
                ),
                blk(1, vec![], Terminator::Ret(Some(Value::Const(0)))),
            ],
        );
        expect_err(&prog, "register %0 does not match i32");
    }

    #[test]
    #[ignore = "verifier gap: a use in an unreachable block of a reg defined in a disjoint unreachable block is accepted (src/ir/verify.rs check_availability skips unreachable use blocks)"]
    fn gap_unreachable_use_of_disjoint_def() {
        let prog = func(
            vec![],
            vec![
                blk(0, vec![], Terminator::Ret(Some(Value::Const(0)))),
                blk(
                    1,
                    vec![ibin(0, Value::Const(1), Value::Const(2))],
                    Terminator::Br(BlockId(2)),
                ),
                blk(2, vec![], Terminator::Ret(Some(Value::Reg(0)))),
            ],
        );
        expect_err(
            &prog,
            "register %0 used in bb2 is not available on all paths from entry (defined in bb1)",
        );
    }
}
