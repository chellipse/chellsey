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
}
