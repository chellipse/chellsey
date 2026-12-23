//! A structural verifier for HIR (XC-2 "verification culture"). It checks the
//! invariants hir-gen is supposed to uphold, so a desugaring bug is caught as
//! a clear internal error before elaboration. Failures are compiler bugs, not
//! user errors.
//!
//! Checked: region ids unique; labels unique and every `goto` resolved; every
//! temp defined exactly once, used only where its definition dominates in the
//! region tree (a def inside a region is invisible after that region exits —
//! the "temps never cross joins or back-edges" rule from hir_design.org §3);
//! `break` targets an enclosing region; `case`/`default` sit inside a switch,
//! with no duplicate values and at most one default per switch; every local
//! reference is in range, and no aggregate local is loaded or stored as a
//! scalar; a call defines a result exactly when it returns non-`void`, and a
//! `void` function's `ret` carries no value (a non-`void` function's carries
//! one); integer instruction operands fit their `ty`; a local load/store's
//! `ty` is its local's type and a stored value fits it.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::types::*;

pub fn verify(program: &Program) -> Result<(), String> {
    crate::types::verify_globals(&program.decls, &program.globals)?;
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
        verify_fn(&program.decls, &program.globals, decl, func)
            .map_err(|e| format!("in @{}: {e}", decl.name))?;
    }
    Ok(())
}

// Per-switch bookkeeping while its body is on the walk stack, innermost last.
// Case arcs are kept keyed by their low endpoint (as unsigned bits) so the
// overlap check is a predecessor/successor lookup instead of a scan of
// every earlier case — a switch may carry 100k labels.
struct SwitchFrame {
    default_seen: bool,
    ty: Type,
    ranges: BTreeMap<u128, u128>,
}

fn arc_contains(lo: u128, hi: u128, x: u128) -> bool {
    x.wrapping_sub(lo) <= hi.wrapping_sub(lo)
}

// Whether `arc` overlaps a stored arc, inserting it if not. Stored arcs are
// pairwise disjoint, so an overlap must show at a neighbor: the stored arc
// containing `arc.lo` starts at `arc.lo`'s predecessor (circularly), and an
// arc containing a stored arc's low endpoint shows at the successor.
fn insert_arc(ranges: &mut BTreeMap<u128, u128>, arc: (u128, u128)) -> bool {
    let (lo, hi) = arc;
    let pred = ranges
        .range(..=lo)
        .next_back()
        .or_else(|| ranges.iter().next_back());
    if pred.is_some_and(|(&alo, &ahi)| arc_contains(alo, ahi, lo)) {
        return true;
    }
    let succ = ranges.range(lo..).next().or_else(|| ranges.iter().next());
    if succ.is_some_and(|(&alo, _)| arc_contains(lo, hi, alo)) {
        return true;
    }
    ranges.insert(lo, hi);
    false
}

// Coarse value shape tracked per defined temp so call arguments and returns
// can be checked against `Signature` without re-implementing C typing.
#[derive(Clone, Copy)]
enum ValShape {
    IntPtr(usize),
    I128,
    Float(Type),
}

impl ValShape {
    fn of_type(ty: Type) -> Result<Self, String> {
        if ty.is_float() {
            Ok(Self::Float(ty))
        } else if ty == Type::I128 {
            Ok(Self::I128)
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
            Self::I128 => target == Type::I128,
            Self::IntPtr(bytes) => {
                !target.is_float() && target != Type::I128 && bytes <= target.size()
            }
        }
    }
}

struct Checker<'a> {
    decls: &'a IdTable<FuncId, FuncDecl>,
    globals: &'a IdTable<GlobalId, GlobalDecl>,
    decl: &'a FuncDecl,
    func: &'a Function,
    // whole-function single-assignment set and defining value shapes
    defined: HashMap<TempId, ValShape>,
    // visibility stack: temps defined per open region, innermost last
    scopes: Vec<HashSet<TempId>>,
    // enclosing region ids (`break` targets), innermost last
    enclosing: Vec<RegionId>,
    seen_regions: HashSet<RegionId>,
    labels: HashSet<LabelId>,
    switches: Vec<SwitchFrame>,
}

fn verify_fn(
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    decl: &FuncDecl,
    func: &Function,
) -> Result<(), String> {
    let params = &decl.sig.params;
    if params.len() > func.locals.len() {
        return Err(format!(
            "{} parameters but only {} locals",
            params.len(),
            func.locals.len()
        ));
    }
    for (i, param) in params.iter().enumerate() {
        if func.locals[i].ty != param.ty() {
            return Err(format!(
                "parameter {i} has type {} but local ${i} has type {}",
                param.ty(),
                func.locals[i].ty
            ));
        }
    }
    let mut labels = HashSet::new();
    collect_labels(&func.body, &mut labels)?;
    let mut checker = Checker {
        decls,
        globals,
        decl,
        func,
        defined: HashMap::new(),
        scopes: Vec::new(),
        enclosing: Vec::new(),
        seen_regions: HashSet::new(),
        labels,
        switches: Vec::new(),
    };
    checker.region(&func.body)
}

/// Collect every label in the tree (they have function scope, so a `goto` may
/// target one lowered later), diagnosing duplicates.
fn collect_labels(region: &Region, labels: &mut HashSet<LabelId>) -> Result<(), String> {
    let (items, arms): (&[Item], &[&[Item]]) = match &region.kind {
        RegionKind::Block { body } | RegionKind::Loop { body } => (body, &[]),
        RegionKind::If { then, els, .. } => (&[], &[then, els]),
        RegionKind::Switch { body, .. } => (body, &[]),
    };
    for item in items.iter().chain(arms.iter().flat_map(|a| a.iter())) {
        match item {
            Item::Label(l) => {
                if !labels.insert(*l) {
                    return Err(format!("label {l} defined more than once"));
                }
            }
            Item::Region(r) => collect_labels(r, labels)?,
            _ => {}
        }
    }
    Ok(())
}

