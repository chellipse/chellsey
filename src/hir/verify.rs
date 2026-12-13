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
//! `void` function's `ret` carries no value.

use std::collections::{HashMap, HashSet};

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

// Per-switch bookkeeping while its body is on the walk stack, innermost last.
struct SwitchFrame {
    default_seen: bool,
    cases: HashSet<i64>,
}

// Coarse value shape tracked per defined temp so call arguments and returns
// can be checked against `Signature` without re-implementing C typing.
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

struct Checker<'a> {
    decls: &'a IdTable<FuncId, FuncDecl>,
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
            RegionKind::Switch { scrut, body, .. } => {
                self.uses(&[scrut])?;
                self.switches
                    .push(SwitchFrame { default_seen: false, cases: HashSet::new() });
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
            Item::Label(_) => Ok(()),
            Item::Case { value } => {
                let frame = self
                    .switches
                    .last_mut()
                    .ok_or_else(|| format!("case {value}: outside a switch"))?;
                if !frame.cases.insert(*value) {
                    return Err(format!("duplicate case {value}: in one switch"));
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
            InstKind::IBin { dst, ty, .. } => self.define(*dst, ValShape::of_type(*ty)?),
            InstKind::ICmp { dst, .. } => self.define(*dst, ValShape::IntPtr(1)),
            InstKind::Convert { dst, kind, .. } => {
                let bytes = match kind {
                    CastKind::Sext8 | CastKind::Zext8 => 1,
                    CastKind::Sext16 | CastKind::Zext16 => 2,
                    CastKind::Sext32 | CastKind::Zext32 => 4,
                };
                self.define(*dst, ValShape::IntPtr(bytes))
            }
            InstKind::LoadLocal { dst, ty, .. } | InstKind::LoadPtr { dst, ty, .. } => {
                self.define(*dst, ValShape::of_type(*ty)?)
            }
            InstKind::AddrLocal { dst, .. } => {
                self.define(*dst, ValShape::IntPtr(Type::Ptr.size()))
            }
            // a call defines a result exactly when its declaration returns one
            InstKind::Call { dst, callee, args } => {
                let Some(callee_decl) = self.decls.get(*callee) else {
                    return Err(format!("call to nonexistent declaration {callee}"));
                };
                let params = &callee_decl.sig.params;
                if args.len() != params.len() {
                    return Err(format!(
                        "call to @{} expects {} argument(s), got {}",
                        callee_decl.name,
                        params.len(),
                        args.len()
                    ));
                }
                for (i, (arg, param)) in args.iter().zip(params).enumerate() {
                    self.check_value_param(
                        arg,
                        *param,
                        &format!("argument {i} of call to @{}", callee_decl.name),
                    )?;
                }
                match (dst, callee_decl.sig.ret) {
                    (None, None) => Ok(()),
                    (Some(dst), Some(ret)) => self.define(*dst, ValShape::of_type(ret.ty())?),
                    _ => Err("call result does not match its return type".into()),
                }
            }
            InstKind::StoreLocal { .. } | InstKind::StorePtr { .. } => Ok(()),
        }
    }

    fn check_value_param(&self, v: &Value, param: AbiParam, ctx: &str) -> Result<(), String> {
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
            Value::Temp(t) => {
                let shape = self.defined[&t];
                if !shape.fits(target) {
                    return Err(format!("{ctx}: temp {t} does not match {target}"));
                }
                Ok(())
            }
            Value::Const(_) | Value::FConst(_) => Ok(()),
        }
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
        InstKind::IBin { lhs, rhs, .. } | InstKind::ICmp { lhs, rhs, .. } => vec![lhs, rhs],
        InstKind::Convert { val, .. }
        | InstKind::StoreLocal { val, .. }
        | InstKind::LoadPtr { addr: val, .. } => vec![val],
        InstKind::StorePtr { addr, val, .. } => vec![addr, val],
        InstKind::LoadLocal { .. } | InstKind::AddrLocal { .. } => vec![],
        InstKind::Call { args, .. } => args.iter().collect(),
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
        | InstKind::Convert { .. }
        | InstKind::LoadPtr { .. }
        | InstKind::StorePtr { .. }
        | InstKind::Call { .. } => None,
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
        Item::Inst(Inst { kind, span: span() })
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
            sig: Signature { params: vec![], ret: Some(AbiParam::signed(NarrowInt::I32)) },
        });
        let locals = (0..locals)
            .map(|_| LocalDecl { ty: Type::I32, addr_taken: false, volatile: false })
            .collect();
        let f = Function { id, locals, temps: 8, body };
        Program { decls, funcs: vec![f] }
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
                Item::Inst(Inst { kind: store, span: span() }),
                Item::Inst(Inst { kind: load, span: span() }),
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
                Item::Inst(Inst { kind: addr, span: span() }),
                Item::Inst(Inst { kind: store, span: span() }),
                Item::Inst(Inst { kind: load, span: span() }),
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
        let body = block(0, vec![Item::Inst(Inst { kind: load, span: span() })]);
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
            },
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I8)],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
            },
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
            callee: ext,
            args: vec![Value::Temp(TempId(1)), Value::Temp(TempId(0))],
        };
        let body = block(
            0,
            vec![
                Item::Inst(Inst { kind: load, span: span() }),
                Item::Inst(Inst { kind: cmp, span: span() }),
                Item::Inst(Inst { kind: call, span: span() }),
                Item::Ret(Some(Value::Temp(TempId(2)))),
            ],
        );
        let prog = Program {
            decls,
            funcs: vec![Function {
                id: f_id,
                locals: vec![LocalDecl { ty: Type::I8, addr_taken: false, volatile: false }],
                temps: 3,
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
                kind: InstKind::Call { dst: None, callee: missing, args: vec![] },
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
            },
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::signed(NarrowInt::I32)) },
        });
        let wrong_arity = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                locals: vec![],
                temps: 4,
                body: block(
                    0,
                    vec![Item::Inst(Inst {
                        kind: InstKind::Call {
                            dst: Some(TempId(0)),
                            callee: ext,
                            args: vec![Value::Const(1)],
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
            funcs: vec![Function {
                id: f_id,
                locals: vec![],
                temps: 4,
                body: block(
                    0,
                    vec![Item::Inst(Inst {
                        kind: InstKind::Call {
                            dst: None,
                            callee: ext,
                            args: vec![Value::Const(1), Value::Const(2)],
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
            funcs: vec![Function {
                id: f_id,
                locals: vec![LocalDecl { ty: Type::I64, addr_taken: false, volatile: false }],
                temps: 4,
                body: block(
                    0,
                    vec![
                        Item::Inst(Inst {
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
                            kind: InstKind::Call {
                                dst: Some(TempId(1)),
                                callee: ext,
                                args: vec![Value::Temp(TempId(0)), Value::Const(2)],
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
            funcs: vec![Function {
                id: f_id,
                locals: vec![],
                temps: 4,
                body: block(
                    0,
                    vec![Item::Inst(Inst {
                        kind: InstKind::Call {
                            dst: Some(TempId(0)),
                            callee: ext,
                            args: vec![Value::FConst(1.5), Value::Const(2)],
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
            funcs: vec![Function {
                id: ext,
                locals: vec![
                    LocalDecl { ty: Type::I64, addr_taken: false, volatile: false },
                    LocalDecl { ty: Type::I32, addr_taken: false, volatile: false },
                ],
                temps: 1,
                body: block(0, vec![Item::Ret(Some(Value::Const(0)))]),
            }],
        };
        assert!(verify(&bad_param_local).is_err());

        // Duplicate function definition for the same FuncId.
        let dup_def = Program {
            decls,
            funcs: vec![
                Function { id: f_id, locals: vec![], temps: 1, body: block(0, vec![]) },
                Function { id: f_id, locals: vec![], temps: 1, body: block(0, vec![]) },
            ],
        };
        assert!(verify(&dup_def).is_err());
    }
}
