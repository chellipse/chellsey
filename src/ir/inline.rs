//! The inliner: direct calls to small functions defined in this translation
//! unit are replaced by a copy of the callee's body, bottom-up over the call
//! graph (a callee has received its own inlining before it is copied). It
//! runs on the memory form, ahead of the scalar passes, so each copy is
//! promoted and folded in its caller's context.
//!
//! A copy takes the callee's stack slots as fresh caller slots: the call
//! stores its arguments into the parameter slots exactly as the callee's
//! prologue would, and each `ret` becomes an edge to the continuation (the
//! rest of the calling block), whose parameter is the call's result. A copy
//! inside a loop re-enters its slots every iteration; the callee initialises
//! whatever it reads, so nothing is assumed to survive between iterations.

use super::analysis::{Cfg, Dominators, loop_depth, reg_bound};
use super::types::*;
use crate::diagnostic::Span;
use crate::types::Signedness;

// A callee is copied when its `cost` is at most `SMALL`, or `IN_LOOP` at a
// call inside a loop of the caller.
const SMALL: usize = 16;
const IN_LOOP: usize = 16;
// How much one caller may grow by in total: its own cost plus this.
const GROWTH: usize = 400;

/// Inline the direct calls the cost model selects, in every function that
/// does not call a `returns_twice` function.
pub(super) fn inline(prog: &mut Program) {
    let n = prog.funcs.len();
    let mut index: IdMap<FuncId, usize> = IdMap::new();
    for (i, func) in prog.funcs.iter().enumerate() {
        index.insert(func.id, i);
    }
    let mut calls: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (f, func) in prog.funcs.iter().enumerate() {
        for inst in func.blocks.iter().flat_map(|b| &b.insts) {
            calls[f].extend(direct_callee(&index, &inst.kind));
        }
    }

    // Components come callees first, and a function is priced only after
    // its own inlining, so `cost[g]` is set exactly for the inlinable
    // functions of earlier components; the members of a recursive one
    // (a cycle, or one function calling itself) are never priced.
    let mut cost: Vec<Option<usize>> = vec![None; n];
    for component in sccs(&calls) {
        for &f in &component {
            if !prog.funcs[f].calls_returns_twice(&prog.decls) {
                inline_into(prog, f, &index, &cost);
            }
        }
        let f = component[0];
        if component.len() == 1 && !calls[f].contains(&f) {
            cost[f] = inlinable(prog, f).then(|| body_cost(&prog.funcs[f]));
        }
    }
}

// The defined function a call instruction calls directly, by index.
fn direct_callee(index: &IdMap<FuncId, usize>, kind: &InstKind) -> Option<usize> {
    match kind {
        InstKind::Call { callee: Callee::Direct(id, _), .. } => index.get(*id).copied(),
        _ => None,
    }
}

