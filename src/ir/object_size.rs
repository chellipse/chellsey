use super::analysis::{At, DefUse, Subst, reg_bound};
use super::types::*;
use crate::types::{GlobalDecl, InlineOp};

enum Size {
    Fixed(u64),
    Runtime { size: Value, base: Value },
}

struct Bounds<'a> {
    func: &'a Function,
    globals: &'a IdTable<GlobalId, GlobalDecl>,
    defs: DefUse,
}

impl Bounds<'_> {
    // Follow the pointer back to the whole object or the nearest subobject.
    // The budget bounds the walk through loop-carried values and joins.
    fn size(
        &self,
        ptr: Value,
        offset: Option<i128>,
        mode: u8,
        dynamic: bool,
        budget: &mut usize,
    ) -> Option<Size> {
        *budget = budget.checked_sub(1)?;
        let Value::Reg(reg) = ptr else { return None };
        let site = self.defs.def(reg)?;
        let inst = match site.at {
            At::Inst(i) => &self.func.blocks[site.block].insts[i].kind,
            At::Param(i) => {
                let mut merged: Option<u64> = None;
                for edge in self.func.blocks.iter().flat_map(|b| b.term.edges()) {
                    if edge.block.0 as usize != site.block {
                        continue;
                    }
                    let Size::Fixed(size) =
                        self.size(edge.args[i], offset, mode, dynamic, budget)?
                    else {
                        return None;
                    };
                    merged = Some(match merged {
                        None => size,
                        Some(other) if dynamic && other != size => return None,
                        Some(other) if mode < 2 => other.max(size),
                        Some(other) => other.min(size),
                    });
                }
                return merged.map(Size::Fixed);
            }
            At::Term => unreachable!("terminators do not define registers"),
        };
        let (size, base) = match *inst {
            InstKind::SlotAddr { slot, .. } => (
                Value::Const(self.func.slots[slot.0 as usize].ty.size() as i64),
                ptr,
            ),
            InstKind::GlobalAddr { global, .. } => {
                let global = &self.globals[global];
                // An incomplete external declaration can also have size zero.
                if global.size == 0 && global.init.is_none() {
                    return None;
                }
                (Value::Const(global.size as i64), ptr)
            }
            InstKind::Alloca { size, .. } => (size, ptr),
            InstKind::Inline { op: InlineOp::Member(size), arg: Some(base), .. } => {
                if mode & 1 == 0 {
                    return self.size(base, offset, mode, dynamic, budget);
                }
                (Value::Const(size as i64), ptr)
            }
            InstKind::IBin {
                op: op @ (IBinOp::Add | IBinOp::Sub),
                lhs,
                rhs,
                ty: Type::Ptr,
                ..
            } => {
                let offset = match (offset, rhs) {
                    (Some(offset), Value::Const(delta)) if op == IBinOp::Add => {
                        Some(offset + i128::from(delta))
                    }
                    (Some(offset), Value::Const(delta)) => Some(offset - i128::from(delta)),
                    _ => None,
                };
                return self.size(lhs, offset, mode, dynamic, budget);
            }
            _ => return None,
        };
        match (size, offset) {
            (Value::Const(size), Some(offset)) => {
                let size = i128::from(size as u64);
                let remaining = if offset < 0 {
                    0
                } else {
                    (size - offset).max(0)
                };
                Some(Size::Fixed(remaining as u64))
            }
            _ if dynamic => Some(Size::Runtime { size, base }),
            _ => None,
        }
    }
}

/// Resolve queries after inlining and scalar propagation have exposed the
/// original pointer. Strip the subobject annotations before code generation.
pub fn resolve_object_sizes(prog: &mut Program) {
    for func in &mut prog.funcs {
        if !func
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| matches!(i.kind, InstKind::Inline { .. }))
        {
            continue;
        }
        let bounds = Bounds { func, globals: &prog.globals, defs: DefUse::new(func) };
        let mut next = reg_bound(func);
        let mut subst = Subst::default();
        let mut runtime = Vec::new();
        for inst in func.blocks.iter().flat_map(|b| &b.insts) {
            match inst.kind {
                InstKind::Inline { dst, op: InlineOp::Member(_), arg: Some(addr) } => {
                    subst.replace(dst, addr);
                }
                InstKind::Inline {
                    dst,
                    op: InlineOp::ObjectSize { mode, dynamic },
                    arg: Some(ptr),
                } => match bounds.size(ptr, Some(0), mode, dynamic, &mut 128) {
                    Some(Size::Fixed(size)) => subst.replace(dst, Value::Const(size as i64)),
                    Some(Size::Runtime { size, base }) if base == ptr => subst.replace(dst, size),
                    Some(Size::Runtime { size, base }) => runtime.push((dst, size, base)),
                    None => subst.replace(dst, Value::Const(if mode < 2 { -1 } else { 0 })),
                },
                _ => {}
            }
        }
        let mut runtime = runtime.into_iter().peekable();
        for block in &mut func.blocks {
            block.insts = std::mem::take(&mut block.insts)
                .into_iter()
                .flat_map(|inst| {
                    let InstKind::Inline {
                        dst,
                        arg,
                        op: InlineOp::ObjectSize { .. } | InlineOp::Member(_),
                    } = inst.kind
                    else {
                        return vec![inst];
                    };
                    if !runtime.peek().is_some_and(|&(pending, ..)| pending == dst) {
                        return Vec::new();
                    }
                    let (_, size, base) = runtime.next().unwrap();
                    let offset = RegId(next);
                    let fits = RegId(next + 1);
                    let remaining = RegId(next + 2);
                    next += 3;
                    let int = |dst, op, lhs, rhs| InstKind::IBin {
                        dst,
                        op,
                        lhs,
                        rhs,
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    };
                    let ptr = arg.unwrap();
                    [
                        int(offset, IBinOp::Sub, ptr, base),
                        InstKind::ICmp {
                            dst: fits,
                            pred: IPred::ULe,
                            lhs: Value::Reg(offset),
                            rhs: size,
                            ty: Type::I64,
                        },
                        int(remaining, IBinOp::Sub, size, Value::Reg(offset)),
                        int(dst, IBinOp::Mul, Value::Reg(remaining), Value::Reg(fits)),
                    ]
                    .into_iter()
                    .map(|kind| Inst { kind, span: inst.span.clone(), fenv_access: false })
                    .collect()
                })
                .collect();
        }
        subst.apply(func);
        if func
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|inst| matches!(inst.kind, InstKind::Inline { op: InlineOp::ConstantP, .. }))
        {
            super::opt::sccp(func);
            let mut subst = Subst::default();
            for block in &mut func.blocks {
                block.insts.retain(|inst| {
                    if let InstKind::Inline { dst, op: InlineOp::ConstantP, arg } = inst.kind {
                        subst.replace(
                            dst,
                            Value::Const(i64::from(matches!(
                                arg,
                                Some(Value::Const(_) | Value::I128Const(_))
                            ))),
                        );
                        false
                    } else {
                        true
                    }
                });
            }
            subst.apply(func);
            super::opt::sccp(func);
        }
        super::opt::dce(func);
    }
}