impl Checker<'_> {
    fn region(&mut self, region: &Region) -> Result<(), String> {
        if !self.seen_regions.insert(region.id) {
            return Err(format!("region {} defined more than once", region.id));
        }
        self.enclosing.push(region.id);
        match &region.kind {
            RegionKind::Block { body } | RegionKind::Loop { body } => self.scoped(body)?,
            RegionKind::If { cond, then, els } => {
                self.uses(&[cond])?;
                // each arm is its own visibility scope: a def in one arm is
                // invisible in the other and after the join
                self.scoped(then)?;
                self.scoped(els)?;
            }
            RegionKind::Switch { ty, scrut, body, .. } => {
                self.uses(&[scrut])?;
                self.check_int_operands(&[scrut], *ty, "switch discriminant")?;
                self.switches.push(SwitchFrame {
                    default_seen: false,
                    ty: *ty,
                    ranges: BTreeMap::new(),
                });
                self.scoped(body)?;
                self.switches.pop();
            }
        }
        self.enclosing.pop();
        Ok(())
    }

    /// Walk `items` in a fresh visibility scope; its temps die on exit.
    fn scoped(&mut self, items: &[Item]) -> Result<(), String> {
        self.scopes.push(HashSet::new());
        for item in items {
            self.item(item)?;
        }
        self.scopes.pop();
        Ok(())
    }

    fn item(&mut self, item: &Item) -> Result<(), String> {
        match item {
            Item::Inst(inst) => self.inst(&inst.kind),
            Item::Region(region) => self.region(region),
            Item::Break(r) => {
                if !self.enclosing.contains(r) {
                    return Err(format!("break {r} does not target an enclosing region"));
                }
                Ok(())
            }
            Item::Goto(l) => {
                if !self.labels.contains(l) {
                    return Err(format!("goto {l} targets no label"));
                }
                Ok(())
            }
            Item::IndirectGoto { target, targets } => {
                self.uses(&[target])?;
                self.check_value_shape(target, Type::Ptr, "indirect goto target")?;
                for l in targets {
                    if !self.labels.contains(l) {
                        return Err(format!("indirect goto targets nonexistent label {l}"));
                    }
                }
                Ok(())
            }
            Item::AsmGoto { asm, args, targets, .. } => {
                let refs: Vec<&Value> = args.iter().collect();
                self.uses(&refs)?;
                let expected = asm.outputs.len() + asm.inputs.len();
                if args.len() != expected {
                    return Err(format!(
                        "asm goto expects {expected} args, got {}",
                        args.len()
                    ));
                }
                for (op, val) in asm.outputs.iter().chain(&asm.inputs).zip(args) {
                    let ty = if op.is_addr { Type::Ptr } else { op.ty };
                    self.check_value_shape(val, ty, "asm goto operand")?;
                }
                for (l, cleanup) in targets {
                    if !self.labels.contains(l) {
                        return Err(format!("asm goto targets nonexistent label {l}"));
                    }
                    for c in cleanup {
                        self.item(c)?;
                    }
                }
                Ok(())
            }
            Item::Label(_) => Ok(()),
            Item::Case { value } => {
                let frame = self
                    .switches
                    .last_mut()
                    .ok_or_else(|| format!("case {value}: outside a switch"))?;
                let v = if frame.ty == Type::I128 {
                    *value as u128
                } else {
                    u128::from(*value as u64)
                };
                if insert_arc(&mut frame.ranges, (v, v)) {
                    return Err(format!("duplicate case {value}: in one switch"));
                }
                Ok(())
            }
            Item::CaseRange { lo, hi } => {
                let frame = self
                    .switches
                    .last_mut()
                    .ok_or_else(|| format!("case {lo} ... {hi}: outside a switch"))?;
                let (lo_u, hi_u) = if frame.ty == Type::I128 {
                    (*lo as u128, *hi as u128)
                } else {
                    (u128::from(*lo as u64), u128::from(*hi as u64))
                };
                if insert_arc(&mut frame.ranges, (lo_u, hi_u)) {
                    return Err(format!("overlapping case {lo} ... {hi}: in one switch"));
                }
                Ok(())
            }
            Item::Default => {
                let frame = self
                    .switches
                    .last_mut()
                    .ok_or_else(|| "default: outside a switch".to_string())?;
                if frame.default_seen {
                    return Err("duplicate default: in one switch".into());
                }
                frame.default_seen = true;
                Ok(())
            }
            Item::Ret(v) => {
                if v.is_some() && self.decl.sig.ret.is_none() {
                    return Err("ret with a value in a void function".into());
                }
                if v.is_none() && self.decl.sig.ret.is_some() {
                    return Err("ret without a value in a non-void function".into());
                }
                self.uses(&v.iter().collect::<Vec<_>>())?;
                if let (Some(v), Some(ret)) = (v, self.decl.sig.ret) {
                    self.check_value_param(v, ret, "return value")?;
                }
                Ok(())
            }
        }
    }

    fn inst(&mut self, kind: &InstKind) -> Result<(), String> {
        // uses are checked before the def lands: `%0 = add %0, 1` is invalid
        self.uses(&inst_uses(kind))?;
        if let Some(local) = inst_local(kind)
            && local.0 as usize >= self.func.locals.len()
        {
            return Err(format!("access to nonexistent local {local}"));
        }
        // an aggregate is storage only: reached by address, never as a value
        if let InstKind::LoadLocal { local, .. } | InstKind::StoreLocal { local, .. } = kind
            && self.func.locals[local.0 as usize].ty.is_agg()
        {
            return Err(format!("scalar access to aggregate local {local}"));
        }
        match kind {
            InstKind::IBin { dst, op, ty, lhs, rhs, .. } => {
                // A shift count keeps its own promoted type (N3220 6.5.8p3),
                // so it may be wider than the value being shifted.
                if matches!(op, IBinOp::Shl | IBinOp::AShr | IBinOp::LShr) {
                    self.check_int_operands(&[lhs], *ty, "ibin operand")?;
                    self.check_value_shape(rhs, Type::I64, "shift count")?;
                } else {
                    self.check_int_operands(&[lhs, rhs], *ty, "ibin operand")?;
                }
                self.define(*dst, ValShape::of_type(*ty)?)
            }
            InstKind::ICmp { dst, ty, lhs, rhs, .. } => {
                self.check_int_operands(&[lhs, rhs], *ty, "icmp operand")?;
                self.define(*dst, ValShape::IntPtr(1))
            }
            InstKind::FBin { dst, ty, lhs, rhs, .. } => {
                self.check_float_operands(&[lhs, rhs], *ty, "fbin operand")?;
                self.define(*dst, ValShape::Float(*ty))
            }
            InstKind::FCmp { dst, ty, lhs, rhs, .. } => {
                self.check_float_operands(&[lhs, rhs], *ty, "fcmp operand")?;
                self.define(*dst, ValShape::IntPtr(1))
            }
            InstKind::FNeg { dst, ty, val, .. } => {
                self.check_float_operands(&[val], *ty, "fneg operand")?;
                self.define(*dst, ValShape::Float(*ty))
            }
            InstKind::Convert { dst, kind, val } => {
                let (from, to) = kind.float_sides();
                match from {
                    Some(t) => self.check_float_operands(&[val], t, "convert operand")?,
                    None if kind.takes_i128() => {
                        self.check_value_shape(val, Type::I128, "convert operand")?
                    }
                    None => self.check_value_shape(val, Type::I64, "convert operand")?,
                }
                let shape = match (kind, to) {
                    (_, Some(t)) => ValShape::Float(t),
                    (CastKind::Sext64To128 | CastKind::Zext64To128, _) => ValShape::I128,
                    (CastKind::Sext8 | CastKind::Zext8, _) => ValShape::IntPtr(1),
                    (CastKind::Sext16 | CastKind::Zext16, _) => ValShape::IntPtr(2),
                    (CastKind::Sext32 | CastKind::Zext32, _) => ValShape::IntPtr(4),
                    _ => ValShape::IntPtr(8),
                };
                self.define(*dst, shape)
            }
            InstKind::LoadLocal { dst, local, ty, .. } => {
                let local_ty = self.func.locals[local.0 as usize].ty;
                if *ty != local_ty {
                    return Err(format!(
                        "load of local {local} has type {ty} but local has type {local_ty}"
                    ));
                }
                self.define(*dst, ValShape::of_type(*ty)?)
            }
            InstKind::LoadPtr { dst, ty, .. } => self.define(*dst, ValShape::of_type(*ty)?),
            InstKind::AtomicLoad { dst, addr, ty, .. } => {
                check_atomic_ty(*ty)?;
                self.check_value_shape(addr, Type::Ptr, "atomic_load address")?;
                self.define(*dst, ValShape::of_type(*ty)?)
            }
            InstKind::AtomicStore { addr, val, ty, .. } => {
                check_atomic_ty(*ty)?;
                self.check_value_shape(addr, Type::Ptr, "atomic_store address")?;
                self.check_value_shape(val, *ty, "atomic_store value")
            }
            InstKind::AtomicXchg { dst, addr, val, ty, .. } => {
                check_atomic_ty(*ty)?;
                self.check_value_shape(addr, Type::Ptr, "atomic_xchg address")?;
                self.check_value_shape(val, *ty, "atomic_xchg value")?;
                self.define(*dst, ValShape::of_type(*ty)?)
            }
            InstKind::AtomicCmpXchg { dst, addr, expected, desired, ty, .. } => {
                check_atomic_ty(*ty)?;
                self.check_value_shape(addr, Type::Ptr, "atomic_cmpxchg address")?;
                self.check_value_shape(expected, *ty, "atomic_cmpxchg expected")?;
                self.check_value_shape(desired, *ty, "atomic_cmpxchg desired")?;
                self.define(*dst, ValShape::of_type(*ty)?)
            }
            InstKind::AtomicRmw { dst, addr, val, ty, .. } => {
                check_atomic_ty(*ty)?;
                self.check_value_shape(addr, Type::Ptr, "atomic_rmw address")?;
                self.check_value_shape(val, *ty, "atomic_rmw value")?;
                match dst {
                    Some(dst) => self.define(*dst, ValShape::of_type(*ty)?),
                    None => Ok(()),
                }
            }
            InstKind::SpeculationBarrier | InstKind::AtomicFence { .. } => Ok(()),
            InstKind::Trap => Ok(()),
            InstKind::Inline { dst, op, arg } => {
                match (op, arg) {
                    (crate::types::InlineOp::VaArgPackLen(_), None) if self.decl.sig.variadic => {}
                    (
                        crate::types::InlineOp::ObjectSize { .. }
                        | crate::types::InlineOp::Member(_),
                        Some(v),
                    ) => {
                        self.check_value_shape(v, Type::Ptr, "inline builtin operand")?;
                    }
                    (crate::types::InlineOp::ConstantP, Some(v)) => {
                        if self
                            .check_value_shape(v, Type::Ptr, "inline builtin operand")
                            .is_err()
                        {
                            self.check_value_shape(v, Type::I128, "inline builtin operand")?;
                        }
                    }
                    _ => return Err("invalid inline builtin operand".into()),
                }
                self.define(*dst, ValShape::of_type(op.ty())?)
            }
            InstKind::InlineAsm { asm, args } => {
                let expected = asm.outputs.len() + asm.inputs.len();
                if args.len() != expected {
                    return Err(format!(
                        "inline asm expects {expected} args, got {}",
                        args.len()
                    ));
                }
                for (op, val) in asm.outputs.iter().chain(&asm.inputs).zip(args) {
                    let ty = if op.is_addr { Type::Ptr } else { op.ty };
                    self.check_value_shape(val, ty, "inline asm operand")?;
                }
                Ok(())
            }
            InstKind::Allocation { dst, ptr, size } => {
                self.check_value_shape(ptr, Type::Ptr, "allocation address")?;
                self.check_value_shape(size, Type::I64, "allocation size")?;
                self.define(*dst, ValShape::of_type(Type::Ptr)?)
            }
            InstKind::Alloca { dst, size, align } => {
                if !align.is_power_of_two() || *align > crate::types::MAX_STACK_ALIGN {
                    return Err(format!("invalid alloca alignment {align}"));
                }
                self.check_value_shape(size, Type::I64, "alloca size")?;
                self.define(*dst, ValShape::of_type(Type::Ptr)?)
            }
            InstKind::StackSave { dst } => self.define(*dst, ValShape::of_type(Type::Ptr)?),
            InstKind::StackRestore { val } => {
                self.check_value_shape(val, Type::Ptr, "stack restore operand")
            }
            InstKind::VaStart { ap } => {
                if !self.decl.sig.variadic {
                    return Err(format!("va_start in non-variadic @{}", self.decl.name));
                }
                self.check_value_shape(ap, Type::Ptr, "va_start operand")
            }
            // the default argument promotions leave nothing narrower than `int`
            InstKind::VaArg { dst, ap, param } => {
                self.check_value_shape(ap, Type::Ptr, "va_arg operand")?;
                let ty = param.ty();
                if matches!(ty, Type::I8 | Type::I16 | Type::F32) {
                    return Err(format!("va_arg of unpromoted type {ty}"));
                }
                // an aggregate's value is the address of its storage
                let ty = if ty.is_agg() { Type::Ptr } else { ty };
                self.define(*dst, ValShape::of_type(ty)?)
            }
            InstKind::AddrLocal { dst, .. } | InstKind::FrameAddr { dst } => {
                self.define(*dst, ValShape::IntPtr(Type::Ptr.size()))
            }
            InstKind::FuncAddr { dst, func } => {
                if self.decls.get(*func).is_none() {
                    return Err(format!("address of nonexistent declaration {func}"));
                }
                self.define(*dst, ValShape::IntPtr(Type::Ptr.size()))
            }
            InstKind::LabelAddr { dst, label } => {
                if !self.labels.contains(label) {
                    return Err(format!("address of nonexistent label {label}"));
                }
                self.define(*dst, ValShape::IntPtr(Type::Ptr.size()))
            }
            InstKind::AddrGlobal { dst, global } => {
                if self.globals.get(*global).is_none() {
                    return Err(format!("address of nonexistent global {global}"));
                }
                self.define(*dst, ValShape::IntPtr(Type::Ptr.size()))
            }
            // a call defines a result exactly when its declaration returns one
            InstKind::Call { dst, callee, args, varargs, forward_varargs } => {
                let (name, sig) = match callee {
                    Callee::Direct(id, sig) | Callee::Symbol(id, sig) => {
                        let Some(decl) = self.decls.get(*id) else {
                            return Err(format!("call to nonexistent declaration {id}"));
                        };
                        (format!("@{}", decl.name), sig)
                    }
                    Callee::Indirect { ptr, sig } => {
                        self.check_value_shape(ptr, Type::Ptr, "indirect callee")?;
                        (format!("[{ptr}]"), sig)
                    }
                };
                if (!varargs.is_empty() || *forward_varargs) && !sig.variadic {
                    return Err(format!("variadic arguments passed to non-variadic {name}"));
                }
                if *forward_varargs && !self.decl.sig.variadic {
                    return Err("forwarding a variadic pack from a fixed-arity function".into());
                }
                let params = sig.at_call(varargs).params;
                if args.len() != params.len() {
                    return Err(format!(
                        "call to {name} expects {} argument(s), got {}",
                        params.len(),
                        args.len()
                    ));
                }
                for (i, (arg, param)) in args.iter().zip(params).enumerate() {
                    self.check_value_param(arg, param, &format!("argument {i} of call to {name}"))?;
                }
                match (dst, sig.ret) {
                    (None, None) => Ok(()),
                    // an aggregate result is the address of its storage
                    (Some(dst), Some(ret)) if ret.ty().is_agg() => {
                        self.define(*dst, ValShape::of_type(Type::Ptr)?)
                    }
                    (Some(dst), Some(ret)) => self.define(*dst, ValShape::of_type(ret.ty())?),
                    _ => Err("call result does not match its return type".into()),
                }
            }
            InstKind::StoreLocal { local, val, ty, .. } => {
                let local_ty = self.func.locals[local.0 as usize].ty;
                if *ty != local_ty {
                    return Err(format!(
                        "store to local {local} has type {ty} but local has type {local_ty}"
                    ));
                }
                self.check_value_shape(val, *ty, "stored value")
            }
            InstKind::StorePtr { .. } => Ok(()),
            InstKind::Copy { dst, src, .. } => {
                // a zero-byte copy (empty/zero-length aggregate) is a no-op
                self.check_value_shape(dst, Type::Ptr, "copy destination")?;
                self.check_value_shape(src, Type::Ptr, "copy source")
            }
        }
    }

    // An aggregate argument or return value travels as its storage's address.
    fn check_value_param(&self, v: &Value, param: AbiParam, ctx: &str) -> Result<(), String> {
        let ty = if param.ty().is_agg() {
            Type::Ptr
        } else {
            param.ty()
        };
        self.check_value_shape(v, ty, ctx)
    }

    // The shape check behind `check_value_param`, against a bare target type
    // (an instruction's `ty`, a local's type) rather than a signature slot.
    fn check_value_shape(&self, v: &Value, target: Type, ctx: &str) -> Result<(), String> {
        if target.is_agg() {
            return Err(format!("{ctx} has non-scalar parameter type {target}"));
        }
        match *v {
            Value::Const(_) if target.is_float() || target == Type::I128 => {
                Err(format!("{ctx}: integer constant passed for {target}"))
            }
            Value::I128Const(_) if target != Type::I128 => {
                Err(format!("{ctx}: i128 constant passed for {target}"))
            }
            Value::FConst(_) if !target.is_float() => {
                Err(format!("{ctx}: float constant passed for {target}"))
            }
            Value::F80Const(_) if target != Type::F80 => {
                Err(format!("{ctx}: f80 constant passed for {target}"))
            }
            Value::F128Const(_) if target != Type::F128 => {
                Err(format!("{ctx}: f128 constant passed for {target}"))
            }
            Value::Temp(t) => {
                let shape = self.defined[&t];
                if !shape.fits(target) {
                    return Err(format!("{ctx}: temp {t} does not match {target}"));
                }
                Ok(())
            }
            Value::Const(_)
            | Value::I128Const(_)
            | Value::FConst(_)
            | Value::F80Const(_)
            | Value::F128Const(_) => Ok(()),
        }
    }

    // An integer instruction's `ty` must be a non-float scalar, and each
    // operand must fit it (the same widening rule calls and returns use).
    fn check_int_operands(&self, operands: &[&Value], ty: Type, ctx: &str) -> Result<(), String> {
        if matches!(ty, Type::Void | Type::Agg { .. }) || ty.is_float() {
            return Err(format!("invalid integer operand type {ty}"));
        }
        for operand in operands {
            self.check_value_shape(operand, ty, ctx)?;
        }
        Ok(())
    }

    // A float instruction's `ty` must be `f32`/`f64`, and each operand that type.
    fn check_float_operands(&self, operands: &[&Value], ty: Type, ctx: &str) -> Result<(), String> {
        if !ty.is_float() {
            return Err(format!("invalid float operand type {ty}"));
        }
        for operand in operands {
            self.check_value_shape(operand, ty, ctx)?;
        }
        Ok(())
    }

    fn define(&mut self, dst: TempId, shape: ValShape) -> Result<(), String> {
        if dst.0 >= self.func.temps {
            return Err(format!("temp {dst} outside the function's temp count"));
        }
        if self.defined.insert(dst, shape).is_some() {
            return Err(format!("temp {dst} defined more than once"));
        }
        self.scopes.last_mut().unwrap().insert(dst);
        Ok(())
    }

    fn uses(&self, values: &[&Value]) -> Result<(), String> {
        for v in values {
            if let Value::Temp(t) = v
                && !self.scopes.iter().any(|s| s.contains(t))
            {
                return Err(if self.defined.contains_key(t) {
                    format!("temp {t} used outside the region that defines it")
                } else {
                    format!("use of undefined temp {t}")
                });
            }
        }
        Ok(())
    }
}

