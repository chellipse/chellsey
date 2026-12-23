use super::analysis::{At, DefUse, Subst, reg_bound, remove_unreachable};
use super::types::*;
use crate::diagnostic::Warning;
use crate::types::{DataChunk, FuncDecl, FxHashMap, GlobalDecl, GlobalInit, InlineKind, InlineOp};

enum Size {
    Fixed(u64),
    Runtime(Origin),
    // This path adds no new size to the static extrema of a loop.
    Backedge,
}

enum Origin {
    Object { base: Value, size: Value },
    Join { reg: RegId, block: usize, inputs: Vec<(IncomingEdge, Origin)> },
    Backedge(RegId),
}

#[derive(Clone, Copy)]
struct IncomingEdge {
    source: usize,
    index: usize,
}

impl IncomingEdge {
    fn edge(self, func: &Function) -> &BlockCall {
        func.blocks[self.source]
            .term
            .edges()
            .nth(self.index)
            .unwrap()
    }

    fn args_mut(self, func: &mut Function) -> &mut Vec<Value> {
        &mut func.blocks[self.source]
            .term
            .edges_mut()
            .nth(self.index)
            .unwrap()
            .args
    }
}

impl Origin {
    // Select the base and extent on the same incoming edge as the pointer.
    // Keeping the base lets later offsets move in either direction.
    fn materialize(
        self,
        func: &mut Function,
        next: &mut u32,
        joins: &mut FxHashMap<RegId, (Value, Value)>,
    ) -> (Value, Value) {
        match self {
            Self::Object { base, size } => (base, size),
            Self::Backedge(reg) => joins[&reg],
            Self::Join { reg, block, inputs } => {
                if let Some(&pair) = joins.get(&reg) {
                    return pair;
                }
                let base = RegId(*next);
                let size = RegId(*next + 1);
                *next += 2;
                let pair = (Value::Reg(base), Value::Reg(size));
                joins.insert(reg, pair);
                let params = &mut func.blocks[block].params;
                let index = params.len();
                params.extend([
                    BlockParam { reg: base, ty: Type::Ptr },
                    BlockParam { reg: size, ty: Type::I64 },
                ]);
                // Reserve both argument positions before descending through a backedge
                // or another pointer parameter in the same block.
                for (edge, _) in &inputs {
                    edge.args_mut(func).extend([Value::Const(0); 2]);
                }
                for (edge, origin) in inputs {
                    let (base, size) = origin.materialize(func, next, joins);
                    edge.args_mut(func)[index..index + 2].copy_from_slice(&[base, size]);
                }
                pair
            }
        }
    }
}

struct Search {
    mode: u8,
    dynamic: bool,
    budget: usize,
    active: Vec<(RegId, Option<i128>)>,
}

struct Bounds<'a> {
    func: &'a Function,
    globals: &'a IdTable<GlobalId, GlobalDecl>,
    defs: DefUse,
    incoming: Vec<Vec<IncomingEdge>>,
}

impl<'a> Bounds<'a> {
    fn new(func: &'a Function, globals: &'a IdTable<GlobalId, GlobalDecl>) -> Self {
        let mut incoming = vec![Vec::new(); func.blocks.len()];
        for (source, block) in func.blocks.iter().enumerate() {
            for (index, edge) in block.term.edges().enumerate() {
                incoming[edge.block.0 as usize].push(IncomingEdge { source, index });
            }
        }
        Self { func, globals, defs: DefUse::new(func), incoming }
    }