// The call graph's strongly connected components, callees' before their
// callers' (Tarjan's emission order), on an explicit stack.
fn sccs(calls: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNSEEN: usize = usize::MAX;
    let n = calls.len();
    let (mut order, mut low) = (vec![UNSEEN; n], vec![0; n]);
    let mut on_stack = vec![false; n];
    let (mut stack, mut out, mut next) = (Vec::new(), Vec::new(), 0);
    for root in 0..n {
        if order[root] != UNSEEN {
            continue;
        }
        let mut work = vec![(root, 0)];
        order[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(top) = work.last_mut() {
            let (v, k) = *top;
            if let Some(&w) = calls[v].get(k) {
                top.1 += 1;
                if order[w] == UNSEEN {
                    order[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(order[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(u, _)) = work.last() {
                low[u] = low[u].min(low[v]);
            }
            if low[v] == order[v] {
                let mut component = Vec::new();
                loop {
                    let w = stack.pop().expect("v is on the stack");
                    on_stack[w] = false;
                    component.push(w);
                    if w == v {
                        break;
                    }
                }
                out.push(component);
            }
        }
    }
    out
}

// Whether a function's body may be copied into a caller: a non-weak static
// definition taking a fixed parameter list, returning nothing a block
// parameter cannot carry, with no `va_*` or `returns_twice` use and no frame
// object over-aligned beyond the stack's own 16 bytes.
fn inlinable(prog: &Program, f: usize) -> bool {
    let func = &prog.funcs[f];
    let decl = &prog.decls[func.id];
    let sig = &decl.sig;
    decl.linkage == Linkage::Internal
        && !decl.weak
        && !decl.returns_twice
        && !sig.variadic
        && sig.ret.is_none_or(|ret| ret.ty() != Type::F80)
        && func.slots.iter().all(|slot| slot.ty.align() <= 16)
        && !func.calls_returns_twice(&prog.decls)
        && !func
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|inst| matches!(inst.kind, InstKind::VaStart { .. } | InstKind::VaArg { .. }))
}

// A body's size as roughly what survives the scalar passes: scalar slot
// traffic, slot addresses, integer re-extensions, constant folds and
// constant pointer offsets (an addressing mode's displacement) cost
// nothing, a call costs its arguments as well, a conditional branch or
// switch its tests.
fn body_cost(func: &Function) -> usize {
    let constant = |v: &Value| !matches!(v, Value::Reg(_));
    let inst = |kind: &InstKind| match kind {
        InstKind::Load { .. } | InstKind::Store { .. } | InstKind::SlotAddr { .. } => 0,
        InstKind::Convert { kind, .. } if int_ext(*kind).is_some() => 0,
        InstKind::IBin { op: IBinOp::Add, ty: Type::Ptr, rhs, .. } if constant(rhs) => 0,
        InstKind::Call { args, .. } => 1 + args.len(),
        InstKind::IBin { .. }
        | InstKind::ICmp { .. }
        | InstKind::FBin { .. }
        | InstKind::FCmp { .. }
        | InstKind::FNeg { .. }
        | InstKind::Convert { .. }
            if kind.uses().all(constant) =>
        {
            0
        }
        _ => 1,
    };
    let term = |term: &Terminator| match term {
        Terminator::Ret(_) | Terminator::Br(_) => 0,
        Terminator::CondBr { .. } => 1,
        Terminator::Switch { cases, .. } => cases.len(),
    };
    func.blocks
        .iter()
        .map(|b| b.insts.iter().map(|i| inst(&i.kind)).sum::<usize>() + term(&b.term))
        .sum()
}

// An integer re-extension's type and signedness.
fn int_ext(kind: CastKind) -> Option<(Type, Signedness)> {
    use Signedness::{Signed, Unsigned};
    Some(match kind {
        CastKind::Sext8 => (Type::I8, Signed),
        CastKind::Sext16 => (Type::I16, Signed),
        CastKind::Sext32 => (Type::I32, Signed),
        CastKind::Zext8 => (Type::I8, Unsigned),
        CastKind::Zext16 => (Type::I16, Unsigned),
        CastKind::Zext32 => (Type::I32, Unsigned),
        _ => return None,
    })
}

// The re-extension that makes a value canonical for a narrow integer
// return, as a call's result is.
fn ret_ext(ret: AbiParam) -> Option<CastKind> {
    let want = (ret.ty(), ret.sign()?);
    [
        CastKind::Sext8,
        CastKind::Sext16,
        CastKind::Sext32,
        CastKind::Zext8,
        CastKind::Zext16,
        CastKind::Zext32,
    ]
    .into_iter()
    .find(|&kind| int_ext(kind) == Some(want))
}

// Pick the call sites of `f` to inline, then rebuild its block list with
// each selected call replaced by its callee's copy.
fn inline_into(prog: &mut Program, f: usize, index: &IdMap<FuncId, usize>, cost: &[Option<usize>]) {
    let func = &prog.funcs[f];
    let depth = {
        let cfg = Cfg::new(func);
        loop_depth(&cfg, &Dominators::new(&cfg))
    };
    let limit = body_cost(func) + GROWTH;
    let mut grown = 0;
    // (block, instruction, callee), in block and instruction order
    let mut plan: Vec<(usize, usize, usize)> = Vec::new();
    for (b, block) in func.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            let InstKind::Call { callee: Callee::Direct(id, sig), args, varargs, .. } = &inst.kind
            else {
                continue;
            };
            let Some((g, c)) = index.get(*id).and_then(|&g| Some((g, cost[g]?))) else {
                continue;
            };
            // the call must pass exactly what the definition takes
            if *sig != prog.decls[*id].sig || !varargs.is_empty() || args.len() != sig.params.len()
            {
                continue;
            }
            let small = if depth[b] > 0 { IN_LOOP } else { SMALL };
            if c <= small && grown + c <= limit {
                grown += c;
                plan.push((b, i, g));
            }
        }
    }
    if plan.is_empty() {
        return;
    }

    // Each original block becomes its first piece, then per copied call the
    // callee's blocks and a continuation piece: number them up front.
    let next_reg = reg_bound(func);
    let blocks = std::mem::take(&mut prog.funcs[f].blocks);
    let mut new_id = Vec::with_capacity(blocks.len());
    let mut next = 0;
    for b in 0..blocks.len() {
        new_id.push(BlockId(next));
        next += 1;
        for &(_, _, g) in plan.iter().filter(|&&(pb, _, _)| pb == b) {
            next += prog.funcs[g].blocks.len() as u32 + 1;
        }
    }
    let mut copy = Copier {
        out: Vec::with_capacity(next as usize),
        slots: std::mem::take(&mut prog.funcs[f].slots),
        next_reg,
    };
    let mut plan = plan.into_iter().peekable();
    for (b, block) in blocks.into_iter().enumerate() {
        let Block { params, insts, mut term, .. } = block;
        let mut cur = piece(new_id[b], params);
        for (i, inst) in insts.into_iter().enumerate() {
            match plan.next_if(|&(pb, pi, _)| (pb, pi) == (b, i)) {
                Some((_, _, g)) => {
                    let callee = &prog.funcs[g];
                    cur = copy.splice(cur, inst, callee, prog.decls[callee.id].sig.ret);
                }
                None => cur.insts.push(inst),
            }
        }
        for edge in term.edges_mut() {
            edge.block = new_id[edge.block.0 as usize];
        }
        cur.term = term;
        copy.out.push(cur);
    }
    let func = &mut prog.funcs[f];
    func.blocks = copy.out;
    func.slots = copy.slots;
}

// An empty block, until its instructions and terminator arrive.
fn piece(id: BlockId, params: Vec<BlockParam>) -> Block {
    Block { id, params, insts: Vec::new(), term: Terminator::Ret(None) }
}

// The caller's rebuilt block list and slot table, and its next free
// register.
struct Copier {
    out: Vec<Block>,
    slots: Vec<Slot>,
    next_reg: u32,
}

impl Copier {
    fn fresh(&mut self) -> RegId {
        self.next_reg += 1;
        RegId(self.next_reg - 1)
    }

    // End `cur` with the prologue of a copy of `callee` replacing `call`,
    // append it and the copy, and return the continuation, which defines
    // the call's result. `ret` is the callee's return.
    fn splice(
        &mut self,
        mut cur: Block,
        call: Inst,
        callee: &Function,
        ret: Option<AbiParam>,
    ) -> Block {
        let InstKind::Call { dst, args, callee: Callee::Direct(_, sig), .. } = call.kind else {
            unreachable!("planned at a direct call")
        };
        let span = call.span;
        let entry = cur.id.0 + 1;
        let mut cont = piece(BlockId(entry + callee.blocks.len() as u32), Vec::new());
        let (slot_base, reg_base) = (self.slots.len() as u32, self.next_reg);
        self.next_reg += reg_bound(callee);
        self.slots.extend_from_slice(&callee.slots);

        // the prologue: each argument into its parameter's slot
        for (j, (arg, param)) in args.into_iter().zip(&sig.params).enumerate() {
            let slot = SlotId(slot_base + j as u32);
            match param.ty() {
                Type::Agg { size, .. } => self.copy_to(&mut cur.insts, slot, arg, size, &span),
                ty => {
                    let kind = InstKind::Store { slot, val: arg, ty };
                    cur.insts.push(Inst { kind, span: span.clone() });
                }
            }
        }
        cur.term = Terminator::br(BlockId(entry));
        self.out.push(cur);

        // An aggregate result lands in a fresh slot, as in the caller's own
        // storage for it; a scalar one is the continuation's parameter.
        let result = dst.zip(ret);
        let mut agg = None;
        match result {
            Some((dst, ret)) if ret.ty().is_agg() => {
                let slot = SlotId(self.slots.len() as u32);
                self.slots.push(Slot { ty: ret.ty(), volatile: false });
                agg = Some((slot, ret.ty().size()));
                let kind = InstKind::SlotAddr { dst, slot };
                cont.insts.push(Inst { kind, span: span.clone() });
            }
            Some((dst, ret)) => cont.params.push(BlockParam { reg: dst, ty: ret.ty() }),
            None => {}
        }
        for block in &callee.blocks {
            let mut block = block.clone();
            rename(&mut block, reg_base, slot_base, entry);
            if let Terminator::Ret(v) = block.term {
                let mut args = Vec::new();
                match (result, agg, v) {
                    (Some(_), Some((tmp, size)), Some(v)) => {
                        self.copy_to(&mut block.insts, tmp, v, size, &span);
                    }
                    (Some((_, ret)), None, v) => {
                        let v = v.unwrap_or(zero(ret.ty()));
                        args.push(self.canonical(&mut block.insts, v, ret, &span));
                    }
                    _ => {}
                }
                block.term = Terminator::Br(BlockCall { block: cont.id, args });
            }
            self.out.push(block);
        }
        cont
    }

    // Append `copy size, [addr slot], [src]` to `insts`.
    fn copy_to(
        &mut self,
        insts: &mut Vec<Inst>,
        slot: SlotId,
        src: Value,
        size: usize,
        span: &Span,
    ) {
        let addr = self.fresh();
        let kinds = [
            InstKind::SlotAddr { dst: addr, slot },
            InstKind::Copy { dst: Value::Reg(addr), src, size },
        ];
        insts.extend(kinds.map(|kind| Inst { kind, span: span.clone() }));
    }

    // `v` as a call returning `ret` yields it: a narrow integer re-extended.
    fn canonical(&mut self, insts: &mut Vec<Inst>, v: Value, ret: AbiParam, span: &Span) -> Value {
        let Some(kind) = ret_ext(ret) else {
            return v;
        };
        let dst = self.fresh();
        let kind = InstKind::Convert { dst, kind, val: v };
        insts.push(Inst { kind, span: span.clone() });
        Value::Reg(dst)
    }
}

// Shift a copied block's registers, slots and successors past the caller's.
fn rename(block: &mut Block, regs: u32, slots: u32, blocks: u32) {
    let shift = |v: &mut Value| {
        if let Value::Reg(r) = v {
            r.0 += regs;
        }
    };
    block.id.0 += blocks;
    for param in &mut block.params {
        param.reg.0 += regs;
    }
    for inst in &mut block.insts {
        if let Some(dst) = inst.kind.dst_mut() {
            dst.0 += regs;
        }
        inst.kind.uses_mut().for_each(shift);
        if let Some(slot) = inst.kind.slot_mut() {
            slot.0 += slots;
        }
    }
    block.term.uses_mut().for_each(shift);
    for edge in block.term.edges_mut() {
        edge.block.0 += blocks;
    }
}

// The value a falling-off-the-end return yields: anything, so zero.
fn zero(ty: Type) -> Value {
    if ty.is_float() {
        Value::FConst(0.0)
    } else {
        Value::Const(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::analysis::build::{Builder, r};
    use crate::ir::{Pass, optimize};
    use crate::types::{AggBytes, Id, NarrowInt};

    // One program from single-function ones: function `k` gets `FuncId`
    // `k`, the name and linkage given.
    fn module(funcs: Vec<(&str, Linkage, Program)>) -> Program {
        let mut decls = IdTable::new();
        let mut out = Vec::new();
        for (name, linkage, mut prog) in funcs {
            let mut func = prog.funcs.pop().expect("one function");
            let mut decl = prog.decls[func.id].clone();
            decl.name = name.into();
            decl.linkage = linkage;
            func.id = decls.push(decl);
            out.push(func);
        }
        Program { decls, globals: IdTable::new(), funcs: out }
    }

    fn call(dst: Option<u32>, callee: usize, sig: &Signature, args: Vec<Value>) -> InstKind {
        InstKind::Call {
            dst: dst.map(RegId),
            callee: Callee::Direct(FuncId::from_index(callee), sig.clone()),
            args,
            varargs: vec![],
        }
    }

    fn sig(params: &[AbiParam], ret: Option<AbiParam>) -> Signature {
        Signature { params: params.to_vec(), ret, variadic: false }
    }

    fn inline_text(mut prog: Program) -> String {
        optimize(&mut prog, &[Pass::Inline]).expect("verifies");
        prog.to_string()
    }

    // The text of function `name` within a program's.
    fn text_of<'a>(text: &'a str, name: &str) -> &'a str {
        let start = text.find(&format!("fn @{name}(")).expect("defined");
        let len = text[start..].find("\n}\n").expect("ends") + 3;
        &text[start..start + len]
    }

    // `g(x) = x < 0 ? 0 : x + 1` with two returns: the call stores its
    // argument into g's parameter slot (now f's `$1`), jumps into the copy,
    // and both returns join in the rest of f's block.
    #[test]
    fn a_small_static_callee_becomes_its_body() {
        let i64s = sig(&[AbiParam::i64()], Some(AbiParam::i64()));
        let mut g = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (neg, pos) = (g.block(), g.block());
        g.load(0, SlotId(0)).inst(InstKind::ICmp {
            dst: RegId(1),
            pred: IPred::SLt,
            lhs: r(0),
            rhs: Value::Const(0),
            ty: Type::I64,
        });
        g.cond_br(r(1), neg, pos);
        g.at(neg).ret(Some(Value::Const(0)));
        g.at(pos).add(2, r(0), Value::Const(1)).ret(Some(r(2)));
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        f.load(0, SlotId(0));
        f.inst(call(Some(1), 1, &i64s, vec![r(0)]));
        f.add(2, r(1), r(1)).ret(Some(r(2)));
        let prog = module(vec![
            ("f", Linkage::External, f.finish()),
            ("g", Linkage::Internal, g.finish()),
        ]);
        assert_eq!(
            text_of(&inline_text(prog), "f"),
            "fn @f(i64) -> i64 {\n    $0: i64\n    $1: i64\nbb0:\n    %0 = load i64 $0\n    \
             store i64 %0, $1\n    br bb1\nbb1:\n    %3 = load i64 $1\n    \
             %4 = icmp slt i64 %3, 0\n    condbr %4, bb2, bb3\nbb2:\n    br bb4(0)\n\
             bb3:\n    %5 = add i64 %3, 1\n    br bb4(%5)\nbb4(%1: i64):\n    \
             %2 = add i64 %1, %1\n    ret %2\n}\n"
        );
    }

    // What the cost model must never copy: a recursive function, a
    // variadic one, a call whose signature differs from the definition's,
    // and an external definition.
    #[test]
    fn recursion_varargs_mismatches_and_external_definitions_stay() {
        let i64s = sig(&[AbiParam::i64()], Some(AbiParam::i64()));
        let mut rec = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        rec.load(0, SlotId(0));
        rec.inst(call(Some(1), 1, &i64s, vec![r(0)]));
        rec.ret(Some(r(1)));
        let variadic = Signature { variadic: true, ..i64s.clone() };
        let leaf = || {
            let mut leaf = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
            leaf.load(0, SlotId(0)).ret(Some(r(0)));
            leaf.finish()
        };
        let narrow = sig(&[AbiParam::signed(NarrowInt::I32)], Some(AbiParam::i64()));
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        f.load(0, SlotId(0));
        f.inst(call(Some(1), 1, &i64s, vec![r(0)]));
        f.inst(call(Some(2), 2, &variadic, vec![r(0)]));
        f.inst(call(Some(3), 3, &i64s, vec![r(0)]));
        f.inst(call(Some(4), 4, &narrow, vec![r(0)]));
        f.ret(Some(r(4)));
        let mut prog = module(vec![
            ("f", Linkage::External, f.finish()),
            ("rec", Linkage::Internal, rec.finish()),
            ("var", Linkage::Internal, leaf()),
            ("ext", Linkage::External, leaf()),
            ("other", Linkage::Internal, leaf()),
        ]);
        prog.decls[FuncId::from_index(2)].sig = variadic;
        let before = prog.to_string();
        assert_eq!(inline_text(prog), before);
    }

    // A narrow result is re-extended where it leaves the copy; an
    // aggregate parameter is copied into its slot as the prologue would,
    // and an aggregate result into a fresh slot whose address is the
    // call's value.
    #[test]
    fn results_and_arguments_keep_their_abi_forms() {
        let agg = AbiParam::agg(16, 8, AggBytes::NONE);
        let byte = AbiParam::signed(NarrowInt::I8);
        let narrow = sig(&[AbiParam::i64()], Some(byte));
        let by_value = sig(&[agg], Some(agg));
        let mut n = Builder::new(&[AbiParam::i64()], Some(byte));
        n.load(0, SlotId(0)).ret(Some(r(0)));
        let mut id = Builder::new(&[agg], Some(agg));
        id.inst(InstKind::SlotAddr { dst: RegId(0), slot: SlotId(0) });
        id.ret(Some(r(0)));
        let mut f = Builder::new(&[AbiParam::ptr()], Some(AbiParam::i64()));
        f.load(0, SlotId(0));
        f.inst(call(Some(1), 1, &narrow, vec![Value::Const(300)]));
        f.inst(call(Some(2), 2, &by_value, vec![r(0)]));
        f.ret(Some(r(1)));
        let prog = module(vec![
            ("f", Linkage::External, f.finish()),
            ("n", Linkage::Internal, n.finish()),
            ("id", Linkage::Internal, id.finish()),
        ]);
        assert_eq!(
            text_of(&inline_text(prog), "f"),
            "fn @f(ptr) -> i64 {\n    $0: ptr\n    $1: i64\n    $2: agg(16, align 8)\n    \
             $3: agg(16, align 8)\nbb0:\n    %0 = load ptr $0\n    store i64 300, $1\n    \
             br bb1\nbb1:\n    %3 = load i64 $1\n    %4 = sext8 %3\n    br bb2(%4)\n\
             bb2(%1: i8):\n    %6 = addr $2\n    copy 16, [%6], [%0]\n    br bb3\nbb3:\n    \
             %5 = addr $2\n    %7 = addr $3\n    copy 16, [%7], [%5]\n    br bb4\nbb4:\n    \
             %2 = addr $3\n    ret %1\n}\n"
        );
    }

    // A caller of a returns_twice function keeps its calls.
    #[test]
    fn returns_twice_callers_keep_their_calls() {
        let none = sig(&[], None);
        let mut leaf = Builder::new(&[], None);
        leaf.ret(None);
        let mut setjmp = Builder::new(&[], None);
        setjmp.ret(None);
        let mut f = Builder::new(&[], None);
        f.inst(call(None, 2, &none, vec![]));
        f.inst(call(None, 1, &none, vec![]));
        let mut prog = module(vec![
            ("f", Linkage::External, f.finish()),
            ("leaf", Linkage::Internal, leaf.finish()),
            ("setjmp", Linkage::External, setjmp.finish()),
        ]);
        prog.decls[FuncId::from_index(2)].returns_twice = true;
        let before = prog.to_string();
        assert_eq!(inline_text(prog), before);
    }
}