// The temp operands an instruction reads. Exhaustive on purpose: a new
// `InstKind` must teach the verifier where its uses are.
fn inst_uses(kind: &InstKind) -> Vec<&Value> {
    match kind {
        InstKind::Inline { arg, .. } => arg.iter().collect(),
        InstKind::Allocation { ptr, size, .. } => vec![ptr, size],
        InstKind::IBin { lhs, rhs, .. }
        | InstKind::ICmp { lhs, rhs, .. }
        | InstKind::FBin { lhs, rhs, .. }
        | InstKind::FCmp { lhs, rhs, .. } => vec![lhs, rhs],
        InstKind::Convert { val, .. }
        | InstKind::FNeg { val, .. }
        | InstKind::StoreLocal { val, .. }
        | InstKind::LoadPtr { addr: val, .. }
        | InstKind::AtomicLoad { addr: val, .. }
        | InstKind::VaStart { ap: val }
        | InstKind::VaArg { ap: val, .. }
        | InstKind::Alloca { size: val, .. }
        | InstKind::StackRestore { val } => vec![val],
        InstKind::StorePtr { addr, val, .. }
        | InstKind::AtomicStore { addr, val, .. }
        | InstKind::AtomicXchg { addr, val, .. }
        | InstKind::AtomicRmw { addr, val, .. } => vec![addr, val],
        InstKind::AtomicCmpXchg { addr, expected, desired, .. } => vec![addr, expected, desired],
        InstKind::Copy { dst, src, .. } => vec![dst, src],
        InstKind::LoadLocal { .. }
        | InstKind::AddrLocal { .. }
        | InstKind::FuncAddr { .. }
        | InstKind::LabelAddr { .. }
        | InstKind::FrameAddr { .. }
        | InstKind::Trap
        | InstKind::SpeculationBarrier
        | InstKind::AtomicFence { .. }
        | InstKind::StackSave { .. }
        | InstKind::AddrGlobal { .. } => vec![],
        InstKind::InlineAsm { args, .. } => args.iter().collect(),
        InstKind::Call { callee, args, .. } => match callee {
            Callee::Direct(..) | Callee::Symbol(..) => args.iter().collect(),
            Callee::Indirect { ptr, .. } => std::iter::once(ptr).chain(args).collect(),
        },
    }
}

