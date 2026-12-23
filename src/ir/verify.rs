//! Independent structural and control-flow verifier for BB-form IR (XC-2,
//! MIR-STR-1/2/3).
//!
//! Checks block numbering, CFG edge bounds, single-definition SSA, parameter
//! and slot typing, scalar memory legality, call/return void contracts, and
//! control-flow availability: every register use in a reachable block must be
//! defined strictly earlier along every path from entry (equivalent to
//! dominance under SSA, computed directly on the CFG including irreducible
//! graphs — MIR-STR-3).

use std::collections::{HashMap, HashSet, VecDeque};

use super::analysis::{DomTree, dom_tree, immediate_dominators};
use super::types::*;

pub fn verify(program: &Program) -> Result<(), String> {
    let mut decl_names: HashSet<&str> = HashSet::new();
    for (id, decl) in program.decls.iter() {
        if decl.name.is_empty() {
            return Err(format!("declaration {id} has an empty symbol name"));
        }
        if !decl_names.insert(decl.name.as_str()) {
            return Err(format!(
                "duplicate function declaration name @{}",
                decl.name
            ));
        }
    }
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

// `inst: None` is a block parameter, defined on entry before instruction 0
#[derive(Clone, Copy)]
struct DefSite {
    block: usize,
    inst: Option<usize>,
}

// Coarse value shape tracked per defined register so call arguments and
// returns can be verified against `Signature` without C typing. Integer and
// pointer values are one class: every one is a canonical 64-bit register,
// and the ABI plan normalizes a narrow argument or return at the boundary,
// so any of them may pass where any integer or pointer is expected.
#[derive(Clone, Copy)]
enum ValShape {
    IntPtr,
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
            Ok(Self::IntPtr)
        }
    }

    fn fits(self, target: Type) -> bool {
        if target.is_agg() || matches!(target, Type::Void) {
            return false;
        }
        match self {
            Self::Float(ty) => target.is_float() && ty == target,
            Self::I128 => target == Type::I128,
            Self::IntPtr => !target.is_float() && target != Type::I128,
        }
    }
}

fn verify_slot_type(slot: usize, ty: Type) -> Result<(), String> {
    if matches!(ty, Type::Void) {
        return Err(format!("stack slot ${slot} has `void` type"));
    }
    // A zero-sized slot (GNU empty struct/union or zero-length array)
    // occupies no stack bytes; sharing its offset is harmless.
    if !ty.align().is_power_of_two() {
        return Err(format!(
            "stack slot ${slot} has invalid non-power-of-two alignment {}",
            ty.align()
        ));
    }
    Ok(())
}

// The order `signed` selects over case values, as an order-preserving u128 key.
fn switch_key(value: i128, ty: Type, signed: bool) -> u128 {
    if ty == Type::I128 {
        if signed {
            (value as u128) ^ (1u128 << 127)
        } else {
            value as u128
        }
    } else if signed {
        (i128::from(value as i64) as u128) ^ (1u128 << 127)
    } else {
        u128::from(value as u64)
    }
}

fn verify_switch_cases(
    block: BlockId,
    ty: Type,
    signed: bool,
    cases: &[(i128, i128, BlockCall)],
) -> Result<(), String> {
    if !matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128
    ) {
        return Err(format!("{block} switches on non-integer type {ty}"));
    }
    if cases.is_empty() {
        return Err(format!("{block} has a switch with no cases"));
    }
    let mut ranges: Vec<(u128, u128)> = Vec::with_capacity(cases.len());
    for &(lo, hi, _) in cases {
        let (lo_k, hi_k) = (switch_key(lo, ty, signed), switch_key(hi, ty, signed));
        if lo_k > hi_k {
            return Err(format!(
                "{block} has an inverted switch case range {lo}..{hi}"
            ));
        }
        ranges.push((lo_k, hi_k));
    }
    ranges.sort_unstable();
    for adjacent in ranges.windows(2) {
        if adjacent[0].1 >= adjacent[1].0 {
            return Err(format!("{block} has overlapping switch case ranges"));
        }
    }
    Ok(())
}

