//! The optimizer: passes over the BB-form IR, run in the order the driver
//! names them (`--passes=`; none by default). Every pass is semantics-exact
//! (it exploits no undefined behaviour, so a UB-free program behaves the
//! same with passes on and off) and leaves IR the verifier accepts; debug
//! builds verify after each pass. A function that calls a `returns_twice`
//! function (setjmp and kin) is left entirely untouched.

use std::fmt;
use std::str::FromStr;

use super::analysis::{
    At, Cfg, DefUse, Dominators, Site, Subst, compact_slots, iterated_frontier, reg_bound,
    remove_unreachable,
};
use super::load_elim::load_elim;
use super::types::*;
use crate::types::{FuncId, IdTable, Scalar, eval_fneg};

/// One optimization pass, or `Default`: the default pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    Inline,
    Mem2Reg,
    Sccp,
    Simplify,
    Dce,
    CfgSimplify,
    LoadElim,
    Default,
}

const PASSES: [(Pass, &str); 8] = [
    (Pass::Inline, "inline"),
    (Pass::Mem2Reg, "mem2reg"),
    (Pass::Sccp, "sccp"),
    (Pass::Simplify, "simplify"),
    (Pass::Dce, "dce"),
    (Pass::CfgSimplify, "cfg-simplify"),
    (Pass::LoadElim, "load-elim"),
    (Pass::Default, "default"),
];

/// What `--passes=default` (and so `-O1` and up) runs: inlining, then
/// promotion, constant propagation, local simplification and dead code,
/// then the CFG cleanup and redundant load elimination, after which the
/// merged blocks and forwarded values give simplify and dce one more round.
pub const DEFAULT_PIPELINE: [Pass; 9] = [
    Pass::Inline,
    Pass::Mem2Reg,
    Pass::Sccp,
    Pass::Simplify,
    Pass::Dce,
    Pass::CfgSimplify,
    Pass::LoadElim,
    Pass::Simplify,
    Pass::Dce,
];

impl FromStr for Pass {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match PASSES.iter().find(|(_, name)| *name == s) {
            Some(&(pass, _)) => Ok(pass),
            None => {
                let names: Vec<&str> = PASSES.iter().map(|(_, name)| *name).collect();
                Err(format!(
                    "unknown pass `{s}` (expected one of {})",
                    names.join(", ")
                ))
            }
        }
    }
}

impl fmt::Display for Pass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = PASSES
            .iter()
            .find(|(pass, _)| pass == self)
            .expect("every pass is named")
            .1;
        f.write_str(name)
    }
}

