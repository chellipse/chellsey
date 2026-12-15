//! The optimizer: passes over the BB-form IR, run in the order the driver
//! names them (`--passes=`; none by default). Every pass is semantics-exact
//! (it exploits no undefined behaviour, so a UB-free program behaves the
//! same with passes on and off) and leaves IR the verifier accepts; debug
//! builds verify after each pass. A function that calls a `returns_twice`
//! function (setjmp and kin) is left entirely untouched.

use std::fmt;
use std::str::FromStr;

use super::analysis::{
    Cfg, Dominators, Subst, compact_slots, iterated_frontier, reg_bound, remove_unreachable,
};
use super::types::*;

/// One optimization pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    Mem2Reg,
}

impl FromStr for Pass {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "mem2reg" => Ok(Pass::Mem2Reg),
            _ => Err(format!("unknown pass `{s}` (expected mem2reg)")),
        }
    }
}

impl fmt::Display for Pass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Pass::Mem2Reg => "mem2reg",
        })
    }
}

/// Run `passes` in order over every function. An `Err` is an internal
/// compiler error: the IR a pass produced does not verify.
pub fn optimize(prog: &mut Program, passes: &[Pass]) -> Result<(), String> {
    for &pass in passes {
        let Program { decls, funcs, .. } = &mut *prog;
        for func in funcs.iter_mut() {
            if func.calls_returns_twice(decls) {
                continue;
            }
            match pass {
                Pass::Mem2Reg => mem2reg(func, decls[func.id].sig.params.len()),
            }
        }
        if cfg!(debug_assertions) {
            super::verify(prog).map_err(|e| format!("invalid IR after {pass}: {e}"))?;
        }
    }
    Ok(())
}

// ----- mem2reg --------------------------------------------------------------

// What a register's value is known to be canonical as: 0/1 (a comparison),
// or the result of one integer extension.
#[derive(Clone, Copy)]
enum Known {
    Bool01,
    Ext(CastKind),
}

// The signedness and width of an integer extension.
fn ext_parts(kind: CastKind) -> Option<(bool, u32)> {
    match kind {
        CastKind::Sext8 => Some((true, 8)),
        CastKind::Sext16 => Some((true, 16)),
        CastKind::Sext32 => Some((true, 32)),
        CastKind::Zext8 => Some((false, 8)),
        CastKind::Zext16 => Some((false, 16)),
        CastKind::Zext32 => Some((false, 32)),
        _ => None,
    }
}

// The extension a load of `ty` performs, `None` at full width or a float.
fn load_ext(ty: Type, signed: bool) -> Option<CastKind> {
    Some(match (ty, signed) {
        (Type::I8, true) => CastKind::Sext8,
        (Type::I8, false) => CastKind::Zext8,
        (Type::I16, true) => CastKind::Sext16,
        (Type::I16, false) => CastKind::Zext16,
        (Type::I32, true) => CastKind::Sext32,
        (Type::I32, false) => CastKind::Zext32,
        _ => return None,
    })
}

// Whether a value known canonical as `have` already is what extending it
// by `want` gives (contract C4's exact lattice, by value-range
// containment): a sign extension never counts as a zero extension, and a
// zero extension counts as a sign extension only from a narrower width.
fn covers(have: Known, want: CastKind) -> bool {
    let Some((want_signed, want_bits)) = ext_parts(want) else {
        return false;
    };
    match have {
        Known::Bool01 => true,
        Known::Ext(kind) => match ext_parts(kind) {
            Some((true, bits)) => want_signed && bits <= want_bits,
            Some((false, bits)) if want_signed => bits < want_bits,
            Some((false, bits)) => bits <= want_bits,
            None => false,
        },
    }
}