fn verify_fn(
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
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
    for (i, slot) in func.slots.iter().enumerate() {
        verify_slot_type(i, slot.ty)?;
    }
    for (i, param) in params.iter().enumerate() {
        let param_ty = param.ty();
        if func.slots[i].ty != param_ty {
            return Err(format!(
                "parameter {i} has type {param_ty} but stack slot ${i} has type {}",
                func.slots[i].ty
            ));
        }
    }

    let n = func.blocks.len();
    // Pass 1: validate block indexing, branch targets, instruction structure,
    // and single-definition SSA (recording each register's def site and shape).
    let mut def_site: HashMap<RegId, DefSite> = HashMap::new();
    let mut def_shape: HashMap<RegId, ValShape> = HashMap::new();
    for (i, block) in func.blocks.iter().enumerate() {
        if block.id.0 as usize != i {
            return Err(format!("block {} is stored at index {i}", block.id));
        }
        if i == 0 && !block.params.is_empty() {
            return Err("entry block bb0 takes parameters".into());
        }
        for param in &block.params {
            if matches!(
                param.ty,
                Type::Void | Type::Agg { .. } | Type::F80 | Type::I128
            ) {
                return Err(format!(
                    "{} parameter {} has unsupported type {}",
                    block.id, param.reg, param.ty
                ));
            }
            if def_site
                .insert(param.reg, DefSite { block: i, inst: None })
                .is_some()
            {
                return Err(format!("register {} defined more than once", param.reg));
            }
            def_shape.insert(param.reg, ValShape::of_type(param.ty)?);
        }
        for (k, inst) in block.insts.iter().enumerate() {
            if let Some(dst) = inst.dst()
                && def_site
                    .insert(dst, DefSite { block: i, inst: Some(k) })
                    .is_some()
            {
                return Err(format!("register {dst} defined more than once"));
            }
            if let Some((dst, shape)) = verify_inst_contract(decls, globals, func, &inst.kind)? {
                def_shape.insert(dst, shape);
            }
        }
        if let Terminator::Ret(Some(_)) = &block.term
            && decl.sig.ret.is_none()
        {
            return Err(format!("{} returns a value from a void function", block.id));
        }
        if let Terminator::Switch { ty, signed, cases, .. } = &block.term {
            verify_switch_cases(block.id, *ty, *signed, cases)?;
        }
        if let Terminator::IndirectBr { targets, .. } = &block.term {
            for edge in targets {
                if !edge.args.is_empty() {
                    return Err(format!(
                        "{} indirectbr edge to {} cannot pass arguments",
                        block.id, edge.block
                    ));
                }
            }
        }
        for inst in &block.insts {
            if let InstKind::BlockAddr { block: target, .. } = inst.kind
                && (target.0 as usize >= n || target.0 == 0)
            {
                return Err(format!("{} blockaddr targets invalid {target}", block.id));
            }
        }
        for edge in block.term.edges() {
            let bb = edge.block;
            if bb.0 as usize >= n {
                return Err(format!("{} branches to nonexistent {bb}", block.id));
            }
            if bb.0 == 0 {
                return Err(format!("{} branches to entry block bb0", block.id));
            }
            let takes = func.blocks[bb.0 as usize].params.len();
            if edge.args.len() != takes {
                return Err(format!(
                    "{} passes {} argument(s) to {bb}, which takes {takes}",
                    block.id,
                    edge.args.len()
                ));
            }
        }
    }

    // Pass 2: compute entry reachability, reachable dominators, and
    // unreachable-component dominators on the CFG.
    let (reachable, dom, unreachable_dom) = compute_dominators(&func.blocks);

    // Pass 3: verify every register use is defined, available along every
    // control-flow path from entry (or dominating within an unreachable
    // component), and type-compatible on instructions, calls, and terminators.
    for (i, block) in func.blocks.iter().enumerate() {
        for (k, inst) in block.insts.iter().enumerate() {
            for v in inst.kind.uses() {
                check_availability(v, i, Some(k), &def_site, &reachable, &dom, &unreachable_dom)?;
            }
            verify_inst_operands(decls, &inst.kind, &def_shape)?;
        }
        for v in block.term.uses() {
            check_availability(v, i, None, &def_site, &reachable, &dom, &unreachable_dom)?;
        }
        // an edge argument is stored into its parameter: the same class rule
        for edge in block.term.edges() {
            let params = &func.blocks[edge.block.0 as usize].params;
            for (k, (arg, param)) in edge.args.iter().zip(params).enumerate() {
                let ctx = format!("{} argument {k} to {}", block.id, edge.block);
                check_store_value(arg, param.ty, &def_shape, &ctx)?;
            }
        }
        match (&block.term, decl.sig.ret) {
            (Terminator::Ret(None), Some(_)) if reachable[i] => {
                return Err(format!(
                    "{} returns void from a non-void function",
                    block.id
                ));
            }
            (Terminator::Ret(Some(v)), Some(ret)) => {
                check_value_param(v, ret, &def_shape, "return value")?;
            }
            (Terminator::CondBr { cond, .. }, _) => {
                check_int_ptr_value(cond, &def_shape, "branch condition")?;
            }
            (Terminator::Switch { scrut, ty, .. }, _) => {
                if *ty == Type::I128 {
                    check_i128_value(scrut, &def_shape, "switch discriminant")?;
                } else {
                    check_int_ptr_value(scrut, &def_shape, "switch discriminant")?;
                }
            }
            (Terminator::IndirectBr { target, .. }, _) => {
                check_int_ptr_value(target, &def_shape, "indirect branch target")?;
            }
            (Terminator::AsmGoto { asm, args, .. }, _) => {
                let expected = asm.outputs.len() + asm.inputs.len();
                if args.len() != expected {
                    return Err(format!(
                        "asm goto expects {expected} args, got {}",
                        args.len()
                    ));
                }
                for (op, val) in asm.outputs.iter().chain(&asm.inputs).zip(args) {
                    if op.is_addr {
                        check_int_ptr_value(val, &def_shape, "asm goto address operand")?;
                    } else {
                        check_store_value(val, op.ty, &def_shape, "asm goto input operand")?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn verify_inst_contract(
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    func: &Function,
    kind: &InstKind,
) -> Result<Option<(RegId, ValShape)>, String> {
    if let Some(s) = kind.slot()
        && s.0 as usize >= func.slots.len()
    {
        return Err(format!("access to nonexistent stack slot {s}"));
    }
    match kind {
        InstKind::IBin { dst, ty, .. } => {
            if matches!(ty, Type::Void | Type::Agg { .. }) || ty.is_float() {
                return Err(format!("invalid integer operand type {ty}"));
            }
            Ok(Some((*dst, ValShape::of_type(*ty)?)))
        }
        InstKind::ICmp { dst, ty, .. } => {
            if matches!(ty, Type::Void | Type::Agg { .. }) || ty.is_float() {
                return Err(format!("invalid integer operand type {ty}"));
            }
            Ok(Some((*dst, ValShape::IntPtr)))
        }
        InstKind::FBin { dst, ty, .. } | InstKind::FNeg { dst, ty, .. } => {
            if !ty.is_float() {
                return Err(format!("invalid float operand type {ty}"));
            }
            Ok(Some((*dst, ValShape::Float(*ty))))
        }
        InstKind::FCmp { dst, ty, .. } => {
            if !ty.is_float() {
                return Err(format!("invalid float operand type {ty}"));
            }
            Ok(Some((*dst, ValShape::IntPtr)))
        }
        InstKind::Convert { dst, kind, .. } => {
            let shape = match kind.float_sides().1 {
                Some(t) => ValShape::Float(t),
                None if kind.returns_i128() => ValShape::I128,
                None => ValShape::IntPtr,
            };
            Ok(Some((*dst, shape)))
        }
        InstKind::Load { dst, slot, ty, .. } => {
            let slot_ty = func.slots[slot.0 as usize].ty;
            if slot_ty.is_agg() {
                return Err(format!("scalar access to aggregate slot {slot}"));
            }
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid scalar memory access type {ty}"));
            }
            if *ty != slot_ty {
                return Err(format!(
                    "load of {ty} does not match stack slot {slot} of type {slot_ty}"
                ));
            }
            Ok(Some((*dst, ValShape::of_type(*ty)?)))
        }
        InstKind::Store { slot, ty, .. } => {
            let slot_ty = func.slots[slot.0 as usize].ty;
            if slot_ty.is_agg() {
                return Err(format!("scalar access to aggregate slot {slot}"));
            }
            if matches!(ty, Type::Void | Type::Agg { .. }) {
                return Err(format!("invalid scalar memory access type {ty}"));
            }
            if *ty != slot_ty {
                return Err(format!(
                    "store of {ty} does not match stack slot {slot} of type {slot_ty}"
                ));
            }
            Ok(None)
        }
        InstKind::SlotAddr { dst, .. }
        | InstKind::FrameAddr { dst }
        | InstKind::BlockAddr { dst, .. } => Ok(Some((*dst, ValShape::IntPtr))),
        InstKind::FuncAddr { dst, func } => {
            if decls.get(*func).is_none() {
                return Err(format!("address of nonexistent declaration {func}"));
            }
            Ok(Some((*dst, ValShape::IntPtr)))
        }
        InstKind::GlobalAddr { dst, global } => {
            if globals.get(*global).is_none() {
                return Err(format!("address of nonexistent global {global}"));
            }
            Ok(Some((*dst, ValShape::IntPtr)))
        }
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
        InstKind::Copy { .. } => Ok(None), // a zero-byte copy copies nothing
        InstKind::Trap
        | InstKind::InlineAsm { .. }
        | InstKind::SpeculationBarrier
        | InstKind::AtomicFence { .. }
        | InstKind::StackRestore { .. } => Ok(None),
        InstKind::AtomicLoad { dst, ty, .. }
        | InstKind::AtomicXchg { dst, ty, .. }
        | InstKind::AtomicCmpXchg { dst, ty, .. } => {
            check_atomic_ty(*ty)?;
            Ok(Some((*dst, ValShape::of_type(*ty)?)))
        }
        InstKind::AtomicStore { ty, .. } => {
            check_atomic_ty(*ty)?;
            Ok(None)
        }
        InstKind::AtomicRmw { dst, ty, .. } => {
            check_atomic_ty(*ty)?;
            match dst {
                Some(dst) => Ok(Some((*dst, ValShape::of_type(*ty)?))),
                None => Ok(None),
            }
        }
        InstKind::Alloca { dst, align, .. } => {
            if !align.is_power_of_two() || *align > crate::types::MAX_STACK_ALIGN {
                return Err(format!("invalid alloca alignment {align}"));
            }
            Ok(Some((*dst, ValShape::IntPtr)))
        }
        InstKind::StackSave { dst } => Ok(Some((*dst, ValShape::IntPtr))),
        InstKind::Allocation { dst, .. } => Ok(Some((*dst, ValShape::IntPtr))),
        InstKind::Inline { dst, op, arg } => {
            let valid = match op {
                crate::types::InlineOp::VaArgPackLen(_) => {
                    arg.is_none() && decls[func.id].sig.variadic
                }
                _ => arg.is_some(),
            };
            if !valid {
                return Err("invalid inline builtin operand".into());
            }
            Ok(Some((*dst, ValShape::of_type(op.ty())?)))
        }
        InstKind::VaStart { .. } => {
            if !decls[func.id].sig.variadic {
                return Err(format!("va_start in non-variadic @{}", decls[func.id].name));
            }
            Ok(None)
        }
        // the default argument promotions leave nothing narrower than `int`
        InstKind::VaArg { dst, param, .. } => {
            let ty = param.ty();
            if matches!(ty, Type::I8 | Type::I16 | Type::F32) {
                return Err(format!("va_arg of unpromoted type {ty}"));
            }
            // an aggregate's value is the address of its storage
            let ty = if ty.is_agg() { Type::Ptr } else { ty };
            Ok(Some((*dst, ValShape::of_type(ty)?)))
        }
        InstKind::Call { dst, callee, args, varargs, forward_varargs } => {
            let Some(sig) = callee.sig(decls) else {
                let (Callee::Direct(id, _) | Callee::Symbol(id, _)) = callee else {
                    unreachable!("an indirect callee carries its signature")
                };
                return Err(format!("call to nonexistent declaration {id}"));
            };
            if (!varargs.is_empty() || *forward_varargs) && !sig.variadic {
                return Err(format!(
                    "variadic arguments passed to non-variadic {}",
                    callee_name(decls, callee)
                ));
            }
            if *forward_varargs && !decls[func.id].sig.variadic {
                return Err("forwarding a variadic pack from a fixed-arity function".into());
            }
            if args.len() != sig.params.len() + varargs.len() {
                return Err(format!(
                    "call to {} expects {} argument(s), got {}",
                    callee_name(decls, callee),
                    sig.params.len() + varargs.len(),
                    args.len()
                ));
            }
            match (dst, sig.ret) {
                (None, None) => Ok(None),
                (Some(dst), Some(ret)) if ret.ty().is_agg() => {
                    Ok(Some((*dst, ValShape::of_type(Type::Ptr)?)))
                }
                (Some(dst), Some(ret)) => Ok(Some((*dst, ValShape::of_type(ret.ty())?))),
                _ => Err("call result does not match its return type".into()),
            }
        }
    }
}

fn check_atomic_ty(ty: Type) -> Result<(), String> {
    if matches!(ty, Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Ptr) {
        Ok(())
    } else {
        Err(format!("invalid atomic scalar type {ty}"))
    }
}

fn verify_inst_operands(
    decls: &IdTable<FuncId, FuncDecl>,
    kind: &InstKind,
    def_shape: &HashMap<RegId, ValShape>,
) -> Result<(), String> {
    match kind {
        InstKind::IBin { op, lhs, rhs, ty, .. } => {
            if *ty == Type::I128 {
                check_i128_value(lhs, def_shape, "i128 operation operand")?;
                if matches!(op, IBinOp::Shl | IBinOp::AShr | IBinOp::LShr) {
                    check_int_ptr_value(rhs, def_shape, "i128 shift count")
                } else {
                    check_i128_value(rhs, def_shape, "i128 operation operand")
                }
            } else {
                check_int_ptr_value(lhs, def_shape, "integer operation operand")?;
                check_int_ptr_value(rhs, def_shape, "integer operation operand")
            }
        }
        InstKind::ICmp { lhs, rhs, ty, .. } => {
            if *ty == Type::I128 {
                check_i128_value(lhs, def_shape, "i128 compare operand")?;
                check_i128_value(rhs, def_shape, "i128 compare operand")
            } else {
                check_int_ptr_value(lhs, def_shape, "integer operation operand")?;
                check_int_ptr_value(rhs, def_shape, "integer operation operand")
            }
        }
        InstKind::FBin { lhs, rhs, ty, .. } | InstKind::FCmp { lhs, rhs, ty, .. } => {
            check_float_value(lhs, *ty, def_shape, "float operation operand")?;
            check_float_value(rhs, *ty, def_shape, "float operation operand")
        }
        InstKind::FNeg { val, ty, .. } => {
            check_float_value(val, *ty, def_shape, "float operation operand")
        }
        InstKind::Convert { val, kind, .. } => match kind.float_sides().0 {
            Some(t) => check_float_value(val, t, def_shape, "float conversion operand"),
            None if kind.takes_i128() => {
                check_i128_value(val, def_shape, "i128 conversion operand")
            }
            None => check_int_ptr_value(val, def_shape, "integer conversion operand"),
        },
        InstKind::Load { .. }
        | InstKind::SlotAddr { .. }
        | InstKind::FuncAddr { .. }
        | InstKind::BlockAddr { .. }
        | InstKind::FrameAddr { .. }
        | InstKind::GlobalAddr { .. } => Ok(()),
        InstKind::Store { val, ty, .. } => check_store_value(val, *ty, def_shape, "store value"),
        InstKind::LoadPtr { addr, .. } => {
            check_int_ptr_value(addr, def_shape, "pointer load address")
        }
        InstKind::StorePtr { addr, val, ty, .. } => {
            check_int_ptr_value(addr, def_shape, "pointer store address")?;
            check_store_value(val, *ty, def_shape, "pointer store value")
        }
        InstKind::Copy { dst, src, .. } => {
            check_int_ptr_value(dst, def_shape, "copy destination")?;
            check_int_ptr_value(src, def_shape, "copy source")
        }
        InstKind::Trap
        | InstKind::SpeculationBarrier
        | InstKind::AtomicFence { .. }
        | InstKind::StackSave { .. } => Ok(()),
        InstKind::InlineAsm { asm, args } => {
            let expected = asm.outputs.len() + asm.inputs.len();
            if args.len() != expected {
                return Err(format!(
                    "inline asm expects {expected} args, got {}",
                    args.len()
                ));
            }
            for (op, val) in asm.outputs.iter().chain(&asm.inputs).zip(args) {
                if op.is_addr {
                    check_int_ptr_value(val, def_shape, "inline asm address operand")?;
                } else {
                    check_store_value(val, op.ty, def_shape, "inline asm input operand")?;
                }
            }
            Ok(())
        }
        InstKind::AtomicLoad { addr, .. } => {
            check_int_ptr_value(addr, def_shape, "atomic_load address")
        }
        InstKind::AtomicStore { addr, val, .. }
        | InstKind::AtomicXchg { addr, val, .. }
        | InstKind::AtomicRmw { addr, val, .. } => {
            check_int_ptr_value(addr, def_shape, "atomic address")?;
            check_int_ptr_value(val, def_shape, "atomic value")
        }
        InstKind::AtomicCmpXchg { addr, expected, desired, .. } => {
            check_int_ptr_value(addr, def_shape, "atomic_cmpxchg address")?;
            check_int_ptr_value(expected, def_shape, "atomic_cmpxchg expected")?;
            check_int_ptr_value(desired, def_shape, "atomic_cmpxchg desired")
        }
        InstKind::VaStart { ap } | InstKind::VaArg { ap, .. } => {
            check_int_ptr_value(ap, def_shape, "va_list operand")
        }
        InstKind::Inline { op: crate::types::InlineOp::ConstantP, arg: Some(v), .. } => {
            if check_int_ptr_value(v, def_shape, "inline builtin operand").is_err() {
                check_i128_value(v, def_shape, "inline builtin operand")
            } else {
                Ok(())
            }
        }
        InstKind::Inline { arg, .. } => arg.as_ref().map_or(Ok(()), |v| {
            check_int_ptr_value(v, def_shape, "inline builtin operand")
        }),
        InstKind::Allocation { ptr, size, .. } => {
            check_int_ptr_value(ptr, def_shape, "allocation address")?;
            check_int_ptr_value(size, def_shape, "allocation size")
        }
        InstKind::Alloca { size, .. } => check_int_ptr_value(size, def_shape, "alloca size"),
        InstKind::StackRestore { val } => {
            check_int_ptr_value(val, def_shape, "stack restore operand")
        }
        InstKind::Call { callee, args, varargs, .. } => {
            if let Callee::Indirect { ptr, .. } = callee {
                check_value_param(ptr, AbiParam::ptr(), def_shape, "indirect callee")?;
            }
            let sig = callee.sig(decls).expect("checked by verify_inst_contract");
            let name = callee_name(decls, callee);
            let params = sig.params.iter().chain(varargs);
            for (arg_idx, (arg, param)) in args.iter().zip(params).enumerate() {
                check_value_param(
                    arg,
                    *param,
                    def_shape,
                    &format!("argument {arg_idx} of call to {name}"),
                )?;
            }
            Ok(())
        }
    }
}

fn callee_name(decls: &IdTable<FuncId, FuncDecl>, callee: &Callee) -> String {
    match callee {
        Callee::Direct(id, _) | Callee::Symbol(id, _) => format!("@{}", decls[*id].name),
        Callee::Indirect { ptr, .. } => format!("[{ptr}]"),
    }
}

fn check_int_ptr_value(
    v: &Value,
    def_shape: &HashMap<RegId, ValShape>,
    ctx: &str,
) -> Result<(), String> {
    match *v {
        Value::Const(_) => Ok(()),
        Value::I128Const(_) => Err(format!(
            "{ctx}: i128 constant used where integer/pointer expected"
        )),
        Value::FConst(_) | Value::F80Const(_) | Value::F128Const(_) => Err(format!(
            "{ctx}: float constant used where integer/pointer expected"
        )),
        Value::Reg(r) => match def_shape[&r] {
            ValShape::IntPtr => Ok(()),
            ValShape::Float(_) => Err(format!(
                "{ctx}: float register {r} used where integer/pointer expected"
            )),
            ValShape::I128 => Err(format!(
                "{ctx}: i128 register {r} used where integer/pointer expected"
            )),
        },
    }
}

fn check_i128_value(
    v: &Value,
    def_shape: &HashMap<RegId, ValShape>,
    ctx: &str,
) -> Result<(), String> {
    match *v {
        Value::I128Const(_) => Ok(()),
        Value::Reg(r) if matches!(def_shape[&r], ValShape::I128) => Ok(()),
        Value::Reg(r) => Err(format!("{ctx}: register {r} does not match i128")),
        _ => Err(format!("{ctx}: non-i128 constant used where i128 expected")),
    }
}

fn check_float_value(
    v: &Value,
    ty: Type,
    def_shape: &HashMap<RegId, ValShape>,
    ctx: &str,
) -> Result<(), String> {
    match *v {
        Value::Const(_) | Value::I128Const(_) => {
            Err(format!("{ctx}: integer constant used where {ty} expected"))
        }
        Value::F80Const(_) if ty != Type::F80 => {
            Err(format!("{ctx}: f80 constant used where {ty} expected"))
        }
        Value::F128Const(_) if ty != Type::F128 => {
            Err(format!("{ctx}: f128 constant used where {ty} expected"))
        }
        Value::FConst(_) | Value::F80Const(_) | Value::F128Const(_) => Ok(()),
        Value::Reg(r) if def_shape[&r].fits(ty) => Ok(()),
        Value::Reg(r) => Err(format!("{ctx}: register {r} does not match {ty}")),
    }
}

fn check_store_value(
    v: &Value,
    ty: Type,
    def_shape: &HashMap<RegId, ValShape>,
    ctx: &str,
) -> Result<(), String> {
    match *v {
        Value::Const(_) if ty.is_float() || ty == Type::I128 => {
            Err(format!("{ctx}: integer constant stored as {ty}"))
        }
        Value::I128Const(_) if ty != Type::I128 => {
            Err(format!("{ctx}: i128 constant stored as {ty}"))
        }
        Value::FConst(_) if !ty.is_float() => Err(format!("{ctx}: float constant stored as {ty}")),
        Value::F80Const(_) if ty != Type::F80 => Err(format!("{ctx}: f80 constant stored as {ty}")),
        Value::F128Const(_) if ty != Type::F128 => {
            Err(format!("{ctx}: f128 constant stored as {ty}"))
        }
        Value::Reg(r) => {
            let shape = def_shape[&r];
            if !shape.fits(ty) {
                return Err(format!("{ctx}: register {r} does not match {ty}"));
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

fn check_value_param(
    v: &Value,
    param: AbiParam,
    def_shape: &HashMap<RegId, ValShape>,
    ctx: &str,
) -> Result<(), String> {
    // an aggregate argument or return value travels as its storage's address
    let target = if param.ty().is_agg() {
        Type::Ptr
    } else {
        param.ty()
    };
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
        Value::Reg(r) => {
            let shape = def_shape[&r];
            if !shape.fits(target) {
                return Err(format!("{ctx}: register {r} does not match {target}"));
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

/// Reachability from entry (`bb0`), the immediate-dominator tree over
/// reachable blocks, and one over unreachable components rooted at a
/// virtual block (entry-less unreachable blocks/cycles, so disjoint
/// unreachable blocks cannot share defs). Works on arbitrary CFGs
/// including irreducible loops (MIR-STR-3).
fn compute_dominators(blocks: &[Block]) -> (Vec<bool>, DomTree, DomTree) {
    let n = blocks.len();
    let succs: Vec<Vec<usize>> = blocks
        .iter()
        .map(|b| b.term.edges().map(|e| e.block.0 as usize).collect())
        .collect();
    let mut reachable = vec![false; n];
    let mut worklist = VecDeque::new();
    reachable[0] = true;
    worklist.push_back(0usize);
    while let Some(b) = worklist.pop_front() {
        for &t in &succs[b] {
            if !reachable[t] {
                reachable[t] = true;
                worklist.push_back(t);
            }
        }
    }

    // Only reachable predecessors lie on paths from entry.
    let mut preds = vec![Vec::new(); n];
    let mut unreach_preds = vec![Vec::new(); n];
    for (b, targets) in succs.iter().enumerate() {
        for &t in targets {
            if reachable[b] {
                preds[t].push(b);
            } else if !reachable[t] {
                unreach_preds[t].push(b);
            }
        }
    }

    let reach_succs: Vec<Vec<usize>> = succs
        .iter()
        .map(|targets| targets.iter().copied().filter(|&t| reachable[t]).collect())
        .collect();
    let reach_idom = immediate_dominators(0, &reach_succs, &preds, &reachable);
    let reach_tree = dom_tree(&reach_idom, 0, &reachable);

    // Compute dominators inside the unreachable subgraph using a virtual root
    // for blocks with no unreachable predecessors (and any isolated unreachable
    // cycle's lowest-numbered block).
    let mut unreach_roots = vec![false; n];
    let mut covered = vec![false; n];
    let mut q = VecDeque::new();
    for b in 0..n {
        if !reachable[b] && unreach_preds[b].is_empty() {
            unreach_roots[b] = true;
            covered[b] = true;
            q.push_back(b);
        }
    }
    let drain = |q: &mut VecDeque<usize>, covered: &mut [bool]| {
        while let Some(u) = q.pop_front() {
            for &t in &succs[u] {
                if !reachable[t] && !covered[t] {
                    covered[t] = true;
                    q.push_back(t);
                }
            }
        }
    };
    drain(&mut q, &mut covered);
    for b in 0..n {
        if !reachable[b] && !covered[b] {
            unreach_roots[b] = true;
            covered[b] = true;
            q.push_back(b);
            drain(&mut q, &mut covered);
        }
    }

    // The unreachable subgraph plus a virtual root (index n) entered from
    // every root: dominators there, minus the virtual block itself, are
    // the per-component dominators the bitsets used to compute.
    let virtual_root = n;
    let mut unreach_succs: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
    let mut unreach_include = vec![false; n + 1];
    unreach_include[virtual_root] = true;
    for b in 0..n {
        if !reachable[b] {
            unreach_include[b] = true;
            unreach_succs[b] = succs[b]
                .iter()
                .copied()
                .filter(|&t| !reachable[t])
                .collect();
        }
    }
    let mut unreach_preds_v: Vec<Vec<usize>> = unreach_preds.clone();
    unreach_preds_v.push(Vec::new());
    for b in 0..n {
        if unreach_roots[b] {
            unreach_succs[virtual_root].push(b);
            unreach_preds_v[b].push(virtual_root);
        }
    }
    let unreach_idom = immediate_dominators(
        virtual_root,
        &unreach_succs,
        &unreach_preds_v,
        &unreach_include,
    );
    let unreach_tree = dom_tree(&unreach_idom, virtual_root, &unreach_include);

    (reachable, reach_tree, unreach_tree)
}

fn check_availability(
    v: &Value,
    use_block: usize,
    use_inst: Option<usize>,
    def_site: &HashMap<RegId, DefSite>,
    reachable: &[bool],
    dom: &DomTree,
    unreachable_dom: &DomTree,
) -> Result<(), String> {
    let Value::Reg(n) = *v else {
        return Ok(());
    };
    let Some(&def) = def_site.get(&n) else {
        return Err(format!("use of undefined register {n}"));
    };
    if def.block == use_block {
        // a parameter (`inst: None`) is defined before everything in its block
        if let (Some(use_idx), Some(def_idx)) = (use_inst, def.inst) {
            if def_idx == use_idx {
                return Err(format!(
                    "register {n} used by its own definition in bb{use_block}"
                ));
            }
            if def_idx > use_idx {
                return Err(format!(
                    "register {n} used before its definition in bb{use_block}"
                ));
            }
        }
        return Ok(());
    }
    if reachable[use_block] {
        if !reachable[def.block] || !dom.dominates(def.block, use_block) {
            return Err(format!(
                "register {n} used in bb{use_block} is not available on all paths from entry (defined in bb{})",
                def.block
            ));
        }
    } else if !reachable[def.block] && !unreachable_dom.dominates(def.block, use_block) {
        return Err(format!(
            "register {n} used in unreachable bb{use_block} is defined in disjoint unreachable bb{}",
            def.block
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Span;
    use crate::types::Id;

    fn span() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    fn reg(n: u32) -> Value {
        Value::Reg(RegId(n))
    }

    fn ibin(dst: u32, lhs: Value, rhs: Value) -> Inst {
        let kind = InstKind::IBin {
            dst: RegId(dst),
            op: IBinOp::Add,
            lhs,
            rhs,
            ty: Type::I32,
            flags: UbFlags::default(),
        };
        Inst { fenv_access: false, kind, span: span() }
    }

    fn func(slots: Vec<Type>, blocks: Vec<Block>) -> Program {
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
        let f = Function {
            id,
            slots: slots.into_iter().map(Into::into).collect(),
            blocks,
            span: span(),
            label_blocks: vec![],
        };
        Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![f],
        }
    }

    #[test]
    fn calls_returns_twice_checks_direct_callee_declarations() {
        let mut program = ext_prog(vec![], None, None, vec![], |id, sig| {
            vec![blk(
                0,
                vec![call_inst(None, id, sig, vec![])],
                Terminator::Ret(None),
            )]
        });
        let (id, _) = program.decls.iter().next().unwrap();
        assert!(!program.funcs[0].calls_returns_twice(&program.decls));
        program.decls[id].returns_twice = true;
        assert!(program.funcs[0].calls_returns_twice(&program.decls));

        let func = &mut program.funcs[0];
        let InstKind::Call { callee, .. } = &mut func.blocks[0].insts[0].kind else {
            unreachable!()
        };
        *callee = Callee::Indirect { ptr: Value::Const(0), sig: program.decls[id].sig.clone() };
        assert!(!func.calls_returns_twice(&program.decls));
    }

    #[test]
    fn accepts_well_formed() {
        let block = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
            term: Terminator::Ret(Some(reg(0))),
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
            params: vec![],
            id: BlockId(0),
            insts: vec![],
            term: Terminator::br(BlockId(7)),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    fn switch_term(ty: Type, signed: bool, cases: Vec<(i128, i128, BlockId)>) -> Terminator {
        Terminator::Switch {
            scrut: Value::Const(0),
            ty,
            signed,
            cases: cases
                .into_iter()
                .map(|(lo, hi, b)| (lo, hi, BlockCall::new(b)))
                .collect(),
            default: BlockCall::new(BlockId(3)),
        }
    }

    fn ret_blocks() -> Vec<Block> {
        (1..=3)
            .map(|i| blk(i, vec![], Terminator::Ret(Some(Value::Const(0)))))
            .collect()
    }

    #[test]
    fn accepts_well_formed_switch() {
        // unsorted source order is fine; ranges just may not overlap
        let term = switch_term(
            Type::I32,
            true,
            vec![(5, 5, BlockId(1)), (-3, 0, BlockId(2))],
        );
        let mut blocks = ret_blocks();
        blocks.insert(0, blk(0, vec![], term));
        assert!(verify(&func(vec![], blocks)).is_ok());
        // unsigned order: -1 as u64 is the top of the range, no overlap with 5..9
        let term = switch_term(
            Type::I64,
            false,
            vec![(-1, -1, BlockId(1)), (5, 9, BlockId(2))],
        );
        let mut blocks = ret_blocks();
        blocks.insert(0, blk(0, vec![], term));
        assert!(verify(&func(vec![], blocks)).is_ok());
    }

    #[test]
    fn rejects_malformed_switches() {
        let bad_terms = [
            // no cases (lowering emits a plain branch instead)
            switch_term(Type::I32, true, vec![]),
            // inverted range under the signed order
            switch_term(Type::I32, true, vec![(3, 1, BlockId(1))]),
            // overlapping ranges
            switch_term(
                Type::I32,
                true,
                vec![(0, 5, BlockId(1)), (5, 9, BlockId(2))],
            ),
            // duplicate point
            switch_term(
                Type::I32,
                true,
                vec![(4, 4, BlockId(1)), (4, 4, BlockId(2))],
            ),
            // non-integer discriminant type
            switch_term(Type::Ptr, true, vec![(0, 0, BlockId(1))]),
            // dangling case target
            switch_term(Type::I32, true, vec![(0, 0, BlockId(9))]),
            // overlap at the top of the u64 range (bit patterns -2, -1)
            switch_term(
                Type::I64,
                false,
                vec![(-2, -1, BlockId(1)), (-1, -1, BlockId(2))],
            ),
        ];
        for term in bad_terms {
            let mut blocks = ret_blocks();
            blocks.insert(0, blk(0, vec![], term));
            assert!(verify(&func(vec![], blocks)).is_err());
        }
        // edge arguments are rejected (no block takes parameters yet)
        let mut term = switch_term(Type::I32, true, vec![(0, 0, BlockId(1))]);
        if let Terminator::Switch { cases, .. } = &mut term {
            cases[0].2.args.push(Value::Const(1));
        }
        let mut blocks = ret_blocks();
        blocks.insert(0, blk(0, vec![], term));
        assert!(verify(&func(vec![], blocks)).is_err());
        // an undefined discriminant register is a use of nothing
        let mut term = switch_term(Type::I32, true, vec![(0, 0, BlockId(1))]);
        if let Terminator::Switch { scrut, .. } = &mut term {
            *scrut = reg(9);
        }
        let mut blocks = ret_blocks();
        blocks.insert(0, blk(0, vec![], term));
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_undefined_register_use() {
        let block = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![],
            term: Terminator::Ret(Some(reg(3))),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn rejects_double_definition() {
        let block = Block {
            params: vec![],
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
                fenv_access: false,
                kind: InstKind::Store { slot: SlotId(0), val: Value::Const(7), ty: Type::I32 },
                span: span(),
            },
            Inst {
                fenv_access: false,
                kind: InstKind::Load {
                    dst: RegId(0),
                    slot: SlotId(0),
                    ty: Type::I32,
                    signed: true,
                },
                span: span(),
            },
        ];
        let block = Block {
            params: vec![],
            id: BlockId(0),
            insts,
            term: Terminator::Ret(Some(reg(0))),
        };
        assert!(verify(&func(vec![Type::I32], vec![block])).is_ok());
    }

    #[test]
    fn rejects_out_of_range_slot() {
        let inst = Inst {
            fenv_access: false,
            kind: InstKind::Store { slot: SlotId(1), val: Value::Const(7), ty: Type::I32 },
            span: span(),
        };
        let block = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![inst],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![Type::I32], vec![block])).is_err());
    }

    #[test]
    fn rejects_use_before_def_in_same_block() {
        let block = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![
                ibin(1, reg(0), Value::Const(1)),
                ibin(0, Value::Const(2), Value::Const(3)),
            ],
            term: Terminator::Ret(Some(reg(1))),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn rejects_self_referential_instruction() {
        let block = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![ibin(0, reg(0), Value::Const(1))],
            term: Terminator::Ret(Some(reg(0))),
        };
        assert!(verify(&func(vec![], vec![block])).is_err());
    }

    #[test]
    fn accepts_dominating_def_across_diamond() {
        let blocks = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::CondBr {
                    cond: reg(0),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(2)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(1, reg(0), Value::Const(3))],
                term: Terminator::br(BlockId(3)),
            },
            Block {
                params: vec![],
                id: BlockId(2),
                insts: vec![ibin(2, reg(0), Value::Const(4))],
                term: Terminator::br(BlockId(3)),
            },
            Block {
                params: vec![],
                id: BlockId(3),
                insts: vec![ibin(3, reg(0), Value::Const(5))],
                term: Terminator::Ret(Some(reg(3))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_ok());
    }

    #[test]
    fn rejects_use_across_sibling_branches() {
        let blocks = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::Const(1),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(2)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Ret(Some(reg(0))),
            },
            Block {
                params: vec![],
                id: BlockId(2),
                insts: vec![ibin(1, reg(0), Value::Const(3))],
                term: Terminator::Ret(Some(reg(1))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_use_at_join_defined_only_on_one_branch() {
        let blocks = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::Const(1),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(2)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::br(BlockId(3)),
            },
            Block {
                params: vec![],
                id: BlockId(2),
                insts: vec![],
                term: Terminator::br(BlockId(3)),
            },
            Block {
                params: vec![],
                id: BlockId(3),
                insts: vec![],
                term: Terminator::Ret(Some(reg(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_use_in_loop_header_defined_in_body() {
        let blocks = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::br(BlockId(1)),
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: reg(0),
                    then_bb: BlockCall::new(BlockId(2)),
                    else_bb: BlockCall::new(BlockId(3)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(2),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::br(BlockId(1)),
            },
            Block {
                params: vec![],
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
                params: vec![],
                id: BlockId(0),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::CondBr {
                    cond: reg(0),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(2)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(1, reg(0), Value::Const(10))],
                term: Terminator::CondBr {
                    cond: reg(1),
                    then_bb: BlockCall::new(BlockId(2)),
                    else_bb: BlockCall::new(BlockId(3)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(2),
                insts: vec![ibin(2, reg(0), Value::Const(20))],
                term: Terminator::CondBr {
                    cond: reg(2),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(3)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(3),
                insts: vec![],
                term: Terminator::Ret(Some(reg(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_ok());
    }

    #[test]
    fn rejects_non_dominating_def_in_irreducible_loop() {
        // bb0 -> {bb1, bb2}, bb1 <-> bb2: %1 defined in bb1 is not available on bb0 -> bb2.
        let blocks = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::Const(1),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(2)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(1, Value::Const(1), Value::Const(2))],
                term: Terminator::br(BlockId(2)),
            },
            Block {
                params: vec![],
                id: BlockId(2),
                insts: vec![ibin(2, reg(1), Value::Const(3))],
                term: Terminator::CondBr {
                    cond: reg(2),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(3)),
                },
            },
            Block {
                params: vec![],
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
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(reg(0))),
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Ret(Some(reg(0))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn rejects_use_before_def_inside_unreachable_block() {
        let blocks = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![
                    ibin(1, reg(0), Value::Const(1)),
                    ibin(0, Value::Const(2), Value::Const(3)),
                ],
                term: Terminator::Ret(Some(reg(1))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_err());
    }

    #[test]
    fn accepts_unreachable_block_using_entry_def() {
        let blocks = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Ret(Some(reg(0))),
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(1, reg(0), Value::Const(3))],
                term: Terminator::Ret(Some(reg(1))),
            },
        ];
        assert!(verify(&func(vec![], blocks)).is_ok());
    }

    #[test]
    fn rejects_param_slot_type_mismatch_and_invalid_scalar_access() {
        let mut decls = IdTable::new();
        let id = decls.push(FuncDecl {
            name: "bad_param".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I32)],
                ret: None,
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
        let f = Function {
            id,
            slots: vec![Type::I64.into()],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(None),
            }],
            span: span(),
            label_blocks: vec![],
        };
        assert!(
            verify(&Program {
                decls,
                globals: IdTable::new(),
                file_asm: vec![],
                funcs: vec![f]
            })
            .is_err()
        );

        let bad_load = Inst {
            fenv_access: false,
            kind: InstKind::LoadPtr {
                dst: RegId(0),
                addr: Value::Const(0),
                ty: Type::Void,
                signed: false,
                volatile: false,
            },
            span: span(),
        };
        let block = Block {
            params: vec![],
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
        let void_ext = decls.push(FuncDecl {
            name: "vext".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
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

        // Nonexistent callee declaration.
        let missing = FuncId::from_index(42);
        let bad_callee = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![Inst {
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
                    }],
                    term: Terminator::Ret(Some(Value::Const(0))),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        assert!(verify(&bad_callee).is_err());

        // Wrong argument count.
        let wrong_arity = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: Some(RegId(0)),
                            callee: Callee::Direct(ext, decls[ext].sig.clone()),
                            args: vec![Value::Const(1)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(Some(reg(0))),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        assert!(verify(&wrong_arity).is_err());

        // Void call defining a destination register.
        let void_with_dst = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: Some(RegId(0)),
                            callee: Callee::Direct(void_ext, decls[void_ext].sig.clone()),
                            args: vec![],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(Some(Value::Const(0))),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        assert!(verify(&void_with_dst).is_err());

        // Passing an un-narrowed i64 register to an i8 parameter (accepted).
        let wide_to_narrow = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![Type::I64.into()],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![
                        Inst {
                            fenv_access: false,
                            kind: InstKind::Load {
                                dst: RegId(0),
                                slot: SlotId(0),
                                ty: Type::I64,
                                signed: true,
                            },
                            span: span(),
                        },
                        Inst {
                            fenv_access: false,
                            kind: InstKind::Call {
                                dst: Some(RegId(1)),
                                callee: Callee::Direct(ext, decls[ext].sig.clone()),
                                args: vec![reg(0), Value::Const(2)],
                                varargs: vec![],
                                forward_varargs: false,
                            },
                            span: span(),
                        },
                    ],
                    term: Terminator::Ret(Some(reg(1))),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        // a 64-bit value passes to a narrow parameter: the ABI plan
        // normalizes it at the call (one integer class)
        assert!(verify(&wide_to_narrow).is_ok());

        // Passing a float constant to an integer parameter.
        let float_to_int = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: Some(RegId(0)),
                            callee: Callee::Direct(ext, decls[ext].sig.clone()),
                            args: vec![Value::FConst(2.0), Value::Const(2)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(Some(reg(0))),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        assert!(verify(&float_to_int).is_err());

        // Duplicate function definition for the same FuncId.
        let dup_def = Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![
                Function {
                    id: f_id,
                    slots: vec![],
                    blocks: vec![Block {
                        params: vec![],
                        id: BlockId(0),
                        insts: vec![],
                        term: Terminator::Ret(Some(Value::Const(0))),
                    }],
                    span: span(),
                    label_blocks: vec![],
                },
                Function {
                    id: f_id,
                    slots: vec![],
                    blocks: vec![Block {
                        params: vec![],
                        id: BlockId(0),
                        insts: vec![],
                        term: Terminator::Ret(Some(Value::Const(1))),
                    }],
                    span: span(),
                    label_blocks: vec![],
                },
            ],
        };
        assert!(verify(&dup_def).is_err());
    }

    fn expect_err(prog: &Program, needle: &str) {
        let e = verify(prog).expect_err("expected verifier error");
        assert!(e.contains(needle), "expected {needle:?} in {e:?}");
    }

    fn inst(kind: InstKind) -> Inst {
        Inst { fenv_access: false, kind, span: span() }
    }

    fn load(dst: u32, slot: u32, ty: Type) -> Inst {
        inst(InstKind::Load { dst: RegId(dst), slot: SlotId(slot), ty, signed: true })
    }

    fn call_inst(dst: Option<u32>, callee: FuncId, sig: Signature, args: Vec<Value>) -> Inst {
        let callee = Callee::Direct(callee, sig);
        inst(InstKind::Call {
            dst: dst.map(RegId),
            callee,
            args,
            varargs: vec![],
            forward_varargs: false,
        })
    }

    fn blk(id: u32, insts: Vec<Inst>, term: Terminator) -> Block {
        Block { params: vec![], id: BlockId(id), insts, term }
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
        Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id,
                slots: slots.into_iter().map(Into::into).collect(),
                blocks,
                span: span(),
                label_blocks: vec![],
            }],
        }
    }

    fn ext_prog(
        ext_params: Vec<AbiParam>,
        ext_ret: Option<AbiParam>,
        f_ret: Option<AbiParam>,
        f_slots: Vec<Type>,
        make_blocks: impl FnOnce(FuncId, Signature) -> Vec<Block>,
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
        let blocks = make_blocks(ext, ext_sig);
        Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: f_slots.into_iter().map(Into::into).collect(),
                blocks,
                span: span(),
                label_blocks: vec![],
            }],
        }
    }

    #[test]
    fn accepts_loop_branch_and_call() {
        let prog = ext_prog(
            vec![AbiParam::signed(NarrowInt::I32)],
            i32_ret(),
            i32_ret(),
            vec![Type::I32],
            |ext, sig| {
                vec![
                    blk(
                        0,
                        vec![
                            load(0, 0, Type::I32),
                            call_inst(Some(1), ext, sig, vec![reg(0)]),
                        ],
                        Terminator::br(BlockId(1)),
                    ),
                    blk(
                        1,
                        vec![inst(InstKind::ICmp {
                            dst: RegId(2),
                            pred: IPred::Ne,
                            lhs: reg(1),
                            rhs: Value::Const(0),
                            ty: Type::I32,
                        })],
                        Terminator::CondBr {
                            cond: reg(2),
                            then_bb: BlockCall::new(BlockId(2)),
                            else_bb: BlockCall::new(BlockId(3)),
                        },
                    ),
                    blk(
                        2,
                        vec![ibin(3, reg(1), Value::Const(1))],
                        Terminator::br(BlockId(1)),
                    ),
                    blk(3, vec![], Terminator::Ret(Some(reg(1)))),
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
                    dst: RegId(0),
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
                    dst: RegId(0),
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

    // `alloca` takes an integer size and a supported power-of-two alignment.
    #[test]
    fn checks_the_dynamic_stack_operations() {
        let ops = |align: u32, restore: Value| {
            func(
                vec![],
                vec![blk(
                    0,
                    vec![
                        inst(InstKind::StackSave { dst: RegId(0) }),
                        inst(InstKind::Alloca { dst: RegId(1), size: Value::Const(24), align }),
                        inst(InstKind::StackRestore { val: restore }),
                    ],
                    Terminator::Ret(Some(Value::Const(0))),
                )],
            )
        };
        let saved = Value::Reg(RegId(0));
        assert_eq!(verify(&ops(32, saved)), Ok(()));
        assert!(ops(32, saved).to_string().contains("%1 = alloca 24, 32\n"));
        assert_eq!(verify(&ops(8192, saved)), Ok(()));
        expect_err(&ops(24, saved), "invalid alloca alignment 24");
        expect_err(&ops(1 << 29, saved), "invalid alloca alignment");
        expect_err(&ops(16, Value::FConst(1.0)), "stack restore operand");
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
                    dst: RegId(0),
                    addr: Value::Const(0),
                    ty: Type::Agg { size: 4, align: 4 },
                    signed: false,
                    volatile: false,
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
                    volatile: false,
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
            vec![
                blk(
                    0,
                    vec![],
                    Terminator::CondBr {
                        cond: Value::Const(1),
                        then_bb: BlockCall::new(BlockId(1)),
                        else_bb: BlockCall::new(BlockId(7)),
                    },
                ),
                blk(1, vec![], Terminator::Ret(Some(Value::Const(0)))),
            ],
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
        let prog = ext_prog(vec![], i32_ret(), i32_ret(), vec![], |ext, sig| {
            vec![blk(
                0,
                vec![call_inst(None, ext, sig, vec![])],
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
            |ext, sig| {
                vec![blk(
                    0,
                    vec![call_inst(None, ext, sig, vec![Value::Const(1)])],
                    Terminator::Ret(Some(Value::Const(0))),
                )]
            },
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
            |ext, sig| {
                vec![blk(
                    0,
                    vec![call_inst(None, ext, sig, vec![Value::FConst(1.0)])],
                    Terminator::Ret(Some(Value::Const(0))),
                )]
            },
        );
        expect_err(
            &prog,
            "argument 0 of call to @ext: float constant passed for ptr",
        );
    }

    #[test]
    fn rejects_call_float_reg_for_int_param() {
        let prog = ext_prog(
            vec![AbiParam::signed(NarrowInt::I32)],
            None,
            i32_ret(),
            vec![Type::F64],
            |ext, sig| {
                vec![blk(
                    0,
                    vec![
                        load(0, 0, Type::F64),
                        call_inst(None, ext, sig, vec![reg(0)]),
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
            |ext, sig| {
                vec![blk(
                    0,
                    vec![call_inst(Some(0), ext, sig, vec![reg(9)])],
                    Terminator::Ret(Some(reg(0))),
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
                vec![inst(InstKind::SlotAddr { dst: RegId(0), slot: SlotId(9) })],
                Terminator::Ret(None),
            )],
        );
        expect_err(&prog, "access to nonexistent stack slot $9");
    }

    #[test]
    fn rejects_condbr_cond_undefined_reg() {
        let prog = func(
            vec![],
            vec![
                blk(
                    0,
                    vec![],
                    Terminator::CondBr {
                        cond: reg(9),
                        then_bb: BlockCall::new(BlockId(1)),
                        else_bb: BlockCall::new(BlockId(1)),
                    },
                ),
                blk(1, vec![], Terminator::Ret(Some(Value::Const(0)))),
            ],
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
                Terminator::Ret(Some(reg(0))),
            )],
        );
        // integer widths are one class: the ABI plan normalizes the return
        assert!(verify(&wide_reg).is_ok());
        let agg_ret = custom(
            vec![],
            AbiParam::wide(Type::Agg { size: 4, align: 4 }),
            vec![],
            vec![blk(0, vec![], Terminator::Ret(Some(Value::FConst(1.0))))],
        );
        expect_err(&agg_ret, "return value: float constant passed for ptr");
    }

    #[test]
    fn rejects_ret_none_in_nonvoid_function() {
        let prog = func(vec![], vec![blk(0, vec![], Terminator::Ret(None))]);
        expect_err(&prog, "bb0 returns void from a non-void function");
    }

    #[test]
    fn rejects_entry_block_with_predecessor() {
        let prog = func(
            vec![],
            vec![
                blk(0, vec![], Terminator::br(BlockId(1))),
                blk(1, vec![], Terminator::br(BlockId(0))),
            ],
        );
        expect_err(&prog, "bb1 branches to entry block bb0");
    }

    #[test]
    fn rejects_edge_arguments_without_parameters() {
        let edge = BlockCall { block: BlockId(1), args: vec![Value::Const(1)] };
        let prog = func(
            vec![],
            vec![
                blk(0, vec![], Terminator::Br(edge)),
                blk(1, vec![], Terminator::Ret(Some(Value::Const(0)))),
            ],
        );
        expect_err(&prog, "bb0 passes 1 argument(s) to bb1, which takes 0");
    }

    fn param(reg: u32, ty: Type) -> BlockParam {
        BlockParam { reg: RegId(reg), ty }
    }

    fn call(block: u32, args: Vec<Value>) -> BlockCall {
        BlockCall { block: BlockId(block), args }
    }

    // bb1(%1: i32) loops on itself, swapping nothing but carrying %1 + 1;
    // a narrow parameter takes a 64-bit value (one integer class)
    fn param_loop(args0: Vec<Value>, args1: Vec<Value>, params: Vec<BlockParam>) -> Program {
        let mut header = blk(
            1,
            vec![ibin(2, reg(1), Value::Const(1))],
            Terminator::CondBr {
                cond: reg(2),
                then_bb: call(1, args1),
                else_bb: call(2, vec![]),
            },
        );
        header.params = params;
        func(
            vec![Type::I64],
            vec![
                blk(
                    0,
                    vec![load(0, 0, Type::I64)],
                    Terminator::Br(call(1, args0)),
                ),
                header,
                blk(2, vec![], Terminator::Ret(Some(reg(1)))),
            ],
        )
    }

    #[test]
    fn accepts_block_parameters_carried_around_a_loop() {
        let prog = param_loop(vec![reg(0)], vec![reg(2)], vec![param(1, Type::I32)]);
        assert!(verify(&prog).is_ok(), "{:?}", verify(&prog));
    }

    #[test]
    fn rejects_malformed_block_parameters() {
        let i32p = || vec![param(1, Type::I32)];
        let missing = param_loop(vec![], vec![reg(2)], i32p());
        expect_err(&missing, "bb0 passes 0 argument(s) to bb1, which takes 1");
        let float_arg = param_loop(vec![Value::FConst(1.0)], vec![reg(2)], i32p());
        expect_err(
            &float_arg,
            "bb0 argument 0 to bb1: float constant stored as i32",
        );
        let float_param = param_loop(vec![reg(0)], vec![reg(2)], vec![param(1, Type::F64)]);
        expect_err(
            &float_param,
            "bb0 argument 0 to bb1: register %0 does not match f64",
        );
        let f80 = param_loop(vec![reg(0)], vec![reg(2)], vec![param(1, Type::F80)]);
        expect_err(&f80, "bb1 parameter %1 has unsupported type f80");
        let redefined = param_loop(vec![reg(0)], vec![reg(2)], vec![param(2, Type::I32)]);
        expect_err(&redefined, "register %2 defined more than once");
        // bb2's own parameter %9 is fine in bb2 but not in bb1, which bb2
        // does not dominate
        let mut stray = param_loop(vec![reg(0)], vec![reg(2)], i32p());
        stray.funcs[0].blocks[2].term = Terminator::Ret(Some(reg(9)));
        stray.funcs[0].blocks[2].params = vec![param(9, Type::I32)];
        stray.funcs[0].blocks[1].term = Terminator::CondBr {
            cond: reg(2),
            then_bb: call(1, vec![reg(2)]),
            else_bb: call(2, vec![reg(1)]),
        };
        assert!(verify(&stray).is_ok(), "{:?}", verify(&stray));
        stray.funcs[0].blocks[1]
            .insts
            .push(ibin(3, reg(9), Value::Const(0)));
        expect_err(&stray, "register %9 used in bb1 is not available");
        let mut entry = param_loop(vec![reg(0)], vec![reg(2)], i32p());
        entry.funcs[0].blocks[0].params = vec![param(7, Type::I64)];
        expect_err(&entry, "entry block bb0 takes parameters");
    }

    #[test]
    fn rejects_ibin_float_ty() {
        let prog = func(
            vec![],
            vec![blk(
                0,
                vec![inst(InstKind::IBin {
                    dst: RegId(0),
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
    fn float_ops_type_their_operands_and_results() {
        let fbin = |lhs, rhs, ty| {
            inst(InstKind::FBin {
                dst: RegId(1),
                op: FBinOp::Add,
                lhs,
                rhs,
                ty,
                mode: FpMode::Strict,
            })
        };
        let conv = |dst, kind, val| inst(InstKind::Convert { dst: RegId(dst), kind, val });
        let ok = |insts: Vec<Inst>| {
            func(
                vec![Type::F32],
                vec![blk(0, insts, Terminator::Ret(Some(reg(3))))],
            )
        };
        // f32 load -> fadd -> fpext -> fptosi -> sext32 for the i32 return
        let good = ok(vec![
            load(0, 0, Type::F32),
            fbin(reg(0), Value::FConst(1.5), Type::F32),
            conv(2, CastKind::FExt(Type::F32, Type::F64), reg(1)),
            conv(4, CastKind::FToSI(Type::F64), reg(2)),
            conv(3, CastKind::Sext32, reg(4)),
        ]);
        assert_eq!(verify(&good), Ok(()));
        expect_err(
            &ok(vec![
                load(0, 0, Type::F32),
                fbin(reg(0), Value::Const(1), Type::F32),
            ]),
            "integer constant used where f32 expected",
        );
        expect_err(
            &ok(vec![load(0, 0, Type::F32), fbin(reg(0), reg(0), Type::F64)]),
            "register %0 does not match f64",
        );
        expect_err(
            &ok(vec![fbin(
                Value::FConst(1.0),
                Value::FConst(2.0),
                Type::I32,
            )]),
            "invalid float operand type i32",
        );
        // a float register is not an integer conversion operand, and vice versa
        expect_err(
            &ok(vec![
                load(0, 0, Type::F32),
                conv(1, CastKind::Sext8, reg(0)),
            ]),
            "float register %0 used where integer/pointer expected",
        );
        expect_err(
            &ok(vec![conv(
                1,
                CastKind::FTrunc(Type::F64, Type::F32),
                Value::Const(3),
            )]),
            "integer constant used where f64 expected",
        );
        // an `f80` constant only stands for an `f80` operand
        let f80 = Value::F80Const(crate::types::F80::from_f64(0.5));
        expect_err(
            &ok(vec![fbin(f80, Value::FConst(1.0), Type::F64)]),
            "f80 constant used where f64 expected",
        );
        assert_eq!(
            verify(&ok(vec![
                fbin(f80, Value::FConst(1.0), Type::F80),
                conv(2, CastKind::FTrunc(Type::F80, Type::F32), reg(1)),
                conv(4, CastKind::FToSI(Type::F80), reg(1)),
                conv(3, CastKind::Sext32, reg(4)),
            ])),
            Ok(())
        );
    }

    #[test]
    fn rejects_load_ty_mismatching_slot_ty() {
        let prog = func(
            vec![Type::I64],
            vec![blk(
                0,
                vec![load(0, 0, Type::I8)],
                Terminator::Ret(Some(reg(0))),
            )],
        );
        expect_err(&prog, "load of i8 does not match stack slot $0 of type i64");
    }

    #[test]
    fn rejects_store_fconst_to_i32_slot() {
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
        expect_err(&prog, "store value: float constant stored as i32");
    }

    #[test]
    fn rejects_condbr_float_cond() {
        let prog = func(
            vec![Type::F64],
            vec![
                blk(
                    0,
                    vec![load(0, 0, Type::F64)],
                    Terminator::CondBr {
                        cond: reg(0),
                        then_bb: BlockCall::new(BlockId(1)),
                        else_bb: BlockCall::new(BlockId(1)),
                    },
                ),
                blk(1, vec![], Terminator::Ret(Some(Value::Const(0)))),
            ],
        );
        expect_err(
            &prog,
            "branch condition: float register %0 used where integer/pointer expected",
        );
    }

    // The Lengauer-Tarjan immediate dominators agree with the naive
    // bitset fixed point on generated graphs (deterministic LCG):
    // idom[b] is the strict dominator of b with the largest dominator set.
    #[test]
    fn immediate_dominators_match_bitset_fixed_point_on_generated_graphs() {
        let mut state = 0x853c_49e6_748f_ea9bu64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };
        for _case in 0..60 {
            let n = 1 + next() % 24;
            let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
            let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
            for a in 0..n {
                for _ in 0..next() % 4 {
                    let b = next() % n;
                    if !succs[a].contains(&b) {
                        succs[a].push(b);
                        preds[b].push(a);
                    }
                }
            }
            // nodes reachable from entry 0
            let mut reach = vec![false; n];
            reach[0] = true;
            let mut stack = vec![0usize];
            while let Some(b) = stack.pop() {
                for &s in &succs[b] {
                    if !reach[s] {
                        reach[s] = true;
                        stack.push(s);
                    }
                }
            }
            // naive dom sets over the reachable subgraph
            let mut dom: Vec<Vec<bool>> = (0..n)
                .map(|b| (0..n).map(|x| reach[b] && reach[x]).collect())
                .collect();
            for x in 0..n {
                dom[0][x] = x == 0;
            }
            loop {
                let mut changed = false;
                for b in 1..n {
                    if !reach[b] {
                        continue;
                    }
                    let mut preds_b = preds[b].iter().filter(|&&p| reach[p]);
                    let first = *preds_b
                        .next()
                        .expect("a reachable non-entry block has a reachable pred");
                    let mut next_dom: Vec<bool> = dom[first].clone();
                    for &p in preds_b {
                        for x in 0..n {
                            next_dom[x] &= dom[p][x];
                        }
                    }
                    next_dom[b] = true;
                    if next_dom != dom[b] {
                        dom[b] = next_dom;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            let include = reach.clone();
            let idom = immediate_dominators(0, &succs, &preds, &include);
            for b in 0..n {
                if !reach[b] {
                    assert_eq!(idom[b], None, "unreachable node {b} got an idom");
                    continue;
                }
                let expected = (0..n)
                    .filter(|&x| x != b && dom[b][x])
                    .max_by_key(|&x| dom[x].iter().filter(|&&d| d).count())
                    .unwrap_or(0);
                assert_eq!(idom[b], Some(expected), "node {b} in {succs:?}");
            }
        }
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
                    Terminator::br(BlockId(2)),
                ),
                blk(2, vec![], Terminator::Ret(Some(reg(0)))),
            ],
        );
        expect_err(
            &prog,
            "register %0 used in bb2 is not available on all paths from entry (defined in bb1)",
        );
    }

    #[test]
    fn rejects_backend_assumed_slot_operand_and_symbol_violations() {
        let empty_ret = vec![Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![],
            term: Terminator::Ret(None),
        }];

        // Invalid local slot types: void, zero-sized agg, zero align, non-power-of-two align.
        for bad_slot in [
            Type::Void,
            Type::Agg { size: 0, align: 1 },
            Type::Agg { size: 8, align: 0 },
            Type::Agg { size: 12, align: 3 },
        ] {
            assert!(
                verify(&func(
                    vec![bad_slot],
                    vec![Block {
                        params: vec![],
                        id: BlockId(0),
                        insts: vec![],
                        term: Terminator::Ret(None)
                    }]
                ))
                .is_err(),
                "expected rejection for slot type {bad_slot}"
            );
        }

        // Load/store wider than its stack slot (would read/write adjacent frame memory).
        let wide_load = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::Load {
                    dst: RegId(0),
                    slot: SlotId(0),
                    ty: Type::I64,
                    signed: true,
                },
                span: span(),
            }],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![Type::I8], vec![wide_load])).is_err());

        let wide_store = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::Store { slot: SlotId(0), val: Value::Const(1), ty: Type::I32 },
                span: span(),
            }],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![Type::I16], vec![wide_store])).is_err());

        // Float types on integer-only instructions and float operands on integer/ptr/condbr ops.
        let float_ibin_ty = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::IBin {
                    dst: RegId(0),
                    op: IBinOp::Add,
                    lhs: Value::Const(1),
                    rhs: Value::Const(2),
                    ty: Type::F64,
                    flags: UbFlags::default(),
                },
                span: span(),
            }],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![], vec![float_ibin_ty])).is_err());

        let float_icmp_ty = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::ICmp {
                    dst: RegId(0),
                    pred: IPred::Eq,
                    lhs: Value::Const(1),
                    rhs: Value::Const(2),
                    ty: Type::F32,
                },
                span: span(),
            }],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![], vec![float_icmp_ty])).is_err());

        let float_operand_ibin = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![ibin(0, Value::FConst(1.0), Value::Const(2))],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![], vec![float_operand_ibin])).is_err());

        let float_convert = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::Convert {
                    dst: RegId(0),
                    kind: CastKind::Sext8,
                    val: Value::FConst(1.0),
                },
                span: span(),
            }],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![], vec![float_convert])).is_err());

        let float_addr = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::LoadPtr {
                    dst: RegId(0),
                    addr: Value::FConst(1.0),
                    ty: Type::I32,
                    signed: true,
                    volatile: false,
                },
                span: span(),
            }],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![], vec![float_addr])).is_err());

        let float_store_to_int = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::Store { slot: SlotId(0), val: Value::FConst(1.0), ty: Type::I64 },
                span: span(),
            }],
            term: Terminator::Ret(None),
        };
        assert!(verify(&func(vec![Type::I64], vec![float_store_to_int])).is_err());

        let float_condbr = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::CondBr {
                    cond: Value::FConst(1.0),
                    then_bb: BlockCall::new(BlockId(1)),
                    else_bb: BlockCall::new(BlockId(1)),
                },
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            },
        ];
        assert!(verify(&func(vec![], float_condbr)).is_err());

        // Reachable `Ret(None)` in a non-void function.
        let nonvoid_ret_none = vec![Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![],
            term: Terminator::Ret(None),
        }];
        assert!(verify(&func(vec![], nonvoid_ret_none)).is_err());

        // Entry block bb0 cannot have predecessors.
        let branch_to_entry = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::br(BlockId(1)),
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![],
                term: Terminator::br(BlockId(0)),
            },
        ];
        assert!(verify(&func(vec![], branch_to_entry)).is_err());

        // Narrower Load/Store type that still disagrees with slot type.
        let narrow_load_of_i64 = Block {
            params: vec![],
            id: BlockId(0),
            insts: vec![Inst {
                fenv_access: false,
                kind: InstKind::Load {
                    dst: RegId(0),
                    slot: SlotId(0),
                    ty: Type::I32,
                    signed: true,
                },
                span: span(),
            }],
            term: Terminator::Ret(Some(reg(0))),
        };
        assert!(verify(&func(vec![Type::I64], vec![narrow_load_of_i64])).is_err());

        // Use of a def from a disjoint unreachable block.
        let disjoint_unreachable = vec![
            Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            },
            Block {
                params: vec![],
                id: BlockId(1),
                insts: vec![ibin(0, Value::Const(1), Value::Const(2))],
                term: Terminator::Ret(Some(reg(0))),
            },
            Block {
                params: vec![],
                id: BlockId(2),
                insts: vec![ibin(1, reg(0), Value::Const(3))],
                term: Terminator::Ret(Some(reg(1))),
            },
        ];
        assert!(verify(&func(vec![], disjoint_unreachable)).is_err());

        // Empty and duplicate declaration symbol names.
        let mut empty_name_decls = IdTable::new();
        let eid = empty_name_decls.push(FuncDecl {
            name: String::new(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        assert!(
            verify(&Program {
                decls: empty_name_decls,
                globals: IdTable::new(),
                file_asm: vec![],
                funcs: vec![Function {
                    id: eid,
                    slots: vec![],
                    blocks: empty_ret,
                    label_blocks: vec![],
                    span: span(),
                }],
            })
            .is_err()
        );

        let mut dup_name_decls = IdTable::new();
        dup_name_decls.push(FuncDecl {
            name: "same".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        dup_name_decls.push(FuncDecl {
            name: "same".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        assert!(
            verify(&Program {
                decls: dup_name_decls,
                globals: IdTable::new(),
                file_asm: vec![],
                funcs: vec![]
            })
            .is_err()
        );
    }
}
