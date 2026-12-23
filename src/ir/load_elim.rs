//! Redundant load elimination and store-to-load forwarding (`load-elim`).
//! A load from an address that an earlier load or store already accessed,
//! at the same type, takes that access's value instead of reading memory
//! again. The earlier access is in the same block or in a dominating one.
//! The pass skips the load when an instruction in between (on any path
//! from the dominator) may write those bytes.
//!
//! An address is a base plus a constant byte offset. The base is a stack
//! slot, a global, a constant, or the register left after peeling off
//! full-width additions and subtractions of constants. Two accesses may
//! alias unless one of these rules proves otherwise (there is no type-based
//! rule):
//! - they share a base and their byte ranges do not overlap;
//! - they lie in two different stack slots, or in a slot and a global;
//! - one lies in a slot whose address never escapes, and the other goes
//!   through a pointer not derived from that slot.
//!
//! A call, `va_start`, `va_arg` or `trap` may write anything except a
//! non-escaping slot, and a block copy writes its destination range. The
//! pass never removes a volatile access (a volatile load or store, or any
//! access to a volatile slot), never forwards a value from one, and counts
//! one as a write of the bytes it touches.

use super::analysis::{Cfg, Dominators, Subst, reg_bound};
use super::opt::{Known, covers, known_facts, load_ext, note};
use super::types::*;

// The object an address points into, as far as the pass can tell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Obj {
    Slot(SlotId),
    Global(GlobalId),
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Base {
    Slot(SlotId),
    Global(GlobalId),
    Reg(RegId),
    // an absolute (constant) address
    Abs,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Addr {
    base: Base,
    off: i64,
}

// `size` bytes at `addr`, inside `obj`.
#[derive(Clone, Copy, Debug)]
struct Access {
    addr: Addr,
    size: u64,
    obj: Obj,
}

// A load of `ty` at `at` would read `val`: for a narrow integer, `val`'s
// low bits are the bytes in memory.
#[derive(Clone, Copy, Debug)]
struct Fact {
    at: Access,
    ty: Type,
    val: Value,
}

// The most facts a program point keeps; past it the oldest go first.
const MAX_FACTS: usize = 64;

// The most blocks a block's entry walk visits before it gives up and
// starts from no facts, bounding the pass on huge loops.
const MAX_REGION: usize = 1000;

// Whether a byte range starting `a.off` and one starting `b.off` from the
// same base overlap, on 64-bit wrapping addresses.
fn overlaps(a: Access, b: Access) -> bool {
    let d = b.addr.off.wrapping_sub(a.addr.off) as u64;
    d < a.size || d.wrapping_neg() < b.size
}

/// Per register, the object it points into: a slot or global address, or
/// one derived from it by pointer arithmetic (its pointer operand, at
/// `ptr` type). Per slot, whether its address escapes: whether a value
/// derived from it is used other than as the address of a load, store or
/// copy, or the pointer operand of further pointer arithmetic.
struct Provenance {
    objs: Vec<Obj>,
    escaped: Vec<bool>,
}

impl Provenance {
    fn new(func: &Function, cfg: &Cfg, bound: usize) -> Self {
        let mut objs = vec![Obj::Unknown; bound];
        // reverse postorder sees every definition before its uses
        for &b in &cfg.rpo {
            for inst in &func.blocks[b].insts {
                let obj = match &inst.kind {
                    InstKind::SlotAddr { slot, .. } => Obj::Slot(*slot),
                    InstKind::GlobalAddr { global, .. } => Obj::Global(*global),
                    kind => match pointer_step(kind) {
                        Some((ptr, _)) => obj_of(&objs, ptr),
                        None => continue,
                    },
                };
                if let Some(dst) = inst.dst() {
                    objs[dst.0 as usize] = obj;
                }
            }
        }
        let mut escaped = vec![false; func.slots.len()];
        let mut escape = |v: &Value| {
            if let Obj::Slot(s) = obj_of(&objs, *v) {
                escaped[s.0 as usize] = true;
            }
        };
        for block in &func.blocks {
            for inst in &block.insts {
                match &inst.kind {
                    InstKind::LoadPtr { .. } | InstKind::Copy { .. } => {}
                    InstKind::StorePtr { val, .. } => escape(val),
                    kind => match pointer_step(kind) {
                        Some((_, offset)) => escape(&offset),
                        None => kind.uses().for_each(&mut escape),
                    },
                }
            }
            block.term.uses().for_each(&mut escape);
        }
        Provenance { objs, escaped }
    }

    fn obj(&self, base: Base) -> Obj {
        match base {
            Base::Slot(s) => Obj::Slot(s),
            Base::Global(g) => Obj::Global(g),
            Base::Reg(r) => obj_of(&self.objs, Value::Reg(r)),
            Base::Abs => Obj::Unknown,
        }
    }

    // a slot nothing outside the function can reach
    fn private(&self, obj: Obj) -> bool {
        matches!(obj, Obj::Slot(s) if !self.escaped[s.0 as usize])
    }

    fn may_alias(&self, a: Access, b: Access) -> bool {
        if a.addr.base == b.addr.base {
            return overlaps(a, b);
        }
        match (a.obj, b.obj) {
            (Obj::Slot(s), Obj::Slot(t)) => s == t,
            (Obj::Slot(_), Obj::Global(_)) | (Obj::Global(_), Obj::Slot(_)) => false,
            (Obj::Slot(_), Obj::Unknown) => !self.private(a.obj),
            (Obj::Unknown, Obj::Slot(_)) => !self.private(b.obj),
            _ => true,
        }
    }
}

// Pointer arithmetic: an addition or subtraction at `ptr` type, as its
// pointer operand and the offset.
fn pointer_step(kind: &InstKind) -> Option<(Value, Value)> {
    match kind {
        InstKind::IBin { op: IBinOp::Add | IBinOp::Sub, ty: Type::Ptr, lhs, rhs, .. } => {
            Some((*lhs, *rhs))
        }
        _ => None,
    }
}

fn obj_of(objs: &[Obj], v: Value) -> Obj {
    match v {
        Value::Reg(r) => objs.get(r.0 as usize).copied().unwrap_or(Obj::Unknown),
        _ => Obj::Unknown,
    }
}

// The types a pass may forward a value at: not `f80` (its slot is wider
// than its value) and not an aggregate.
fn forwardable(ty: Type) -> bool {
    matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Ptr | Type::F32 | Type::F64
    )
}