    // Follow the pointer back to the whole object or the nearest subobject.
    // The budget bounds the walk through loop-carried values and joins.
    fn size(&self, ptr: Value, offset: Option<i128>, search: &mut Search) -> Option<Size> {
        search.budget = search.budget.checked_sub(1)?;
        let Value::Reg(reg) = ptr else { return None };
        let site = self.defs.def(reg)?;
        let inst = match site.at {
            At::Inst(i) => &self.func.blocks[site.block].insts[i].kind,
            At::Param(i) => {
                if let Some(&(_, prior_offset)) = search.active.iter().find(|&&(r, _)| r == reg) {
                    return if search.dynamic {
                        Some(Size::Runtime(Origin::Backedge(reg)))
                    } else {
                        (offset == prior_offset).then_some(Size::Backedge)
                    };
                }
                let inputs = &self.incoming[site.block];
                if inputs.is_empty() {
                    return None;
                }
                search.active.push((reg, offset));
                let size = if search.dynamic {
                    inputs
                        .iter()
                        .map(|&edge| {
                            let Size::Runtime(origin) =
                                self.size(edge.edge(self.func).args[i], None, search)?
                            else {
                                return None;
                            };
                            Some((edge, origin))
                        })
                        .collect::<Option<Vec<_>>>()
                        .map(|inputs| {
                            Size::Runtime(Origin::Join { reg, block: site.block, inputs })
                        })
                } else {
                    inputs.iter().try_fold(Size::Backedge, |extreme, edge| {
                        let size = self.size(edge.edge(self.func).args[i], offset, search)?;
                        match (extreme, size) {
                            (Size::Fixed(a), Size::Fixed(b)) => {
                                Some(Size::Fixed(if search.mode < 2 {
                                    a.max(b)
                                } else {
                                    a.min(b)
                                }))
                            }
                            (size, Size::Backedge) | (Size::Backedge, size) => Some(size),
                            _ => None,
                        }
                    })
                };
                search.active.pop();
                return size;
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
            InstKind::Alloca { size, .. } | InstKind::Allocation { size, .. } => (size, ptr),
            InstKind::Inline { op: InlineOp::Member(size), arg: Some(base), .. } => {
                if search.mode & 1 == 0 {
                    return self.size(base, offset, search);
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
                return self.size(lhs, offset, search);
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
            _ if search.dynamic => Some(Size::Runtime(Origin::Object { base, size })),
            _ => None,
        }
    }
}

/// Resolve queries after inlining and scalar propagation have exposed the
/// original pointer. Strip the subobject annotations before code generation.
pub fn resolve_object_sizes(prog: &mut Program) {
    for func in &mut prog.funcs {
        if !func.blocks.iter().flat_map(|b| &b.insts).any(|i| {
            matches!(
                i.kind,
                InstKind::Inline { .. } | InstKind::Allocation { .. }
            )
        }) {
            continue;
        }
        remove_unreachable(func);
        let bounds = Bounds::new(func, &prog.globals);
        let mut next = reg_bound(func);
        let mut subst = Subst::default();
        let mut runtime = Vec::new();
        for inst in func.blocks.iter().flat_map(|b| &b.insts) {
            match inst.kind {
                InstKind::Inline { dst, op: InlineOp::Member(_), arg: Some(addr) }
                | InstKind::Allocation { dst, ptr: addr, .. } => {
                    subst.replace(dst, addr);
                }
                InstKind::Inline {
                    dst,
                    op: InlineOp::ObjectSize { mode, dynamic },
                    arg: Some(ptr),
                } => match bounds.size(
                    ptr,
                    Some(0),
                    &mut Search { mode, dynamic, budget: 128, active: Vec::new() },
                ) {
                    Some(Size::Fixed(size)) => subst.replace(dst, Value::Const(size as i64)),
                    Some(Size::Runtime(origin)) => runtime.push((dst, ptr, mode, origin)),
                    None | Some(Size::Backedge) => {
                        subst.replace(dst, Value::Const(if mode < 2 { -1 } else { 0 }))
                    }
                },
                _ => {}
            }
        }
        let mut joins = [FxHashMap::default(), FxHashMap::default()];
        let mut runtime = runtime
            .into_iter()
            .filter_map(|(dst, ptr, mode, origin)| {
                let (base, size) =
                    origin.materialize(func, &mut next, &mut joins[usize::from(mode & 1)]);
                if base == ptr {
                    subst.replace(dst, size);
                    None
                } else {
                    Some((dst, size, base))
                }
            })
            .collect::<Vec<_>>()
            .into_iter()
            .peekable();
        for block in &mut func.blocks {
            block.insts = std::mem::take(&mut block.insts)
                .into_iter()
                .flat_map(|inst| {
                    if matches!(inst.kind, InstKind::Allocation { .. }) {
                        return Vec::new();
                    }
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
        super::opt::dce(func, &prog.decls);
    }
}

/// The `_chk` folding table: (plain symbol, length argument,
/// object-size argument). A length of `usize::MAX` stands for
/// `strlen(src) + 1` of a string-literal source argument.
fn chk_fold_spec(name: &str) -> Option<(&'static str, usize, usize)> {
    Some(match name {
        "__memcpy_chk" => ("memcpy", 2, 3),
        "__memmove_chk" => ("memmove", 2, 3),
        "__mempcpy_chk" => ("mempcpy", 2, 3),
        "__memset_chk" => ("memset", 2, 3),
        "__strncpy_chk" => ("strncpy", 2, 3),
        "__stpncpy_chk" => ("stpncpy", 2, 3),
        "__strncat_chk" => ("strncat", 2, 3),
        "__strcpy_chk" => ("strcpy", usize::MAX, 2),
        "__stpcpy_chk" => ("stpcpy", usize::MAX, 2),
        _ => return None,
    })
}

fn const_u64(v: Value) -> Option<u64> {
    match v {
        Value::Const(c) if c >= 0 => Some(c as u64),
        _ => None,
    }
}

/// Length of a string literal global's bytes, terminator included.
fn string_global_len(decl: &GlobalDecl) -> Option<u64> {
    let GlobalInit::Data { chunks, relocs } = decl.init.as_ref()? else {
        return None;
    };
    if !relocs.is_empty() {
        return None;
    }
    let mut len: u64 = 0;
    for chunk in chunks {
        match chunk {
            DataChunk::Bytes(bytes) => {
                if let Some(pos) = bytes.iter().position(|&b| b == 0) {
                    return Some(len + pos as u64 + 1);
                }
                len += bytes.len() as u64;
            }
            DataChunk::Zero(n) => return Some(len + 1).filter(|l| *l <= len + *n as u64),
        }
    }
    None
}

/// Fold `__*_chk` calls whose write length and destination size both
/// resolved to constants (after inlining exposed the destination and
/// `resolve_object_sizes` substituted its size): gcc drops the check
/// for the plain function when the length fits, and warns when it
/// known-overflows (keeping the checked call, which aborts at run
/// time). Returns the overflow warnings for the driver to report.
pub fn fold_checked_calls(prog: &mut Program, fold: bool) -> Vec<Warning> {
    let mut warnings = Vec::new();
    let mut plain_ids: std::collections::HashMap<String, FuncId> = std::collections::HashMap::new();
    for func in &mut prog.funcs {
        // string-literal lengths by defining register, computed before
        // the mutable rewrite below borrows the function
        let mut string_lens: std::collections::HashMap<RegId, u64> =
            std::collections::HashMap::new();
        for block in &func.blocks {
            for inst in &block.insts {
                if let InstKind::GlobalAddr { dst, global, .. } = inst.kind
                    && let Some(len) = string_global_len(&prog.globals[global])
                {
                    string_lens.insert(dst, len);
                }
            }
        }
        for block in &mut func.blocks {
            for inst in &mut block.insts {
                let InstKind::Call { callee, args, varargs, .. } = &mut inst.kind else {
                    continue;
                };
                let (id, sig, symbol_form) = match callee {
                    Callee::Direct(id, sig) => (*id, sig, false),
                    Callee::Symbol(id, sig) => (*id, sig, true),
                    Callee::Indirect { .. } => continue,
                };
                let chk_name = prog.decls[id].name.clone();
                let Some((plain, len_idx, osz_idx)) = chk_fold_spec(&chk_name) else {
                    continue;
                };
                if !varargs.is_empty() || args.len() <= osz_idx {
                    continue;
                }
                let len = if len_idx == usize::MAX {
                    match args[1] {
                        Value::Reg(r) => string_lens.get(&r).copied(),
                        _ => None,
                    }
                } else {
                    args.get(len_idx).and_then(|&a| const_u64(a))
                };
                let Some((len, osz)) = len.zip(const_u64(args[osz_idx])) else {
                    continue;
                };
                if len > osz {
                    warnings.push(Warning {
                        span: inst.span.clone(),
                        message: format!(
                            "`__builtin_{chk_name}` writing {len} bytes into a region of size {osz} overflows the destination"
                        ),
                        pedantic: false,
                        always: false,
                    });
                    continue;
                }
                if !fold {
                    continue;
                }
                let plain_id = match plain_ids.get(plain) {
                    Some(&pid) => pid,
                    None => {
                        let existing = prog
                            .decls
                            .iter()
                            .find(|(_, d)| d.name == plain)
                            .map(|(pid, _)| pid);
                        let pid = match existing {
                            Some(pid) => pid,
                            None => {
                                let mut pdecl: FuncDecl = prog.decls[id].clone();
                                pdecl.name = plain.to_owned();
                                if pdecl.sig.params.len() > osz_idx {
                                    pdecl.sig.params.remove(osz_idx);
                                }
                                pdecl.sig.variadic = false;
                                pdecl.inline = InlineKind::None;
                                pdecl.emission.section = None;
                                pdecl.emission.alias = None;
                                prog.decls.push(pdecl)
                            }
                        };
                        plain_ids.insert(plain.to_owned(), pid);
                        pid
                    }
                };
                // the plain signature drops the object-size parameter
                let mut psig = sig.clone();
                if psig.params.len() > osz_idx {
                    psig.params.remove(osz_idx);
                }
                psig.variadic = false;
                args.remove(osz_idx);
                *callee = if symbol_form {
                    Callee::Symbol(plain_id, psig)
                } else {
                    Callee::Direct(plain_id, psig)
                };
            }
        }
    }
    warnings
}