// The local an instruction touches, if any. Exhaustive for the same reason.
// (`LoadPtr`/`StorePtr` reach memory through a value, not a local reference.)
fn inst_local(kind: &InstKind) -> Option<LocalId> {
    match kind {
        InstKind::LoadLocal { local, .. }
        | InstKind::StoreLocal { local, .. }
        | InstKind::AddrLocal { local, .. } => Some(*local),
        InstKind::IBin { .. }
        | InstKind::ICmp { .. }
        | InstKind::FBin { .. }
        | InstKind::FCmp { .. }
        | InstKind::FNeg { .. }
        | InstKind::Convert { .. }
        | InstKind::FuncAddr { .. }
        | InstKind::LabelAddr { .. }
        | InstKind::FrameAddr { .. }
        | InstKind::AddrGlobal { .. }
        | InstKind::LoadPtr { .. }
        | InstKind::StorePtr { .. }
        | InstKind::AtomicLoad { .. }
        | InstKind::AtomicStore { .. }
        | InstKind::AtomicXchg { .. }
        | InstKind::AtomicCmpXchg { .. }
        | InstKind::AtomicRmw { .. }
        | InstKind::SpeculationBarrier
        | InstKind::AtomicFence { .. }
        | InstKind::Copy { .. }
        | InstKind::VaStart { .. }
        | InstKind::VaArg { .. }
        | InstKind::Inline { .. }
        | InstKind::Allocation { .. }
        | InstKind::Trap
        | InstKind::InlineAsm { .. }
        | InstKind::Alloca { .. }
        | InstKind::StackSave { .. }
        | InstKind::StackRestore { .. }
        | InstKind::Call { .. } => None,
    }
}