// What a load turns into.
enum Rewrite {
    Keep,
    Replace(Value),
    Extend(CastKind, Value),
}

struct LoadElim {
    prov: Provenance,
    volatile_slots: Vec<bool>,
    known: Vec<Option<Known>>,
    types: Vec<Option<Type>>,
    // the address each register computes, where it is base plus constant
    addrs: Vec<Option<Addr>>,
    subst: Subst,
    removed: usize,
}

impl LoadElim {
    fn addr(&mut self, v: Value) -> Addr {
        match self.subst.resolve(v) {
            Value::Reg(r) => self
                .addrs
                .get(r.0 as usize)
                .copied()
                .flatten()
                .unwrap_or(Addr { base: Base::Reg(r), off: 0 }),
            Value::Const(c) => Addr { base: Base::Abs, off: c },
            // not an address the verifier accepts; any answer is safe
            Value::I128Const(_) | Value::FConst(_) | Value::F80Const(_) | Value::F128Const(_) => {
                Addr { base: Base::Abs, off: 0 }
            }
        }
    }

    fn access(&mut self, addr: Value, size: usize) -> Access {
        let addr = self.addr(addr);
        Access { addr, size: size as u64, obj: self.prov.obj(addr.base) }
    }

    fn slot_access(&self, slot: SlotId, ty: Type) -> Access {
        let addr = Addr { base: Base::Slot(slot), off: 0 };
        Access { addr, size: ty.size() as u64, obj: Obj::Slot(slot) }
    }

    fn volatile_obj(&self, obj: Obj) -> bool {
        matches!(obj, Obj::Slot(s) if self.volatile_slots[s.0 as usize])
    }

    fn kill(&self, facts: &mut Vec<Fact>, at: Access) {
        facts.retain(|f| !self.prov.may_alias(f.at, at));
    }

    fn push(facts: &mut Vec<Fact>, fact: Fact) {
        if facts.len() >= MAX_FACTS {
            facts.remove(0);
        }
        facts.push(fact);
    }