/// Run `passes` in order over every function. An `Err` is an internal
/// compiler error: the IR a pass produced does not verify.
pub fn optimize(prog: &mut Program, passes: &[Pass]) -> Result<(), String> {
    let passes = passes.iter().flat_map(|&pass| match pass {
        Pass::Default => DEFAULT_PIPELINE.to_vec(),
        _ => vec![pass],
    });
    for pass in passes {
        // the one module-level pass
        if pass == Pass::Inline {
            super::inline::inline(prog);
        }
        let Program { decls, funcs, .. } = &mut *prog;
        for func in funcs.iter_mut() {
            if pass == Pass::Inline || func.calls_returns_twice(decls) {
                continue;
            }
            match pass {
                Pass::Mem2Reg => mem2reg(func, decls[func.id].sig.params.len()),
                Pass::Sccp => sccp(func),
                Pass::Simplify => simplify(func, decls),
                Pass::Dce => dce(func, decls),
                Pass::CfgSimplify => cfg_simplify(func),
                Pass::LoadElim => {
                    load_elim(func);
                }
                Pass::Inline | Pass::Default => unreachable!("run or expanded above"),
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
pub(super) enum Known {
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
pub(super) fn load_ext(ty: Type, signed: bool) -> Option<CastKind> {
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
pub(super) fn covers(have: Known, want: CastKind) -> bool {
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
pub(super) fn known_facts(func: &Function, bound: usize) -> Vec<Option<Known>> {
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
pub(super) fn note(known: &mut Vec<Option<Known>>, reg: RegId, fact: Option<Known>) {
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
    let mut slots = promotable(func);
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
    for s in 0..slots.len() {
        let Some((slot_ty, slot_ext)) = slots[s].as_ref().map(|slot| (slot.ty, slot.ext)) else {
            continue;
        };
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
        let frontier: Vec<usize> = iterated_frontier(&df, stores[s].iter().copied())
            .into_iter()
            .filter(|&b| live_in[b])
            .collect();
        if frontier
            .iter()
            .any(|&b| func.is_addr_taken(BlockId(b as u32)))
        {
            slots[s] = None;
            continue;
        }
        for b in frontier {
            let reg = fresh();
            func.blocks[b].params.push(BlockParam { reg, ty: slot_ty });
            note(&mut known, reg, slot_ext.map(Known::Ext));
            placed[b].push(s);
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
        for edge in func.blocks[b].term.edges_mut() {
            let target = edge.block.0 as usize;
            edge.args
                .extend(placed[target].iter().map(|&s| read(&stacks, s)));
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
            func.blocks[0]
                .insts
                .insert(0, Inst { fenv_access: false, kind, span });
        }
    }
    subst.apply(func);
    compact_slots(func, params);
}

// ----- sccp -----------------------------------------------------------------

// What sparse conditional constant propagation knows of a register: not
// yet reached (`Top`), one constant, or not a constant (`Bottom`).
#[derive(Clone, Copy)]
enum Lat {
    Top,
    Const(Scalar),
    Bottom,
}

// The same constant: floats by their bits (so -0.0 is not 0.0)
fn same(a: Scalar, b: Scalar) -> bool {
    match (a, b) {
        (Scalar::Int(a), Scalar::Int(b)) => a == b,
        (Scalar::Int128(a), Scalar::Int128(b)) => a == b,
        (Scalar::Float(a), Scalar::Float(b)) => a.to_bits() == b.to_bits(),
        _ => false,
    }
}

fn meet(a: Lat, b: Lat) -> Lat {
    match (a, b) {
        (Lat::Top, x) | (x, Lat::Top) => x,
        (Lat::Const(x), Lat::Const(y)) if same(x, y) => a,
        _ => Lat::Bottom,
    }
}

fn lat_of(v: &Value, lat: &[Lat]) -> Lat {
    match *v {
        Value::Const(c) => Lat::Const(Scalar::Int(c)),
        Value::I128Const(c) => Lat::Const(Scalar::Int128(c)),
        Value::FConst(x) => Lat::Const(Scalar::Float(x)),
        Value::F80Const(_) | Value::F128Const(_) => Lat::Bottom,
        Value::Reg(r) => lat[r.0 as usize],
    }
}

// An operation's result from its operands' lattice values, through the one
// evaluator (`eval`, src/types.rs): an operation `eval` refuses (a trap, a
// NaN, f80) is no constant, whatever its operands.
fn transfer(inst: &Inst, lat: &[Lat]) -> Lat {
    if inst.accesses_fenv() {
        return Lat::Bottom;
    }
    let kind = &inst.kind;
    let operands: Vec<Lat> = kind.uses().map(|v| lat_of(v, lat)).collect();
    if operands.iter().any(|l| matches!(l, Lat::Bottom)) {
        return Lat::Bottom;
    }
    if operands.iter().any(|l| matches!(l, Lat::Top)) {
        return Lat::Top;
    }
    let c: Vec<Scalar> = operands
        .iter()
        .map(|l| match l {
            Lat::Const(c) => *c,
            _ => unreachable!("both other cases returned"),
        })
        .collect();
    let folded = match (kind, c.as_slice()) {
        (InstKind::IBin { op, ty: Type::I128, .. }, &[Scalar::Int128(a), Scalar::Int128(b)]) => {
            op.eval_128(a, b).map(Scalar::Int128)
        }
        (InstKind::IBin { op, ty: Type::I128, .. }, &[Scalar::Int128(a), Scalar::Int(b)]) => {
            op.eval_128(a, i128::from(b)).map(Scalar::Int128)
        }
        (InstKind::IBin { op, .. }, &[Scalar::Int(a), Scalar::Int(b)]) => {
            op.eval(a, b).map(Scalar::Int)
        }
        (InstKind::ICmp { pred, ty: Type::I128, .. }, &[Scalar::Int128(a), Scalar::Int128(b)]) => {
            Some(Scalar::Int(i64::from(pred.eval_128(a, b))))
        }
        (InstKind::ICmp { pred, .. }, &[Scalar::Int(a), Scalar::Int(b)]) => {
            Some(Scalar::Int(i64::from(pred.eval(a, b))))
        }
        (InstKind::FBin { op, ty, .. }, &[Scalar::Float(a), Scalar::Float(b)]) => {
            op.eval(*ty, a, b).map(Scalar::Float)
        }
        (InstKind::FCmp { pred, ty, .. }, &[Scalar::Float(a), Scalar::Float(b)])
            if *ty != Type::F80 && !(pred.signaling() && (a.is_nan() || b.is_nan())) =>
        {
            Some(Scalar::Int(i64::from(pred.eval(a, b))))
        }
        (InstKind::FNeg { ty, .. }, &[Scalar::Float(x)]) if *ty != Type::F80 => {
            eval_fneg(x).map(Scalar::Float)
        }
        (InstKind::Convert { kind, .. }, &[v]) => kind.eval(v),
        _ => None,
    };
    folded.map_or(Lat::Bottom, Lat::Const)
}

/// Sparse conditional constant propagation (Wegman and Zadeck): registers
/// and block parameters start unreached and lower to a constant or to
/// "not constant", following only edges that can execute, so a branch on a
/// constant leaves its other side unexecuted. Afterwards constant
/// registers become immediates (their instructions and parameters go),
/// branches and switches on constants become plain branches, and blocks
/// that never execute are removed.
pub fn sccp(func: &mut Function) {
    let du = DefUse::new(func);
    let mut state = Sccp {
        lat: vec![Lat::Top; reg_bound(func) as usize],
        executable: vec![false; func.blocks.len()],
        blocks: Vec::new(),
        regs: Vec::new(),
    };
    state.reach(0);
    loop {
        if let Some(b) = state.blocks.pop() {
            for inst in &func.blocks[b].insts {
                state.evaluate(inst);
            }
            state.branch(func, b);
        } else if let Some(r) = state.regs.pop() {
            // a value lowered: look again at its uses in executable blocks
            for &site in du.uses(r) {
                if !state.executable[site.block] {
                    continue;
                }
                match site.at {
                    At::Inst(i) => state.evaluate(&func.blocks[site.block].insts[i]),
                    _ => state.branch(func, site.block),
                }
            }
        } else {
            break;
        }
    }
    rewrite_constants(func, &state.lat, &state.executable);
}

// The propagation state: the lattice per register, which blocks can
// execute, and the work lists of newly executable blocks and newly
// lowered registers.
struct Sccp {
    lat: Vec<Lat>,
    executable: Vec<bool>,
    blocks: Vec<usize>,
    regs: Vec<RegId>,
}

impl Sccp {
    fn reach(&mut self, b: usize) {
        if !self.executable[b] {
            self.executable[b] = true;
            self.blocks.push(b);
        }
    }

    // meet `to` into `r`'s value, queueing `r` if that changed it
    fn lower(&mut self, r: RegId, to: Lat) {
        let old = self.lat[r.0 as usize];
        let new = meet(old, to);
        let unchanged = match (old, new) {
            (Lat::Top, Lat::Top) | (Lat::Bottom, Lat::Bottom) => true,
            (Lat::Const(a), Lat::Const(b)) => same(a, b),
            _ => false,
        };
        if !unchanged {
            self.lat[r.0 as usize] = new;
            self.regs.push(r);
        }
    }

    fn evaluate(&mut self, inst: &Inst) {
        if let Some(dst) = inst.dst() {
            let value = transfer(inst, &self.lat);
            self.lower(dst, value);
        }
    }

    // follow the edges of `b`'s terminator its operand lets execute: each
    // target can execute and its parameters meet the edge's arguments
    fn branch(&mut self, func: &Function, b: usize) {
        let term = &func.blocks[b].term;
        // `None`: every edge; `Some(k)`: only edge k (or none, past the end)
        let only: Option<usize> = match term {
            Terminator::Ret(_) | Terminator::Unreachable => return,
            Terminator::Br(_) | Terminator::IndirectBr { .. } | Terminator::AsmGoto { .. } => None,
            Terminator::CondBr { cond, .. } => match lat_of(cond, &self.lat) {
                Lat::Top => return,
                Lat::Const(Scalar::Int(c)) => Some(usize::from(c == 0)),
                _ => None,
            },
            Terminator::Switch { scrut, .. } => match lat_of(scrut, &self.lat) {
                Lat::Top => return,
                Lat::Const(Scalar::Int(v)) => term.switch_edge(i128::from(v)),
                Lat::Const(Scalar::Int128(v)) => term.switch_edge(v),
                _ => None,
            },
        };
        for (e, edge) in term.edges().enumerate() {
            if only.is_some_and(|k| k != e) {
                continue;
            }
            let t = edge.block.0 as usize;
            self.reach(t);
            for (arg, param) in edge.args.iter().zip(&func.blocks[t].params) {
                let value = lat_of(arg, &self.lat);
                self.lower(param.reg, value);
            }
        }
    }
}

// Replace every constant register by its value, drop the instructions and
// parameters that defined them, turn branches on constants into plain
// branches, and remove the blocks that never execute.
fn rewrite_constants(func: &mut Function, lat: &[Lat], executable: &[bool]) {
    let constant = |r: RegId| match lat.get(r.0 as usize) {
        Some(Lat::Const(Scalar::Int(c))) => Some(Value::Const(*c)),
        Some(Lat::Const(Scalar::Int128(c))) => Some(Value::I128Const(*c)),
        Some(Lat::Const(Scalar::Float(x))) => Some(Value::FConst(*x)),
        _ => None,
    };
    let mut subst = Subst::default();
    for (b, block) in func.blocks.iter_mut().enumerate() {
        if !executable[b] {
            continue;
        }
        block
            .insts
            .retain(|inst| match inst.dst().and_then(constant) {
                Some(v) => {
                    subst.replace(inst.dst().expect("checked"), v);
                    false
                }
                None => true,
            });
        let fold = match &block.term {
            Terminator::CondBr { cond, .. } => match lat_of(cond, lat) {
                Lat::Const(Scalar::Int(c)) => Some(usize::from(c == 0)),
                _ => None,
            },
            Terminator::Switch { scrut, .. } => match lat_of(scrut, lat) {
                Lat::Const(Scalar::Int(v)) => block.term.switch_edge(i128::from(v)),
                Lat::Const(Scalar::Int128(v)) => block.term.switch_edge(v),
                _ => None,
            },
            _ => None,
        };
        if let Some(e) = fold {
            let edge = block.term.edges().nth(e).expect("taken edge").clone();
            block.term = Terminator::Br(edge);
        }
    }
    // constant parameters: drop each with its argument on every edge in
    let dropped: Vec<Vec<usize>> = func
        .blocks
        .iter()
        .map(|block| {
            let consts = block.params.iter().enumerate();
            consts
                .filter(|(_, p)| constant(p.reg).is_some())
                .map(|(k, _)| k)
                .collect()
        })
        .collect();
    for block in &mut func.blocks {
        for edge in block.term.edges_mut() {
            for &k in dropped[edge.block.0 as usize].iter().rev() {
                edge.args.remove(k);
            }
        }
    }
    for (block, dropped) in func.blocks.iter_mut().zip(&dropped) {
        for &k in dropped.iter().rev() {
            let param = block.params.remove(k);
            subst.replace(param.reg, constant(param.reg).expect("constant"));
        }
    }
    subst.apply(func);
    remove_unreachable(func);
}

// ----- simplify -------------------------------------------------------------

// The six integer extensions, as the bits of a set: which of them leave a
// value unchanged ("the value is canonical for them").
const EXTS: [CastKind; 6] = [
    CastKind::Sext8,
    CastKind::Sext16,
    CastKind::Sext32,
    CastKind::Zext8,
    CastKind::Zext16,
    CastKind::Zext32,
];

fn ext_bit(kind: CastKind) -> u8 {
    EXTS.iter().position(|&k| k == kind).map_or(0, |i| 1 << i)
}

// The set's seventh member, past the extensions: the value is 0 or 1.
const BOOL: u8 = 1 << 6;
const NONZERO: u8 = 1 << 7;

// What a value of known form `fact` is canonical for, by C4's lattice.
fn fact_set(fact: Known) -> u8 {
    let bool = if let Known::Bool01 = fact { BOOL } else { 0 };
    EXTS.iter()
        .filter(|&&k| covers(fact, k))
        .fold(bool, |set, &k| set | ext_bit(k))
}

// What the constant `c` is canonical for.
fn const_set(c: i64) -> u8 {
    let bool = if c == 0 || c == 1 { BOOL } else { 0 };
    EXTS.iter()
        .filter(|&&k| k.apply(c) == c)
        .fold(bool, |set, &k| set | ext_bit(k))
}

// The same operand: floats by their bits.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::FConst(x), Value::FConst(y)) => x.to_bits() == y.to_bits(),
        _ => a == b,
    }
}

// Per register, the extensions it is canonical for, and whether it is 0/1
// (`BOOL`). Instructions state it directly; a block parameter holds what
// every incoming argument holds, found optimistically (all, then narrowed
// to a fixpoint) so a value carried around a loop keeps its form. Needs
// every block reachable: a parameter with no incoming edge would keep "all".
fn canonical_sets(func: &Function, decls: &IdTable<FuncId, FuncDecl>) -> Vec<u8> {
    let mut sets = vec![0u8; reg_bound(func) as usize];
    for block in &func.blocks {
        for param in &block.params {
            sets[param.reg.0 as usize] = u8::MAX;
        }
        for inst in &block.insts {
            let set = match &inst.kind {
                InstKind::Call { callee: Callee::Direct(id, sig), .. }
                    if decls[*id].emission.returns_nonnull
                        && sig.ret.is_some_and(|ret| ret.ty() == Type::Ptr) =>
                {
                    NONZERO
                }
                InstKind::ICmp { .. } | InstKind::FCmp { .. } => fact_set(Known::Bool01),
                InstKind::Convert { kind, .. } if ext_bit(*kind) != 0 => {
                    fact_set(Known::Ext(*kind))
                }
                InstKind::Load { ty, signed, .. } | InstKind::LoadPtr { ty, signed, .. } => {
                    load_ext(*ty, *signed).map_or(0, |k| fact_set(Known::Ext(k)))
                }
                // `x & m` for a constant m >= 0 lies in [0, m], which (the
                // canonical ranges being intervals around 0) fits wherever m does
                InstKind::IBin { op: IBinOp::And, lhs, rhs, .. } => match (lhs, rhs) {
                    (Value::Const(m), _) | (_, Value::Const(m)) if *m >= 0 => const_set(*m),
                    _ => 0,
                },
                _ => 0,
            };
            if let Some(dst) = inst.dst() {
                sets[dst.0 as usize] = set;
            }
        }
    }
    let arg_set = |v: &Value, sets: &[u8]| match v {
        Value::Const(c) => const_set(*c) | if *c != 0 { NONZERO } else { 0 },
        Value::Reg(r) => sets[r.0 as usize],
        _ => 0,
    };
    // (parameter, argument) for every edge, revisited from a work list when
    // the argument (itself a parameter) narrows: each set narrows at most six
    // times, so this is linear in the edges
    let mut flows: Vec<(RegId, Value)> = Vec::new();
    for block in &func.blocks {
        for edge in block.term.edges() {
            let params = &func.blocks[edge.block.0 as usize].params;
            flows.extend(params.iter().map(|p| p.reg).zip(edge.args.iter().copied()));
        }
    }
    let mut readers: Vec<Vec<usize>> = vec![Vec::new(); sets.len()];
    for (i, (_, arg)) in flows.iter().enumerate() {
        if let Value::Reg(r) = arg {
            readers[r.0 as usize].push(i);
        }
    }
    let mut work: Vec<usize> = (0..flows.len()).collect();
    while let Some(i) = work.pop() {
        let (param, arg) = flows[i];
        let new = sets[param.0 as usize] & arg_set(&arg, &sets);
        if new != sets[param.0 as usize] {
            sets[param.0 as usize] = new;
            work.extend(&readers[param.0 as usize]);
        }
    }
    sets
}

// What simplifying an instruction yields: its value is another value (the
// instruction goes), or it becomes a simpler instruction.
enum Simpler {
    Value(Value),
    Inst(InstKind),
}

fn scalar_value(s: Scalar) -> Value {
    match s {
        Scalar::Int(c) => Value::Const(c),
        Scalar::Int128(c) => Value::I128Const(c),
        Scalar::Float(x) => Value::FConst(x),
    }
}

// A compare's predicate and operands, as `simplify` finds them per register.
#[derive(Clone, Copy)]
enum Cmp {
    Int(IPred, Value, Value, Type),
    Float(FPred, Value, Value, Type, FpMode),
}

impl Cmp {
    fn of(kind: &InstKind) -> Option<Cmp> {
        match *kind {
            InstKind::ICmp { pred, lhs, rhs, ty, .. } => Some(Cmp::Int(pred, lhs, rhs, ty)),
            InstKind::FCmp { pred, lhs, rhs, ty, mode, .. } => {
                Some(Cmp::Float(pred, lhs, rhs, ty, mode))
            }
            _ => None,
        }
    }

    // The compare true exactly when this one is false, for every input:
    // any integer predicate's complement, but among the floats only `oeq`
    // and `une` (NaN included); `olt` and kin have no unordered
    // counterpart to become.
    fn negated(self, dst: RegId) -> Option<InstKind> {
        Some(match self {
            Cmp::Int(pred, lhs, rhs, ty) => {
                InstKind::ICmp { dst, pred: pred.negated(), lhs, rhs, ty }
            }
            Cmp::Float(pred, lhs, rhs, ty, mode) => {
                let pred = match pred {
                    FPred::OEq => FPred::UNe,
                    FPred::UNe => FPred::OEq,
                    _ => return None,
                };
                InstKind::FCmp { dst, pred, lhs, rhs, ty, mode }
            }
        })
    }
}

// One instruction's exact simplification, if any: constants fold through
// `eval`; integer identities hold for every 64-bit operand (no float
// identity does, given -0.0 and NaN); an extension of a value already
// canonical for it is that value; an extension of a wider-or-equal one
// reads the inner operand directly, since only the low bits matter; and a
// 0/1 value tested against 0 or 1 is that value, or its compare negated.
fn simplify_inst(
    inst: &Inst,
    sets: &[u8],
    converts: &[Option<(CastKind, Value)>],
    cmps: &[Option<Cmp>],
) -> Option<Simpler> {
    let kind = &inst.kind;
    if kind.uses().all(|v| !matches!(v, Value::Reg(_)))
        && let Lat::Const(c) = transfer(inst, &[])
    {
        return Some(Simpler::Value(scalar_value(c)));
    }
    let int = |v: &Value| match v {
        Value::Const(c) => Some(*c),
        _ => None,
    };
    let keep = |v: &Value| Some(Simpler::Value(*v));
    let zero = Some(Simpler::Value(Value::Const(0)));
    match kind {
        InstKind::IBin { op, lhs, rhs, ty: Type::I128, .. } => {
            let int128 = |v: &Value| match v {
                Value::I128Const(c) => Some(*c),
                _ => None,
            };
            let (l, r) = (int128(lhs), int128(rhs));
            let same = matches!(lhs, Value::Reg(_)) && same_value(lhs, rhs);
            let zero128 = Some(Simpler::Value(Value::I128Const(0)));
            match op {
                IBinOp::Add | IBinOp::Or | IBinOp::Xor if r == Some(0) => keep(lhs),
                IBinOp::Add | IBinOp::Or | IBinOp::Xor if l == Some(0) => keep(rhs),
                IBinOp::Sub if r == Some(0) => keep(lhs),
                IBinOp::Sub | IBinOp::Xor if same => zero128,
                IBinOp::And | IBinOp::Or if same => keep(lhs),
                IBinOp::Mul if r == Some(1) => keep(lhs),
                IBinOp::Mul if l == Some(1) => keep(rhs),
                IBinOp::Mul | IBinOp::And if l == Some(0) || r == Some(0) => zero128,
                IBinOp::And if r == Some(-1) => keep(lhs),
                IBinOp::And if l == Some(-1) => keep(rhs),
                IBinOp::Or if l == Some(-1) || r == Some(-1) => keep(&Value::I128Const(-1)),
                IBinOp::Shl | IBinOp::AShr | IBinOp::LShr
                    if int(rhs).is_some_and(|c| c & 127 == 0) =>
                {
                    keep(lhs)
                }
                IBinOp::Shl | IBinOp::AShr | IBinOp::LShr if l == Some(0) => zero128,
                IBinOp::SDiv | IBinOp::UDiv if r == Some(1) => keep(lhs),
                IBinOp::SRem | IBinOp::URem if r == Some(1) => zero128,
                _ => None,
            }
        }
        InstKind::IBin { op, lhs, rhs, .. } => {
            let (l, r) = (int(lhs), int(rhs));
            let same = matches!(lhs, Value::Reg(_)) && same_value(lhs, rhs);
            match op {
                IBinOp::Add | IBinOp::Or | IBinOp::Xor if r == Some(0) => keep(lhs),
                IBinOp::Add | IBinOp::Or | IBinOp::Xor if l == Some(0) => keep(rhs),
                IBinOp::Sub if r == Some(0) => keep(lhs),
                IBinOp::Sub | IBinOp::Xor if same => zero,
                IBinOp::And | IBinOp::Or if same => keep(lhs),
                IBinOp::Mul if r == Some(1) => keep(lhs),
                IBinOp::Mul if l == Some(1) => keep(rhs),
                IBinOp::Mul | IBinOp::And if l == Some(0) || r == Some(0) => zero,
                IBinOp::And if r == Some(-1) => keep(lhs),
                IBinOp::And if l == Some(-1) => keep(rhs),
                IBinOp::Or if l == Some(-1) || r == Some(-1) => keep(&Value::Const(-1)),
                IBinOp::Shl | IBinOp::AShr | IBinOp::LShr if r.is_some_and(|c| c & 63 == 0) => {
                    keep(lhs)
                }
                IBinOp::Shl | IBinOp::AShr | IBinOp::LShr if l == Some(0) => zero,
                IBinOp::SDiv | IBinOp::UDiv if r == Some(1) => keep(lhs),
                IBinOp::SRem | IBinOp::URem if r == Some(1) => zero,
                _ => None,
            }
        }
        InstKind::ICmp { pred, lhs, rhs, .. }
            if matches!(lhs, Value::Reg(_)) && same_value(lhs, rhs) =>
        {
            Some(Simpler::Value(Value::Const(i64::from(pred.eval(0, 0)))))
        }
        &InstKind::ICmp { dst, pred: pred @ (IPred::Eq | IPred::Ne), lhs, rhs, .. } => {
            let (b, c) = match (lhs, rhs) {
                (Value::Reg(b), Value::Const(c)) | (Value::Const(c), Value::Reg(b)) => (b, c),
                _ => return None,
            };
            if c == 0 && sets[b.0 as usize] & NONZERO != 0 {
                return keep(&Value::Const(i64::from(pred == IPred::Ne)));
            }
            if sets[b.0 as usize] & BOOL == 0 || !(c == 0 || c == 1) {
                return None;
            }
            // true exactly when b is: b itself, else its negation
            if (pred == IPred::Ne) == (c == 0) {
                keep(&Value::Reg(b))
            } else {
                cmps[b.0 as usize]?.negated(dst).map(Simpler::Inst)
            }
        }
        InstKind::Convert { kind, val: Value::Reg(r), dst } if ext_bit(*kind) != 0 => {
            if sets[r.0 as usize] & ext_bit(*kind) != 0 {
                return keep(&Value::Reg(*r));
            }
            let (inner, of) = converts[r.0 as usize]?;
            let width = |k| ext_parts(k).map(|(_, w)| w);
            (width(inner) >= width(*kind) && ext_bit(inner) != 0)
                .then(|| Simpler::Inst(InstKind::Convert { dst: *dst, kind: *kind, val: of }))
        }
        _ => None,
    }
}

/// Exact local simplifications, repeated until nothing changes: constant
/// folding, integer identities, extension elision by the known-extension
/// lattice (C4), re-tests of 0/1 values (`icmp ne %cmp, 0` is `%cmp`,
/// `icmp eq %cmp, 0` its negation), and block parameters whose every
/// incoming argument is one value (or the parameter itself), which become
/// that value.
fn simplify(func: &mut Function, decls: &IdTable<FuncId, FuncDecl>) {
    remove_unreachable(func);
    while simplify_round(func, decls) {}
}

fn simplify_round(func: &mut Function, decls: &IdTable<FuncId, FuncDecl>) -> bool {
    let sets = canonical_sets(func, decls);
    let mut converts: Vec<Option<(CastKind, Value)>> = vec![None; sets.len()];
    let mut cmps: Vec<Option<Cmp>> = vec![None; sets.len()];
    for inst in func.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::Convert { dst, kind, val } = inst.kind {
            converts[dst.0 as usize] = Some((kind, val));
        }
        // Re-testing a comparison must not repeat an exception or move it
        // past a call that can observe or clear the flags.
        if let Some(dst) = inst.dst()
            && !inst.accesses_fenv()
        {
            cmps[dst.0 as usize] = Cmp::of(&inst.kind);
        }
    }
    let simpler = |inst: &Inst| simplify_inst(inst, &sets, &converts, &cmps);
    let mut subst = Subst::default();
    let mut changed = false;
    for block in &mut func.blocks {
        block.insts.retain_mut(|inst| match simpler(inst) {
            Some(Simpler::Value(v)) => {
                subst.replace(inst.dst().expect("a simplified value has a register"), v);
                changed = true;
                false
            }
            Some(Simpler::Inst(kind)) => {
                inst.kind = kind;
                changed = true;
                true
            }
            None => true,
        });
    }
    // a parameter all of whose incoming arguments are one value `v` (or the
    // parameter itself) is `v`; for a reachable block, `v` dominates it
    let mut incoming: Vec<Vec<Vec<Value>>> = func
        .blocks
        .iter()
        .map(|b| vec![Vec::new(); b.params.len()])
        .collect();
    for block in &func.blocks {
        for edge in block.term.edges() {
            for (k, arg) in edge.args.iter().enumerate() {
                incoming[edge.block.0 as usize][k].push(*arg);
            }
        }
    }
    let mut dropped: Vec<Vec<usize>> = vec![Vec::new(); func.blocks.len()];
    for (b, block) in func.blocks.iter().enumerate() {
        for (k, param) in block.params.iter().enumerate() {
            let me = Value::Reg(param.reg);
            let mut only: Option<Value> = None;
            let mut trivial = true;
            for arg in &incoming[b][k] {
                let arg = subst.resolve(*arg);
                if same_value(&arg, &me) {
                    continue;
                }
                match only {
                    Some(v) if !same_value(&v, &arg) => trivial = false,
                    _ => only = Some(arg),
                }
            }
            if let (true, Some(v)) = (trivial, only) {
                subst.replace(param.reg, v);
                dropped[b].push(k);
            }
        }
    }
    for block in &mut func.blocks {
        for edge in block.term.edges_mut() {
            for &k in dropped[edge.block.0 as usize].iter().rev() {
                edge.args.remove(k);
            }
        }
    }
    for (block, dropped) in func.blocks.iter_mut().zip(&dropped) {
        for &k in dropped.iter().rev() {
            block.params.remove(k);
            changed = true;
        }
    }
    subst.apply(func);
    changed
}

// ----- dce ------------------------------------------------------------------

// Whether an unused instruction may go: anything pure, a division whose
// constant divisor cannot trap, and a read of a non-volatile slot. Pointer
// loads stay (per-access volatile is not carried yet, contract C5), as do
// every write, call and trap.
fn removable(inst: &Inst, slots: &[Slot], decls: &IdTable<FuncId, FuncDecl>) -> bool {
    if inst.accesses_fenv() {
        return false;
    }
    let kind = &inst.kind;
    match kind.effect() {
        Effect::Pure => true,
        Effect::MayTrap => match kind {
            InstKind::IBin { op, rhs: Value::Const(c), .. } => {
                *c != 0 && !(matches!(op, IBinOp::SDiv | IBinOp::SRem) && *c == -1)
            }
            InstKind::IBin { op, rhs: Value::I128Const(c), .. } => {
                *c != 0 && !(matches!(op, IBinOp::SDiv | IBinOp::SRem) && *c == -1)
            }
            _ => false,
        },
        Effect::Read => {
            matches!(kind, InstKind::Load { slot, .. } if !slots[slot.0 as usize].volatile)
        }
        Effect::Opaque => matches!(kind,
            InstKind::Call { callee: Callee::Direct(id, _), .. }
                if decls[*id].emission.call_readonly && !decls[*id].emission.noreturn),
        Effect::Write => false,
    }
}

/// Dead-code elimination by marking: what is live is what an effect, a
/// terminator's own operand (a returned value, a condition, a
/// discriminant) or a live value needs, a live parameter needing the
/// matching argument of each incoming edge. Unmarked removable
/// instructions go, and so do dead parameters with their arguments.
pub(super) fn dce(func: &mut Function, decls: &IdTable<FuncId, FuncDecl>) {
    let du = DefUse::new(func);
    let mut live = vec![false; reg_bound(func) as usize];
    let mut work: Vec<RegId> = Vec::new();
    let mark = |v: &Value, live: &mut Vec<bool>, work: &mut Vec<RegId>| {
        if let Value::Reg(r) = v
            && !std::mem::replace(&mut live[r.0 as usize], true)
        {
            work.push(*r);
        }
    };
    // each block's incoming edges' arguments
    let mut incoming: Vec<Vec<&[Value]>> = vec![Vec::new(); func.blocks.len()];
    for block in &func.blocks {
        for edge in block.term.edges() {
            incoming[edge.block.0 as usize].push(&edge.args);
        }
        for inst in &block.insts {
            if !removable(inst, &func.slots, decls) {
                inst.kind.uses().for_each(|v| mark(v, &mut live, &mut work));
            }
        }
        match &block.term {
            Terminator::Ret(v) => v.iter().for_each(|v| mark(v, &mut live, &mut work)),
            Terminator::Br(_) | Terminator::Unreachable => {}
            Terminator::CondBr { cond, .. }
            | Terminator::Switch { scrut: cond, .. }
            | Terminator::IndirectBr { target: cond, .. } => mark(cond, &mut live, &mut work),
            Terminator::AsmGoto { args, .. } => {
                args.iter().for_each(|v| mark(v, &mut live, &mut work));
            }
        }
    }
    while let Some(r) = work.pop() {
        match du.def(r) {
            Some(Site { block, at: At::Inst(i) }) => {
                let inst = &func.blocks[block].insts[i];
                inst.kind.uses().for_each(|v| mark(v, &mut live, &mut work));
            }
            Some(Site { block, at: At::Param(k) }) => {
                for args in &incoming[block] {
                    mark(&args[k], &mut live, &mut work);
                }
            }
            _ => {}
        }
    }
    let is_live = |r: RegId| live[r.0 as usize];
    let slots = func.slots.clone();
    for block in &mut func.blocks {
        block
            .insts
            .retain(|inst| !removable(inst, &slots, decls) || inst.dst().is_some_and(is_live));
    }
    let dead: Vec<Vec<usize>> = func
        .blocks
        .iter()
        .map(|b| {
            (0..b.params.len())
                .filter(|&k| !is_live(b.params[k].reg))
                .collect()
        })
        .collect();
    for block in &mut func.blocks {
        for edge in block.term.edges_mut() {
            for &k in dead[edge.block.0 as usize].iter().rev() {
                edge.args.remove(k);
            }
        }
    }
    for (block, dead) in func.blocks.iter_mut().zip(&dead) {
        for &k in dead.iter().rev() {
            block.params.remove(k);
        }
    }
}

// ----- cfg-simplify ---------------------------------------------------------

/// CFG cleanup, repeated (a bounded number of times) until nothing
/// changes: a branch or switch on a constant, or whose edges are all the
/// same, becomes a plain branch; an empty block that only forwards to
/// another is bypassed, its predecessors branching straight to the target
/// with the arguments substituted (when its parameters serve nothing but
/// that forwarding); likewise an empty block that only branches on a
/// parameter is bypassed by edges passing a constant for it and taken
/// over by predecessors that branch to it unconditionally; a block
/// entered from exactly one predecessor that branches to it
/// unconditionally is merged into that predecessor; and unreachable
/// blocks are removed.
fn cfg_simplify(func: &mut Function) {
    remove_unreachable(func);
    for _ in 0..16 {
        let mut changed = fold_branches(func);
        changed |= thread_empty_blocks(func);
        changed |= localize_test_params(func);
        changed |= thread_tests(func);
        changed |= merge_straight_lines(func);
        changed |= remove_unreachable(func);
        if !changed {
            break;
        }
    }
}

fn same_edge(a: &BlockCall, b: &BlockCall) -> bool {
    a.block == b.block
        && a.args.len() == b.args.len()
        && a.args.iter().zip(&b.args).all(|(x, y)| same_value(x, y))
}

fn fold_branches(func: &mut Function) -> bool {
    let mut changed = false;
    for block in &mut func.blocks {
        let taken = match &block.term {
            Terminator::CondBr { cond: Value::Const(c), .. } => Some(usize::from(*c == 0)),
            Terminator::Switch { scrut: Value::Const(v), .. } => {
                block.term.switch_edge(i128::from(*v))
            }
            Terminator::Switch { scrut: Value::I128Const(v), .. } => block.term.switch_edge(*v),
            Terminator::CondBr { .. } | Terminator::Switch { .. } => {
                let mut edges = block.term.edges();
                let first = edges.next().expect("a branch has edges");
                edges.all(|e| same_edge(first, e)).then_some(0)
            }
            _ => None,
        };
        if let Some(e) = taken {
            let edge = block.term.edges().nth(e).expect("taken edge").clone();
            block.term = Terminator::Br(edge);
            changed = true;
        }
    }
    changed
}

// Whether block `e` can be bypassed: not the entry, no instructions, and
// its parameters used nowhere but its own terminator, so no block e
// dominated loses them.
fn bypassable(func: &Function, du: &DefUse, e: usize) -> bool {
    let block = &func.blocks[e];
    let only_forwarded = block.params.iter().all(|p| {
        let uses = du.uses(p.reg);
        uses.iter()
            .all(|site| site.block == e && site.at == At::Term)
    });
    e != 0 && !func.is_addr_taken(BlockId(e as u32)) && block.insts.is_empty() && only_forwarded
}

// `fwd`, an edge out of a block with parameters `params`, as taken from an
// edge into that block passing `args`.
fn forwarded(fwd: &BlockCall, params: &[BlockParam], args: &[Value]) -> BlockCall {
    let args = fwd
        .args
        .iter()
        .map(
            |v| match params.iter().position(|q| *v == Value::Reg(q.reg)) {
                Some(i) => args[i],
                None => *v,
            },
        )
        .collect();
    BlockCall { block: fwd.block, args }
}

// Bypass empty forwarding blocks: `p -> e(args)`, `e(params): br t(fwd)`
// becomes `p -> t(fwd[params := args])`.
fn thread_empty_blocks(func: &mut Function) -> bool {
    let du = DefUse::new(func);
    // each bypassable block's forwarding edge and parameters
    let forward: Vec<Option<(BlockCall, Vec<BlockParam>)>> = (0..func.blocks.len())
        .map(|e| {
            let block = &func.blocks[e];
            let Terminator::Br(fwd) = &block.term else {
                return None;
            };
            (fwd.block.0 as usize != e && bypassable(func, &du, e))
                .then(|| (fwd.clone(), block.params.clone()))
        })
        .collect();
    let mut changed = false;
    for block in &mut func.blocks {
        // An indirectbr edge cannot pass arguments (the target is chosen
        // at runtime, so no per-edge copies can precede it): thread it
        // only onto a successor that needs none.
        let indirect = matches!(block.term, Terminator::IndirectBr { .. });
        for edge in block.term.edges_mut() {
            // follow a chain of empty blocks, a bounded number of hops (a
            // cycle of them is an infinite loop and stays one)
            for _ in 0..64 {
                let Some((fwd, params)) = &forward[edge.block.0 as usize] else {
                    break;
                };
                let next = forwarded(fwd, params, &edge.args);
                if indirect && !next.args.is_empty() {
                    break;
                }
                *edge = next;
                changed = true;
            }
        }
    }
    changed
}

// Make testing blocks bypassable whose parameters are used past them, as
// `*++p == *++q && ...` leaves its pointers: `e(..%p..): condbr %c, s, t`
// where every use of %p outside e's terminator lies in the region of a
// successor `s` that e alone enters. Such an `s` gains a parameter that
// e's edge passes %p to, and the uses in its region read that instead.
// Only when every edge into e will then be threaded (it passes a
// constant for %c, or ends an unconditional branch), so e goes and no
// copy is added.
fn localize_test_params(func: &mut Function) -> bool {
    let cfg = Cfg::new(func);
    let doms = Dominators::new(&cfg);
    let du = DefUse::new(func);
    let mut incoming: Vec<Vec<(bool, &BlockCall)>> = vec![Vec::new(); func.blocks.len()];
    for block in &func.blocks {
        let br = matches!(block.term, Terminator::Br(_));
        for edge in block.term.edges() {
            incoming[edge.block.0 as usize].push((br, edge));
        }
    }
    // per testing block, (successor edge, parameter, its uses to rename)
    let mut plans: Vec<(usize, Vec<(usize, BlockParam, Vec<Site>)>)> = Vec::new();
    for (e, block) in func.blocks.iter().enumerate() {
        let Terminator::CondBr { cond: Value::Reg(c), .. } = &block.term else {
            continue;
        };
        let Some(k) = block.params.iter().position(|p| p.reg == *c) else {
            continue;
        };
        let threaded =
            |&(br, edge): &(bool, &BlockCall)| br || matches!(edge.args[k], Value::Const(_));
        if e == 0 || !block.insts.is_empty() || !incoming[e].iter().all(threaded) {
            continue;
        }
        let succs: Vec<(usize, usize)> = block
            .term
            .edges()
            .enumerate()
            .map(|(i, edge)| (i, edge.block.0 as usize))
            .filter(|&(_, s)| {
                s != e && incoming[s].len() == 1 && !func.is_addr_taken(BlockId(s as u32))
            })
            .collect();
        let mut plan = Vec::new();
        let localizable = block.params.iter().all(|p| {
            let mut by_succ: Vec<Vec<Site>> = vec![Vec::new(); succs.len()];
            for site in du.uses(p.reg) {
                if site.block == e && site.at == At::Term {
                    continue;
                }
                let side = |&(_, s): &(usize, usize)| doms.dominates(s, site.block);
                let Some(i) = succs.iter().position(side) else {
                    return false;
                };
                by_succ[i].push(*site);
            }
            for (&(edge, _), sites) in succs.iter().zip(by_succ) {
                if !sites.is_empty() {
                    plan.push((edge, *p, sites));
                }
            }
            true
        });
        if localizable && !plan.is_empty() {
            plans.push((e, plan));
        }
    }
    let mut next = reg_bound(func);
    for (e, plan) in &plans {
        for (edge, param, sites) in plan {
            let fresh = RegId(next);
            next += 1;
            let edge = func.blocks[*e].term.edges_mut().nth(*edge).expect("edge");
            edge.args.push(Value::Reg(param.reg));
            let s = edge.block.0 as usize;
            let ty = param.ty;
            func.blocks[s].params.push(BlockParam { reg: fresh, ty });
            for site in sites {
                let block = &mut func.blocks[site.block];
                let uses: Vec<&mut Value> = match site.at {
                    At::Inst(i) => block.insts[i].kind.uses_mut().collect(),
                    _ => block.term.uses_mut().collect(),
                };
                for v in uses.into_iter().filter(|v| **v == Value::Reg(param.reg)) {
                    *v = Value::Reg(fresh);
                }
            }
        }
    }
    !plans.is_empty()
}

// An empty block that only branches on one of its parameters.
struct Test {
    cond: usize,
    then_bb: BlockCall,
    else_bb: BlockCall,
    params: Vec<BlockParam>,
}

// Jump threading through empty blocks that only test a parameter,
// `e(params): condbr %p, t(..), f(..)` (bypassable as above), where an
// `||` or `&&` joins its 0/1 operands. An edge passing a constant for %p
// goes straight to the side it selects, a bounded number of hops; a
// predecessor ending in `br e(args)` takes the branch over, on the value
// it passes for %p.
fn thread_tests(func: &mut Function) -> bool {
    let du = DefUse::new(func);
    let tests: Vec<Option<Test>> = (0..func.blocks.len())
        .map(|e| {
            let block = &func.blocks[e];
            let Terminator::CondBr { cond: Value::Reg(c), then_bb, else_bb } = &block.term else {
                return None;
            };
            let cond = block.params.iter().position(|p| p.reg == *c)?;
            bypassable(func, &du, e).then(|| Test {
                cond,
                then_bb: then_bb.clone(),
                else_bb: else_bb.clone(),
                params: block.params.clone(),
            })
        })
        .collect();
    let mut changed = false;
    for block in &mut func.blocks {
        if let Terminator::Br(edge) = &block.term
            && let Some(test) = &tests[edge.block.0 as usize]
            && !matches!(edge.args[test.cond], Value::Const(_))
        {
            block.term = Terminator::CondBr {
                cond: edge.args[test.cond],
                then_bb: forwarded(&test.then_bb, &test.params, &edge.args),
                else_bb: forwarded(&test.else_bb, &test.params, &edge.args),
            };
            changed = true;
        }
        // As in `thread_empty_blocks`: no arguments onto an indirectbr edge.
        let indirect = matches!(block.term, Terminator::IndirectBr { .. });
        for edge in block.term.edges_mut() {
            for _ in 0..64 {
                let Some(test) = &tests[edge.block.0 as usize] else {
                    break;
                };
                let Value::Const(c) = edge.args[test.cond] else {
                    break;
                };
                let taken = if c != 0 { &test.then_bb } else { &test.else_bb };
                let next = forwarded(taken, &test.params, &edge.args);
                if same_edge(&next, edge) || (indirect && !next.args.is_empty()) {
                    break; // a block re-entering itself: an infinite loop
                }
                *edge = next;
                changed = true;
            }
        }
    }
    changed
}

// Merge `c` into its only predecessor `b` when `b` ends in `br c(args)`:
// c's parameters become the arguments, its instructions and terminator
// move to the end of `b`, and `c` is left unreachable.
fn merge_straight_lines(func: &mut Function) -> bool {
    let mut incoming = vec![0usize; func.blocks.len()];
    for edge in func.blocks.iter().flat_map(|b| b.term.edges()) {
        incoming[edge.block.0 as usize] += 1;
    }
    let mut subst = Subst::default();
    let mut changed = false;
    for b in 0..func.blocks.len() {
        loop {
            let Terminator::Br(edge) = &func.blocks[b].term else {
                break;
            };
            let c = edge.block.0 as usize;
            if c == b || c == 0 || incoming[c] != 1 || func.is_addr_taken(BlockId(c as u32)) {
                break;
            }
            let args = edge.args.clone();
            let merged = std::mem::replace(
                &mut func.blocks[c],
                Block {
                    id: BlockId(c as u32),
                    params: Vec::new(),
                    insts: Vec::new(),
                    term: Terminator::Ret(None),
                },
            );
            incoming[c] = 0;
            for (param, arg) in merged.params.iter().zip(args) {
                subst.replace(param.reg, arg);
            }
            let block = &mut func.blocks[b];
            block.insts.extend(merged.insts);
            block.term = merged.term;
            changed = true;
        }
    }
    subst.apply(func);
    changed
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
            forward_varargs: false,
        });
        f.load(1, x).ret(Some(r(1)));
        let mut prog = f.finish();
        prog.decls.push(FuncDecl {
            name: "setjmp".into(),
            sig,
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: true,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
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

    fn sccp_text(mut prog: Program) -> String {
        optimize(&mut prog, &[Pass::Sccp]).expect("verifies");
        prog.to_string()
    }

    fn ibin(op: IBinOp, dst: u32, lhs: Value, rhs: Value) -> InstKind {
        let (ty, flags) = (Type::I64, UbFlags::default());
        InstKind::IBin { dst: RegId(dst), op, lhs, rhs, ty, flags }
    }

    fn icmp(pred: IPred, dst: u32, lhs: Value, rhs: Value) -> InstKind {
        InstKind::ICmp { dst: RegId(dst), pred, lhs, rhs, ty: Type::I64 }
    }

    // 2 + 3 > 4 decides the branch: the other arm never executes, so its
    // argument 7 never reaches the join, whose parameter is 5 and whose
    // add folds to 6; the dead arm is removed.
    #[test]
    fn constant_branches_fold_and_their_dead_side_goes() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (yes, no, join) = (f.block(), f.block(), f.block());
        f.add(0, Value::Const(2), Value::Const(3));
        f.inst(icmp(IPred::SGt, 1, r(0), Value::Const(4)));
        f.cond_br(r(1), yes, no);
        f.at(yes).jump(join, vec![r(0)]);
        f.at(no).jump(join, vec![Value::Const(7)]);
        f.at(join)
            .param(2, Type::I64)
            .add(3, r(2), Value::Const(1))
            .ret(Some(r(3)));
        assert_eq!(
            sccp_text(f.finish()),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    br bb1\nbb1:\n    br bb2\n\
             bb2:\n    ret 6\n}\n"
        );
    }

    // Around a loop: the step stays 5 on both incoming edges and folds
    // away; the counter meets 0 and a non-constant and stays.
    #[test]
    fn loop_parameters_fold_only_when_every_edge_agrees() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (head, exit) = (f.block(), f.block());
        f.load(0, SlotId(0))
            .jump(head, vec![Value::Const(0), Value::Const(5)]);
        f.at(head).param(1, Type::I64).param(2, Type::I64);
        f.inst(ibin(IBinOp::Add, 3, r(1), r(2)));
        f.inst(icmp(IPred::SLt, 4, r(3), r(0)));
        f.term(Terminator::CondBr {
            cond: r(4),
            then_bb: BlockCall { block: head, args: vec![r(3), r(2)] },
            else_bb: BlockCall::new(exit),
        });
        f.at(exit).ret(Some(r(2)));
        assert_eq!(
            sccp_text(f.finish()),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    br bb1(0)\n\
             bb1(%1: i64):\n    %3 = add i64 %1, 5\n    %4 = icmp slt i64 %3, %0\n    \
             condbr %4, bb1(%3), bb2\nbb2:\n    ret 5\n}\n"
        );
    }

    // Nothing folds whose result `eval` refuses (a trap, a NaN, an
    // out-of-range conversion), and 0.0 and -0.0 are different constants.
    #[test]
    fn traps_nans_and_signed_zeros_stay() {
        let f64p = AbiParam::wide(Type::F64).unwrap();
        let mut f = Builder::new(&[AbiParam::i64()], Some(f64p));
        let join = f.block();
        let mode = FpMode::Strict;
        f.load(0, SlotId(0));
        f.inst(ibin(IBinOp::SDiv, 1, Value::Const(1), Value::Const(0)));
        f.inst(ibin(
            IBinOp::SRem,
            2,
            Value::Const(i64::MIN),
            Value::Const(-1),
        ));
        let (zero, ty) = (Value::FConst(0.0), Type::F64);
        f.inst(InstKind::FBin { dst: RegId(3), op: FBinOp::Div, lhs: zero, rhs: zero, ty, mode });
        let (kind, val) = (CastKind::FToSI(Type::F64), Value::FConst(1e30));
        f.inst(InstKind::Convert { dst: RegId(4), kind, val });
        f.term(Terminator::CondBr {
            cond: r(0),
            then_bb: BlockCall { block: join, args: vec![Value::FConst(0.0)] },
            else_bb: BlockCall { block: join, args: vec![Value::FConst(-0.0)] },
        });
        f.at(join).param(5, Type::F64).ret(Some(r(5)));
        let text = sccp_text(f.finish());
        for kept in [
            "%1 = sdiv i64 1, 0",
            "%2 = srem i64 -9223372036854775808, -1",
            "%3 = fdiv f64 0.0, 0.0",
            "%4 = fptosi f64 1e30",
            "condbr %0, bb1(0.0), bb1(-0.0)",
            "bb1(%5: f64):\n    ret %5",
        ] {
            assert!(text.contains(kept), "{kept} in {text}");
        }
    }

    // The signaling comparison must execute even when its result is dead.
    // Its quiet counterpart can still fold to false.
    #[test]
    fn signaling_nan_comparison_survives_folding_and_dce() {
        let mut f = Builder::new(&[], Some(AbiParam::i64()));
        let cmp = |dst, pred| InstKind::FCmp {
            dst: RegId(dst),
            pred,
            lhs: Value::FConst(1.0),
            rhs: Value::FConst(f64::NAN),
            ty: Type::F64,
            mode: FpMode::Strict,
        };
        f.inst(cmp(0, FPred::OLt))
            .inst(cmp(1, FPred::QLt))
            .ret(Some(r(1)));
        let text = passes_text(f.finish(), &DEFAULT_PIPELINE);
        assert!(text.contains("fcmp olt"), "{text}");
        assert!(text.contains("ret 0"), "{text}");
    }

    // A switch on a constant becomes a branch along the matching case's
    // edge, its argument with it; the other targets go.
    #[test]
    fn constant_switches_fold_to_their_case() {
        let mut f = Builder::new(&[], Some(AbiParam::i64()));
        let (one, two) = (f.block(), f.block());
        f.add(0, Value::Const(3), Value::Const(4));
        f.term(Terminator::Switch {
            scrut: r(0),
            ty: Type::I64,
            signed: true,
            cases: vec![
                (1, 1, BlockCall { block: one, args: vec![Value::Const(10)] }),
                (5, 9, BlockCall { block: two, args: vec![Value::Const(20)] }),
            ],
            default: BlockCall { block: one, args: vec![Value::Const(30)] },
        });
        f.at(one).param(1, Type::I64).ret(Some(r(1)));
        f.at(two)
            .param(2, Type::I64)
            .add(3, r(2), r(0))
            .ret(Some(r(3)));
        assert_eq!(
            sccp_text(f.finish()),
            "fn @f() -> i64 {\nbb0:\n    br bb1\nbb1:\n    ret 27\n}\n"
        );
    }

    fn passes_text(mut prog: Program, passes: &[Pass]) -> String {
        optimize(&mut prog, passes).expect("verifies");
        prog.to_string()
    }

    fn convert(dst: u32, kind: CastKind, val: Value) -> InstKind {
        InstKind::Convert { dst: RegId(dst), kind, val }
    }

    // Integer identities exact for every 64-bit operand fold away; the
    // shift by 64 is one by 0 (counts are masked); x / 1 and x % 1 cannot
    // trap. What is left is the sum of `x` and the folded constants.
    #[test]
    fn exact_integer_identities_simplify() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let x = r(0);
        f.load(0, SlotId(0));
        let steps = [
            (IBinOp::Add, x, Value::Const(0)),
            (IBinOp::Mul, r(1), Value::Const(1)),
            (IBinOp::And, r(2), Value::Const(-1)),
            (IBinOp::Shl, r(3), Value::Const(64)),
            (IBinOp::SDiv, r(4), Value::Const(1)),
            (IBinOp::Xor, r(5), r(5)),
            (IBinOp::Or, r(6), r(5)),
            (IBinOp::URem, r(5), Value::Const(1)),
            (IBinOp::Mul, r(8), r(7)),
            (IBinOp::Add, r(5), r(9)),
        ];
        for (k, (op, lhs, rhs)) in steps.into_iter().enumerate() {
            f.inst(ibin(op, k as u32 + 1, lhs, rhs));
        }
        f.inst(icmp(IPred::ULe, 11, r(10), r(10)));
        f.inst(ibin(IBinOp::Add, 12, r(10), r(11)));
        f.ret(Some(r(12)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::Simplify]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    \
             %12 = add i64 %0, 1\n    ret %12\n}\n"
        );
    }

    // An unsigned char counter carried around a loop is zero-extended on
    // every edge, so its re-extension on the header goes; a sign-extended
    // byte is not zero-extended (C4's lattice), so that zext32 stays.
    #[test]
    fn extensions_elide_by_the_exact_lattice_through_parameters() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (head, exit) = (f.block(), f.block());
        f.load(0, SlotId(0)).inst(convert(1, CastKind::Zext8, r(0)));
        f.inst(convert(2, CastKind::Sext8, r(0)))
            .jump(head, vec![r(1)]);
        f.at(head)
            .param(3, Type::I8)
            .inst(convert(4, CastKind::Zext8, r(3)));
        f.inst(ibin(IBinOp::Add, 5, r(4), Value::Const(1)));
        f.inst(convert(6, CastKind::Zext8, r(5)));
        f.inst(convert(7, CastKind::Zext32, r(2)));
        f.term(Terminator::CondBr {
            cond: r(7),
            then_bb: BlockCall { block: head, args: vec![r(6)] },
            else_bb: BlockCall::new(exit),
        });
        f.at(exit).ret(Some(r(4)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::Simplify]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    \
             %1 = zext8 %0\n    %2 = sext8 %0\n    br bb1(%1)\nbb1(%3: i8):\n    \
             %5 = add i64 %3, 1\n    %6 = zext8 %5\n    %7 = zext32 %2\n    \
             condbr %7, bb1(%6), bb2\nbb2:\n    ret %3\n}\n"
        );
    }

    // A compare re-tested against 0 or 1 (either side) is itself or its
    // negation; so is a parameter every edge gives 0, 1 or a compare,
    // though with no compare to negate its `eq 0` stays. A float `olt`
    // has no exact negation (NaN), `oeq` has `une`; a non-0/1 value's
    // test stays.
    #[test]
    fn re_tested_booleans_are_their_compare_or_its_negation() {
        let f64p = AbiParam::wide(Type::F64).unwrap();
        let mut f = Builder::new(&[AbiParam::i64(), AbiParam::i64(), f64p, f64p], None);
        let join = f.block();
        let (zero, one) = (Value::Const(0), Value::Const(1));
        let fcmp = |dst, pred| InstKind::FCmp {
            dst: RegId(dst),
            pred,
            lhs: r(2),
            rhs: r(3),
            ty: Type::F64,
            mode: FpMode::Strict,
        };
        for k in 0..4 {
            f.load(k, SlotId(k));
        }
        f.inst(icmp(IPred::SLt, 4, r(0), r(1)))
            .inst(icmp(IPred::Ne, 5, r(4), zero))
            .inst(icmp(IPred::Eq, 6, r(4), zero))
            .inst(icmp(IPred::Eq, 7, one, r(4)))
            .inst(icmp(IPred::Ne, 8, r(4), one))
            .inst(fcmp(9, FPred::OLt))
            .inst(icmp(IPred::Eq, 10, r(9), zero))
            .inst(fcmp(11, FPred::OEq))
            .inst(icmp(IPred::Eq, 12, r(11), zero))
            .inst(icmp(IPred::Ne, 13, r(0), zero));
        let args = vec![r(5), r(6), r(7), r(8), r(10), r(12), r(13)];
        f.term(Terminator::CondBr {
            cond: r(0),
            then_bb: BlockCall { block: join, args: [vec![one], args.clone()].concat() },
            else_bb: BlockCall { block: join, args: [vec![r(4)], args].concat() },
        });
        f.at(join);
        for k in 20..28 {
            f.param(k, Type::I32);
        }
        f.inst(icmp(IPred::Ne, 28, r(20), zero))
            .inst(icmp(IPred::Eq, 29, r(20), zero));
        let mut sum = r(28);
        for (k, v) in (21..28).chain([29]).enumerate() {
            f.inst(ibin(IBinOp::Add, 30 + k as u32, sum, r(v)));
            sum = r(30 + k as u32);
        }
        f.store(SlotId(0), sum).ret(None);
        assert_eq!(
            passes_text(f.finish(), &[Pass::Simplify]),
            "fn @f(i64, i64, f64, f64) -> void {\n    $0: i64\n    $1: i64\n    $2: f64\n    \
             $3: f64\nbb0:\n    %0 = load i64 $0\n    %1 = load i64 $1\n    \
             %2 = load f64 $2\n    %3 = load f64 $3\n    %4 = icmp slt i64 %0, %1\n    \
             %6 = icmp sge i64 %0, %1\n    %8 = icmp sge i64 %0, %1\n    \
             %9 = fcmp olt f64 %2, %3\n    %10 = icmp eq i64 %9, 0\n    \
             %11 = fcmp oeq f64 %2, %3\n    %12 = fcmp une f64 %2, %3\n    \
             %13 = icmp ne i64 %0, 0\n    condbr %0, bb1(1), bb1(%4)\nbb1(%20: i32):\n    \
             %29 = icmp eq i64 %20, 0\n    %30 = add i64 %20, %4\n    %31 = add i64 %30, %6\n    \
             %32 = add i64 %31, %4\n    %33 = add i64 %32, %8\n    %34 = add i64 %33, %10\n    \
             %35 = add i64 %34, %12\n    %36 = add i64 %35, %13\n    %37 = add i64 %36, %29\n    \
             store i64 %37, $0\n    ret void\n}\n"
        );
    }

    // A join receiving one value on every edge (or itself, around a loop)
    // is that value.
    #[test]
    fn trivial_parameters_become_their_value() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (head, exit) = (f.block(), f.block());
        f.load(0, SlotId(0)).jump(head, vec![r(0), Value::Const(1)]);
        f.at(head).param(1, Type::I64).param(2, Type::I64);
        f.inst(ibin(IBinOp::Add, 3, r(2), Value::Const(1)));
        f.term(Terminator::CondBr {
            cond: r(3),
            then_bb: BlockCall { block: head, args: vec![r(1), r(3)] },
            else_bb: BlockCall::new(exit),
        });
        f.at(exit).ret(Some(r(1)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::Simplify]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    br bb1(1)\n\
             bb1(%2: i64):\n    %3 = add i64 %2, 1\n    condbr %3, bb1(%3), bb2\n\
             bb2:\n    ret %0\n}\n"
        );
    }

    // Unused pure values, divisions that cannot trap, slot reads and a dead
    // loop-carried parameter go; every effect stays: the call, the store,
    // the volatile and pointer loads, and the divisions that may trap.
    #[test]
    fn dead_code_goes_and_effects_stay() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (x, v) = (f.slot(Type::I64), f.slot(Type::I64));
        let (head, exit) = (f.block(), f.block());
        f.load(0, SlotId(0)).load(1, x).load(2, v);
        let (ty, volatile) = (Type::I64, false);
        f.inst(InstKind::LoadPtr { dst: RegId(3), addr: r(0), ty, signed: true, volatile });
        f.inst(ibin(IBinOp::Add, 4, r(0), Value::Const(9)));
        f.inst(ibin(IBinOp::SDiv, 5, r(0), Value::Const(3)));
        f.inst(ibin(IBinOp::SDiv, 6, r(0), Value::Const(-1)));
        f.inst(ibin(IBinOp::UDiv, 7, r(0), r(0)));
        f.store(x, r(0));
        let sig = Signature { params: vec![], ret: Some(AbiParam::i64()), variadic: false };
        f.inst(InstKind::Call {
            dst: Some(RegId(8)),
            callee: Callee::Indirect { ptr: r(0), sig },
            args: vec![],
            varargs: vec![],
            forward_varargs: false,
        });
        f.jump(head, vec![Value::Const(0)]);
        f.at(head)
            .param(9, Type::I64)
            .inst(ibin(IBinOp::Add, 10, r(9), Value::Const(1)));
        f.term(Terminator::CondBr {
            cond: r(0),
            then_bb: BlockCall { block: head, args: vec![r(10)] },
            else_bb: BlockCall::new(exit),
        });
        f.at(exit).ret(Some(Value::Const(0)));
        let mut prog = f.finish();
        prog.funcs[0].slots[v.0 as usize].volatile = true;
        assert_eq!(
            passes_text(prog, &[Pass::Dce]),
            "fn @f(i64) -> i64 {\n    $0: i64\n    $1: i64\n    $2: volatile i64\nbb0:\n    \
             %0 = load i64 $0\n    %2 = load i64 $2\n    %3 = load i64 [%0]\n    \
             %6 = sdiv i64 %0, -1\n    %7 = udiv i64 %0, %0\n    store i64 %0, $1\n    \
             %8 = call i64 [%0]()\n    br bb1\nbb1:\n    condbr %0, bb1, bb2\nbb2:\n    \
             ret 0\n}\n"
        );
    }

    // A condbr whose arms are the same edge becomes a branch, and the chain
    // of straight-line blocks after it merges into one.
    #[test]
    fn same_target_branches_fold_and_straight_lines_merge() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (a, b, c) = (f.block(), f.block(), f.block());
        f.load(0, SlotId(0)).cond_br(r(0), a, a);
        f.at(a).add(1, r(0), Value::Const(1)).br(b);
        f.at(b).br(c);
        f.at(c).ret(Some(r(1)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::CfgSimplify]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    \
             %1 = add i64 %0, 1\n    ret %1\n}\n"
        );
    }

    // Both arms enter an empty block that only forwards: they branch past
    // it, its parameter replaced by each arm's argument.
    #[test]
    fn empty_forwarding_blocks_are_bypassed() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (fwd, join) = (f.block(), f.block());
        f.load(0, SlotId(0)).term(Terminator::CondBr {
            cond: r(0),
            then_bb: BlockCall { block: fwd, args: vec![Value::Const(5)] },
            else_bb: BlockCall { block: fwd, args: vec![Value::Const(6)] },
        });
        f.at(fwd)
            .param(1, Type::I64)
            .jump(join, vec![r(1), Value::Const(9)]);
        f.at(join).param(2, Type::I64).param(3, Type::I64);
        f.add(4, r(2), r(3)).ret(Some(r(4)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::CfgSimplify]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    \
             condbr %0, bb1(5, 9), bb1(6, 9)\nbb1(%2: i64, %3: i64):\n    \
             %4 = add i64 %2, %3\n    ret %4\n}\n"
        );
    }

    // An empty block whose parameter is used past it (in the block it
    // dominates) is not bypassed; that block merges into it instead.
    #[test]
    fn forwarding_blocks_whose_parameters_escape_stay() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (fwd, after) = (f.block(), f.block());
        f.load(0, SlotId(0)).term(Terminator::CondBr {
            cond: r(0),
            then_bb: BlockCall { block: fwd, args: vec![Value::Const(1)] },
            else_bb: BlockCall { block: fwd, args: vec![Value::Const(2)] },
        });
        f.at(fwd).param(1, Type::I64).br(after);
        f.at(after).ret(Some(r(1)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::CfgSimplify]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    \
             condbr %0, bb1(1), bb1(2)\nbb1(%1: i64):\n    ret %1\n}\n"
        );
    }

    // `a != 0 || b < 5` joined into a parameter that a block only tests:
    // the arm passing 1 goes straight to the taken side, and the arm
    // passing the compare branches on it itself, each forwarding its
    // second argument; the join goes.
    #[test]
    fn branches_thread_through_blocks_that_only_test_a_parameter() {
        let mut f = Builder::new(&[AbiParam::i64(), AbiParam::i64()], Some(AbiParam::i64()));
        let (rhs, join, yes, no) = (f.block(), f.block(), f.block(), f.block());
        f.load(0, SlotId(0)).load(1, SlotId(1));
        f.inst(icmp(IPred::Ne, 2, r(0), Value::Const(0)));
        f.term(Terminator::CondBr {
            cond: r(2),
            then_bb: BlockCall { block: join, args: vec![Value::Const(1), Value::Const(7)] },
            else_bb: BlockCall::new(rhs),
        });
        f.at(rhs).inst(icmp(IPred::SLt, 3, r(1), Value::Const(5)));
        f.jump(join, vec![r(3), Value::Const(8)]);
        f.at(join).param(4, Type::I32).param(5, Type::I64);
        f.term(Terminator::CondBr {
            cond: r(4),
            then_bb: BlockCall { block: yes, args: vec![r(5)] },
            else_bb: BlockCall::new(no),
        });
        f.at(yes).param(6, Type::I64).ret(Some(r(6)));
        f.at(no).ret(Some(Value::Const(0)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::CfgSimplify]),
            "fn @f(i64, i64) -> i64 {\n    $0: i64\n    $1: i64\nbb0:\n    \
             %0 = load i64 $0\n    %1 = load i64 $1\n    %2 = icmp ne i64 %0, 0\n    \
             condbr %2, bb2(7), bb1\nbb1:\n    %3 = icmp slt i64 %1, 5\n    \
             condbr %3, bb2(8), bb3\nbb2(%6: i64):\n    ret %6\nbb3:\n    ret 0\n}\n"
        );
    }

    // A testing block re-entering itself with 1 (an infinite loop) keeps
    // that edge, though its unconditional predecessor takes it over; one
    // whose parameter is used in a join past it keeps the constant it is
    // passed.
    #[test]
    fn testing_blocks_that_loop_or_escape_stay() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (spin, test, arm, join) = (f.block(), f.block(), f.block(), f.block());
        f.load(0, SlotId(0)).jump(spin, vec![r(0)]);
        f.at(spin).param(1, Type::I64).term(Terminator::CondBr {
            cond: r(1),
            then_bb: BlockCall { block: spin, args: vec![Value::Const(1)] },
            else_bb: BlockCall { block: test, args: vec![Value::Const(0)] },
        });
        f.at(test).param(2, Type::I64).term(Terminator::CondBr {
            cond: r(2),
            then_bb: BlockCall::new(arm),
            else_bb: BlockCall { block: join, args: vec![Value::Const(5)] },
        });
        f.at(arm)
            .add(3, r(2), Value::Const(1))
            .jump(join, vec![r(3)]);
        f.at(join)
            .param(4, Type::I64)
            .add(5, r(4), r(2))
            .ret(Some(r(5)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::CfgSimplify]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %0 = load i64 $0\n    \
             condbr %0, bb1(1), bb2(0)\nbb1(%1: i64):\n    condbr %1, bb1(1), bb2(0)\n\
             bb2(%2: i64):\n    condbr %2, bb3, bb4(5)\nbb3:\n    %3 = add i64 %2, 1\n    \
             br bb4(%3)\nbb4(%4: i64):\n    %5 = add i64 %4, %2\n    ret %5\n}\n"
        );
    }

    // `p == q && p + 1 < 10` joining p (or p + 1) with the result, used on
    // both sides of the test: each side, entered from the join alone,
    // takes p as a parameter of its own, and the join is threaded away.
    #[test]
    fn testing_blocks_hand_their_parameters_to_single_entry_sides() {
        let mut f = Builder::new(&[AbiParam::i64(), AbiParam::i64()], Some(AbiParam::i64()));
        let (rhs, join, yes, no) = (f.block(), f.block(), f.block(), f.block());
        f.load(0, SlotId(0)).load(1, SlotId(1));
        f.inst(icmp(IPred::Eq, 2, r(0), r(1)));
        f.term(Terminator::CondBr {
            cond: r(2),
            then_bb: BlockCall::new(rhs),
            else_bb: BlockCall { block: join, args: vec![r(0), Value::Const(0)] },
        });
        f.at(rhs).add(3, r(0), Value::Const(1));
        f.inst(icmp(IPred::SLt, 4, r(3), Value::Const(10)));
        f.jump(join, vec![r(3), r(4)]);
        f.at(join).param(5, Type::I64).param(6, Type::I32);
        f.cond_br(r(6), yes, no);
        f.at(yes).add(7, r(5), Value::Const(100)).ret(Some(r(7)));
        f.at(no).ret(Some(r(5)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::CfgSimplify]),
            "fn @f(i64, i64) -> i64 {\n    $0: i64\n    $1: i64\nbb0:\n    \
             %0 = load i64 $0\n    %1 = load i64 $1\n    %2 = icmp eq i64 %0, %1\n    \
             condbr %2, bb1, bb3(%0)\nbb1:\n    %3 = add i64 %0, 1\n    \
             %4 = icmp slt i64 %3, 10\n    condbr %4, bb2(%3), bb3(%3)\n\
             bb2(%8: i64):\n    %7 = add i64 %8, 100\n    ret %7\nbb3(%9: i64):\n    \
             ret %9\n}\n"
        );
    }

    // The default pipeline end to end on a summing loop: the locals become
    // parameters of the loop header, the dead exit test's arm and the empty
    // blocks the elaborator left go, and the slots for the locals with them.
    #[test]
    fn default_pipeline_on_a_summing_loop() {
        let mut f = Builder::new(&[AbiParam::i64()], Some(AbiParam::i64()));
        let (sum, i) = (f.slot(Type::I64), f.slot(Type::I64));
        let (head, body, step, exit) = (f.block(), f.block(), f.block(), f.block());
        f.store(sum, Value::Const(0))
            .store(i, Value::Const(0))
            .br(head);
        f.at(head).load(0, i).load(1, SlotId(0));
        f.inst(icmp(IPred::SLt, 2, r(0), r(1)))
            .cond_br(r(2), body, exit);
        f.at(body)
            .load(3, sum)
            .load(4, i)
            .add(5, r(3), r(4))
            .store(sum, r(5))
            .br(step);
        f.at(step)
            .load(6, i)
            .add(7, r(6), Value::Const(1))
            .store(i, r(7))
            .br(head);
        f.at(exit).load(8, sum).ret(Some(r(8)));
        assert_eq!(
            passes_text(f.finish(), &[Pass::Default]),
            "fn @f(i64) -> i64 {\n    $0: i64\nbb0:\n    %11 = load i64 $0\n    \
             br bb1(0, 0)\nbb1(%9: i64, %10: i64):\n    %2 = icmp slt i64 %10, %11\n    \
             condbr %2, bb2, bb3\nbb2:\n    %5 = add i64 %9, %10\n    %7 = add i64 %10, 1\n    \
             br bb1(%5, %7)\nbb3:\n    ret %9\n}\n"
        );
    }

    // Atomic ops and fences are opaque side-effecting barriers: the default
    // pipeline neither promotes an atomic slot, folds/removes an unused
    // atomic read/RMW/fence, nor forwards loads across one.
    #[test]
    fn default_pipeline_preserves_atomics_and_slots() {
        let mut f = Builder::new(&[], Some(AbiParam::i64()));
        let s = f.slot(Type::I64);
        f.inst(InstKind::SlotAddr { dst: RegId(0), slot: s });
        f.inst(InstKind::AtomicStore {
            addr: r(0),
            val: Value::Const(7),
            ty: Type::I64,
            order: AtomicOrder::SeqCst,
        });
        f.inst(InstKind::AtomicLoad {
            dst: RegId(1),
            addr: r(0),
            ty: Type::I64,
            signed: true,
            order: AtomicOrder::Acquire,
        });
        f.inst(InstKind::AtomicRmw {
            dst: Some(RegId(2)),
            op: AtomicRmwOp::Add,
            addr: r(0),
            val: Value::Const(1),
            ty: Type::I64,
            signed: true,
            order: AtomicOrder::SeqCst,
        });
        f.inst(InstKind::AtomicFence { order: AtomicOrder::SeqCst, signal: false });
        f.inst(InstKind::AtomicCmpXchg {
            dst: RegId(3),
            addr: r(0),
            expected: Value::Const(8),
            desired: Value::Const(9),
            ty: Type::I64,
            signed: true,
            success: AtomicOrder::SeqCst,
            failure: AtomicOrder::Acquire,
        });
        f.ret(Some(Value::Const(0)));
        let out = passes_text(f.finish(), &[Pass::Default]);
        assert!(out.contains("$0: i64"), "{out}");
        assert!(out.contains("atomic_store seq_cst"), "{out}");
        assert!(out.contains("atomic_load acquire"), "{out}");
        assert!(out.contains("atomic_add seq_cst"), "{out}");
        assert!(out.contains("atomic_fence seq_cst"), "{out}");
        assert!(out.contains("atomic_cmpxchg seq_cst/acquire"), "{out}");
    }
}