fn check_atomic_ty(ty: Type) -> Result<(), String> {
    if matches!(ty, Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Ptr) {
        Ok(())
    } else {
        Err(format!("invalid atomic scalar type {ty}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Span;
    use crate::types::{IBinOp, Id, UbFlags};

    fn span() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    fn ibin(dst: u32, lhs: Value, rhs: Value) -> Item {
        let kind = InstKind::IBin {
            dst: TempId(dst),
            op: IBinOp::Add,
            lhs,
            rhs,
            ty: Type::I32,
            flags: UbFlags::default(),
        };
        Item::Inst(Inst { fenv_access: false, kind, span: span() })
    }

    fn block(id: u32, body: Vec<Item>) -> Region {
        Region {
            id: RegionId(id),
            kind: RegionKind::Block { body },
            span: span(),
        }
    }

    fn func(locals: usize, body: Region) -> Program {
        let mut decls = IdTable::new();
        let id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature {
                params: vec![],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let locals = (0..locals)
            .map(|_| LocalDecl { ty: Type::I32, addr_taken: false, volatile: false })
            .collect();
        let f = Function { id, locals, temps: 8, addr_taken_labels: vec![], body };
        Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![f],
        }
    }

    #[test]
    fn accepts_straightline() {
        let store = InstKind::StoreLocal {
            local: LocalId(0),
            val: Value::Const(5),
            ty: Type::I32,
            volatile: false,
        };
        let load = InstKind::LoadLocal {
            dst: TempId(0),
            local: LocalId(0),
            ty: Type::I32,
            signed: true,
            volatile: false,
        };
        let body = block(
            0,
            vec![
                Item::Inst(Inst { fenv_access: false, kind: store, span: span() }),
                Item::Inst(Inst { fenv_access: false, kind: load, span: span() }),
                ibin(1, Value::Temp(TempId(0)), Value::Const(1)),
                Item::Ret(Some(Value::Temp(TempId(1)))),
            ],
        );
        assert!(verify(&func(1, body)).is_ok());
    }

    #[test]
    fn rejects_temp_double_def() {
        let body = block(
            0,
            vec![
                ibin(0, Value::Const(1), Value::Const(2)),
                ibin(0, Value::Const(3), Value::Const(4)),
            ],
        );
        assert!(verify(&func(0, body)).is_err());
    }

    #[test]
    fn rejects_temp_escaping_region() {
        // %0 is defined inside a nested block and used after it exits: the
        // "temps never cross joins" rule.
        let inner = block(1, vec![ibin(0, Value::Const(1), Value::Const(2))]);
        let body = block(
            0,
            vec![Item::Region(inner), Item::Ret(Some(Value::Temp(TempId(0))))],
        );
        assert!(verify(&func(0, body)).is_err());
    }

    #[test]
    fn accepts_loop_with_break() {
        let looped = Region {
            id: RegionId(1),
            kind: RegionKind::Loop { body: vec![Item::Break(RegionId(1))] },
            span: span(),
        };
        let body = block(
            0,
            vec![Item::Region(looped), Item::Ret(Some(Value::Const(0)))],
        );
        assert!(verify(&func(0, body)).is_ok());
    }

    #[test]
    fn rejects_break_to_non_enclosing() {
        let body = block(0, vec![Item::Break(RegionId(7))]);
        assert!(verify(&func(0, body)).is_err());
    }

    #[test]
    fn rejects_goto_missing_label() {
        let body = block(0, vec![Item::Goto(LabelId(0))]);
        assert!(verify(&func(0, body)).is_err());
    }

    #[test]
    fn accepts_ptr_roundtrip() {
        // $0's address flows through %0; the store and load through it are uses.
        let addr = InstKind::AddrLocal { dst: TempId(0), local: LocalId(0) };
        let store = InstKind::StorePtr {
            addr: Value::Temp(TempId(0)),
            val: Value::Const(7),
            ty: Type::I32,
            volatile: false,
        };
        let load = InstKind::LoadPtr {
            dst: TempId(1),
            addr: Value::Temp(TempId(0)),
            ty: Type::I32,
            signed: true,
            volatile: false,
        };
        let body = block(
            0,
            vec![
                Item::Inst(Inst { fenv_access: false, kind: addr, span: span() }),
                Item::Inst(Inst { fenv_access: false, kind: store, span: span() }),
                Item::Inst(Inst { fenv_access: false, kind: load, span: span() }),
                Item::Ret(Some(Value::Temp(TempId(1)))),
            ],
        );
        assert!(verify(&func(1, body)).is_ok());
    }

    #[test]
    fn rejects_load_through_undefined_addr() {
        let load = InstKind::LoadPtr {
            dst: TempId(0),
            addr: Value::Temp(TempId(3)),
            ty: Type::I32,
            signed: true,
            volatile: false,
        };
        let body = block(
            0,
            vec![Item::Inst(Inst {
                fenv_access: false,
                kind: load,
                span: span(),
            })],
        );
        assert!(verify(&func(0, body)).is_err());
    }

    #[test]
    fn rejects_case_outside_switch() {
        let body = block(0, vec![Item::Case { value: 1 }]);
        assert!(verify(&func(0, body)).is_err());
    }

    #[test]
    fn accepts_switch_with_cases() {
        let switch = Region {
            id: RegionId(1),
            kind: RegionKind::Switch {
                ty: Type::I32,
                signed: true,
                scrut: Value::Const(3),
                body: vec![
                    Item::Case { value: 1 },
                    Item::Break(RegionId(1)),
                    Item::Default,
                    Item::Break(RegionId(1)),
                ],
            },
            span: span(),
        };
        let body = block(
            0,
            vec![Item::Region(switch), Item::Ret(Some(Value::Const(0)))],
        );
        assert!(verify(&func(0, body)).is_ok());
    }

    #[test]
    fn accepts_typed_external_call_with_widening_and_bool_icmp() {
        let mut decls = IdTable::new();
        let ext = decls.push(FuncDecl {
            name: "ext".into(),
            sig: Signature {
                params: vec![AbiParam::unsigned(NarrowInt::I8), AbiParam::i64()],
                ret: Some(AbiParam::signed(NarrowInt::I16)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I8)],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let load = InstKind::LoadLocal {
            dst: TempId(0),
            local: LocalId(0),
            ty: Type::I8,
            signed: true,
            volatile: false,
        };
        let cmp = InstKind::ICmp {
            dst: TempId(1),
            pred: IPred::Ne,
            lhs: Value::Temp(TempId(0)),
            rhs: Value::Const(0),
            ty: Type::I8,
        };
        let call = InstKind::Call {
            dst: Some(TempId(2)),
            callee: Callee::Direct(ext, decls[ext].sig.clone()),
            args: vec![Value::Temp(TempId(1)), Value::Temp(TempId(0))],
            varargs: vec![],
            forward_varargs: false,
        };
        let body = block(
            0,
            vec![
                Item::Inst(Inst { fenv_access: false, kind: load, span: span() }),
                Item::Inst(Inst { fenv_access: false, kind: cmp, span: span() }),
                Item::Inst(Inst { fenv_access: false, kind: call, span: span() }),
                Item::Ret(Some(Value::Temp(TempId(2)))),
            ],
        );
        let prog = Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                locals: vec![LocalDecl { ty: Type::I8, addr_taken: false, volatile: false }],
                temps: 3,
                addr_taken_labels: vec![],
                body,
            }],
        };
        assert!(verify(&prog).is_ok());
    }

    #[test]
    fn rejects_malformed_calls_and_declarations() {
        // Nonexistent callee declaration.
        let mut prog = func(0, block(0, vec![]));
        let missing = FuncId::from_index(99);
        prog.funcs[0].body = block(
            0,
            vec![Item::Inst(Inst {
                fenv_access: false,
                kind: InstKind::Call {
                    dst: None,
                    callee: Callee::Direct(
                        missing,
                        Signature { params: vec![], ret: None, variadic: false },
                    ),
                    args: vec![],
                    varargs: vec![],
                    forward_varargs: false,
                },
                span: span(),
            })],
        );
        assert!(verify(&prog).is_err());

        // Wrong argument count.
        let mut decls = IdTable::new();
        let ext = decls.push(FuncDecl {
            name: "ext".into(),
            sig: Signature {
                params: vec![
                    AbiParam::signed(NarrowInt::I8),
                    AbiParam::signed(NarrowInt::I32),
                ],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature {
                params: vec![],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let wrong_arity = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                locals: vec![],
                temps: 4,
                addr_taken_labels: vec![],
                body: block(
                    0,
                    vec![Item::Inst(Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: Some(TempId(0)),
                            callee: Callee::Direct(ext, decls[ext].sig.clone()),
                            args: vec![Value::Const(1)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    })],
                ),
            }],
        };
        assert!(verify(&wrong_arity).is_err());

        // Non-void call missing dst.
        let missing_dst = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                locals: vec![],
                temps: 4,
                addr_taken_labels: vec![],
                body: block(
                    0,
                    vec![Item::Inst(Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: None,
                            callee: Callee::Direct(ext, decls[ext].sig.clone()),
                            args: vec![Value::Const(1), Value::Const(2)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    })],
                ),
            }],
        };
        assert!(verify(&missing_dst).is_err());

        // Passing an un-narrowed i64 temp to an i8 parameter.
        let wide_to_narrow = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                locals: vec![LocalDecl { ty: Type::I64, addr_taken: false, volatile: false }],
                temps: 4,
                addr_taken_labels: vec![],
                body: block(
                    0,
                    vec![
                        Item::Inst(Inst {
                            fenv_access: false,
                            kind: InstKind::LoadLocal {
                                dst: TempId(0),
                                local: LocalId(0),
                                ty: Type::I64,
                                signed: true,
                                volatile: false,
                            },
                            span: span(),
                        }),
                        Item::Inst(Inst {
                            fenv_access: false,
                            kind: InstKind::Call {
                                dst: Some(TempId(1)),
                                callee: Callee::Direct(ext, decls[ext].sig.clone()),
                                args: vec![Value::Temp(TempId(0)), Value::Const(2)],
                                varargs: vec![],
                                forward_varargs: false,
                            },
                            span: span(),
                        }),
                    ],
                ),
            }],
        };
        assert!(verify(&wide_to_narrow).is_err());

        // Passing a float constant to an integer parameter.
        let float_to_int = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                locals: vec![],
                temps: 4,
                addr_taken_labels: vec![],
                body: block(
                    0,
                    vec![Item::Inst(Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: Some(TempId(0)),
                            callee: Callee::Direct(ext, decls[ext].sig.clone()),
                            args: vec![Value::FConst(1.5), Value::Const(2)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    })],
                ),
            }],
        };
        assert!(verify(&float_to_int).is_err());

        // Parameter local type disagrees with declaration signature.
        let bad_param_local = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: ext,
                locals: vec![
                    LocalDecl { ty: Type::I64, addr_taken: false, volatile: false },
                    LocalDecl { ty: Type::I32, addr_taken: false, volatile: false },
                ],
                temps: 1,
                addr_taken_labels: vec![],
                body: block(0, vec![Item::Ret(Some(Value::Const(0)))]),
            }],
        };
        assert!(verify(&bad_param_local).is_err());

        // Duplicate function definition for the same FuncId.
        let dup_def = Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![
                Function {
                    id: f_id,
                    locals: vec![],
                    temps: 1,
                    addr_taken_labels: vec![],
                    body: block(0, vec![]),
                },
                Function {
                    id: f_id,
                    locals: vec![],
                    temps: 1,
                    addr_taken_labels: vec![],
                    body: block(0, vec![]),
                },
            ],
        };
        assert!(verify(&dup_def).is_err());
    }

    fn expect_err(prog: &Program, needle: &str) {
        let e = verify(prog).expect_err("expected verifier error");
        assert!(e.contains(needle), "expected {needle:?} in {e:?}");
    }

    fn inst(kind: InstKind) -> Item {
        Item::Inst(Inst { fenv_access: false, kind, span: span() })
    }

    fn load_local(dst: u32, local: u32, ty: Type) -> Item {
        inst(InstKind::LoadLocal {
            dst: TempId(dst),
            local: LocalId(local),
            ty,
            signed: true,
            volatile: false,
        })
    }

    fn call_item(dst: Option<u32>, callee: FuncId, sig: Signature, args: Vec<Value>) -> Item {
        let callee = Callee::Direct(callee, sig);
        inst(InstKind::Call {
            dst: dst.map(TempId),
            callee,
            args,
            varargs: vec![],
            forward_varargs: false,
        })
    }

    fn custom(
        params: Vec<AbiParam>,
        ret: Option<AbiParam>,
        local_tys: Vec<Type>,
        temps: u32,
        body: Region,
    ) -> Program {
        let mut decls = IdTable::new();
        let id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params, ret, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let locals = local_tys
            .into_iter()
            .map(|ty| LocalDecl { ty, addr_taken: false, volatile: false })
            .collect();
        Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function { id, locals, temps, addr_taken_labels: vec![], body }],
        }
    }

    fn i32_ret() -> Option<AbiParam> {
        Some(AbiParam::signed(NarrowInt::I32))
    }

    fn ext_prog(
        ext_params: Vec<AbiParam>,
        ext_ret: Option<AbiParam>,
        f_ret: Option<AbiParam>,
        f_local_tys: Vec<Type>,
        temps: u32,
        make_body: impl FnOnce(FuncId, Signature) -> Region,
    ) -> Program {
        let mut decls = IdTable::new();
        let ext_sig = Signature { params: ext_params, ret: ext_ret, variadic: false };
        let ext = decls.push(FuncDecl {
            name: "ext".into(),
            sig: ext_sig.clone(),
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: f_ret, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let body = make_body(ext, ext_sig);
        let locals = f_local_tys
            .into_iter()
            .map(|ty| LocalDecl { ty, addr_taken: false, volatile: false })
            .collect();
        Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function { id: f_id, locals, temps, addr_taken_labels: vec![], body }],
        }
    }

    fn switch_region(scrut: Value, body: Vec<Item>) -> Region {
        Region {
            id: RegionId(1),
            kind: RegionKind::Switch { ty: Type::I32, signed: true, scrut, body },
            span: span(),
        }
    }

    #[test]
    fn accepts_loop_branch_and_call() {
        let prog = ext_prog(
            vec![AbiParam::signed(NarrowInt::I32)],
            i32_ret(),
            i32_ret(),
            vec![],
            8,
            |ext, sig| {
                let if_region = Region {
                    id: RegionId(2),
                    kind: RegionKind::If {
                        cond: Value::Const(1),
                        then: vec![
                            call_item(Some(0), ext, sig, vec![Value::Const(3)]),
                            Item::Break(RegionId(1)),
                        ],
                        els: vec![ibin(1, Value::Const(0), Value::Const(1))],
                    },
                    span: span(),
                };
                let looped = Region {
                    id: RegionId(1),
                    kind: RegionKind::Loop { body: vec![Item::Region(if_region)] },
                    span: span(),
                };
                block(
                    0,
                    vec![Item::Region(looped), Item::Ret(Some(Value::Const(0)))],
                )
            },
        );
        assert!(verify(&prog).is_ok(), "loop+branch+call should verify");
    }

    #[test]
    fn rejects_nonexistent_function_decl() {
        let mut prog = func(0, block(0, vec![]));
        prog.funcs[0].id = FuncId::from_index(99);
        expect_err(&prog, "function references nonexistent declaration f99");
    }

    #[test]
    fn rejects_too_few_locals_for_params() {
        let prog = custom(
            vec![
                AbiParam::signed(NarrowInt::I32),
                AbiParam::signed(NarrowInt::I32),
            ],
            i32_ret(),
            vec![Type::I32],
            8,
            block(0, vec![]),
        );
        expect_err(&prog, "2 parameters but only 1 locals");
    }

    #[test]
    fn rejects_duplicate_label() {
        let prog = func(
            0,
            block(0, vec![Item::Label(LabelId(0)), Item::Label(LabelId(0))]),
        );
        expect_err(&prog, "label L0 defined more than once");
    }

    #[test]
    fn rejects_duplicate_region() {
        let prog = func(0, block(0, vec![Item::Region(block(0, vec![]))]));
        expect_err(&prog, "region r0 defined more than once");
    }

    #[test]
    fn rejects_duplicate_case() {
        let prog = func(
            0,
            block(
                0,
                vec![Item::Region(switch_region(
                    Value::Const(1),
                    vec![Item::Case { value: 1 }, Item::Case { value: 1 }],
                ))],
            ),
        );
        expect_err(&prog, "duplicate case 1: in one switch");
    }

    #[test]
    fn rejects_default_outside_switch() {
        let prog = func(0, block(0, vec![Item::Default]));
        expect_err(&prog, "default: outside a switch");
    }

    #[test]
    fn rejects_duplicate_default() {
        let prog = func(
            0,
            block(
                0,
                vec![Item::Region(switch_region(
                    Value::Const(1),
                    vec![Item::Default, Item::Default],
                ))],
            ),
        );
        expect_err(&prog, "duplicate default: in one switch");
    }

    #[test]
    fn rejects_ret_value_in_void_function() {
        let prog = custom(
            vec![],
            None,
            vec![],
            8,
            block(0, vec![Item::Ret(Some(Value::Const(0)))]),
        );
        expect_err(&prog, "ret with a value in a void function");
    }

    #[test]
    fn rejects_temp_outside_temps_count() {
        let prog = func(0, block(0, vec![ibin(8, Value::Const(1), Value::Const(2))]));
        expect_err(&prog, "temp %8 outside the function's temp count");
    }

    #[test]
    fn rejects_nonexistent_local() {
        let prog = func(0, block(0, vec![load_local(0, 9, Type::I32)]));
        expect_err(&prog, "access to nonexistent local $9");
    }

    #[test]
    fn rejects_scalar_access_to_aggregate_local() {
        let agg = Type::Agg { size: 4, align: 4 };
        let load_prog = custom(
            vec![],
            i32_ret(),
            vec![agg],
            8,
            block(0, vec![load_local(0, 0, Type::I32)]),
        );
        expect_err(&load_prog, "scalar access to aggregate local $0");
        let store_prog = custom(
            vec![],
            i32_ret(),
            vec![agg],
            8,
            block(
                0,
                vec![inst(InstKind::StoreLocal {
                    local: LocalId(0),
                    val: Value::Const(1),
                    ty: Type::I32,
                    volatile: false,
                })],
            ),
        );
        expect_err(&store_prog, "scalar access to aggregate local $0");
    }

    #[test]
    fn rejects_nonscalar_value_types() {
        let void_ibin = func(
            0,
            block(
                0,
                vec![inst(InstKind::IBin {
                    dst: TempId(0),
                    op: IBinOp::Add,
                    lhs: Value::Const(1),
                    rhs: Value::Const(2),
                    ty: Type::Void,
                    flags: UbFlags::default(),
                })],
            ),
        );
        expect_err(&void_ibin, "invalid integer operand type void");
        let agg_load = func(
            1,
            block(0, vec![load_local(0, 0, Type::Agg { size: 4, align: 4 })]),
        );
        expect_err(
            &agg_load,
            "load of local $0 has type agg(4, align 4) but local has type i32",
        );
    }

    #[test]
    fn rejects_void_call_with_dst() {
        let prog = ext_prog(vec![], None, i32_ret(), vec![], 8, |ext, sig| {
            block(0, vec![call_item(Some(0), ext, sig, vec![])])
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
            8,
            |ext, sig| block(0, vec![call_item(None, ext, sig, vec![Value::Const(1)])]),
        );
        expect_err(
            &prog,
            "argument 0 of call to @ext: integer constant passed for f64",
        );
    }

    // an aggregate argument is the address of its storage
    #[test]
    fn rejects_call_agg_param_that_is_not_an_address() {
        let prog = ext_prog(
            vec![AbiParam::wide(Type::Agg { size: 4, align: 4 }).unwrap()],
            None,
            i32_ret(),
            vec![],
            8,
            |ext, sig| block(0, vec![call_item(None, ext, sig, vec![Value::FConst(1.0)])]),
        );
        expect_err(
            &prog,
            "argument 0 of call to @ext: float constant passed for ptr",
        );
    }

    #[test]
    fn rejects_call_float_temp_for_int_param() {
        let prog = ext_prog(
            vec![AbiParam::signed(NarrowInt::I32)],
            None,
            i32_ret(),
            vec![Type::F64],
            8,
            |ext, sig| {
                block(
                    0,
                    vec![
                        load_local(0, 0, Type::F64),
                        call_item(None, ext, sig, vec![Value::Temp(TempId(0))]),
                    ],
                )
            },
        );
        expect_err(
            &prog,
            "argument 0 of call to @ext: temp %0 does not match i32",
        );
    }

    #[test]
    fn rejects_return_value_type_mismatches() {
        let int_for_float = custom(
            vec![],
            AbiParam::wide(Type::F64),
            vec![],
            8,
            block(0, vec![Item::Ret(Some(Value::Const(1)))]),
        );
        expect_err(
            &int_for_float,
            "return value: integer constant passed for f64",
        );
        let float_for_int = func(0, block(0, vec![Item::Ret(Some(Value::FConst(1.0)))]));
        expect_err(
            &float_for_int,
            "return value: float constant passed for i32",
        );
        let wide_temp = custom(
            vec![],
            i32_ret(),
            vec![Type::I64],
            8,
            block(
                0,
                vec![
                    load_local(0, 0, Type::I64),
                    Item::Ret(Some(Value::Temp(TempId(0)))),
                ],
            ),
        );
        expect_err(&wide_temp, "return value: temp %0 does not match i32");
        let agg_ret = custom(
            vec![],
            AbiParam::wide(Type::Agg { size: 4, align: 4 }),
            vec![],
            8,
            block(0, vec![Item::Ret(Some(Value::FConst(1.0)))]),
        );
        expect_err(&agg_ret, "return value: float constant passed for ptr");
    }

    #[test]
    fn rejects_undefined_if_cond_and_switch_scrut() {
        let if_prog = func(
            0,
            block(
                0,
                vec![Item::Region(Region {
                    id: RegionId(1),
                    kind: RegionKind::If {
                        cond: Value::Temp(TempId(9)),
                        then: vec![],
                        els: vec![],
                    },
                    span: span(),
                })],
            ),
        );
        expect_err(&if_prog, "use of undefined temp %9");
        let switch_prog = func(
            0,
            block(
                0,
                vec![Item::Region(switch_region(Value::Temp(TempId(9)), vec![]))],
            ),
        );
        expect_err(&switch_prog, "use of undefined temp %9");
    }

    #[test]
    fn rejects_self_use_before_def() {
        let prog = func(
            0,
            block(0, vec![ibin(0, Value::Temp(TempId(0)), Value::Const(1))]),
        );
        expect_err(&prog, "use of undefined temp %0");
    }

    #[test]
    fn rejects_temp_defined_in_then_used_in_else() {
        let if_region = Region {
            id: RegionId(1),
            kind: RegionKind::If {
                cond: Value::Const(1),
                then: vec![ibin(0, Value::Const(1), Value::Const(2))],
                els: vec![ibin(1, Value::Temp(TempId(0)), Value::Const(1))],
            },
            span: span(),
        };
        let prog = func(0, block(0, vec![Item::Region(if_region)]));
        expect_err(&prog, "temp %0 used outside the region that defines it");
    }

    #[test]
    fn rejects_ret_none_in_nonvoid_function() {
        let prog = func(0, block(0, vec![Item::Ret(None)]));
        expect_err(&prog, "ret without a value in a non-void function");
    }

    #[test]
    fn rejects_float_temp_in_int_ibin() {
        let prog = custom(
            vec![],
            i32_ret(),
            vec![Type::F64],
            8,
            block(
                0,
                vec![
                    load_local(0, 0, Type::F64),
                    ibin(1, Value::Temp(TempId(0)), Value::Const(1)),
                    Item::Ret(Some(Value::Temp(TempId(1)))),
                ],
            ),
        );
        expect_err(&prog, "ibin operand: temp %0 does not match i32");
    }

    #[test]
    fn rejects_icmp_void_ty() {
        let prog = func(
            0,
            block(
                0,
                vec![
                    inst(InstKind::ICmp {
                        dst: TempId(0),
                        pred: IPred::Eq,
                        lhs: Value::Const(1),
                        rhs: Value::Const(2),
                        ty: Type::Void,
                    }),
                    Item::Ret(Some(Value::Temp(TempId(0)))),
                ],
            ),
        );
        expect_err(&prog, "invalid integer operand type void");
    }

    #[test]
    fn rejects_store_fconst_to_i32_local() {
        let prog = func(
            1,
            block(
                0,
                vec![inst(InstKind::StoreLocal {
                    local: LocalId(0),
                    val: Value::FConst(1.5),
                    ty: Type::I32,
                    volatile: false,
                })],
            ),
        );
        expect_err(&prog, "stored value: float constant passed for i32");
    }

    #[test]
    #[ignore = "verifier gap: goto jumping over a def makes the later use non-dominating but is accepted; needs CFG dominance over the region tree, not sequential scopes (src/hir/verify.rs uses/scoped)"]
    fn gap_goto_skips_def() {
        let prog = func(
            0,
            block(
                0,
                vec![
                    Item::Goto(LabelId(0)),
                    ibin(0, Value::Const(1), Value::Const(2)),
                    Item::Label(LabelId(0)),
                    Item::Ret(Some(Value::Temp(TempId(0)))),
                ],
            ),
        );
        expect_err(&prog, "temp %0 used outside the region that defines it");
    }

    #[test]
    fn rejects_load_ty_mismatches_local_ty() {
        let prog = custom(
            vec![],
            i32_ret(),
            vec![Type::I64],
            8,
            block(
                0,
                vec![
                    load_local(0, 0, Type::I8),
                    Item::Ret(Some(Value::Temp(TempId(0)))),
                ],
            ),
        );
        expect_err(&prog, "load of local $0 has type i8 but local has type i64");
    }
}