    // A load of `ty` at `at` into `dst`: the value it takes from an
    // available fact, or a new fact for later loads.
    fn load(
        &mut self,
        facts: &mut Vec<Fact>,
        dst: RegId,
        at: Access,
        (ty, signed): (Type, bool),
        volatile: bool,
    ) -> Rewrite {
        if volatile || self.volatile_obj(at.obj) {
            self.kill(facts, at);
            return Rewrite::Keep;
        }
        if !forwardable(ty) {
            return Rewrite::Keep;
        }
        let Some(fact) = facts.iter().find(|f| f.at.addr == at.addr && f.ty == ty) else {
            Self::push(facts, Fact { at, ty, val: Value::Reg(dst) });
            return Rewrite::Keep;
        };
        let val = fact.val;
        let Some(ext) = load_ext(ty, signed) else {
            return Rewrite::Replace(val);
        };
        match val {
            Value::Const(c) => Rewrite::Replace(Value::Const(ext.apply(c))),
            Value::Reg(r)
                if self
                    .known
                    .get(r.0 as usize)
                    .copied()
                    .flatten()
                    .is_some_and(|k| covers(k, ext)) =>
            {
                Rewrite::Replace(val)
            }
            _ => Rewrite::Extend(ext, val),
        }
    }

    // A store of `val` at `at`: what it overwrites is gone, and a later
    // load of the same type reads `val`.
    fn store(&mut self, facts: &mut Vec<Fact>, at: Access, ty: Type, val: Value, volatile: bool) {
        self.kill(facts, at);
        if volatile || self.volatile_obj(at.obj) || !forwardable(ty) {
            return;
        }
        let val = self.subst.resolve(val);
        // a full-width load reads the whole register, so only a full-width
        // value stands in for it
        let full = |t: Option<&Option<Type>>| matches!(t, Some(Some(Type::I64 | Type::Ptr)));
        if let Value::Reg(r) = val
            && full(Some(&Some(ty)))
            && !full(self.types.get(r.0 as usize))
        {
            return;
        }
        Self::push(facts, Fact { at, ty, val });
    }

    // Record the address an instruction computes, if it is base plus
    // constant.
    fn define_addr(&mut self, kind: &InstKind) {
        let (dst, addr) = match *kind {
            InstKind::SlotAddr { dst, slot } => (dst, Addr { base: Base::Slot(slot), off: 0 }),
            InstKind::GlobalAddr { dst, global } => {
                (dst, Addr { base: Base::Global(global), off: 0 })
            }
            InstKind::IBin { dst, op, lhs, rhs, ty: Type::I64 | Type::Ptr, .. } => {
                let (v, c) = match (op, lhs, rhs) {
                    (IBinOp::Add, v, Value::Const(c)) | (IBinOp::Add, Value::Const(c), v) => (v, c),
                    (IBinOp::Sub, v, Value::Const(c)) => (v, c.wrapping_neg()),
                    _ => return,
                };
                let a = self.addr(v);
                (dst, Addr { off: a.off.wrapping_add(c), ..a })
            }
            _ => return,
        };
        let i = dst.0 as usize;
        if i >= self.addrs.len() {
            self.addrs.resize(i + 1, None);
        }
        self.addrs[i] = Some(addr);
    }

    // What a block may write: its stores and copies, its volatile reads,
    // and whether it calls (or otherwise writes all a call may reach).
    fn summary(&mut self, insts: &[Inst]) -> Summary {
        let mut summary = Summary { writes: Vec::new(), clobbers: false, barrier: false };
        for inst in insts {
            self.define_addr(&inst.kind);
            let write = match inst.kind {
                InstKind::Load { slot, ty, .. } if self.volatile_slots[slot.0 as usize] => {
                    self.slot_access(slot, ty)
                }
                InstKind::LoadPtr { addr, ty, volatile, .. } => {
                    let at = self.access(addr, ty.size());
                    if !volatile && !self.volatile_obj(at.obj) {
                        continue;
                    }
                    at
                }
                InstKind::Store { slot, ty, .. } => self.slot_access(slot, ty),
                InstKind::StorePtr { addr, ty, .. } => self.access(addr, ty.size()),
                InstKind::Copy { dst, size, .. } => self.access(dst, size),
                InstKind::Call { .. }
                | InstKind::VaStart { .. }
                | InstKind::VaArg { .. }
                | InstKind::Trap
                | InstKind::Alloca { .. }
                | InstKind::StackSave { .. }
                | InstKind::StackRestore { .. } => {
                    summary.clobbers = true;
                    continue;
                }
                InstKind::AtomicLoad { .. }
                | InstKind::AtomicStore { .. }
                | InstKind::AtomicXchg { .. }
                | InstKind::AtomicCmpXchg { .. }
                | InstKind::AtomicRmw { .. }
                | InstKind::SpeculationBarrier
                | InstKind::AtomicFence { .. }
                | InstKind::InlineAsm { .. } => {
                    summary.barrier = true;
                    continue;
                }
                InstKind::Load { .. }
                | InstKind::IBin { .. }
                | InstKind::ICmp { .. }
                | InstKind::FBin { .. }
                | InstKind::FCmp { .. }
                | InstKind::FNeg { .. }
                | InstKind::Convert { .. }
                | InstKind::Inline { .. }
                | InstKind::Allocation { .. }
                | InstKind::SlotAddr { .. }
                | InstKind::GlobalAddr { .. }
                | InstKind::FuncAddr { .. }
                | InstKind::BlockAddr { .. }
                | InstKind::FrameAddr { .. } => continue,
            };
            summary.writes.push(write);
        }
        summary
    }