// The facts instructions establish by themselves, per register.
fn known_facts(func: &Function, bound: usize) -> Vec<Option<Known>> {
    let mut known = vec![None; bound];
    for inst in func.blocks.iter().flat_map(|b| &b.insts) {
        let fact = match &inst.kind {
            InstKind::ICmp { .. } | InstKind::FCmp { .. } => Some(Known::Bool01),
            InstKind::Convert { kind, .. } => ext_parts(*kind).map(|_| Known::Ext(*kind)),
            InstKind::Load { ty, signed, .. } | InstKind::LoadPtr { ty, signed, .. } => {
                load_ext(*ty, *signed).map(Known::Ext)
            }
            _ => None,
        };
        if let (Some(dst), Some(fact)) = (inst.dst(), fact) {
            known[dst.0 as usize] = Some(fact);
        }
    }
    known
}

// Record a fact about a register the pass created (numbered past the table).
fn note(known: &mut Vec<Option<Known>>, reg: RegId, fact: Option<Known>) {
    let i = reg.0 as usize;
    if i >= known.len() {
        known.resize(i + 1, None);
    }
    known[i] = fact;
}

// One promotable slot: its type, and the extension its loads perform,
// which every value it holds must already reflect (contract C4).
struct Promoted {
    ty: Type,
    ext: Option<CastKind>,
}

// The slots mem2reg may promote: scalar (not `f80`, not an aggregate), not
// volatile, never addressed, and loaded with one signedness throughout.
fn promotable(func: &Function) -> Vec<Option<Promoted>> {
    let mut signed: Vec<Option<bool>> = vec![None; func.slots.len()];
    let mut ok: Vec<bool> = func
        .slots
        .iter()
        .map(|s| {
            let scalar = matches!(
                s.ty,
                Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Ptr | Type::F32 | Type::F64
            );
            scalar && !s.volatile
        })
        .collect();
    for inst in func.blocks.iter().flat_map(|b| &b.insts) {
        match &inst.kind {
            InstKind::SlotAddr { slot, .. } => ok[slot.0 as usize] = false,
            InstKind::Load { slot, ty, signed: s, .. } if load_ext(*ty, *s).is_some() => {
                let seen = &mut signed[slot.0 as usize];
                if seen.is_some_and(|prev| prev != *s) {
                    ok[slot.0 as usize] = false;
                }
                *seen = Some(*s);
            }
            _ => {}
        }
    }
    func.slots
        .iter()
        .enumerate()
        .map(|(i, slot)| {
            ok[i].then(|| Promoted {
                ty: slot.ty,
                ext: signed[i].and_then(|s| load_ext(slot.ty, s)),
            })
        })
        .collect()
}

// The value of a promoted slot nothing stored to on some path: zero (the
// program read an uninitialized object, so any value is allowed; zero is
// deterministic).
fn zero(ty: Type) -> Value {
    if ty.is_float() {
        Value::FConst(0.0)
    } else {
        Value::Const(0)
    }
}