    fn apply(&self, summary: &Summary, facts: &mut Vec<Fact>) {
        if summary.barrier {
            facts.clear();
            return;
        }
        if summary.clobbers {
            facts.retain(|f| self.prov.private(f.at.obj));
        }
        for &write in &summary.writes {
            self.kill(facts, write);
        }
    }

    // The facts that hold on entry to `b`: those at the end of its
    // immediate dominator `d` that nothing on a path from there to `b` may
    // overwrite. Those paths run through the blocks that reach `b` without
    // passing through `d` again (`b` itself among them when it sits in a
    // loop below `d`), all of them dominated by `d`, so the registers the
    // facts name keep their values along the way.
    fn entry(&self, from: &[Fact], (b, d): (usize, usize), cx: &mut Region) -> Vec<Fact> {
        let mut facts = from.to_vec();
        let mut stack = cx.cfg.preds[b].clone();
        let mut visited = 0;
        while let Some(p) = stack.pop() {
            if facts.is_empty() {
                break;
            }
            if p == d || cx.mark[p] == b {
                continue;
            }
            cx.mark[p] = b;
            let Some(summary) = &cx.summaries[p] else {
                continue; // unreachable
            };
            visited += 1;
            if visited > MAX_REGION {
                return Vec::new();
            }
            self.apply(summary, &mut facts);
            stack.extend(&cx.cfg.preds[p]);
        }
        facts
    }

    // Apply one instruction to the facts; whether it is now dead.
    fn step(&mut self, inst: &mut Inst, facts: &mut Vec<Fact>) -> bool {
        self.define_addr(&inst.kind);
        let rewrite = match inst.kind {
            InstKind::Load { dst, slot, ty, signed } => {
                let at = self.slot_access(slot, ty);
                (dst, self.load(facts, dst, at, (ty, signed), false))
            }
            InstKind::LoadPtr { dst, addr, ty, signed, volatile } => {
                let at = self.access(addr, ty.size());
                (dst, self.load(facts, dst, at, (ty, signed), volatile))
            }
            InstKind::Store { slot, val, ty } => {
                let at = self.slot_access(slot, ty);
                self.store(facts, at, ty, val, false);
                return false;
            }
            InstKind::StorePtr { addr, val, ty, volatile } => {
                let at = self.access(addr, ty.size());
                self.store(facts, at, ty, val, volatile);
                return false;
            }
            InstKind::Copy { dst, size, .. } => {
                let at = self.access(dst, size);
                self.kill(facts, at);
                return false;
            }
            // the stack operations hand out and take back memory that
            // pointers may still name
            InstKind::Call { .. }
            | InstKind::VaStart { .. }
            | InstKind::VaArg { .. }
            | InstKind::Trap
            | InstKind::Alloca { .. }
            | InstKind::StackSave { .. }
            | InstKind::StackRestore { .. } => {
                facts.retain(|f| self.prov.private(f.at.obj));
                return false;
            }
            InstKind::AtomicLoad { .. }
            | InstKind::AtomicStore { .. }
            | InstKind::AtomicXchg { .. }
            | InstKind::AtomicCmpXchg { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::InlineAsm { .. } => {
                facts.clear();
                return false;
            }
            InstKind::IBin { .. }
            | InstKind::ICmp { .. }
            | InstKind::FBin { .. }
            | InstKind::FCmp { .. }
            | InstKind::FNeg { .. }
            | InstKind::Convert { .. }
            | InstKind::Inline { .. }
            | InstKind::Allocation { .. }
            | InstKind::SlotAddr { .. }
            | InstKind::GlobalAddr { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::BlockAddr { .. }
            | InstKind::FrameAddr { .. } => return false,
        };
        match rewrite {
            (_, Rewrite::Keep) => false,
            (dst, Rewrite::Replace(val)) => {
                self.subst.replace(dst, val);
                self.removed += 1;
                true
            }
            (dst, Rewrite::Extend(kind, val)) => {
                inst.kind = InstKind::Convert { dst, kind, val };
                note(&mut self.known, dst, Some(Known::Ext(kind)));
                self.removed += 1;
                false
            }
        }
    }
}

// What a block may write (`LoadElim::summary`).
struct Summary {
    writes: Vec<Access>,
    clobbers: bool,
    barrier: bool,
}

// The CFG walk behind `LoadElim::entry`: each block's summary, and which
// block's walk last visited each block.
struct Region<'a> {
    cfg: &'a Cfg,
    summaries: Vec<Option<Summary>>,
    mark: Vec<usize>,
}

// Each register's type: its block parameter's, or its defining instruction's.
fn reg_types(func: &Function, bound: usize) -> Vec<Option<Type>> {
    let mut types = vec![None; bound];
    for block in &func.blocks {
        for p in &block.params {
            types[p.reg.0 as usize] = Some(p.ty);
        }
        for inst in &block.insts {
            if let (Some(dst), Some(ty)) = (inst.dst(), inst.kind.dst_type()) {
                types[dst.0 as usize] = Some(ty);
            }
        }
    }
    types
}

/// Forward loaded and stored values to the later loads that read the same
/// bytes at the same type, within a block and from a block's dominators.
/// Returns how many loads it removed or turned into an extension of the
/// earlier value.
pub(super) fn load_elim(func: &mut Function) -> usize {
    let cfg = Cfg::new(func);
    let doms = Dominators::new(&cfg);
    let bound = reg_bound(func) as usize;
    let mut pass = LoadElim {
        prov: Provenance::new(func, &cfg, bound),
        volatile_slots: func.slots.iter().map(|s| s.volatile).collect(),
        known: known_facts(func, bound),
        types: reg_types(func, bound),
        addrs: vec![None; bound],
        subst: Subst::default(),
        removed: 0,
    };
    // Summaries describe the IR as it stands, before any rewrite.
    let n = func.blocks.len();
    let mut summaries: Vec<Option<Summary>> = (0..n).map(|_| None).collect();
    for &b in &cfg.rpo {
        let mut sum = pass.summary(&func.blocks[b].insts);
        if matches!(func.blocks[b].term, Terminator::AsmGoto { .. }) {
            sum.barrier = true;
        }
        summaries[b] = Some(sum);
    }
    pass.addrs.fill(None);
    let mut region = Region { cfg: &cfg, summaries, mark: vec![usize::MAX; n] };
    // A preorder of the dominator tree reaches each block after its
    // immediate dominator, whose final facts it starts from.
    let mut out: Vec<Vec<Fact>> = vec![Vec::new(); n];
    for &b in doms.preorder() {
        let mut facts = match doms.idom(b) {
            Some(d) => pass.entry(&out[d], (b, d), &mut region),
            None => Vec::new(),
        };
        let block = &mut func.blocks[b];
        let mut dead = vec![false; block.insts.len()];
        for (i, inst) in block.insts.iter_mut().enumerate() {
            dead[i] = pass.step(inst, &mut facts);
        }
        let mut i = 0;
        block.insts.retain(|_| {
            i += 1;
            !dead[i - 1]
        });
        if matches!(block.term, Terminator::AsmGoto { .. }) {
            facts.clear();
        }
        if !doms.children(b).is_empty() {
            out[b] = facts;
        }
    }
    pass.subst.apply(func);
    pass.removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::analysis::build::{Builder, r};
    use crate::ir::verify;
    use crate::types::Id;

    // `f(ptr, ptr) -> i64`, its parameters loaded into %0 and %1
    fn func() -> Builder {
        let mut f = Builder::new(&[AbiParam::ptr(), AbiParam::ptr()], Some(AbiParam::i64()));
        f.load(0, SlotId(0)).load(1, SlotId(1));
        f
    }

    fn add(f: &mut Builder, dst: u32, lhs: Value, off: i64) {
        let (dst, rhs) = (RegId(dst), Value::Const(off));
        let (op, ty, flags) = (IBinOp::Add, Type::Ptr, UbFlags::default());
        f.inst(InstKind::IBin { dst, op, lhs, rhs, ty, flags });
    }

    fn ld(f: &mut Builder, dst: u32, addr: Value, ty: Type) {
        f.inst(InstKind::LoadPtr { dst: RegId(dst), addr, ty, signed: true, volatile: false });
    }

    fn st(f: &mut Builder, addr: Value, val: Value, ty: Type) {
        f.inst(InstKind::StorePtr { addr, val, ty, volatile: false });
    }

    // a call of `f` itself, with `a` and `b` as arguments
    fn call(f: &mut Builder, dst: u32, a: Value, b: Value) {
        let sig = Signature {
            params: vec![AbiParam::ptr(), AbiParam::ptr()],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        f.inst(InstKind::Call {
            dst: Some(RegId(dst)),
            callee: Callee::Direct(FuncId::from_index(0), sig),
            args: vec![a, b],
            varargs: vec![],
            forward_varargs: false,
        });
    }

    // Run the pass over the program; how many loads it removed, and the
    // instructions after the parameter loads, one per line.
    fn run(mut prog: Program) -> (usize, String) {
        let n = load_elim(&mut prog.funcs[0]);
        verify(&prog).expect("verifies");
        let text = prog.to_string();
        let body: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("    ") && !l.starts_with("    $"))
            .map(str::trim)
            .filter(|l| !matches!(*l, "%0 = load ptr $0" | "%1 = load ptr $1"))
            .collect();
        (n, body.join("\n"))
    }

    // A second load of `[%0 + 8]` (through its own address computation)
    // takes the first one's value, and a load of what a store just wrote
    // takes the stored value.
    #[test]
    fn repeated_loads_and_stored_values_are_forwarded() {
        let mut f = func();
        add(&mut f, 2, r(0), 8);
        ld(&mut f, 3, r(2), Type::I64);
        add(&mut f, 4, r(0), 8);
        ld(&mut f, 5, r(4), Type::I64);
        add(&mut f, 6, r(0), 16);
        st(&mut f, r(6), r(1), Type::Ptr);
        add(&mut f, 7, r(0), 16);
        ld(&mut f, 8, r(7), Type::Ptr);
        f.add(9, r(5), r(8)).ret(Some(r(9)));
        assert_eq!(
            run(f.finish()),
            (
                2,
                "%2 = add ptr %0, 8\n%3 = load i64 [%2]\n%4 = add ptr %0, 8\n\
                 %6 = add ptr %0, 16\nstore ptr %1, [%6]\n%7 = add ptr %0, 16\n\
                 %9 = add i64 %3, %1\nret %9"
                    .into()
            )
        );
    }

    // What may write the loaded bytes in between keeps the second load: a
    // store through another pointer, a call, a block copy over them, or a
    // store at an overlapping offset from the same base. A store at a
    // disjoint offset from the same base does not.
    #[test]
    fn possible_writes_in_between_keep_the_load() {
        let clobbers: [&dyn Fn(&mut Builder); 4] = [
            &|f| st(f, r(1), Value::Const(1), Type::I8),
            &|f| call(f, 9, r(0), r(1)),
            &|f| {
                f.inst(InstKind::Copy { dst: r(1), src: r(0), size: 4 });
            },
            &|f| {
                add(f, 9, r(0), 4);
                st(f, r(9), Value::Const(1), Type::I32);
            },
        ];
        for clobber in clobbers {
            let mut f = func();
            ld(&mut f, 2, r(0), Type::I64);
            clobber(&mut f);
            ld(&mut f, 3, r(0), Type::I64);
            f.ret(Some(r(3)));
            assert_eq!(run(f.finish()).0, 0);
        }
        let mut f = func();
        ld(&mut f, 2, r(0), Type::I64);
        add(&mut f, 9, r(0), 8);
        st(&mut f, r(9), Value::Const(1), Type::I64);
        add(&mut f, 10, r(0), -4);
        st(&mut f, r(10), Value::Const(1), Type::I32);
        ld(&mut f, 3, r(0), Type::I64);
        f.ret(Some(r(3)));
        assert_eq!(run(f.finish()).0, 1);
    }

    // A slot whose address only feeds loads, stores and pointer arithmetic
    // is out of reach of calls and stores through other pointers; once its
    // address is passed to a call it is not. Two slots never alias each
    // other, nor a slot and a global, escaped or not.
    #[test]
    fn private_slots_survive_calls_and_foreign_stores() {
        for escapes in [false, true] {
            let mut f = func();
            let s = f.slot(Type::Agg { size: 16, align: 8 });
            f.inst(InstKind::SlotAddr { dst: RegId(2), slot: s });
            add(&mut f, 3, r(2), 8);
            st(&mut f, r(3), r(1), Type::Ptr);
            call(&mut f, 4, if escapes { r(2) } else { r(0) }, r(1));
            st(&mut f, r(0), Value::Const(0), Type::I64);
            ld(&mut f, 5, r(3), Type::Ptr);
            f.ret(Some(r(5)));
            assert_eq!(run(f.finish()).0, usize::from(!escapes));
        }
        let mut f = func();
        let (a, b) = (f.slot(Type::I64), f.slot(Type::I64));
        f.inst(InstKind::SlotAddr { dst: RegId(2), slot: a });
        f.inst(InstKind::SlotAddr { dst: RegId(3), slot: b });
        f.inst(InstKind::GlobalAddr { dst: RegId(4), global: GlobalId::from_index(0) });
        call(&mut f, 5, r(2), r(3));
        ld(&mut f, 6, r(2), Type::I64);
        st(&mut f, r(3), Value::Const(1), Type::I64);
        st(&mut f, r(4), Value::Const(2), Type::I64);
        ld(&mut f, 7, r(2), Type::I64);
        f.ret(Some(r(7)));
        let mut prog = f.finish();
        prog.globals.push(GlobalDecl {
            name: "g".into(),
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            size: 8,
            align: 8,
            readonly: false,
            thread_local: false,
            init: None,
        });
        assert_eq!(run(prog).0, 1);
    }

    // Only a value of the load's own type stands in for it: a narrower or
    // wider store, or one of another type, keeps the load.
    #[test]
    fn width_or_type_mismatch_keeps_the_load() {
        for (store, load) in [
            (Type::I64, Type::I32),
            (Type::I32, Type::I64),
            (Type::I64, Type::Ptr),
            (Type::F64, Type::I64),
        ] {
            let mut f = func();
            let val = if store.is_float() {
                Value::FConst(1.0)
            } else {
                Value::Const(1)
            };
            st(&mut f, r(0), val, store);
            ld(&mut f, 2, r(0), load);
            f.ret(Some(Value::Const(0)));
            assert_eq!(run(f.finish()).0, 0, "store {store}, load {load}");
        }
    }

    // A narrow load of a value that may not be extended its way becomes
    // that extension; a constant is extended in place.
    #[test]
    fn narrow_values_are_extended_as_the_load_would() {
        let mut f = func();
        ld(&mut f, 2, r(0), Type::I64);
        st(&mut f, r(1), r(2), Type::I32);
        ld(&mut f, 3, r(1), Type::I32);
        f.inst(InstKind::LoadPtr {
            dst: RegId(4),
            addr: r(1),
            ty: Type::I32,
            signed: false,
            volatile: false,
        });
        add(&mut f, 5, r(0), 8);
        st(&mut f, r(5), Value::Const(300), Type::I8);
        ld(&mut f, 6, r(5), Type::I8);
        f.add(7, r(3), r(4)).add(8, r(7), r(6)).ret(Some(r(8)));
        let (n, text) = run(f.finish());
        assert_eq!(n, 3);
        assert!(
            text.contains("%3 = sext32 %2\n%4 = zext32 %2\n")
                && text.contains("%8 = add i64 %7, 44"),
            "{text}"
        );
    }

    // Volatile accesses are never removed and never forward a value: not a
    // volatile load, not the load after a volatile store, not a load of a
    // volatile slot. A volatile load also ends what is known about the
    // bytes it reads.
    #[test]
    fn volatile_accesses_stay() {
        let vld = |f: &mut Builder, dst: u32| {
            let (addr, ty) = (r(0), Type::I64);
            f.inst(InstKind::LoadPtr { dst: RegId(dst), addr, ty, signed: true, volatile: true });
        };
        let mut f = func();
        vld(&mut f, 2);
        vld(&mut f, 3);
        ld(&mut f, 4, r(0), Type::I64);
        vld(&mut f, 5);
        ld(&mut f, 6, r(0), Type::I64);
        let (addr, val, ty) = (r(1), Value::Const(7), Type::I64);
        f.inst(InstKind::StorePtr { addr, val, ty, volatile: true });
        ld(&mut f, 7, r(1), Type::I64);
        f.ret(Some(r(7)));
        assert_eq!(run(f.finish()).0, 0);

        let mut f = func();
        let v = f.slot(Type::I64);
        f.store(v, Value::Const(1)).load(2, v);
        f.load(3, v).ret(Some(r(3)));
        let mut prog = f.finish();
        prog.funcs[0].slots[v.0 as usize].volatile = true;
        assert_eq!(run(prog).0, 0);
    }

    // `bb0` loads `[%0 + 8]` and branches to `then` and `els`, which meet
    // at `join`; each of the three loads it again. `then` stores at a
    // disjoint offset, `els` runs `clobber` after its load. How many loads
    // the pass removes.
    fn diamond(clobber: &dyn Fn(&mut Builder)) -> usize {
        let mut f = func();
        let (then, els, join) = (f.block(), f.block(), f.block());
        add(&mut f, 2, r(0), 8);
        ld(&mut f, 3, r(2), Type::I64);
        f.cond_br(r(3), then, els);
        f.at(then);
        add(&mut f, 4, r(0), 16);
        st(&mut f, r(4), Value::Const(1), Type::I64);
        ld(&mut f, 5, r(2), Type::I64);
        f.br(join).at(els);
        ld(&mut f, 6, r(2), Type::I64);
        clobber(&mut f);
        f.br(join).at(join);
        add(&mut f, 7, r(0), 8);
        ld(&mut f, 8, r(7), Type::I64);
        f.ret(Some(r(8)));
        run(f.finish()).0
    }

    // Facts flow from a block to the blocks it dominates, a join included,
    // unless some path from the dominator to the join may write the bytes;
    // the other arm's own load still takes the dominating value.
    #[test]
    fn dominating_facts_reach_joins_no_path_overwrites() {
        assert_eq!(diamond(&|_| {}), 3);
        assert_eq!(diamond(&|f| st(f, r(1), Value::Const(1), Type::I64)), 2);
        assert_eq!(diamond(&|f| call(f, 9, r(0), r(1))), 2);
    }

    // `bb0` loads `[%0]`; the loop header loads it again each iteration and
    // the body runs `body` before the back edge. How many loads go.
    fn loop_reload(body: &dyn Fn(&mut Builder)) -> usize {
        let mut f = func();
        let (head, latch, exit) = (f.block(), f.block(), f.block());
        ld(&mut f, 2, r(0), Type::I64);
        f.br(head).at(head);
        ld(&mut f, 3, r(0), Type::I64);
        f.cond_br(r(3), latch, exit).at(latch);
        body(&mut f);
        f.br(head).at(exit).ret(Some(r(3)));
        run(f.finish()).0
    }

    // A loop header takes its dominator's value only when nothing in the
    // loop may write the bytes on the way back to it.
    #[test]
    fn loop_headers_need_a_loop_that_leaves_the_bytes_alone() {
        assert_eq!(loop_reload(&|_| {}), 1);
        assert_eq!(
            loop_reload(&|f| {
                add(f, 9, r(0), 8);
                st(f, r(9), Value::Const(1), Type::I64);
            }),
            1
        );
        assert_eq!(
            loop_reload(&|f| {
                add(f, 9, r(0), 4);
                st(f, r(9), Value::Const(1), Type::I32);
            }),
            0
        );
        assert_eq!(loop_reload(&|f| st(f, r(1), Value::Const(1), Type::I64)), 0);
        assert_eq!(loop_reload(&|f| call(f, 9, r(0), r(1))), 0);
    }

    // Atomic operations and fences are memory barriers: never forward a load
    // across one (same block, dominating block, or loop back-edge).
    #[test]
    fn atomics_block_forwarding_in_block_diamond_and_loop() {
        let mut f = func();
        ld(&mut f, 2, r(0), Type::I64);
        f.inst(InstKind::AtomicFence { order: AtomicOrder::SeqCst, signal: false });
        ld(&mut f, 3, r(0), Type::I64);
        f.ret(Some(r(3)));
        assert_eq!(run(f.finish()).0, 0);

        assert_eq!(
            diamond(&|f| {
                f.inst(InstKind::AtomicStore {
                    addr: r(1),
                    val: Value::Const(1),
                    ty: Type::I64,
                    order: AtomicOrder::Release,
                });
            }),
            2
        );
        assert_eq!(
            loop_reload(&|f| {
                f.inst(InstKind::AtomicLoad {
                    dst: RegId(9),
                    addr: r(1),
                    ty: Type::I64,
                    signed: false,
                    order: AtomicOrder::Acquire,
                });
            }),
            0
        );
    }
}