/// Promote the function's promotable slots to SSA values: every load
/// becomes the value last stored on each path, joined by block parameters
/// placed on the iterated dominance frontier of the stores (pruned to the
/// blocks where the slot is live). A parameter slot's incoming value is one
/// load at the top of the entry block, after the prologue's store. A store
/// of a value not already canonical for the slot's loads becomes the
/// explicit conversion those loads would perform.
fn mem2reg(func: &mut Function, params: usize) {
    remove_unreachable(func);
    let slots = promotable(func);
    if slots.iter().all(Option::is_none) {
        return;
    }
    let n = func.blocks.len();
    let bound = reg_bound(func);
    let mut next_reg = bound;
    let mut fresh = || {
        next_reg += 1;
        RegId(next_reg - 1)
    };
    let mut known = known_facts(func, bound as usize);
    let cfg = Cfg::new(func);
    let doms = Dominators::new(&cfg);
    let df = doms.frontiers(&cfg);

    // Per slot: the blocks that store it, and those that load it before
    // any store of their own (upward-exposed).
    let mut stores: Vec<Vec<usize>> = vec![Vec::new(); slots.len()];
    let mut exposed: Vec<Vec<usize>> = vec![Vec::new(); slots.len()];
    for (b, block) in func.blocks.iter().enumerate() {
        let mut stored = vec![false; slots.len()];
        for inst in &block.insts {
            match &inst.kind {
                InstKind::Store { slot, .. } if slots[slot.0 as usize].is_some() => {
                    let s = slot.0 as usize;
                    if !stored[s] {
                        stored[s] = true;
                        stores[s].push(b);
                    }
                }
                InstKind::Load { slot, .. } if slots[slot.0 as usize].is_some() => {
                    let s = slot.0 as usize;
                    if !stored[s] && exposed[s].last() != Some(&b) {
                        exposed[s].push(b);
                    }
                }
                _ => {}
            }
        }
    }

    // Place a parameter for slot `s` at each block of its stores' iterated
    // frontier where it is live on entry; `placed[b]` lists them in order.
    let mut placed: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (s, slot) in slots.iter().enumerate() {
        let Some(slot) = slot else { continue };
        let mut kills = vec![false; n];
        for &b in &stores[s] {
            kills[b] = true;
        }
        let mut live_in = vec![false; n];
        let mut work = exposed[s].clone();
        for &b in &work {
            live_in[b] = true;
        }
        while let Some(b) = work.pop() {
            for &p in &cfg.preds[b] {
                if !kills[p] && !live_in[p] {
                    live_in[p] = true;
                    work.push(p);
                }
            }
        }
        for b in iterated_frontier(&df, stores[s].iter().copied()) {
            if live_in[b] {
                let reg = fresh();
                func.blocks[b].params.push(BlockParam { reg, ty: slot.ty });
                note(&mut known, reg, slot.ext.map(Known::Ext));
                placed[b].push(s);
            }
        }
    }

    // Each slot's reaching value starts as its entry value: a parameter
    // slot's binding (inserted below if read), anyone else's zero.
    let mut bindings: Vec<Option<RegId>> = vec![None; slots.len()];
    let mut stacks: Vec<Vec<Value>> = slots
        .iter()
        .enumerate()
        .map(|(s, slot)| match slot {
            Some(slot) if s < params => {
                let reg = fresh();
                bindings[s] = Some(reg);
                note(&mut known, reg, slot.ext.map(Known::Ext));
                vec![Value::Reg(reg)]
            }
            Some(slot) => vec![zero(slot.ty)],
            None => Vec::new(),
        })
        .collect();
    let mut bound_read = vec![false; slots.len()];
    let mut read = |stacks: &[Vec<Value>], s: usize| {
        bound_read[s] |= stacks[s].len() == 1;
        *stacks[s]
            .last()
            .expect("a promoted slot has an entry value")
    };

    // Rename in a preorder walk of the dominator tree, so every load sees
    // the value of the store that dominates it. `log` records which slot
    // each push went to, for unwinding when the walk leaves a subtree.
    let mut subst = Subst::default();
    let mut dead: Vec<Vec<bool>> = func
        .blocks
        .iter()
        .map(|b| vec![false; b.insts.len()])
        .collect();
    let mut log: Vec<usize> = Vec::new();
    let mut walk: Vec<(usize, Option<usize>)> = vec![(0, None)];
    while let Some((b, unwind)) = walk.pop() {
        if let Some(mark) = unwind {
            while log.len() > mark {
                let s = log.pop().expect("above mark");
                stacks[s].pop();
            }
            continue;
        }
        walk.push((b, Some(log.len())));
        for (&s, param) in placed[b].iter().zip(&func.blocks[b].params) {
            stacks[s].push(Value::Reg(param.reg));
            log.push(s);
        }
        for i in 0..func.blocks[b].insts.len() {
            let inst = &mut func.blocks[b].insts[i];
            match inst.kind {
                InstKind::Load { dst, slot, .. } if slots[slot.0 as usize].is_some() => {
                    let s = slot.0 as usize;
                    subst.replace(dst, read(&stacks, s));
                    dead[b][i] = true;
                }
                InstKind::Store { slot, val, .. } if slots[slot.0 as usize].is_some() => {
                    let s = slot.0 as usize;
                    let val = subst.resolve(val);
                    let canonical = match (slots[s].as_ref().and_then(|p| p.ext), val) {
                        (None, _) => true,
                        (Some(ext), Value::Const(c)) => ext.apply(c) == c,
                        (Some(ext), Value::Reg(r)) => known
                            .get(r.0 as usize)
                            .copied()
                            .flatten()
                            .is_some_and(|k| covers(k, ext)),
                        (Some(_), _) => false,
                    };
                    let value = if canonical {
                        dead[b][i] = true;
                        val
                    } else {
                        let kind = slots[s].as_ref().and_then(|p| p.ext).expect("narrow");
                        let dst = fresh();
                        inst.kind = InstKind::Convert { dst, kind, val };
                        note(&mut known, dst, Some(Known::Ext(kind)));
                        Value::Reg(dst)
                    };
                    stacks[s].push(value);
                    log.push(s);
                }
                _ => {}
            }
        }
        for e in 0..func.blocks[b].term.edges().count() {
            let target = func.blocks[b].term.edges().nth(e).expect("counted").block.0 as usize;
            let args: Vec<Value> = placed[target].iter().map(|&s| read(&stacks, s)).collect();
            let edge = func.blocks[b].term.edges_mut().nth(e).expect("counted");
            edge.args.extend(args);
        }
        for &child in doms.children(b).iter().rev() {
            walk.push((child, None));
        }
    }

    for (block, dead) in func.blocks.iter_mut().zip(&dead) {
        let mut flags = dead.iter();
        block
            .insts
            .retain(|_| !flags.next().expect("one flag per instruction"));
    }
    // a parameter slot read before any store gets its one entry load
    for (s, slot) in slots.iter().enumerate() {
        if let (Some(slot), Some(reg), true) = (slot, bindings[s], bound_read[s]) {
            let signed = matches!(
                slot.ext,
                Some(CastKind::Sext8 | CastKind::Sext16 | CastKind::Sext32)
            );
            let kind = InstKind::Load { dst: reg, slot: SlotId(s as u32), ty: slot.ty, signed };
            let span = func.span.clone();
            func.blocks[0].insts.insert(0, Inst { kind, span });
        }
    }
    subst.apply(func);
    compact_slots(func, params);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::analysis::build::{Builder, r};

    fn mem2reg_text(mut prog: Program) -> String {
        optimize(&mut prog, &[Pass::Mem2Reg]).expect("verifies");
        prog.to_string()
    }

    // x is stored on one arm only: the join takes 5 or the uninitialized
    // zero; the parameter slot is read through one entry load, and the
    // promoted local leaves the slot table.
    #[test]
    fn joins_take_block_parameters_and_uninitialized_reads_zero() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let x = f.slot(Type::I64);
        let (set, skip, join) = (f.block(), f.block(), f.block());
        f.load(0, SlotId(0)).cond_br(r(0), set, skip);
        f.at(set).store(x, Value::Const(5)).br(join);
        f.at(skip).br(join);
        f.at(join).load(1, x).ret(Some(r(1)));
        assert_eq!(
            mem2reg_text(f.finish()),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %3 = load i64 $0\n    \
             condbr %3, bb1, bb2\nbb1:\n    br bb3(5)\nbb2:\n    br bb3(0)\n\
             bb3(%2: i64):\n    ret %2\n}\n"
        );
    }

    // An unsigned char counter: the loop header joins it, and each stored
    // value that is not already what `load zext i8` yields (the constant
    // 300, an unconverted add) becomes that explicit conversion.
    #[test]
    fn narrow_stores_record_the_canonical_value() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let c = f.slot(Type::I8);
        let (head, exit) = (f.block(), f.block());
        let load = |dst| InstKind::Load { dst: RegId(dst), slot: c, ty: Type::I8, signed: false };
        f.store(c, Value::Const(300)).br(head);
        f.at(head)
            .inst(load(0))
            .add(1, r(0), Value::Const(1))
            .store(c, r(1));
        f.cond_br(r(1), head, exit);
        f.at(exit).inst(load(3)).ret(Some(r(3)));
        assert_eq!(
            mem2reg_text(f.finish()),
            // (%5, the unread parameter's binding, is never inserted)
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %6 = zext8 300\n    br bb1(%6)\n\
             bb1(%4: i8):\n    %1 = add i64 %4, 1\n    %7 = zext8 %1\n    \
             condbr %1, bb1(%7), bb2\nbb2:\n    ret %7\n}\n"
        );
    }

    // Slots that stay in memory: one whose address escapes, a volatile
    // one, one loaded both sign- and zero-extended, and an f80.
    #[test]
    fn escaped_volatile_mixed_and_f80_slots_stay() {
        let mut f = Builder::new(&[], Some(AbiParam::i64()));
        let slots: Vec<SlotId> = [Type::I64, Type::I64, Type::I8, Type::F80]
            .into_iter()
            .map(|ty| f.slot(ty))
            .collect();
        let (escaped, volatile, mixed, long_double) = (slots[0], slots[1], slots[2], slots[3]);
        f.inst(InstKind::SlotAddr { dst: RegId(0), slot: escaped });
        f.store(volatile, Value::Const(1)).load(1, volatile);
        f.store(mixed, Value::Const(-1)).load(2, mixed);
        f.inst(InstKind::Load { dst: RegId(3), slot: mixed, ty: Type::I8, signed: false });
        f.store(long_double, Value::F80Const(F80::from_int(false, 1)));
        f.load(4, long_double).ret(Some(r(1)));
        let mut prog = f.finish();
        prog.funcs[0].slots[volatile.0 as usize].volatile = true;
        let before = prog.to_string();
        assert_eq!(mem2reg_text(prog), before);
    }

    // A function calling a returns_twice function keeps every slot.
    #[test]
    fn returns_twice_callers_are_untouched() {
        let mut f = Builder::new(&[], Some(AbiParam::i64()));
        let x = f.slot(Type::I64);
        let sig = Signature { params: vec![], ret: Some(AbiParam::i64()), variadic: false };
        f.store(x, Value::Const(7));
        f.inst(InstKind::Call {
            dst: Some(RegId(0)),
            callee: Callee::Direct(crate::types::Id::from_index(1), sig.clone()),
            args: vec![],
            varargs: vec![],
        });
        f.load(1, x).ret(Some(r(1)));
        let mut prog = f.finish();
        prog.decls.push(FuncDecl {
            name: "setjmp".into(),
            sig,
            linkage: Linkage::External,
            weak: false,
            returns_twice: true,
        });
        let before = prog.to_string();
        assert_eq!(mem2reg_text(prog), before);
    }

    // C4's lattice is exact: `have` covers `want` iff extending any value
    // `have` produces by `want` changes nothing (checked on boundary values,
    // which refute every pair that does not hold).
    #[test]
    fn extension_lattice_is_exact_range_containment() {
        use CastKind::*;
        let kinds = [Sext8, Sext16, Sext32, Zext8, Zext16, Zext32];
        let samples = [
            0i64,
            1,
            -1,
            127,
            128,
            -128,
            -129,
            255,
            256,
            32767,
            32768,
            -32768,
            -32769,
            65535,
            65536,
            0x7FFF_FFFF,
            0x8000_0000,
            -0x8000_0000,
            -0x8000_0001,
            0xFFFF_FFFF,
            0x1_0000_0000,
            i64::MAX,
            i64::MIN,
        ];
        for have in kinds {
            for want in kinds {
                let holds = samples
                    .iter()
                    .all(|&x| want.apply(have.apply(x)) == have.apply(x));
                assert_eq!(
                    covers(Known::Ext(have), want),
                    holds,
                    "{have} covers {want}"
                );
            }
            assert!(covers(Known::Bool01, have));
        }
    }
}
