//! hir-gen: checked program -> HIR (hir_design.org §6.1). This is the one place
//! surface constructs desugar — loops canonicalize to `loop`, `continue`
//! becomes a `Break` of the block wrapping the loop body, `&&`/`||`/`?:` become
//! `If` regions writing a join local, compound updates become load-op-store
//! with the place evaluated once. All names, value categories, conversions,
//! operator meanings, loop/switch targets, and constant expressions were
//! resolved by sema; this stage is infallible and emits machine types only.
//!
//! A non-void function falling off the end returns 0 — `main` by N3220
//! 5.1.2.2.3, any other because its result is then unusable (C17 6.9.1p12) —
//! made explicit here so the language rule never leaks below the frontend.

use super::types::*;
use crate::ast::{CType, Conv, IntTy, Layout, RecordKind};
use crate::checked::{
    self, AggExpr, AggExprKind, ArrayInit, AtomicCmpXchgOp, AtomicDesired, AtomicFetchOp,
    AtomicRmwChecked, AtomicVoid, BitOp, BreakTarget, CallArg, CheckedFuncTy, ComplexExpr,
    ComplexKind, ComplexOperand, ForInit, InitValue, IntUnOp, LabelInfo, LabelKind,
    LocalDecl as CheckedLocalDecl, LocalKind, LogicOp, OverflowExpr, OverflowTarget, ParamTy,
    Place, PlaceKind, PtrStepDir, ScalarTy, Stmt, StmtKind, SyncCmpXchgOp, UpdateOp, UpdateYield,
    ValExpr, ValExprKind, ValueTy, VoidExpr, VoidExprKind, complex_layout,
};
use crate::diagnostic::Span;
use crate::types::{
    AggBytes, AtomicFenv, BitField, FxHashMap, FxHashSet, Id, OverflowOp, RelocTarget,
};
use crate::types::{LoopId, ObjId, SwitchId};
use std::cell::RefCell;
use std::collections::hash_map::Entry;

/// A lowered place: where a read loads from and a write stores to. `Mem`
/// holds an already-evaluated pointer, so a read-modify-write (`*p += n`,
/// `(*p)++`) computes the address exactly once (N3220 6.5.16.2p3).
enum HirPlace {
    Slot(LocalId),
    Mem(Value),
    // a bit-field in the access unit at an already-evaluated address
    Bits(Value, BitField),
}

// C identifiers can share an asm symbol. Keep one declaration per symbol in
// HIR, taking the signature from its definition when present. Each call
// already carries the signature of the C identifier used to make it.
fn function_symbols(
    funcs: &IdTable<FuncId, checked::FuncSig>,
) -> (IdTable<FuncId, FuncDecl>, IdTable<FuncId, FuncId>) {
    let mut decls = IdTable::new();
    let mut ids = IdTable::new();
    let mut symbols = FxHashMap::default();
    for (id, sig) in funcs.iter() {
        let decl = || FuncDecl {
            name: sig.symbol().to_owned(),
            sig: lower_func_sig(sig.ty(), sig.nested_parent.is_some()),
            linkage: sig.linkage(),
            weak: sig.weak(),
            visibility: sig.visibility(),
            emission: crate::types::EmissionAttrs {
                needs_exec_stack: sig.nested_addr_taken,
                ..sig.emission.clone()
            },
            returns_twice: sig.returns_twice,
            always_inline: sig.always_inline,
            no_inline: sig.no_inline,
            inline: sig.inline_kind(),
        };
        let symbol_id = match symbols.entry(sig.symbol()) {
            Entry::Vacant(entry) => {
                let symbol_id = decls.push(decl());
                entry.insert((symbol_id, sig.visibility_explicit()));
                symbol_id
            }
            Entry::Occupied(mut entry) => {
                let (symbol_id, visibility_explicit) = entry.get_mut();
                let symbol = &mut decls[*symbol_id];
                let weak = symbol.weak || sig.weak();
                let returns_twice = symbol.returns_twice || sig.returns_twice;
                let always_inline = symbol.always_inline || sig.always_inline;
                let no_inline = symbol.no_inline || sig.no_inline;
                let visibility = symbol.visibility;
                let section = symbol
                    .emission
                    .section
                    .take()
                    .or_else(|| sig.emission.section.clone());
                let constructor = symbol.emission.constructor.or(sig.emission.constructor);
                let destructor = symbol.emission.destructor.or(sig.emission.destructor);
                let alias = symbol
                    .emission
                    .alias
                    .take()
                    .or_else(|| sig.emission.alias.clone());
                let retain = symbol.emission.retain || sig.emission.retain;
                let ifunc = symbol.emission.ifunc || sig.emission.ifunc;
                let weakref = symbol.emission.weakref || sig.emission.weakref;
                let mut symvers = std::mem::take(&mut symbol.emission.symvers);
                for version in &sig.emission.symvers {
                    if !symvers.contains(version) {
                        symvers.push(version.clone());
                    }
                }
                let used = symbol.emission.used || sig.emission.used;
                let flatten = symbol.emission.flatten || sig.emission.flatten;
                let noreturn = symbol.emission.noreturn || sig.emission.noreturn;
                let call_readonly = symbol.emission.call_readonly || sig.emission.call_readonly;
                let returns_nonnull =
                    symbol.emission.returns_nonnull || sig.emission.returns_nonnull;
                let function_align = symbol
                    .emission
                    .function_align
                    .max(sig.emission.function_align);
                let temperature = symbol.emission.temperature.or(sig.emission.temperature);
                if sig.defined() {
                    *symbol = decl();
                }
                symbol.emission.section = section;
                symbol.emission.constructor = constructor;
                symbol.emission.destructor = destructor;
                symbol.emission.alias = alias;
                symbol.emission.retain = retain;
                symbol.emission.ifunc = ifunc;
                symbol.emission.weakref = weakref;
                symbol.emission.symvers = symvers;
                symbol.emission.used = used;
                symbol.emission.flatten = flatten;
                symbol.emission.noreturn = noreturn;
                symbol.emission.call_readonly = call_readonly;
                symbol.emission.returns_nonnull = returns_nonnull;
                symbol.emission.function_align = function_align;
                symbol.emission.temperature = temperature;
                symbol.weak = weak;
                symbol.returns_twice = returns_twice;
                symbol.always_inline = always_inline;
                symbol.no_inline = no_inline;
                if *visibility_explicit {
                    symbol.visibility = visibility;
                } else if sig.visibility_explicit() {
                    symbol.visibility = sig.visibility();
                    *visibility_explicit = true;
                }
                *symbol_id
            }
        };
        let pushed = ids.push(symbol_id);
        debug_assert_eq!(pushed, id);
    }
    (decls, ids)
}

pub fn build(mut program: checked::Program) -> Program {
    let (mut decls, func_symbols) = function_symbols(program.info().funcs());
    // Static objects keep their `GlobalId`s; an undefined `extern` object of
    // unknown layout is only a symbol reference, so its size is moot.
    let mut globals = IdTable::new();
    for (id, obj) in program.info_mut().statics_mut().iter_mut() {
        let layout = obj.layout().unwrap_or(Layout { size: 0, align: 1 });
        // gcc boosts a static object's alignment to the largest power
        // of two not exceeding its size (capped at 32) once it is at
        // least 8 bytes, whatever its natural alignment (the psABI
        // \u00a73.1.2 array rule is the >=16-byte special case); an
        // explicit alignment overrides the boost, and compiler-generated
        // string literals are packed at their natural alignment. The
        // type's own alignment (`_Alignof`) is unchanged.
        let align = if obj.explicit_align || obj.is_string_literal() || layout.size < 8 {
            layout.align
        } else {
            let pow2 = 1u64 << (63 - layout.size.leading_zeros());
            layout.align.max(pow2.min(32))
        };
        let mut init = obj.take_init();
        if let Some(GlobalInit::Data { relocs, .. }) = &mut init {
            for reloc in relocs {
                match &mut reloc.target {
                    RelocTarget::Func(func)
                    | RelocTarget::Label(func, _)
                    | RelocTarget::LabelDiff { func, .. } => {
                        *func = func_symbols[*func];
                    }
                    RelocTarget::Global(_) => {}
                }
            }
        }
        let pushed = globals.push(GlobalDecl {
            name: obj.symbol().to_owned(),
            linkage: obj.linkage(),
            weak: obj.weak(),
            visibility: obj.visibility(),
            emission: obj.emission.clone(),
            size: layout.size as usize,
            align: align as usize,
            readonly: obj.readonly(),
            thread_local: obj.thread_local(),
            init,
        });
        debug_assert_eq!(pushed, id);
    }
    // An inline definition provides no external definition (6.7.4p7), so
    // its body is marked `InlineOnly` on the declaration: it reaches the
    // inliner (which may copy it into callers) but is dropped before
    // emission, and uses that were not inlined refer to the external
    // definition another translation unit provides.
    let runtime = Runtime { base: decls.len(), used: RefCell::new(Vec::new()) };
    let frames = NestedFrames::new(program.info());
    let funcs = program
        .funcs()
        .iter()
        .map(|f| {
            function(
                &decls,
                &func_symbols,
                &runtime,
                &globals,
                program.info(),
                &frames,
                f,
            )
        })
        .collect();
    // the runtime functions take the ids handed out as they were first
    // called, and only those are declared
    for decl in runtime.used.into_inner() {
        decls.push(decl);
    }
    let file_asm = program.file_asm().to_vec();
    Program { decls, globals, funcs, file_asm }
}

// The functions generated code calls without a declaration in the
// program: libatomic's generic entry points, libgcc's complex arithmetic
// helpers and the backend's floating-point environment operations. Each
// takes the next id after sema's functions when it is first called.
struct Runtime {
    base: usize,
    used: RefCell<Vec<FuncDecl>>,
}

impl Runtime {
    fn id(&self, decl: FuncDecl) -> FuncId {
        let mut used = self.used.borrow_mut();
        let index = match used.iter().position(|d| d.name == decl.name) {
            Some(index) => index,
            None => {
                used.push(decl);
                used.len() - 1
            }
        };
        FuncId::from_index(self.base + index)
    }
}

fn external_decl(name: &str, sig: Signature) -> FuncDecl {
    FuncDecl {
        name: name.to_owned(),
        sig,
        linkage: Linkage::External,
        weak: false,
        visibility: crate::types::Visibility::Default,
        emission: Default::default(),
        returns_twice: false,
        always_inline: false,
        no_inline: false,
        inline: Default::default(),
    }
}

// libgcc's `__mulsc3`/`__muldc3`/`__mulxc3` and `__divsc3`/... : `a+bi`
// times or over `c+di`, the four parts passed as reals, with Annex G's
// recovery of infinities from NaN results
fn libgcc_complex_decl(op: FBinOp, real: ScalarTy) -> FuncDecl {
    let (mode, real_ty) = match real {
        ScalarTy::Float => ("s", CType::Float),
        ScalarTy::Float32 => ("s", CType::Float32),
        ScalarTy::Double => ("d", CType::Double),
        ScalarTy::Float64 | ScalarTy::Float32x => (
            "d",
            match real {
                ScalarTy::Float64 => CType::Float64,
                _ => CType::Float32x,
            },
        ),
        ScalarTy::Float128 => ("t", CType::Float128),
        _ => (
            "x",
            match real {
                ScalarTy::Float64x => CType::Float64x,
                _ => CType::LongDouble,
            },
        ),
    };
    let op = if op == FBinOp::Mul { "mul" } else { "div" };
    let ty = CType::Complex(Box::new(real_ty));
    let ret = record_param(&ty, complex_layout(real));
    let params = vec![abi_param(real); 4];
    external_decl(
        &format!("__{op}{mode}c3"),
        Signature { params, ret: Some(ret), variadic: false },
    )
}

fn libgcc_int128_div_decl(op: IBinOp) -> FuncDecl {
    let name = match op {
        IBinOp::SDiv => "__divti3",
        IBinOp::UDiv => "__udivti3",
        IBinOp::SRem => "__modti3",
        IBinOp::URem => "__umodti3",
        _ => unreachable!("only 128-bit div/rem use libgcc helpers"),
    };
    let i128_p = AbiParam::wide(Type::I128).expect("i128 is a wide ABI slot");
    external_decl(
        name,
        Signature {
            params: vec![i128_p, i128_p],
            ret: Some(i128_p),
            variadic: false,
        },
    )
}

fn libgcc_int128_float_decl(from: ScalarTy, to: ScalarTy) -> FuncDecl {
    let fcode = |ty: ScalarTy| match ty {
        ScalarTy::Float | ScalarTy::Float32 => "sf",
        ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => "df",
        ScalarTy::LongDouble | ScalarTy::Float64x => "xf",
        ScalarTy::Float128 => "tf",
        _ => unreachable!("expected floating scalar type"),
    };
    let name = if from.is_float() {
        let uns = if to.is_signed() { "" } else { "uns" };
        format!("__fix{uns}{}ti", fcode(from))
    } else {
        let uns = if from.is_signed() { "" } else { "un" };
        format!("__float{uns}ti{}", fcode(to))
    };
    external_decl(
        &name,
        Signature {
            params: vec![abi_param(from)],
            ret: Some(abi_param(to)),
            variadic: false,
        },
    )
}

// An atomic object whose size is not 1, 2, 4 or 8 bytes is accessed
// through libatomic's generic entry points, as gcc does on x86-64 (16
// bytes included: no `cmpxchg16b` without `-mcx16`). Each takes the
// object's size and addresses of buffers holding the values.
fn lock_free_size(size: usize) -> bool {
    matches!(size, 1 | 2 | 4 | 8)
}

#[derive(Clone, Copy)]
enum LibAtomicFn {
    Load,
    Store,
    Exchange,
    CompareExchange,
}

impl LibAtomicFn {
    const ALL: [LibAtomicFn; 4] = [
        Self::Load,
        Self::Store,
        Self::Exchange,
        Self::CompareExchange,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Load => "__atomic_load",
            Self::Store => "__atomic_store",
            Self::Exchange => "__atomic_exchange",
            Self::CompareExchange => "__atomic_compare_exchange",
        }
    }

    // `void __atomic_load(size_t, void *obj, void *ret, int order)`, and
    // the store, exchange and compare-exchange variations on it; the last
    // returns `bool`
    fn sig(self) -> Signature {
        let order = abi_param(ScalarTy::Int(IntTy::Int));
        let mut params = vec![abi_param(ScalarTy::Int(IntTy::ULong)), AbiParam::ptr()];
        let (ptrs, orders, ret) = match self {
            Self::Load | Self::Store => (1, 1, None),
            Self::Exchange => (2, 1, None),
            Self::CompareExchange => (2, 2, Some(abi_param(ScalarTy::Int(IntTy::Bool)))),
        };
        params.extend(std::iter::repeat_n(AbiParam::ptr(), ptrs));
        params.extend(std::iter::repeat_n(order, orders));
        Signature { params, ret, variadic: false }
    }

    fn decl(self) -> FuncDecl {
        external_decl(self.name(), self.sig())
    }
}

impl Program {
    /// Whether the program calls into libatomic, so linking it needs `-latomic`.
    pub fn needs_libatomic(&self) -> bool {
        self.decls.iter().any(|(_, d)| {
            d.linkage == Linkage::External
                && (LibAtomicFn::ALL.iter().any(|f| f.name() == d.name)
                    || d.name == "__atomic_is_lock_free"
                    || d.name == AtomicFenv::Update.name())
        })
    }
}

fn atomic_order_arg(order: AtomicOrder) -> Value {
    Value::Const(match order {
        AtomicOrder::Relaxed => 0,
        AtomicOrder::Consume => 1,
        AtomicOrder::Acquire => 2,
        AtomicOrder::Release => 3,
        AtomicOrder::AcqRel => 4,
        AtomicOrder::SeqCst => 5,
    })
}

fn abi_param(ty: ScalarTy) -> AbiParam {
    match ty {
        ScalarTy::Ptr => AbiParam::ptr(),
        ScalarTy::Float | ScalarTy::Float32 => {
            AbiParam::wide(Type::F32).expect("f32 is a wide ABI slot")
        }
        ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => {
            AbiParam::wide(Type::F64).expect("f64 is a wide ABI slot")
        }
        ScalarTy::LongDouble | ScalarTy::Float64x => {
            AbiParam::wide(Type::F80).expect("f80 is a wide ABI slot")
        }
        ScalarTy::Float128 => AbiParam::wide(Type::F128).expect("f128 is a wide ABI slot"),
        ScalarTy::Float16 => AbiParam::wide(Type::F16).expect("f16 is a wide ABI slot"),
        ScalarTy::Int(i) => {
            let sign = if i.is_signed() {
                Signedness::Signed
            } else {
                Signedness::Unsigned
            };
            match i.bits() {
                8 => AbiParam::narrow(NarrowInt::I8, sign),
                16 => AbiParam::narrow(NarrowInt::I16, sign),
                32 => AbiParam::narrow(NarrowInt::I32, sign),
                64 => AbiParam::i64(),
                _ if i.is_bitint() => AbiParam::bitint128(),
                _ => AbiParam::wide(Type::I128).expect("i128 is a wide ABI slot"),
            }
        }
    }
}

fn lower_sig(fty: &CheckedFuncTy) -> Signature {
    let lower = |ty: &ValueTy| match ty {
        ValueTy::Scalar(s) => abi_param(s.scalar_ty()),
        // a record still incomplete at the end of the translation unit is
        // only ever declared, never called or defined (sema requires it
        // complete there): the slot is never classified
        ValueTy::Record(ty) => match ty.layout() {
            Some(layout) => record_param(ty, layout),
            None => AbiParam::ptr(),
        },
    };
    // Transparent unions keep union storage but use their first member's
    // ABI classification only in fixed parameter positions.
    let params = fty
        .params()
        .iter()
        .map(|p| {
            if let ValueTy::Record(ty) = p
                && let Some(def) = ty.record().and_then(|r| r.transparent_union())
            {
                return record_param(&def.members[0].ty, def.layout);
            }
            lower(p)
        })
        .collect();
    let ret = fty.ret().map(lower);
    Signature { params, ret, variadic: fty.varargs() }
}

/// The ABI slot of a structure or union of type `ty` passed by value.
/// Whether `ty` is exactly one `_Float128` field (possibly nested in
/// single-member structs or a 1-element array): psABI passes such an
/// aggregate whole in one XMM register.
fn lone_float128(ty: &CType) -> bool {
    match ty.unqual_top() {
        CType::Float128 => true,
        CType::Array(elem, Some(1)) => lone_float128(elem),
        CType::Record(r) if r.0.kind == RecordKind::Struct => match r.0.def() {
            Some(def) => {
                def.members.len() == 1
                    && def.members[0].bits.is_none()
                    && def.members[0].offset == 0
                    && lone_float128(&def.members[0].ty)
            }
            None => false,
        },
        _ => false,
    }
}

fn record_param(ty: &CType, layout: Layout) -> AbiParam {
    let mut bytes = AggBytes::default();
    agg_bytes(ty, 0, &mut bytes);
    // a whole 16-byte vector travels in one XMM register (gcc)
    bytes.vector16 = {
        // a direct 16-byte vector, or a record whose only member (at
        // offset 0) is one: both travel in one XMM register in gcc
        let mut inner = ty;
        loop {
            if let Some((_, b)) = inner.vector() {
                break b == 16;
            }
            match inner.record().and_then(|r| r.0.def()) {
                Some(def)
                    if def.members.len() == 1
                        && def.members[0].bits.is_none()
                        && def.members[0].offset == 0 =>
                {
                    inner = &def.members[0].ty;
                }
                _ => break false,
            }
        }
    };
    // a `long double _Complex` itself is class COMPLEX_X87 (psABI §3.2.3)
    bytes.complex_x87 = matches!(
        ty.complex_real(),
        Some(&CType::LongDouble) | Some(&CType::Float64x)
    );
    bytes.unaligned = unaligned_member(ty, 0);
    bytes.float128 = layout.size == 16 && lone_float128(ty);
    AbiParam::agg(layout.size as usize, layout.align as usize, bytes)
}

/// Does an object of type `ty` at byte `offset` of an aggregate hold a
/// scalar off its natural alignment, as a packed member can (psABI §3.2.3:
/// such an aggregate is class MEMORY)? As gcc judges it: a scalar by its
/// size (`long double` by 16, a complex one by its part's), an array by
/// its first element, and bit-fields never.
fn unaligned_member(ty: &CType, offset: u64) -> bool {
    match ty.unatomic() {
        CType::Record(r) => {
            r.0.def()
                .expect("by-value records are complete")
                .members
                .iter()
                .any(|m| m.bits.is_none() && unaligned_member(&m.ty, offset + m.offset))
        }
        // a flexible array member is no part of the value
        CType::Array(_, None) => false,
        CType::Array(elem, Some(_)) => unaligned_member(elem, offset),
        CType::Complex(real) => unaligned_member(real, offset),
        scalar => {
            let size = scalar.layout().expect("members are complete").size;
            !offset.is_multiple_of(size)
        }
    }
}

/// Mark which of the first 16 bytes of an object of type `ty` at byte
/// `offset` hold integer/pointer and which floating scalars — the layout
/// facts the ABI classifies an aggregate by.
fn agg_bytes(ty: &CType, offset: u64, bytes: &mut AggBytes) {
    if offset >= 16 {
        return;
    }
    // an `_Atomic` object classifies as its plain type, as in gcc
    match ty.unatomic() {
        CType::Record(r) => {
            for m in &r.0.def().expect("by-value records are complete").members {
                let Some(bits) = m.bits else {
                    agg_bytes(&m.ty, offset + m.offset, bytes);
                    continue;
                };
                if offset + m.offset >= 16 {
                    continue;
                }
                // a bit-field, named or not, makes the bytes holding its
                // bits integer ones (as gcc classifies them)
                let first = (offset + m.offset) * 8 + u64::from(bits.shift);
                let last = first + u64::from(bits.width) - 1;
                for b in first / 8..=(last / 8).min(15) {
                    bytes.int |= 1 << b;
                }
            }
        }
        CType::Array(elem, n) => {
            let size = elem.layout().expect("array elements are complete").size;
            for i in 0..n.unwrap_or(0) {
                let Some(at) = i.checked_mul(size).and_then(|d| offset.checked_add(d)) else {
                    break;
                };
                if at >= 16 {
                    break;
                }
                agg_bytes(elem, at, bytes);
            }
        }
        // a vector member: its elements classified like an array's
        CType::Vector(elem, vbytes) => {
            let size = elem.layout().expect("vector elements are complete").size;
            let mut i = 0;
            while i * size < *vbytes {
                let at = offset + i * size;
                if at >= 16 {
                    break;
                }
                agg_bytes(elem, at, bytes);
                i += 1;
            }
        }
        // classified as its two parts (psABI §3.2.3: `struct { T re, im; }`)
        CType::Complex(real) => {
            let size = real.layout().expect("real types are complete").size;
            agg_bytes(real, offset, bytes);
            agg_bytes(real, offset + size, bytes);
        }
        scalar => {
            let size = scalar.layout().expect("members are complete").size;
            let float = matches!(
                scalar,
                CType::Float
                    | CType::Double
                    | CType::Float32
                    | CType::Float64
                    | CType::Float32x
                    | CType::Float128
            );
            for b in offset..(offset + size).min(16) {
                // a `long double` claims its padding too (X87, X87UP)
                if matches!(scalar, CType::LongDouble | CType::Float64x) {
                    bytes.x87 |= 1 << b;
                } else if float {
                    bytes.float |= 1 << b;
                } else {
                    bytes.int |= 1 << b;
                }
            }
        }
    }
}

fn lower_func_sig(ty: &CheckedFuncTy, nested: bool) -> Signature {
    let mut sig = lower_sig(ty);
    if nested {
        sig.params.insert(0, AbiParam::static_chain());
    }
    sig
}

#[derive(Default)]
struct NestedFrames {
    sizes: FxHashMap<FuncId, u64>,
    captures: FxHashMap<ObjId, (FuncId, u64, bool)>,
    trampolines: FxHashMap<FuncId, (FuncId, u64)>,
}

impl NestedFrames {
    fn new(info: &checked::ProgramInfo) -> Self {
        let mut frames = Self::default();
        for sig in info.funcs().values() {
            if let Some(parent) = sig.nested_parent {
                frames.sizes.insert(parent, 8);
            }
        }
        for (obj, storage) in info.objs().iter().filter(|(_, storage)| storage.captured) {
            let owner = storage.owner();
            let size = frames
                .sizes
                .get_mut(&owner)
                .expect("capture owner has nested children");
            let vla = matches!(storage.ty(), checked::ObjectTy::RuntimeArray(_));
            frames.captures.insert(obj, (owner, *size, vla));
            *size += 8;
        }
        for (id, sig) in info.funcs().iter() {
            if let Some(parent) = sig.nested_parent.filter(|_| sig.nested_addr_taken) {
                let size = frames.sizes.get_mut(&parent).unwrap();
                frames.trampolines.insert(id, (parent, *size));
                *size += 24;
            }
        }
        frames
    }
}

fn function(
    decls: &IdTable<FuncId, FuncDecl>,
    func_symbols: &IdTable<FuncId, FuncId>,
    runtime: &Runtime,
    globals: &IdTable<GlobalId, GlobalDecl>,
    info: &checked::ProgramInfo,
    frames: &NestedFrames,
    func: &checked::Function,
) -> Function {
    let id = func_symbols[func.id()];
    let decl = &decls[id];
    let addr_taken_labels: Vec<LabelId> = info
        .labels()
        .iter()
        .filter(|(_, info)| info.func() == func.id() && info.addr_taken())
        .map(|(lid, _)| lid)
        .collect();
    // Label addresses a global's initializer already holds (`static void
    // *const dispatch[] = {&&a, ...}`), seeding the computed-goto
    // provenance analysis for loads from that global (see `FnGen`).
    let mut global_labels: FxHashMap<Base, FxHashSet<LabelId>> = FxHashMap::default();
    for (gid, gdecl) in globals.iter() {
        if let Some(GlobalInit::Data { relocs, .. }) = &gdecl.init {
            for reloc in relocs {
                if let RelocTarget::Label(f, label) = reloc.target
                    && f == id
                {
                    global_labels
                        .entry(Base::Global(gid))
                        .or_default()
                        .insert(label);
                }
            }
        }
    }
    let mut g = FnGen::new(
        decls,
        func_symbols,
        runtime,
        info.funcs(),
        info.labels(),
        addr_taken_labels.clone(),
        (func.id(), frames),
    );

    if g.checked_funcs[g.owner].nested_parent.is_some() {
        g.chain = Some(g.new_local(Type::Ptr, false));
    }
    // Parameters occupy the leading locals in declaration order, including unnamed ones.
    for p in func.params() {
        let local = g.new_local(
            match p.ty {
                ParamTy::Scalar(s) => s.machine_ty(),
                ParamTy::Record(layout) => agg_storage_ty(layout),
            },
            p.volatile,
        );
        g.bind_local(p.obj(), local);
    }
    if let Some(&size) = frames.sizes.get(&g.owner) {
        g.frame = Some(g.new_local(Type::Agg { size: size as usize, align: 8 }, false));
    }

    // Incoming parameters occupy sized objects; typed loads canonicalize their
    // low bits, so no entry load/convert/store sequence is needed.
    // Control reaching the closing `}` of a non-void function returns a value:
    // 0 from `main` (N3220 5.1.2.2.3); from any other function, using the
    // result is undefined (C17 6.9.1p12), but falling off is valid, so it
    // returns the same fixed 0 (a null pointer for a pointer return type).
    // (A structure or union result is an indeterminate object instead.)
    let mut items = g.block_items(func.body());
    if g.frame.is_some() {
        let mut entry = g.init_nested_frame(&func.body_span);
        entry.append(&mut items);
        items = entry;
    }
    if !matches!(items.last(), Some(Item::Ret(_))) {
        g.run_cleanups(&mut items, 0);
    }
    g.cleanup_live.clear();
    match decl.sig.ret {
        _ if matches!(items.last(), Some(Item::Ret(_))) => {}
        Some(ret) if ret.ty().is_agg() => {
            let local = g.new_local(ret.ty(), false);
            let addr = g.place_addr(&mut items, &HirPlace::Slot(local), &func.body_span);
            items.push(Item::Ret(Some(addr)));
        }
        Some(ret) if ret.ty().is_float() => items.push(Item::Ret(Some(Value::FConst(0.0)))),
        Some(ret) if ret.ty() == Type::I128 => items.push(Item::Ret(Some(Value::I128Const(0)))),
        Some(_) => items.push(Item::Ret(Some(Value::Const(0)))),
        None => {}
    }
    let mut root = Region {
        id: g.new_region_id(),
        kind: RegionKind::Block { body: items },
        span: func.body_span.clone(),
    };
    narrow_indirect_gotos(&mut root, &addr_taken_labels, global_labels);

    Function {
        id,
        locals: g.locals,
        temps: g.next_temp,
        addr_taken_labels: g.addr_taken_labels,
        body: root,
    }
}

/// The storage a pointer value may designate, for computed-goto
/// provenance: a local slot's object, or a global. Pointer *values*
/// track the union of bases they may point into; memory contents track,
/// per base, the union of label addresses stored there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Base {
    Local(LocalId),
    Global(GlobalId),
}

/// Computed-goto provenance state (see `narrow_indirect_gotos`):
/// which labels a temp/slot/memory location may hold the address of,
/// and which bases a pointer temp/slot/location may point into.
/// Absence of an entry means "unknown" and falls back to every
/// address-taken label; untracked writes and calls invalidate entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Prov {
    addr_taken: Vec<LabelId>,
    temp_labels: FxHashMap<TempId, FxHashSet<LabelId>>,
    temp_bases: FxHashMap<TempId, FxHashSet<Base>>,
    slot_labels: FxHashMap<LocalId, FxHashSet<LabelId>>,
    slot_bases: FxHashMap<LocalId, FxHashSet<Base>>,
    mem_labels: FxHashMap<Base, FxHashSet<LabelId>>,
    mem_bases: FxHashMap<Base, FxHashSet<Base>>,
}

fn union_into<K: Eq + std::hash::Hash, V: Eq + std::hash::Hash + Copy>(
    map: &mut FxHashMap<K, FxHashSet<V>>,
    key: K,
    vals: &FxHashSet<V>,
) {
    if !vals.is_empty() {
        map.entry(key).or_default().extend(vals.iter().copied());
    }
}

struct FnGen<'a> {
    fenv_access: bool,
    decls: &'a IdTable<FuncId, FuncDecl>,
    func_symbols: &'a IdTable<FuncId, FuncId>,
    checked_funcs: &'a IdTable<FuncId, checked::FuncSig>,
    owner: FuncId,
    frames: &'a NestedFrames,
    frame: Option<LocalId>,
    chain: Option<LocalId>,
    runtime: &'a Runtime,
    labels: &'a IdTable<LabelId, LabelInfo>,
    locals: Vec<LocalDecl>,
    local_slots: IdMap<ObjId, LocalId>,
    loop_regions: IdMap<LoopId, (RegionId, RegionId)>,
    switch_regions: IdMap<SwitchId, RegionId>,
    // A variable length array's local slot holds its storage's address;
    // `vla_saves` holds the stack pointer from before the allocation.
    // `vla_live` lists the arrays in scope, outermost first, and the loop
    // and switch maps how many were live where each began, so a jump out
    // releases the storage of every scope it leaves.
    vla_saves: IdMap<ObjId, LocalId>,
    vla_live: Vec<ObjId>,
    loop_vlas: IdMap<LoopId, usize>,
    switch_vlas: IdMap<SwitchId, usize>,
    cleanup_live: Vec<(ObjId, checked::Cleanup)>,
    loop_cleanups: IdMap<LoopId, usize>,
    switch_cleanups: IdMap<SwitchId, usize>,
    addr_taken_labels: Vec<LabelId>,
    // Temps holding a `_Float16` value at excess (float) precision:
    // a float-typed binop result not yet narrowed to binary16, which
    // conversions out of `_Float16` must not re-extend.
    excess_floats: FxHashSet<TempId>,
    switch_tys: Vec<Type>,
    next_temp: u32,
    next_region: u32,
}

impl<'a> FnGen<'a> {
    fn new(
        decls: &'a IdTable<FuncId, FuncDecl>,
        func_symbols: &'a IdTable<FuncId, FuncId>,
        runtime: &'a Runtime,
        checked_funcs: &'a IdTable<FuncId, checked::FuncSig>,
        labels: &'a IdTable<LabelId, LabelInfo>,
        addr_taken_labels: Vec<LabelId>,
        (owner, frames): (FuncId, &'a NestedFrames),
    ) -> Self {
        Self {
            fenv_access: false,
            decls,
            func_symbols,
            checked_funcs,
            owner,
            frames,
            frame: None,
            chain: None,
            runtime,
            labels,
            locals: Vec::new(),
            local_slots: IdMap::new(),
            loop_regions: IdMap::new(),
            switch_regions: IdMap::new(),
            vla_saves: IdMap::new(),
            vla_live: Vec::new(),
            loop_vlas: IdMap::new(),
            switch_vlas: IdMap::new(),
            cleanup_live: Vec::new(),
            loop_cleanups: IdMap::new(),
            switch_cleanups: IdMap::new(),
            addr_taken_labels,
            excess_floats: FxHashSet::default(),
            switch_tys: Vec::new(),
            next_temp: 0,
            next_region: 0,
        }
    }

    // Release the storage of every variable length array live past the
    // first `keep`: restore the stack pointer saved before the first of
    // them. Nothing to do when none are.
    fn release_vlas(&mut self, items: &mut Vec<Item>, keep: usize, span: &Span) {
        let Some(&first) = self.vla_live.get(keep) else {
            return;
        };
        let save = self.vla_saves[first];
        let val = Value::Temp(self.load(items, save, ScalarTy::Ptr, span));
        self.emit(items, InstKind::StackRestore { val }, span);
    }

    fn run_cleanups(&mut self, items: &mut Vec<Item>, keep: usize) {
        for i in (keep..self.cleanup_live.len()).rev() {
            let (obj, cleanup) = self.cleanup_live[i].clone();
            let span = &cleanup.span;
            let addr = if self.vla_saves.get(obj).is_some() {
                let slot = self.local_slots[obj];
                Value::Temp(self.load(items, slot, ScalarTy::Ptr, span))
            } else {
                self.place_addr(items, &HirPlace::Slot(self.local_slots[obj]), span)
            };
            let mut sig = lower_sig(&cleanup.sig);
            let dst = sig.ret.map(|_| self.new_temp());
            let arg = match sig.params.first() {
                Some(p) if p.ty().is_agg() => {
                    let slot = self.new_local(p.ty(), false);
                    let dst_addr = self.place_addr(items, &HirPlace::Slot(slot), span);
                    self.emit(
                        items,
                        InstKind::StorePtr {
                            addr: dst_addr,
                            val: addr,
                            ty: Type::Ptr,
                            volatile: false,
                        },
                        span,
                    );
                    dst_addr
                }
                _ => addr,
            };
            let varargs = if sig.params.is_empty() {
                vec![AbiParam::ptr()]
            } else {
                Vec::new()
            };
            let mut args = vec![arg];
            if let Some(parent) = self.checked_funcs[cleanup.func].nested_parent {
                sig.params.insert(0, AbiParam::static_chain());
                args.insert(0, self.lexical_frame(items, parent, span));
            }
            let callee = Callee::Direct(self.func_symbols[cleanup.func], sig);
            self.emit(
                items,
                InstKind::Call { dst, callee, args, varargs, forward_varargs: false },
                span,
            );
        }
    }

    fn new_temp(&mut self) -> TempId {
        let t = TempId(self.next_temp);
        self.next_temp += 1;
        t
    }

    fn new_region_id(&mut self) -> RegionId {
        let r = RegionId(self.next_region);
        self.next_region += 1;
        r
    }

    fn new_local(&mut self, ty: Type, volatile: bool) -> LocalId {
        let id = LocalId(self.locals.len() as u32);
        self.locals
            .push(LocalDecl { ty, addr_taken: false, volatile });
        id
    }

    fn bind_local(&mut self, obj: ObjId, local: LocalId) {
        let prev = self.local_slots.insert(obj, local);
        debug_assert!(prev.is_none(), "each object owns one storage slot");
    }

    fn init_nested_frame(&mut self, span: &Span) -> Vec<Item> {
        let mut items = Vec::new();
        let frame = self.frame.unwrap();
        let base = self.place_addr(&mut items, &HirPlace::Slot(frame), span);
        if let Some(chain) = self.chain {
            let parent = Value::Temp(self.load(&mut items, chain, ScalarTy::Ptr, span));
            self.store_ptr_raw(&mut items, base, parent, Type::Ptr, span);
        }
        for (&obj, &(owner, offset, _)) in &self.frames.captures {
            if owner == self.owner
                && let Some(&slot) = self.local_slots.get(obj)
            {
                let addr = self.offset_addr(&mut items, base, offset, span);
                let val = self.place_addr(&mut items, &HirPlace::Slot(slot), span);
                self.store_ptr_raw(&mut items, addr, val, Type::Ptr, span);
            }
        }
        for (&func, &(owner, offset)) in &self.frames.trampolines {
            if owner == self.owner {
                let dst = self.new_temp();
                let func = self.func_symbols[func];
                self.emit(&mut items, InstKind::FuncAddr { dst, func }, span);
                // movabs entry, %r11; movabs chain, %r10; jmp *%r11; nop
                for (disp, val, ty) in [
                    (0, Value::Const(0xbb49), Type::I16),
                    (2, Value::Temp(dst), Type::Ptr),
                    (10, Value::Const(0xba49), Type::I16),
                    (12, base, Type::Ptr),
                    (20, Value::Const(0x90e3_ff49), Type::I32),
                ] {
                    let addr = self.offset_addr(&mut items, base, offset + disp, span);
                    self.store_ptr_raw(&mut items, addr, val, ty, span);
                }
            }
        }
        items
    }

    fn lexical_frame(&mut self, items: &mut Vec<Item>, target: FuncId, span: &Span) -> Value {
        if target == self.owner {
            return self.place_addr(items, &HirPlace::Slot(self.frame.unwrap()), span);
        }
        let mut parent = self.checked_funcs[self.owner].nested_parent.unwrap();
        let mut frame = Value::Temp(self.load(items, self.chain.unwrap(), ScalarTy::Ptr, span));
        while parent != target {
            parent = self.checked_funcs[parent].nested_parent.unwrap();
            frame = self.load_ptr_raw(items, frame, Type::Ptr, span);
        }
        frame
    }

    fn emit(&mut self, items: &mut Vec<Item>, kind: InstKind, span: &Span) {
        items.push(Item::Inst(Inst {
            kind,
            span: span.clone(),
            fenv_access: self.fenv_access,
        }));
    }
}

impl Prov {
    fn join(&mut self, other: &Prov) {
        for (k, v) in &other.temp_labels {
            union_into(&mut self.temp_labels, *k, v);
        }
        for (k, v) in &other.temp_bases {
            union_into(&mut self.temp_bases, *k, v);
        }
        for (k, v) in &other.slot_labels {
            union_into(&mut self.slot_labels, *k, v);
        }
        for (k, v) in &other.slot_bases {
            union_into(&mut self.slot_bases, *k, v);
        }
        for (k, v) in &other.mem_labels {
            union_into(&mut self.mem_labels, *k, v);
        }
        for (k, v) in &other.mem_bases {
            union_into(&mut self.mem_bases, *k, v);
        }
    }

    fn value_labels(&self, v: &Value) -> Option<FxHashSet<LabelId>> {
        match v {
            Value::Temp(t) => self.temp_labels.get(t).cloned(),
            _ => None,
        }
    }

    fn value_bases(&self, v: &Value) -> Option<FxHashSet<Base>> {
        match v {
            Value::Temp(t) => self.temp_bases.get(t).cloned(),
            _ => None,
        }
    }

    /// The label/bases a load from memory at `addr` may read: present
    /// only when every base the address may designate has a tracked
    /// entry (a seed from a global initializer counts).
    fn mem_load(&self, addr: &Value) -> (Option<FxHashSet<LabelId>>, Option<FxHashSet<Base>>) {
        let Some(bases) = self.value_bases(addr) else {
            return (None, None);
        };
        let mut labels = FxHashSet::default();
        let mut mem_bases = FxHashSet::default();
        for base in &bases {
            match (self.mem_labels.get(base), self.mem_bases.get(base)) {
                (Some(ls), Some(bs)) => {
                    labels.extend(ls.iter().copied());
                    mem_bases.extend(bs.iter().copied());
                }
                (Some(ls), None) => {
                    labels.extend(ls.iter().copied());
                    return (Some(labels), None);
                }
                _ => return (None, None),
            }
        }
        (Some(labels), Some(mem_bases))
    }

    /// Record a store of `val` through `addr` for provenance. A store
    /// through a tracked base unions the value's provenance in (a store
    /// of a value with nothing tracked evicts the entry: that location
    /// may now hold anything). A store through an unknown address may
    /// alias any tracked location: a tracked value unions into every
    /// entry, an untracked one invalidates them all.
    fn note_mem_store(&mut self, addr: &Value, val: &Value) {
        let labels = self.value_labels(val);
        let bases = self.value_bases(val);
        match self.value_bases(addr) {
            Some(targets) => {
                for base in &targets {
                    match &labels {
                        Some(ls) => union_into(&mut self.mem_labels, *base, ls),
                        None => {
                            self.mem_labels.remove(base);
                        }
                    }
                    match &bases {
                        Some(bs) => union_into(&mut self.mem_bases, *base, bs),
                        None => {
                            self.mem_bases.remove(base);
                        }
                    }
                }
            }
            None => {
                match &labels {
                    Some(ls) => {
                        for set in self.mem_labels.values_mut() {
                            set.extend(ls.iter().copied());
                        }
                        for set in self.slot_labels.values_mut() {
                            set.extend(ls.iter().copied());
                        }
                    }
                    None => {
                        self.mem_labels.clear();
                        self.slot_labels.clear();
                    }
                }
                match &bases {
                    Some(bs) => {
                        for set in self.mem_bases.values_mut() {
                            set.extend(bs.iter().copied());
                        }
                        for set in self.slot_bases.values_mut() {
                            set.extend(bs.iter().copied());
                        }
                    }
                    None => {
                        self.mem_bases.clear();
                        self.slot_bases.clear();
                    }
                }
            }
        }
    }

    /// Drop all slot/memory provenance: a call may write through any
    /// pointer that escaped (and to any global), so what was tracked
    /// about storage contents no longer holds. Temp provenance is
    /// single-assignment values and survives.
    fn invalidate_storage(&mut self) {
        self.slot_labels.clear();
        self.slot_bases.clear();
        self.mem_labels.clear();
        self.mem_bases.clear();
    }

    /// Advance the provenance maps over one instruction walked by
    /// `narrow_indirect_gotos` (see the `Prov` field comment).
    fn note_inst(&mut self, kind: &InstKind) {
        match kind {
            InstKind::LabelAddr { dst, label } => {
                self.temp_labels
                    .insert(*dst, FxHashSet::from_iter([*label]));
            }
            InstKind::AddrLocal { dst, local } => {
                self.temp_bases
                    .insert(*dst, FxHashSet::from_iter([Base::Local(*local)]));
            }
            InstKind::AddrGlobal { dst, global } => {
                self.temp_bases
                    .insert(*dst, FxHashSet::from_iter([Base::Global(*global)]));
            }
            InstKind::Convert { dst, val, .. } => {
                if let Some(ls) = self.value_labels(val) {
                    self.temp_labels.insert(*dst, ls);
                }
                if let Some(bs) = self.value_bases(val) {
                    self.temp_bases.insert(*dst, bs);
                }
            }
            InstKind::IBin { dst, op, lhs, rhs, .. } => {
                // Pointer arithmetic keeps the addressed object; a
                // label address plus a constant offset stays that label.
                if matches!(op, IBinOp::Add | IBinOp::Sub) {
                    let from_lhs = self.value_bases(lhs);
                    let from_rhs = if matches!(op, IBinOp::Add) {
                        self.value_bases(rhs)
                    } else {
                        None
                    };
                    for bs in [from_lhs, from_rhs].into_iter().flatten() {
                        union_into(&mut self.temp_bases, *dst, &bs);
                    }
                }
                if matches!(op, IBinOp::Add | IBinOp::Sub) {
                    let (labelled, other) = match (self.value_labels(lhs), self.value_labels(rhs)) {
                        (Some(ls), None) => (ls, rhs),
                        (None, Some(ls)) if matches!(op, IBinOp::Add) => (ls, lhs),
                        _ => (FxHashSet::default(), rhs),
                    };
                    if !labelled.is_empty() {
                        if matches!(other, Value::Const(_)) {
                            union_into(&mut self.temp_labels, *dst, &labelled);
                        } else if !self.addr_taken.is_empty() {
                            // A variable offset from a label address can
                            // reach any of them (relative dispatch).
                            let all: FxHashSet<LabelId> = self.addr_taken.iter().copied().collect();
                            union_into(&mut self.temp_labels, *dst, &all);
                        }
                    }
                }
            }
            InstKind::LoadLocal { dst, local, .. } => {
                if let Some(ls) = self.slot_labels.get(local).cloned() {
                    self.temp_labels.insert(*dst, ls);
                }
                if let Some(bs) = self.slot_bases.get(local).cloned() {
                    self.temp_bases.insert(*dst, bs);
                }
            }
            InstKind::StoreLocal { local, val, .. } => {
                match self.value_labels(val) {
                    Some(ls) => union_into(&mut self.slot_labels, *local, &ls),
                    None => {
                        self.slot_labels.remove(local);
                    }
                }
                match self.value_bases(val) {
                    Some(bs) => union_into(&mut self.slot_bases, *local, &bs),
                    None => {
                        self.slot_bases.remove(local);
                    }
                }
            }
            InstKind::LoadPtr { dst, addr, .. } | InstKind::AtomicLoad { dst, addr, .. } => {
                let (labels, bases) = self.mem_load(addr);
                if let Some(ls) = labels {
                    self.temp_labels.insert(*dst, ls);
                }
                if let Some(bs) = bases {
                    self.temp_bases.insert(*dst, bs);
                }
            }
            InstKind::StorePtr { addr, val, .. } | InstKind::AtomicStore { addr, val, .. } => {
                self.note_mem_store(addr, val);
            }
            InstKind::AtomicXchg { dst, addr, val, .. } => {
                let (labels, bases) = self.mem_load(addr);
                if let Some(ls) = labels {
                    self.temp_labels.insert(*dst, ls);
                }
                if let Some(bs) = bases {
                    self.temp_bases.insert(*dst, bs);
                }
                self.note_mem_store(addr, val);
            }
            InstKind::AtomicCmpXchg { addr, desired, .. } => {
                self.note_mem_store(addr, desired);
            }
            InstKind::AtomicRmw { addr, .. } => match self.value_bases(addr) {
                Some(targets) => {
                    for base in &targets {
                        self.mem_labels.remove(base);
                        self.mem_bases.remove(base);
                    }
                }
                None => self.invalidate_storage(),
            },
            InstKind::Copy { dst, src, .. } => {
                match (self.value_bases(dst), self.value_bases(src)) {
                    (Some(targets), Some(_sources)) => {
                        let (labels, bases) = self.mem_load(src);
                        for base in &targets {
                            match &labels {
                                Some(ls) => union_into(&mut self.mem_labels, *base, ls),
                                None => {
                                    self.mem_labels.remove(base);
                                }
                            }
                            match &bases {
                                Some(bs) => union_into(&mut self.mem_bases, *base, bs),
                                None => {
                                    self.mem_bases.remove(base);
                                }
                            }
                        }
                    }
                    _ => self.invalidate_storage(),
                }
            }
            InstKind::Call { .. } => self.invalidate_storage(),
            _ => {}
        }
    }

    /// The successor labels a computed goto through `target` may reach:
    /// the labels the target value may hold, or every address-taken
    /// label when that is not tracked.
    fn computed_goto_targets(&self, target: &Value) -> Vec<LabelId> {
        if let Value::Temp(t) = target
            && let Some(ls) = self.temp_labels.get(t)
        {
            let targets: Vec<LabelId> = self
                .addr_taken
                .iter()
                .copied()
                .filter(|l| ls.contains(l))
                .collect();
            if !targets.is_empty() {
                return targets;
            }
        }
        self.addr_taken.clone()
    }
}

/// Narrow every `IndirectGoto`'s successors to the labels its target
/// may hold, by a may-provenance dataflow over the finished body:
/// label addresses flow through temps, slots, and base-addressed
/// memory (see `Prov`); anything untracked falls back to every
/// address-taken label. Listing every address-taken label would add
/// spurious edges that bypass definitions of temps live across an
/// indirect goto, which the IR verifier rightly rejects — and a
/// successor set narrower than the truth would lose real edges.
/// The walk repeats to a fixed point (targets and the entry state
/// only grow by union), so labels reaching a goto through a loop
/// back edge or a backward `goto` are included.
fn narrow_indirect_gotos(
    root: &mut Region,
    addr_taken: &[LabelId],
    mem_labels: FxHashMap<Base, FxHashSet<LabelId>>,
) {
    let mut entry = Prov { addr_taken: addr_taken.to_vec(), mem_labels, ..Prov::default() };
    loop {
        let mut st = entry.clone();
        let mut changed = false;
        walk_region(root, &mut st, &mut changed);
        let mut next = entry.clone();
        next.join(&st);
        changed |= next != entry;
        entry = next;
        if !changed {
            break;
        }
    }
}

fn walk_region(region: &mut Region, st: &mut Prov, changed: &mut bool) {
    match &mut region.kind {
        RegionKind::Block { body } | RegionKind::Loop { body } => walk_items(body, st, changed),
        RegionKind::If { then, els, .. } => {
            let mut then_st = st.clone();
            walk_items(then, &mut then_st, changed);
            let mut els_st = st.clone();
            walk_items(els, &mut els_st, changed);
            then_st.join(&els_st);
            *st = then_st;
        }
        RegionKind::Switch { body, .. } => walk_items(body, st, changed),
    }
}

fn walk_items(items: &mut [Item], st: &mut Prov, changed: &mut bool) {
    for item in items {
        match item {
            Item::Inst(inst) => st.note_inst(&inst.kind),
            Item::Region(region) => walk_region(region, st, changed),
            Item::IndirectGoto { target, targets } => {
                let computed = st.computed_goto_targets(target);
                let merged: Vec<LabelId> = st
                    .addr_taken
                    .iter()
                    .copied()
                    .filter(|l| targets.contains(l) || computed.contains(l))
                    .collect();
                if merged.len() != targets.len() {
                    *targets = merged;
                    *changed = true;
                }
            }
            _ => {}
        }
    }
}

impl<'a> FnGen<'a> {
    /// Load a sized local into a fresh canonical 64-bit temp.
    fn load(&mut self, items: &mut Vec<Item>, local: LocalId, ty: ScalarTy, span: &Span) -> TempId {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::LoadLocal {
                dst,
                local,
                ty: ty.machine_ty(),
                signed: ty.is_signed(),
                volatile: false,
            },
            span,
        );
        dst
    }

    fn store(&mut self, items: &mut Vec<Item>, local: LocalId, val: Value, ty: Type, span: &Span) {
        self.emit(
            items,
            InstKind::StoreLocal { local, val, ty, volatile: false },
            span,
        );
    }

    /// Lower a checked place, evaluating any address computation once.
    fn place(&mut self, items: &mut Vec<Item>, place: &Place, span: &Span) -> HirPlace {
        match place.kind() {
            // a variable length array lives where its slot points
            PlaceKind::Local(obj) if self.vla_saves.get(*obj).is_some() => {
                let slot = self.local_slots[*obj];
                HirPlace::Mem(Value::Temp(self.load(items, slot, ScalarTy::Ptr, span)))
            }
            PlaceKind::Local(obj) => {
                if let Some(&slot) = self.local_slots.get(*obj) {
                    return HirPlace::Slot(slot);
                }
                let (owner, offset, vla) = self.frames.captures[obj];
                let frame = self.lexical_frame(items, owner, span);
                let field = self.offset_addr(items, frame, offset, span);
                let mut ptr = self.load_ptr_raw(items, field, Type::Ptr, span);
                if vla {
                    ptr = self.load_ptr_raw(items, ptr, Type::Ptr, span);
                }
                HirPlace::Mem(ptr)
            }
            // a static object lives at its symbol's address (N3220 6.2.4p3)
            PlaceKind::Static(global) => {
                let dst = self.new_temp();
                self.emit(items, InstKind::AddrGlobal { dst, global: *global }, span);
                HirPlace::Mem(Value::Temp(dst))
            }
            PlaceKind::Deref(ptr) => HirPlace::Mem(self.val(items, ptr)),
            // `s.f`: the record's address plus the folded member offset
            PlaceKind::Member { base, offset, .. } => {
                let base = self.place(items, base, span);
                let addr = self.place_addr(items, &base, span);
                HirPlace::Mem(self.offset_addr(items, addr, *offset, span))
            }
            PlaceKind::BitField { base, offset, bits } => {
                let base = self.place(items, base, span);
                let addr = self.place_addr(items, &base, span);
                HirPlace::Bits(self.offset_addr(items, addr, *offset, span), *bits)
            }
            PlaceKind::Agg(agg) => HirPlace::Mem(self.agg(items, agg)),
        }
    }

    fn offset_addr(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        offset: u64,
        span: &Span,
    ) -> Value {
        self.offset_addr_value(items, addr, Value::Const(offset as i64), span)
    }

    /// Evaluate an aggregate expression to the address of storage holding
    /// its value.
    fn agg(&mut self, items: &mut Vec<Item>, e: &AggExpr) -> Value {
        let span = &e.span;
        match e.kind() {
            AggExprKind::Union(init) => {
                let layout = e.layout();
                let slot = self.new_local(
                    Type::Agg { size: layout.size as usize, align: layout.align as usize },
                    false,
                );
                self.init_array(items, slot, layout.size, init, span);
                self.place_addr(items, &HirPlace::Slot(slot), span)
            }
            AggExprKind::Place(place) => {
                let p = self.place(items, place, span);
                let addr = self.place_addr(items, &p, span);
                if place.atomic() {
                    let layout = e.layout();
                    if !lock_free_size(layout.size as usize) {
                        return self.generic_load(items, addr, layout, AtomicOrder::SeqCst, span);
                    }
                    let int_ty = int_ty_for_size(layout.size as usize);
                    let bits = self.new_temp();
                    self.emit(
                        items,
                        InstKind::AtomicLoad {
                            dst: bits,
                            addr,
                            ty: int_ty,
                            signed: false,
                            order: AtomicOrder::SeqCst,
                        },
                        span,
                    );
                    let tmp = self.new_local(
                        Type::Agg { size: layout.size as usize, align: layout.align as usize },
                        false,
                    );
                    let dst = self.place_addr(items, &HirPlace::Slot(tmp), span);
                    self.emit(
                        items,
                        InstKind::StorePtr {
                            addr: dst,
                            val: Value::Temp(bits),
                            ty: int_ty,
                            volatile: false,
                        },
                        span,
                    );
                    return dst;
                }
                addr
            }
            // the lhs address first, as for scalar assignment
            AggExprKind::Assign { lhs, rhs } => {
                let p = self.place(items, lhs, span);
                let src = self.agg(items, rhs);
                let dst = self.place_addr(items, &p, span);
                if lhs.atomic() {
                    let size = e.layout().size as usize;
                    if !lock_free_size(size) {
                        let args = [dst, src, atomic_order_arg(AtomicOrder::SeqCst)];
                        self.libatomic_call(items, LibAtomicFn::Store, size, &args, span);
                        return src;
                    }
                    let int_ty = int_ty_for_size(size);
                    let bits = self.new_temp();
                    self.emit(
                        items,
                        InstKind::LoadPtr {
                            dst: bits,
                            addr: src,
                            ty: int_ty,
                            signed: false,
                            volatile: false,
                        },
                        span,
                    );
                    self.emit(
                        items,
                        InstKind::AtomicStore {
                            addr: dst,
                            val: Value::Temp(bits),
                            ty: int_ty,
                            order: AtomicOrder::SeqCst,
                        },
                        span,
                    );
                    return src;
                }
                self.copy(items, dst, src, e.layout(), span);
                dst
            }
            AggExprKind::Comma { lhs, rhs } => {
                self.void_expr(items, lhs);
                self.agg(items, rhs)
            }
            // like a call's result, the ABI decides where a variadic
            // aggregate is found; `dst` is that storage's address
            AggExprKind::VaArg { ap, ty } => {
                let ap = self.val(items, ap);
                let dst = self.new_temp();
                let param = record_param(ty, e.layout());
                self.emit(items, InstKind::VaArg { dst, ap, param }, span);
                Value::Temp(dst)
            }
            AggExprKind::AtomicLoad { ptr, order } => {
                let addr = self.val(items, ptr);
                let layout = e.layout();
                if !lock_free_size(layout.size as usize) {
                    return self.generic_load(items, addr, layout, *order, span);
                }
                let int_ty = int_ty_for_size(layout.size as usize);
                let bits = self.new_temp();
                self.emit(
                    items,
                    InstKind::AtomicLoad {
                        dst: bits,
                        addr,
                        ty: int_ty,
                        signed: false,
                        order: *order,
                    },
                    span,
                );
                let slot = self.new_local(
                    Type::Agg { size: layout.size as usize, align: layout.align as usize },
                    false,
                );
                let dst = self.place_addr(items, &HirPlace::Slot(slot), span);
                self.store_ptr_raw(items, dst, Value::Temp(bits), int_ty, span);
                dst
            }
            AggExprKind::AtomicXchg { ptr, val, order } => {
                let addr = self.val(items, ptr);
                let src = self.agg(items, val);
                let layout = e.layout();
                if !lock_free_size(layout.size as usize) {
                    let ret = self.atomic_buf(items, layout, span);
                    let args = [addr, src, ret, atomic_order_arg(*order)];
                    let size = layout.size as usize;
                    self.libatomic_call(items, LibAtomicFn::Exchange, size, &args, span);
                    return ret;
                }
                let int_ty = int_ty_for_size(layout.size as usize);
                let in_bits = self.load_ptr_raw(items, src, int_ty, span);
                let out_bits =
                    self.atomic_xchg_raw(items, addr, in_bits, int_ty, false, *order, span);
                let slot = self.new_local(
                    Type::Agg { size: layout.size as usize, align: layout.align as usize },
                    false,
                );
                let dst = self.place_addr(items, &HirPlace::Slot(slot), span);
                self.store_ptr_raw(items, dst, out_bits, int_ty, span);
                dst
            }
            AggExprKind::Complex(c) => {
                let parts = self.complex_parts_of(items, c, span);
                self.complex_temp(items, parts, c.real(), span)
            }
            // an aggregate result's storage belongs to the call (the ABI
            // decides where it lives); its `dst` is that storage's address
            AggExprKind::Call { callee, args } => {
                let dst = self.new_temp();
                self.call(items, Some(dst), callee, args, span);
                Value::Temp(dst)
            }
            // the arms' addresses join like scalar `?:` arms do
            AggExprKind::Cond { cond, then, els } => {
                if let Some(arm) = self.constant_arm(cond, then, els) {
                    return self.agg(items, arm);
                }
                let join = self.new_local(Type::Ptr, false);
                let c = self.val(items, cond);
                let mut then_items = Vec::new();
                let t = self.agg(&mut then_items, then);
                self.store(&mut then_items, join, t, Type::Ptr, span);
                let mut els_items = Vec::new();
                let v = self.agg(&mut els_items, els);
                self.store(&mut els_items, join, v, Type::Ptr, span);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c, then: then_items, els: els_items },
                    span: span.clone(),
                }));
                Value::Temp(self.load(items, join, ScalarTy::Ptr, span))
            }
            AggExprKind::StmtExpr { stmts, tail } => {
                let live = self.vla_live.len();
                let clive = self.cleanup_live.len();
                let layout = e.layout();
                let (mut body, src) = self.block_with_tail(stmts, |g, body| g.agg(body, tail));
                let slot = self.new_local(
                    Type::Agg { size: layout.size as usize, align: layout.align as usize },
                    false,
                );
                let dst = self.place_addr(&mut body, &HirPlace::Slot(slot), span);
                self.copy(&mut body, dst, src, layout, span);
                self.run_cleanups(&mut body, clive);
                self.cleanup_live.truncate(clive);
                self.release_vlas(&mut body, live, span);
                self.vla_live.truncate(live);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::Block { body },
                    span: span.clone(),
                }));
                self.place_addr(items, &HirPlace::Slot(slot), span)
            }
        }
    }

    fn copy(&mut self, items: &mut Vec<Item>, dst: Value, src: Value, layout: Layout, span: &Span) {
        let size = layout.size as usize;
        self.emit(
            items,
            InstKind::Copy { dst, src, size, volatile: false },
            span,
        );
    }

    /// The address a place designates: a local's slot address (marking it
    /// address-taken), or the already-evaluated pointer.
    fn place_addr(&mut self, items: &mut Vec<Item>, place: &HirPlace, span: &Span) -> Value {
        match place {
            HirPlace::Slot(local) => {
                self.locals[local.0 as usize].addr_taken = true;
                let dst = self.new_temp();
                self.emit(items, InstKind::AddrLocal { dst, local: *local }, span);
                Value::Temp(dst)
            }
            HirPlace::Mem(addr) => *addr,
            HirPlace::Bits(..) => unreachable!("sema rejects the address of a bit-field"),
        }
    }

    /// `lhs op rhs` at 64 bits, folded when both are constants.
    fn ibin64(
        &mut self,
        items: &mut Vec<Item>,
        op: IBinOp,
        lhs: Value,
        rhs: Value,
        span: &Span,
    ) -> Value {
        if let (Value::Const(l), Value::Const(r)) = (lhs, rhs) {
            let folded = match op {
                IBinOp::And => Some(l & r),
                IBinOp::Or => Some(l | r),
                IBinOp::Shl => Some(((l as u64) << r) as i64),
                IBinOp::LShr => Some(((l as u64) >> r) as i64),
                IBinOp::AShr => Some(l >> r),
                _ => None,
            };
            if let Some(v) = folded {
                return Value::Const(v);
            }
        }
        let dst = self.new_temp();
        let flags = UbFlags::default();
        let kind = InstKind::IBin { dst, op, lhs, rhs, ty: Type::I64, flags };
        self.emit(items, kind, span);
        Value::Temp(dst)
    }

    /// Reduce a canonical 64-bit value to a bit-field's width, extended
    /// back per its signedness: shift the field's top bit to bit 63, then
    /// back down.
    fn extend_bits(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        bits: BitField,
        span: &Span,
    ) -> Value {
        if let Value::Const(c) = val {
            return Value::Const(bits.truncate(c));
        }
        let up = 64 - bits.width;
        if up == 0 {
            return val;
        }
        let high = self.ibin64(items, IBinOp::Shl, val, Value::Const(i64::from(up)), span);
        let down = if bits.signed {
            IBinOp::AShr
        } else {
            IBinOp::LShr
        };
        self.ibin64(items, down, high, Value::Const(i64::from(up)), span)
    }

    fn load_unit(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) -> Value {
        let mut unit = None;
        for (at, ty) in bits.pieces() {
            let addr = self.offset_addr(items, addr, at, span);
            let dst = self.new_temp();
            let kind = InstKind::LoadPtr { dst, addr, ty, signed: false, volatile };
            self.emit(items, kind, span);
            let piece = Value::Temp(dst);
            unit = Some(match unit {
                None => piece,
                Some(low) => {
                    let shift = Value::Const(8 * at as i64);
                    let high = self.ibin64(items, IBinOp::Shl, piece, shift, span);
                    self.ibin64(items, IBinOp::Or, low, high, span)
                }
            });
        }
        unit.expect("a bit-field's unit has a byte")
    }

    // A nine-byte unit (a packed bit-field's, starting mid-byte and
    // ending past the eighth byte): its first eight bytes and its ninth.
    fn load_nine(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        volatile: bool,
        span: &Span,
    ) -> (Value, Value) {
        let mut load = |this: &mut Self, at: u64, ty: Type| {
            let addr = this.offset_addr(items, addr, at, span);
            let dst = this.new_temp();
            let kind = InstKind::LoadPtr { dst, addr, ty, signed: false, volatile };
            this.emit(items, kind, span);
            Value::Temp(dst)
        };
        (load(self, 0, Type::I64), load(self, 8, Type::I8))
    }

    /// Store into a bit-field with a nine-byte unit: the low `64 - shift`
    /// bits of `val` into the top of the first eight bytes, the rest into
    /// the bottom of the ninth.
    fn write_nine(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        val: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) {
        let (lo, hi) = self.load_nine(items, addr, volatile, span);
        let keep = Value::Const(((1u64 << bits.shift) - 1) as i64);
        let shift = Value::Const(i64::from(bits.shift));
        let kept = self.ibin64(items, IBinOp::And, lo, keep, span);
        let placed = self.ibin64(items, IBinOp::Shl, val, shift, span);
        let lo = self.ibin64(items, IBinOp::Or, kept, placed, span);
        let high_mask = (1i64 << (bits.shift + bits.width - 64)) - 1;
        let kept = self.ibin64(items, IBinOp::And, hi, Value::Const(!high_mask), span);
        let rest = Value::Const(i64::from(64 - bits.shift));
        let high = self.ibin64(items, IBinOp::LShr, val, rest, span);
        let high = self.ibin64(items, IBinOp::And, high, Value::Const(high_mask), span);
        let hi = self.ibin64(items, IBinOp::Or, kept, high, span);
        for (at, ty, val) in [(0, Type::I64, lo), (8, Type::I8, hi)] {
            let addr = self.offset_addr(items, addr, at, span);
            let kind = InstKind::StorePtr { addr, val, ty, volatile };
            self.emit(items, kind, span);
        }
    }

    /// A bit-field's value: its unit loaded, the field's bits moved to the
    /// top and shifted back down, sign- or zero-extending them.
    fn read_bits(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) -> Value {
        let (unit, shift) = if bits.size == 9 {
            // the field's bits from the first eight bytes, then the ninth's
            // above them: the field now starts at bit 0
            let (lo, hi) = self.load_nine(items, addr, volatile, span);
            let rest = Value::Const(i64::from(64 - bits.shift));
            let low = self.ibin64(
                items,
                IBinOp::LShr,
                lo,
                Value::Const(i64::from(bits.shift)),
                span,
            );
            let high = self.ibin64(items, IBinOp::Shl, hi, rest, span);
            (self.ibin64(items, IBinOp::Or, low, high, span), 0)
        } else {
            (
                self.load_unit(items, addr, bits, volatile, span),
                bits.shift,
            )
        };
        let top = 64 - shift - bits.width;
        let high = if top == 0 {
            unit
        } else {
            self.ibin64(items, IBinOp::Shl, unit, Value::Const(i64::from(top)), span)
        };
        let down = 64 - bits.width;
        if down == 0 {
            return high;
        }
        let op = if bits.signed {
            IBinOp::AShr
        } else {
            IBinOp::LShr
        };
        self.ibin64(items, op, high, Value::Const(i64::from(down)), span)
    }

    /// Store `val` into a bit-field, rewriting only its bits of the unit
    /// (unless it fills the unit), and yield the value it now holds.
    fn write_bits(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        val: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) -> Value {
        if bits.size == 9 {
            self.write_nine(items, addr, val, bits, volatile, span);
            return self.extend_bits(items, val, bits, span);
        }
        let unit_bits = u32::from(bits.size) * 8;
        let merged = if bits.width == unit_bits {
            val
        } else {
            let mask = bits.mask();
            let keep = !(mask << bits.shift) as i64;
            let unit = self.load_unit(items, addr, bits, volatile, span);
            let cleared = self.ibin64(items, IBinOp::And, unit, Value::Const(keep), span);
            let field = self.ibin64(items, IBinOp::And, val, Value::Const(mask as i64), span);
            let shift = Value::Const(i64::from(bits.shift));
            let placed = self.ibin64(items, IBinOp::Shl, field, shift, span);
            self.ibin64(items, IBinOp::Or, cleared, placed, span)
        };
        for (at, ty) in bits.pieces() {
            let piece_addr = self.offset_addr(items, addr, at, span);
            let shift = Value::Const(8 * at as i64);
            let piece = if at == 0 {
                merged
            } else {
                self.ibin64(items, IBinOp::LShr, merged, shift, span)
            };
            let kind = InstKind::StorePtr { addr: piece_addr, val: piece, ty, volatile };
            self.emit(items, kind, span);
        }
        self.extend_bits(items, val, bits, span)
    }

    fn ibin128(
        &mut self,
        items: &mut Vec<Item>,
        op: IBinOp,
        lhs: Value,
        rhs: Value,
        span: &Span,
    ) -> Value {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin { dst, op, lhs, rhs, ty: Type::I128, flags: UbFlags::default() },
            span,
        );
        Value::Temp(dst)
    }

    fn zext_to_128(&mut self, items: &mut Vec<Item>, val: Value, span: &Span) -> Value {
        if let Value::Const(c) = val {
            return Value::I128Const(i128::from(c as u64));
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::Convert { dst, kind: CastKind::Zext64To128, val },
            span,
        );
        Value::Temp(dst)
    }

    fn trunc_from_128(&mut self, items: &mut Vec<Item>, val: Value, span: &Span) -> Value {
        if let Value::I128Const(c) = val {
            return Value::Const(c as i64);
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::Convert { dst, kind: CastKind::Trunc128To64, val },
            span,
        );
        Value::Temp(dst)
    }

    fn extend_bits_128(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        bits: BitField,
        span: &Span,
    ) -> Value {
        if let Value::I128Const(c) = val {
            return Value::I128Const(bits.truncate_128(c));
        }
        let up = 128 - bits.width;
        if up == 0 {
            return val;
        }
        let high = self.ibin128(items, IBinOp::Shl, val, Value::Const(i64::from(up)), span);
        let down = if bits.signed {
            IBinOp::AShr
        } else {
            IBinOp::LShr
        };
        self.ibin128(items, down, high, Value::Const(i64::from(up)), span)
    }

    fn load_unit_128(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) -> Value {
        if bits.size == 16 {
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::LoadPtr { dst, addr, ty: Type::I128, signed: false, volatile },
                span,
            );
            return Value::Temp(dst);
        }
        let mut unit = None;
        for (at, ty) in bits.pieces() {
            let addr = self.offset_addr(items, addr, at, span);
            let dst = self.new_temp();
            let kind = InstKind::LoadPtr { dst, addr, ty, signed: false, volatile };
            self.emit(items, kind, span);
            let piece = self.zext_to_128(items, Value::Temp(dst), span);
            unit = Some(match unit {
                None => piece,
                Some(low) => {
                    let shift = Value::Const(8 * at as i64);
                    let high = self.ibin128(items, IBinOp::Shl, piece, shift, span);
                    self.ibin128(items, IBinOp::Or, low, high, span)
                }
            });
        }
        unit.expect("a bit-field's unit has a byte")
    }

    fn load_seventeen(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        volatile: bool,
        span: &Span,
    ) -> (Value, Value) {
        let lo = self.new_temp();
        self.emit(
            items,
            InstKind::LoadPtr { dst: lo, addr, ty: Type::I128, signed: false, volatile },
            span,
        );
        let hi_addr = self.offset_addr(items, addr, 16, span);
        let hi = self.new_temp();
        self.emit(
            items,
            InstKind::LoadPtr { dst: hi, addr: hi_addr, ty: Type::I8, signed: false, volatile },
            span,
        );
        (Value::Temp(lo), Value::Temp(hi))
    }

    fn write_seventeen(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        val: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) {
        let (lo, hi64) = self.load_seventeen(items, addr, volatile, span);
        let keep = Value::I128Const(((1u128 << bits.shift) - 1) as i128);
        let shift = Value::Const(i64::from(bits.shift));
        let kept = self.ibin128(items, IBinOp::And, lo, keep, span);
        let placed = self.ibin128(items, IBinOp::Shl, val, shift, span);
        let lo = self.ibin128(items, IBinOp::Or, kept, placed, span);
        let high_mask = (1i64 << (bits.shift + bits.width - 128)) - 1;
        let kept_hi = self.ibin64(items, IBinOp::And, hi64, Value::Const(!high_mask), span);
        let rest = Value::Const(i64::from(128 - bits.shift));
        let high = self.ibin128(items, IBinOp::LShr, val, rest, span);
        let high = self.trunc_from_128(items, high, span);
        let high = self.ibin64(items, IBinOp::And, high, Value::Const(high_mask), span);
        let hi = self.ibin64(items, IBinOp::Or, kept_hi, high, span);
        self.emit(
            items,
            InstKind::StorePtr { addr, val: lo, ty: Type::I128, volatile },
            span,
        );
        let hi_addr = self.offset_addr(items, addr, 16, span);
        self.emit(
            items,
            InstKind::StorePtr { addr: hi_addr, val: hi, ty: Type::I8, volatile },
            span,
        );
    }

    fn read_bits_128(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) -> Value {
        let (unit, shift) = if bits.size == 17 {
            let (lo, hi64) = self.load_seventeen(items, addr, volatile, span);
            let hi = self.zext_to_128(items, hi64, span);
            let rest = Value::Const(i64::from(128 - bits.shift));
            let low = self.ibin128(
                items,
                IBinOp::LShr,
                lo,
                Value::Const(i64::from(bits.shift)),
                span,
            );
            let high = self.ibin128(items, IBinOp::Shl, hi, rest, span);
            (self.ibin128(items, IBinOp::Or, low, high, span), 0)
        } else {
            (
                self.load_unit_128(items, addr, bits, volatile, span),
                bits.shift,
            )
        };
        let top = 128 - shift - bits.width;
        let high = if top == 0 {
            unit
        } else {
            self.ibin128(items, IBinOp::Shl, unit, Value::Const(i64::from(top)), span)
        };
        let down = 128 - bits.width;
        if down == 0 {
            return high;
        }
        let op = if bits.signed {
            IBinOp::AShr
        } else {
            IBinOp::LShr
        };
        self.ibin128(items, op, high, Value::Const(i64::from(down)), span)
    }

    fn write_bits_128(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        val: Value,
        bits: BitField,
        volatile: bool,
        span: &Span,
    ) -> Value {
        if bits.size == 17 {
            self.write_seventeen(items, addr, val, bits, volatile, span);
            return self.extend_bits_128(items, val, bits, span);
        }
        let unit_bits = u32::from(bits.size) * 8;
        let merged = if bits.width == unit_bits {
            val
        } else {
            let mask = bits.mask_128();
            let keep = !(mask << bits.shift) as i128;
            let unit = self.load_unit_128(items, addr, bits, volatile, span);
            let cleared = self.ibin128(items, IBinOp::And, unit, Value::I128Const(keep), span);
            let field = self.ibin128(
                items,
                IBinOp::And,
                val,
                Value::I128Const(mask as i128),
                span,
            );
            let shift = Value::Const(i64::from(bits.shift));
            let placed = self.ibin128(items, IBinOp::Shl, field, shift, span);
            self.ibin128(items, IBinOp::Or, cleared, placed, span)
        };
        if bits.size == 16 {
            self.emit(
                items,
                InstKind::StorePtr { addr, val: merged, ty: Type::I128, volatile },
                span,
            );
        } else {
            for (at, ty) in bits.pieces() {
                let piece_addr = self.offset_addr(items, addr, at, span);
                let shifted = if at == 0 {
                    merged
                } else {
                    self.ibin128(
                        items,
                        IBinOp::LShr,
                        merged,
                        Value::Const(8 * at as i64),
                        span,
                    )
                };
                let piece = self.trunc_from_128(items, shifted, span);
                let kind = InstKind::StorePtr { addr: piece_addr, val: piece, ty, volatile };
                self.emit(items, kind, span);
            }
        }
        self.extend_bits_128(items, val, bits, span)
    }

    fn read_place(
        &mut self,
        items: &mut Vec<Item>,
        place: &HirPlace,
        ty: ScalarTy,
        volatile: bool,
        span: &Span,
    ) -> Value {
        match place {
            // a volatile local's slot is volatile itself
            HirPlace::Slot(local)
                if !matches!(self.locals[local.0 as usize].ty, Type::Agg { .. }) =>
            {
                let v = Value::Temp(self.load(items, *local, ty, span));
                self.normalize_bit_precise(items, v, ty, span)
            }
            HirPlace::Bits(addr, bits) => {
                if ty.machine_ty() == Type::I128 || bits.width > 64 || bits.size > 9 {
                    let v = self.read_bits_128(items, *addr, *bits, volatile, span);
                    let wide = ScalarTy::Int(if bits.signed {
                        IntTy::Int128
                    } else {
                        IntTy::UInt128
                    });
                    self.apply_conv(items, v, wide, wide.conversion(ty), span)
                } else {
                    let v = self.read_bits(items, *addr, *bits, volatile, span);
                    let wide = ScalarTy::Int(IntTy::LongLong);
                    self.apply_conv(items, v, wide, ty.wrap(), span)
                }
            }
            _ => {
                let addr = self.place_addr(items, place, span);
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::LoadPtr {
                        dst,
                        addr,
                        ty: ty.machine_ty(),
                        signed: ty.is_signed(),
                        volatile,
                    },
                    span,
                );
                self.normalize_bit_precise(items, Value::Temp(dst), ty, span)
            }
        }
    }

    /// A bit-precise value arriving from memory, a parameter, or a call
    /// leaves the bits above its width unspecified (x86-64 psABI): extend
    /// it from its width to restore the canonical form.
    fn normalize_bit_precise(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        match ty {
            ScalarTy::Int(i @ IntTy::BitPrecise { width, .. }) if u32::from(width) != i.bits() => {
                self.apply_conv(items, val, ty, ty.wrap(), span)
            }
            _ => val,
        }
    }

    /// Store `val` and yield the value the place now holds: `val` itself,
    /// or for a bit-field `val` reduced to its width.
    fn write_place(
        &mut self,
        items: &mut Vec<Item>,
        place: &HirPlace,
        val: Value,
        ty: Type,
        volatile: bool,
        span: &Span,
    ) -> Value {
        // An excess-precision `_Float16` value narrows on store.
        let val = if ty == Type::F16
            && let Value::Temp(t) = val
            && self.excess_floats.contains(&t)
        {
            self.convert(items, val, ScalarTy::Float, ScalarTy::Float16, span)
        } else {
            val
        };
        match place {
            HirPlace::Slot(local)
                if !matches!(self.locals[local.0 as usize].ty, Type::Agg { .. }) =>
            {
                self.store(items, *local, val, ty, span)
            }
            HirPlace::Bits(addr, bits) => {
                if ty == Type::I128 || bits.width > 64 || bits.size > 9 {
                    return self.write_bits_128(items, *addr, val, *bits, volatile, span);
                }
                let stored = self.write_bits(items, *addr, val, *bits, volatile, span);
                // back to the declared type's width (its value is unchanged)
                let kind = match (ty, bits.signed) {
                    (Type::I8, true) => CastKind::Sext8,
                    (Type::I8, false) => CastKind::Zext8,
                    (Type::I16, true) => CastKind::Sext16,
                    (Type::I16, false) => CastKind::Zext16,
                    (Type::I32, true) => CastKind::Sext32,
                    (Type::I32, false) => CastKind::Zext32,
                    _ => return stored,
                };
                let wide = ScalarTy::Int(IntTy::LongLong);
                return self.apply_conv(items, stored, wide, Conv::Wrap(kind), span);
            }
            _ => {
                let addr = self.place_addr(items, place, span);
                self.emit(items, InstKind::StorePtr { addr, val, ty, volatile }, span);
            }
        }
        val
    }

    /// Carry out a scalar `Conv`, folding constants in place.
    fn apply_conv(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        src_ty: ScalarTy,
        conv: Conv,
        span: &Span,
    ) -> Value {
        match (val, conv) {
            (Value::Const(c), Conv::Wrap(CastKind::Sext64To128)) => {
                return Value::I128Const(i128::from(c));
            }
            (Value::Const(c), Conv::Wrap(CastKind::Zext64To128)) => {
                return Value::I128Const(i128::from(c as u64));
            }
            (Value::Const(c), Conv::Widen128Mask { src_signed, width, signed }) => {
                let wide = if src_signed {
                    i128::from(c)
                } else {
                    i128::from(c as u64)
                };
                return Value::I128Const(IntTy::bitint(width, signed).wrap_const(wide));
            }
            (Value::Const(c), _) => return Value::Const(conv.apply(c)),
            (Value::I128Const(c), Conv::Keep) => return Value::I128Const(c),
            (Value::I128Const(c), Conv::Test) => return Value::Const(i64::from(c != 0)),
            (Value::I128Const(c), Conv::BitMask { width, signed }) => {
                return Value::I128Const(IntTy::bitint(width, signed).wrap_const(c));
            }
            (Value::I128Const(c), Conv::Trunc64(None)) => return Value::Const(c as i64),
            (Value::I128Const(c), Conv::Trunc64(Some(kind))) => {
                return Value::Const(kind.apply(c as i64));
            }
            (Value::I128Const(c), Conv::Trunc64Mask { .. }) => {
                return Value::Const(conv.apply(c as i64));
            }
            _ => {}
        }
        match conv {
            Conv::Keep => val,
            Conv::Test => {
                let dst = self.new_temp();
                let mty = src_ty.machine_ty();
                let zero = if mty == Type::I128 {
                    Value::I128Const(0)
                } else {
                    Value::Const(0)
                };
                self.emit(
                    items,
                    InstKind::ICmp { dst, pred: IPred::Ne, lhs: val, rhs: zero, ty: mty },
                    span,
                );
                Value::Temp(dst)
            }
            Conv::Wrap(kind) => {
                let dst = self.new_temp();
                self.emit(items, InstKind::Convert { dst, kind, val }, span);
                Value::Temp(dst)
            }
            Conv::BitMask { width, signed } => self.emit_bit_mask(
                items,
                val,
                src_ty.machine_ty() == Type::I128,
                width,
                signed,
                span,
            ),
            Conv::Trunc64(narrow) => {
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::Convert { dst, kind: CastKind::Trunc128To64, val },
                    span,
                );
                if let Some(kind) = narrow {
                    let dst2 = self.new_temp();
                    self.emit(
                        items,
                        InstKind::Convert { dst: dst2, kind, val: Value::Temp(dst) },
                        span,
                    );
                    Value::Temp(dst2)
                } else {
                    Value::Temp(dst)
                }
            }
            Conv::Trunc64Mask { width, signed } => {
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::Convert { dst, kind: CastKind::Trunc128To64, val },
                    span,
                );
                self.emit_bit_mask(items, Value::Temp(dst), false, width, signed, span)
            }
            Conv::Widen128Mask { src_signed, width, signed } => {
                let dst = self.new_temp();
                let kind = if src_signed {
                    CastKind::Sext64To128
                } else {
                    CastKind::Zext64To128
                };
                self.emit(items, InstKind::Convert { dst, kind, val }, span);
                self.emit_bit_mask(items, Value::Temp(dst), true, width, signed, span)
            }
        }
    }

    fn emit_bit_mask(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        is_128: bool,
        width: u16,
        signed: bool,
        span: &Span,
    ) -> Value {
        let mty = if is_128 { Type::I128 } else { Type::I64 };
        let res = if signed {
            let shift = i64::from(if is_128 { 128 } else { 64 } - u32::from(width));
            let s1 = self.new_temp();
            self.emit(
                items,
                InstKind::IBin {
                    dst: s1,
                    op: IBinOp::Shl,
                    lhs: val,
                    rhs: Value::Const(shift),
                    ty: mty,
                    flags: UbFlags::default(),
                },
                span,
            );
            let s2 = self.new_temp();
            self.emit(
                items,
                InstKind::IBin {
                    dst: s2,
                    op: IBinOp::AShr,
                    lhs: Value::Temp(s1),
                    rhs: Value::Const(shift),
                    ty: mty,
                    flags: UbFlags::default(),
                },
                span,
            );
            Value::Temp(s2)
        } else {
            let mask = if is_128 {
                Value::I128Const((u128::MAX >> (128 - u32::from(width))) as i128)
            } else {
                Value::Const((u64::MAX >> (64 - u32::from(width))) as i64)
            };
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::IBin {
                    dst,
                    op: IBinOp::And,
                    lhs: val,
                    rhs: mask,
                    ty: mty,
                    flags: UbFlags::default(),
                },
                span,
            );
            Value::Temp(dst)
        };
        let container = match (is_128, width, signed) {
            (false, 1..=8, true) => Some(CastKind::Sext8),
            (false, 1..=8, false) => Some(CastKind::Zext8),
            (false, 9..=16, true) => Some(CastKind::Sext16),
            (false, 9..=16, false) => Some(CastKind::Zext16),
            (false, 17..=32, true) => Some(CastKind::Sext32),
            (false, 17..=32, false) => Some(CastKind::Zext32),
            _ => None,
        };
        match container {
            Some(kind) => {
                let dst = self.new_temp();
                self.emit(items, InstKind::Convert { dst, kind, val: res }, span);
                Value::Temp(dst)
            }
            None => res,
        }
    }

    /// Lower a value conversion between any two scalars: integer/pointer pairs
    /// reduce by `Conv`; a floating side takes a float `CastKind` (N3220
    /// 6.3.1.4, 6.3.1.5). In the default environment constants fold where
    /// Rust's `as` matches the runtime conversion.
    fn convert(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        from: ScalarTy,
        to: ScalarTy,
        span: &Span,
    ) -> Value {
        if !from.is_float() && !to.is_float() {
            return self.apply_conv(items, val, from, from.conversion(to), span);
        }
        if from == to {
            // An excess-precision `_Float16` temp still narrows on
            // conversion to `_Float16` (a store, pass, or return).
            if from == ScalarTy::Float16
                && let Value::Temp(t) = val
                && self.excess_floats.contains(&t)
            {
                return self.convert_float16(items, val, ScalarTy::Float, to, span);
            }
            return val;
        }
        // Distinct C types with one representation (`_Float64` and
        // `double`, `_Float64x` and `long double`) convert by identity.
        if from.machine_ty() == to.machine_ty() {
            return val;
        }
        if to == ScalarTy::Float128 || from == ScalarTy::Float128 {
            return self.convert_float128(items, val, from, to, span);
        }
        if to == ScalarTy::Float16 || from == ScalarTy::Float16 {
            return self.convert_float16(items, val, from, to, span);
        }
        if from.machine_ty() == Type::I128 || to.machine_ty() == Type::I128 {
            if !self.fenv_access
                && let Value::I128Const(c) = val
            {
                return match to {
                    ScalarTy::LongDouble | ScalarTy::Float64x => {
                        let neg = from.is_signed() && c < 0;
                        let mag = if neg { c.unsigned_abs() } else { c as u128 };
                        Value::F80Const(F80::from_int128(neg, mag))
                    }
                    ScalarTy::Float | ScalarTy::Float32 => {
                        Value::FConst(f64::from(if from.is_signed() {
                            c as f32
                        } else {
                            c as u128 as f32
                        }))
                    }
                    ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => {
                        Value::FConst(if from.is_signed() {
                            c as f64
                        } else {
                            c as u128 as f64
                        })
                    }
                    _ => unreachable!("non-float target on i128 float convert"),
                };
            }
            let decl = libgcc_int128_float_decl(from, to);
            let sig = decl.sig.clone();
            let id = self.runtime.id(decl);
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::Call {
                    dst: Some(dst),
                    callee: Callee::Direct(id, sig),
                    args: vec![val],
                    varargs: Vec::new(),
                    forward_varargs: false,
                },
                span,
            );
            return self.apply_conv(items, Value::Temp(dst), to, to.wrap(), span);
        }
        let u64_ty = |ty: ScalarTy| matches!(ty.int(), Some(i) if i.bits() == 64 && !i.is_signed());
        let kind = match (from.is_float(), to) {
            // to `bool`: the `!= 0` test, not a truncation (6.3.1.2)
            (true, ScalarTy::Int(IntTy::Bool)) => {
                return self.test_nonzero(items, val, from, span);
            }
            (true, _) if to.is_float() => {
                let (f, t) = (from.machine_ty(), to.machine_ty());
                if t.float_rank() > f.float_rank() {
                    CastKind::FExt(f, t)
                } else {
                    CastKind::FTrunc(f, t)
                }
            }
            (true, _) if u64_ty(to) => CastKind::FToUI(from.machine_ty()),
            (true, _) => CastKind::FToSI(from.machine_ty()),
            (false, _) if u64_ty(from) => CastKind::UIToF(to.machine_ty()),
            (false, _) => CastKind::SIToF(to.machine_ty()),
        };
        let single = matches!(to, ScalarTy::Float | ScalarTy::Float32);
        // an `FConst` at `f80` stands for its exact value, so widening it is
        // free and narrowing it back rounds only the once `as` does
        let folded = match (val, kind) {
            _ if self.fenv_access => None,
            (Value::Const(c), CastKind::SIToF(Type::F80)) => {
                return Value::F80Const(F80::from_int(c < 0, c.unsigned_abs()));
            }
            (Value::Const(c), CastKind::UIToF(Type::F80)) => {
                return Value::F80Const(F80::from_int(false, c as u64));
            }
            (Value::Const(c), CastKind::SIToF(_)) if single => Some(f64::from(c as f32)),
            (Value::Const(c), CastKind::SIToF(_)) => Some(c as f64),
            (Value::Const(c), CastKind::UIToF(_)) if single => Some(f64::from(c as u64 as f32)),
            (Value::Const(c), CastKind::UIToF(_)) => Some(c as u64 as f64),
            (Value::FConst(x), CastKind::FExt(..)) => Some(x),
            (Value::FConst(x), CastKind::FTrunc(_, Type::F64)) => Some(x),
            (Value::FConst(x), CastKind::FTrunc(_, _)) => Some(f64::from(x as f32)),
            _ => None,
        };
        if let Some(x) = folded {
            return Value::FConst(x);
        }
        let dst = self.new_temp();
        self.emit(items, InstKind::Convert { dst, kind, val }, span);
        if to.is_float() {
            return Value::Temp(dst);
        }
        // the 64-bit result re-extends to a narrower target, keeping the
        // canonical form even for an out-of-range (undefined) input
        let wide = ScalarTy::Int(IntTy::LongLong);
        self.apply_conv(items, Value::Temp(dst), wide, to.wrap(), span)
    }

    /// The 0/1 `int` "compares unequal to 0" (N3220 6.8.4.1p2, 6.5.3.3p5):
    /// a NaN is unequal to everything, so it tests true.
    fn test_nonzero(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        if ty == ScalarTy::Float16 {
            let val = self.extend_half(items, val, span);
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::FCmp {
                    dst,
                    pred: FPred::UNe,
                    lhs: val,
                    rhs: Value::FConst(0.0),
                    ty: Type::F32,
                    mode: FpMode::Strict,
                },
                span,
            );
            return Value::Temp(dst);
        }
        if ty == ScalarTy::Float128 {
            return self
                .tf_call(
                    items,
                    "__netf2",
                    &[ScalarTy::Float128, ScalarTy::Float128],
                    Some(ScalarTy::Int(IntTy::Int)),
                    vec![val, Value::F128Const(0)],
                    span,
                )
                .expect("tf compare returns a value");
        }
        let dst = self.new_temp();
        let kind = if ty.is_float() {
            InstKind::FCmp {
                dst,
                pred: FPred::UNe,
                lhs: val,
                rhs: Value::FConst(0.0),
                ty: ty.machine_ty(),
                mode: FpMode::Strict,
            }
        } else {
            let mty = ty.machine_ty();
            let zero = if mty == Type::I128 {
                Value::I128Const(0)
            } else {
                Value::Const(0)
            };
            InstKind::ICmp { dst, pred: IPred::Ne, lhs: val, rhs: zero, ty: mty }
        };
        self.emit(items, kind, span);
        Value::Temp(dst)
    }

    // Avoid emitting references to dead callees even without optimization.
    // Keep both arms if a statement expression could contain a label target.
    fn constant_arm<'b, T>(&self, cond: &ValExpr, then: &'b T, els: &'b T) -> Option<&'b T> {
        match cond.kind() {
            ValExprKind::IntLit(v) if self.addr_taken_labels.is_empty() => {
                Some(if *v != 0 { then } else { els })
            }
            _ => None,
        }
    }

    /// A controlling expression's value for an `If` region, which branches
    /// on an integer being nonzero: a floating or 128-bit one is tested first.
    fn cond_val(&mut self, items: &mut Vec<Item>, e: &ValExpr) -> Value {
        let v = self.val(items, e);
        if e.ty().is_float() || e.ty().machine_ty() == Type::I128 {
            self.test_nonzero(items, v, e.ty(), e.span())
        } else {
            v
        }
    }

    /// Emit `IBin` at `ty` and restore canonical 64-bit form for narrower
    /// integer arithmetic. Shared by binary ops, unary `-`/`~`, and updates.
    fn emit_int_bin(
        &mut self,
        items: &mut Vec<Item>,
        op: IBinOp,
        lhs: Value,
        rhs: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let mty = ty.machine_ty();
        if mty == Type::I128
            && matches!(
                op,
                IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem
            )
        {
            let decl = libgcc_int128_div_decl(op);
            let sig = decl.sig.clone();
            let id = self.runtime.id(decl);
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::Call {
                    dst: Some(dst),
                    callee: Callee::Direct(id, sig),
                    args: vec![lhs, rhs],
                    varargs: Vec::new(),
                    forward_varargs: false,
                },
                span,
            );
            return self.apply_conv(items, Value::Temp(dst), ty, ty.wrap(), span);
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin { dst, op, lhs, rhs, ty: mty, flags: UbFlags::default() },
            span,
        );
        self.apply_conv(items, Value::Temp(dst), ty, ty.wrap(), span)
    }

    fn emit_float_bin(
        &mut self,
        items: &mut Vec<Item>,
        op: FBinOp,
        lhs: Value,
        rhs: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        if ty == ScalarTy::Float16 {
            // _Float16 arithmetic evaluates in float (excess precision),
            // narrowing only on store/pass/return (see convert_float16).
            let l = self.extend_half(items, lhs, span);
            let r = self.extend_half(items, rhs, span);
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::FBin { dst, op, lhs: l, rhs: r, ty: Type::F32, mode: FpMode::Strict },
                span,
            );
            self.excess_floats.insert(dst);
            return Value::Temp(dst);
        }
        if ty == ScalarTy::Float128 {
            let name = match op {
                FBinOp::Add => "__addtf3",
                FBinOp::Sub => "__subtf3",
                FBinOp::Mul => "__multf3",
                FBinOp::Div => "__divtf3",
            };
            return self
                .tf_call(items, name, &[ty, ty], Some(ty), vec![lhs, rhs], span)
                .expect("tf binop returns a value");
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::FBin { dst, op, lhs, rhs, ty: ty.machine_ty(), mode: FpMode::Strict },
            span,
        );
        Value::Temp(dst)
    }

    fn emit_int_cmp(
        &mut self,
        items: &mut Vec<Item>,
        pred: IPred,
        lhs: Value,
        rhs: Value,
        ty: Type,
        span: &Span,
    ) -> Value {
        let dst = self.new_temp();
        self.emit(items, InstKind::ICmp { dst, pred, lhs, rhs, ty }, span);
        Value::Temp(dst)
    }

    fn overflow_type_effect(&mut self, items: &mut Vec<Item>, expr: &ValExpr) {
        match expr.kind() {
            ValExprKind::Convert(inner) if !inner.ty().is_float() => {
                self.overflow_type_effect(items, inner);
            }
            ValExprKind::Load(place) if !place.volatile() && !place.atomic() => {
                self.place(items, place, expr.span());
            }
            _ => {
                self.val(items, expr);
            }
        }
    }

    fn lower_overflow(&mut self, items: &mut Vec<Item>, expr: &OverflowExpr, span: &Span) -> Value {
        let [lhs, rhs] = &expr.args;
        // Integer values are already canonical in 64 bits: signed inputs
        // are sign-extended, and unsigned inputs are zero-extended.
        let a = self.val(items, lhs);
        let b = self.val(items, rhs);
        let (bits, signed, store) = match &expr.target {
            OverflowTarget::Store { place, ty } => {
                let dest = self.place(items, place, span);
                (
                    ty.precision(),
                    ty.is_signed(),
                    Some((dest, place.volatile(), *ty)),
                )
            }
            OverflowTarget::Test { bits, signed, effect } => {
                if let Some(effect) = effect {
                    self.overflow_type_effect(items, effect);
                }
                (*bits, *signed, None)
            }
        };
        if lhs.ty().machine_ty() == Type::I128 || rhs.ty().machine_ty() == Type::I128 || bits > 64 {
            return self.lower_overflow_128(items, expr, a, b, bits, signed, store, span);
        }
        let wide = ScalarTy::Int(IntTy::ULong);
        let bin = |this: &mut Self, items: &mut Vec<Item>, op, l, r| {
            this.emit_int_bin(items, op, l, r, wide, span)
        };
        let cmp = |this: &mut Self, items: &mut Vec<Item>, pred, l, r| {
            this.emit_int_cmp(items, pred, l, r, Type::I64, span)
        };
        let zero = Value::Const(0);
        let shift = |n| Value::Const(i64::from(n));
        let hi_a = if lhs.ty().is_signed() {
            bin(self, items, IBinOp::AShr, a, shift(63))
        } else {
            zero
        };
        let hi_b = if rhs.ty().is_signed() {
            bin(self, items, IBinOp::AShr, b, shift(63))
        } else {
            zero
        };
        let op = expr.op.bin_op();
        let low = bin(self, items, op, a, b);
        let overflow = if expr.op == OverflowOp::Mul {
            // Work with unsigned magnitudes, including abs(INT64_MIN).
            // Compare against limit / |b| to avoid an overflowing product.
            let a_mag = bin(self, items, IBinOp::Xor, a, hi_a);
            let a_mag = bin(self, items, IBinOp::Sub, a_mag, hi_a);
            let b_mag = bin(self, items, IBinOp::Xor, b, hi_b);
            let b_mag = bin(self, items, IBinOp::Sub, b_mag, hi_b);
            let neg = bin(self, items, IBinOp::Xor, hi_a, hi_b);
            let max = Value::Const(((1u128 << (bits - u32::from(signed))) - 1) as i64);
            let limit = if signed {
                bin(self, items, IBinOp::Sub, max, neg)
            } else {
                let nonnegative = bin(self, items, IBinOp::Xor, neg, Value::Const(-1));
                bin(self, items, IBinOp::And, max, nonnegative)
            };
            let is_zero = cmp(self, items, IPred::Eq, b_mag, zero);
            let divisor = bin(self, items, IBinOp::Or, b_mag, is_zero);
            let threshold = bin(self, items, IBinOp::UDiv, limit, divisor);
            let too_large = cmp(self, items, IPred::UGt, a_mag, threshold);
            let nonzero = cmp(self, items, IPred::Ne, b_mag, zero);
            bin(self, items, IBinOp::And, too_large, nonzero)
        } else {
            // Compute the high word using unsigned carry / borrow, then
            // compare both words with the extended destination value.
            let carry = if expr.op == OverflowOp::Add {
                cmp(self, items, IPred::ULt, low, a)
            } else {
                cmp(self, items, IPred::ULt, a, b)
            };
            let high = bin(self, items, op, hi_a, hi_b);
            let high = bin(self, items, op, high, carry);
            let wrapped = if bits == 64 {
                low
            } else {
                let n = shift(64 - bits);
                let left = bin(self, items, IBinOp::Shl, low, n);
                let right = if signed { IBinOp::AShr } else { IBinOp::LShr };
                bin(self, items, right, left, n)
            };
            let extended = if signed {
                bin(self, items, IBinOp::AShr, wrapped, shift(63))
            } else {
                zero
            };
            let low_diff = cmp(self, items, IPred::Ne, low, wrapped);
            let high_diff = cmp(self, items, IPred::Ne, high, extended);
            bin(self, items, IBinOp::Or, low_diff, high_diff)
        };
        if let Some((dest, volatile, ty)) = store {
            let low = self.convert(items, low, wide, ScalarTy::Int(ty), span);
            self.write_place(
                items,
                &dest,
                low,
                ScalarTy::Int(ty).machine_ty(),
                volatile,
                span,
            );
        }
        cmp(self, items, IPred::Ne, overflow, zero)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_overflow_128(
        &mut self,
        items: &mut Vec<Item>,
        expr: &OverflowExpr,
        a: Value,
        b: Value,
        bits: u32,
        signed: bool,
        store: Option<(HirPlace, bool, IntTy)>,
        span: &Span,
    ) -> Value {
        let [lhs, rhs] = &expr.args;
        let widen = |this: &mut Self, items: &mut Vec<Item>, v: Value, from: ScalarTy| {
            let dst = ScalarTy::Int(if from.is_signed() {
                IntTy::Int128
            } else {
                IntTy::UInt128
            });
            this.convert(items, v, from, dst, span)
        };
        let a = widen(self, items, a, lhs.ty());
        let b = widen(self, items, b, rhs.ty());
        let wide = ScalarTy::Int(IntTy::UInt128);
        let zero = Value::I128Const(0);
        let shift = |n| Value::Const(i64::from(n));
        let hi_a = if lhs.ty().is_signed() {
            self.ibin128(items, IBinOp::AShr, a, shift(127), span)
        } else {
            zero
        };
        let hi_b = if rhs.ty().is_signed() {
            self.ibin128(items, IBinOp::AShr, b, shift(127), span)
        } else {
            zero
        };
        let op = expr.op.bin_op();
        let low = self.emit_int_bin(items, op, a, b, wide, span);
        let overflow = if expr.op == OverflowOp::Mul {
            let a_mag = self.ibin128(items, IBinOp::Xor, a, hi_a, span);
            let a_mag = self.ibin128(items, IBinOp::Sub, a_mag, hi_a, span);
            let b_mag = self.ibin128(items, IBinOp::Xor, b, hi_b, span);
            let b_mag = self.ibin128(items, IBinOp::Sub, b_mag, hi_b, span);
            let neg = self.ibin128(items, IBinOp::Xor, hi_a, hi_b, span);
            let max_u128 = if bits == 128 && !signed {
                u128::MAX
            } else {
                (1u128 << (bits - u32::from(signed))) - 1
            };
            let max = Value::I128Const(max_u128 as i128);
            let limit = if signed {
                self.ibin128(items, IBinOp::Sub, max, neg, span)
            } else {
                let nonneg = self.ibin128(items, IBinOp::Xor, neg, Value::I128Const(-1), span);
                self.ibin128(items, IBinOp::And, max, nonneg, span)
            };
            let is_zero = self.emit_int_cmp(items, IPred::Eq, b_mag, zero, Type::I128, span);
            let is_zero = self.zext_to_128(items, is_zero, span);
            let divisor = self.ibin128(items, IBinOp::Or, b_mag, is_zero, span);
            let threshold = self.emit_int_bin(items, IBinOp::UDiv, limit, divisor, wide, span);
            let too_large =
                self.emit_int_cmp(items, IPred::UGt, a_mag, threshold, Type::I128, span);
            let nonzero = self.emit_int_cmp(items, IPred::Ne, b_mag, zero, Type::I128, span);
            self.ibin64(items, IBinOp::And, too_large, nonzero, span)
        } else {
            let carry = if expr.op == OverflowOp::Add {
                self.emit_int_cmp(items, IPred::ULt, low, a, Type::I128, span)
            } else {
                self.emit_int_cmp(items, IPred::ULt, a, b, Type::I128, span)
            };
            let carry = self.zext_to_128(items, carry, span);
            let high = self.ibin128(items, op, hi_a, hi_b, span);
            let high = self.ibin128(items, op, high, carry, span);
            let wrapped = if bits == 128 {
                low
            } else {
                let n = shift(128 - bits);
                let left = self.ibin128(items, IBinOp::Shl, low, n, span);
                let right = if signed { IBinOp::AShr } else { IBinOp::LShr };
                self.ibin128(items, right, left, n, span)
            };
            let extended = if signed {
                self.ibin128(items, IBinOp::AShr, wrapped, shift(127), span)
            } else {
                zero
            };
            let low_diff = self.emit_int_cmp(items, IPred::Ne, low, wrapped, Type::I128, span);
            let high_diff = self.emit_int_cmp(items, IPred::Ne, high, extended, Type::I128, span);
            self.ibin64(items, IBinOp::Or, low_diff, high_diff, span)
        };
        if let Some((dest, volatile, ty)) = store {
            let low = self.convert(items, low, wide, ScalarTy::Int(ty), span);
            self.write_place(
                items,
                &dest,
                low,
                ScalarTy::Int(ty).machine_ty(),
                volatile,
                span,
            );
        }
        self.emit_int_cmp(items, IPred::Ne, overflow, Value::Const(0), Type::I64, span)
    }

    /// The element-scaled byte offset for pointer arithmetic: the index's
    /// canonical 64-bit form is its mathematical value, so scaling is a plain
    /// full-width multiply.
    fn scale_index(
        &mut self,
        items: &mut Vec<Item>,
        idx: Value,
        elem_size: i64,
        span: &Span,
    ) -> Value {
        if elem_size == 1 {
            return idx;
        }
        if let Value::Const(c) = idx {
            return Value::Const(c.wrapping_mul(elem_size));
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op: IBinOp::Mul,
                lhs: idx,
                rhs: Value::Const(elem_size),
                ty: Type::I64,
                flags: UbFlags::default(),
            },
            span,
        );
        Value::Temp(dst)
    }

    /// Scale `index` by `elem_size` and add/subtract at `Type::Ptr`. Shared by
    /// `p ± n`, `p ±= n`, and `p++`/`--p`.
    fn emit_ptr_step(
        &mut self,
        items: &mut Vec<Item>,
        ptr: Value,
        index: Value,
        dir: PtrStepDir,
        elem_size: i64,
        span: &Span,
    ) -> Value {
        let off = self.scale_index(items, index, elem_size, span);
        let op = match dir {
            PtrStepDir::Add => IBinOp::Add,
            PtrStepDir::Sub => IBinOp::Sub,
        };
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op,
                lhs: ptr,
                rhs: off,
                ty: Type::Ptr,
                flags: UbFlags::default(),
            },
            span,
        );
        Value::Temp(dst)
    }

    fn block_items(&mut self, stmts: &[Stmt]) -> Vec<Item> {
        self.block_with_tail(stmts, |_, _| ()).0
    }

    fn block_with_tail<T>(
        &mut self,
        stmts: &[Stmt],
        tail: impl FnOnce(&mut Self, &mut Vec<Item>) -> T,
    ) -> (Vec<Item>, T) {
        let fenv_access = self.fenv_access;
        let mut items = Vec::new();
        for s in stmts {
            self.stmt(&mut items, s);
        }
        let result = tail(self, &mut items);
        self.fenv_access = fenv_access;
        (items, result)
    }

    fn declare_locals(&mut self, items: &mut Vec<Item>, decls: &[CheckedLocalDecl]) {
        for decl in decls {
            let slot_ty = match decl.kind() {
                LocalKind::Scalar { ty, .. } => {
                    let mty = ty.machine_ty();
                    match decl.align() {
                        Some(a) if (a as usize) != mty.align() => {
                            Type::Agg { size: mty.size(), align: a as usize }
                        }
                        _ => mty,
                    }
                }
                LocalKind::Array { layout, .. } => match decl.align() {
                    Some(a) => agg_storage_ty(Layout { size: layout.size, align: a }),
                    None => array_storage_ty(*layout),
                },
                LocalKind::Record { layout, .. } => {
                    let mut layout = *layout;
                    if let Some(a) = decl.align() {
                        layout.align = a;
                    }
                    Type::Agg { size: layout.size as usize, align: layout.align as usize }
                }
                // the slot holds the storage's address
                LocalKind::Vla { .. } => Type::Ptr,
            };
            let volatile = decl.volatile && !matches!(decl.kind(), LocalKind::Vla { .. });
            let local = self.new_local(slot_ty, volatile);
            // Binding precedes initializer (N3220 6.2.1p7), matching sema.
            self.bind_local(decl.obj(), local);
            match decl.kind() {
                // save the stack pointer the scope's exit restores, then
                // allocate below it
                LocalKind::Vla { size, align, zero_init } => {
                    let span = &decl.span;
                    let save = self.new_local(Type::Ptr, false);
                    let sp = self.new_temp();
                    self.emit(items, InstKind::StackSave { dst: sp }, span);
                    self.store(items, save, Value::Temp(sp), Type::Ptr, span);
                    let size = self.val(items, size);
                    let addr = self.new_temp();
                    let align = *align as u32;
                    self.emit(items, InstKind::Alloca { dst: addr, size, align }, span);
                    self.store(items, local, Value::Temp(addr), Type::Ptr, span);
                    if *zero_init {
                        self.zero_fill_loop(
                            items,
                            Value::Temp(addr),
                            size,
                            Type::I8,
                            decl.volatile,
                            span,
                        );
                    }
                    self.vla_saves.insert(decl.obj(), save);
                    self.vla_live.push(decl.obj());
                }
                LocalKind::Scalar { ty, init: Some(init) } => {
                    let val = self.val(items, init);
                    let slot = HirPlace::Slot(local);
                    let volatile = decl.volatile;
                    self.write_place(items, &slot, val, ty.machine_ty(), volatile, &decl.span);
                }
                LocalKind::Array { layout, init: Some(init) }
                | LocalKind::Record { layout, init: Some(init) } => {
                    self.init_array(items, local, layout.size, init, &decl.span);
                }
                _ => {}
            }
            if let Some(cleanup) = decl.cleanup() {
                self.cleanup_live.push((decl.obj(), cleanup.clone()));
            }
        }
    }

    /// A brace-initialized array: zero the elements no store covers (here
    /// the whole object, N3220 6.7.10p22), then each element store in list
    /// order, evaluating every initializer exactly once.
    fn init_array(
        &mut self,
        items: &mut Vec<Item>,
        local: LocalId,
        size: u64,
        init: &ArrayInit,
        span: &Span,
    ) {
        if init.zero_fill() {
            self.zero_fill(items, local, size, span);
        }
        let volatile = self.locals[local.0 as usize].volatile;
        for (offset, value) in init.stores() {
            match value {
                InitValue::Scalar(value) => {
                    let mut val = self.val(items, value);
                    // an excess-precision `_Float16` lane narrows on store,
                    // as in `write_place`
                    if value.ty() == ScalarTy::Float16
                        && let Value::Temp(t) = val
                        && self.excess_floats.contains(&t)
                    {
                        val = self.convert(items, val, ScalarTy::Float, ScalarTy::Float16, span);
                    }
                    let offset = Value::Const(*offset as i64);
                    let addr = self.local_offset_addr(items, local, offset, span);
                    let ty = value.ty().machine_ty();
                    self.emit(items, InstKind::StorePtr { addr, val, ty, volatile }, span);
                }
                InitValue::Bits(value, bits) => {
                    let val = self.val(items, value);
                    let offset = Value::Const(*offset as i64);
                    let addr = self.local_offset_addr(items, local, offset, span);
                    if value.ty().machine_ty() == Type::I128 || bits.width > 64 || bits.size > 9 {
                        self.write_bits_128(items, addr, val, *bits, volatile, span);
                    } else {
                        self.write_bits(items, addr, val, *bits, volatile, span);
                    }
                }
                // a structure or union value, copied whole
                InitValue::Agg(value) => {
                    let src = self.agg(items, value);
                    let offset = Value::Const(*offset as i64);
                    let dst = self.local_offset_addr(items, local, offset, span);
                    self.copy(items, dst, src, value.layout(), span);
                }
            }
        }
    }

    /// Store zeros over a local's first `size` bytes: widest stores first, and
    /// for a large object a loop of 8-byte stores rather than straight-line code.
    fn zero_fill(&mut self, items: &mut Vec<Item>, local: LocalId, size: u64, span: &Span) {
        const UNROLL_LIMIT: u64 = 64;
        let volatile = self.locals[local.0 as usize].volatile;
        let mut done = 0;
        if size > UNROLL_LIMIT {
            done = size / 8 * 8;
            let addr = self.local_offset_addr(items, local, Value::Const(0), span);
            self.zero_fill_loop(
                items,
                addr,
                Value::Const(done as i64),
                Type::I64,
                volatile,
                span,
            );
        }
        while done < size {
            let (width, ty) = [
                (8, Type::I64),
                (4, Type::I32),
                (2, Type::I16),
                (1, Type::I8),
            ]
            .into_iter()
            .find(|(width, _)| done + width <= size)
            .expect("a 1-byte store always fits");
            let addr = self.local_offset_addr(items, local, Value::Const(done as i64), span);
            let store = InstKind::StorePtr { addr, val: Value::Const(0), ty, volatile };
            self.emit(items, store, span);
            done += width;
        }
    }

    fn zero_fill_loop(
        &mut self,
        items: &mut Vec<Item>,
        base: Value,
        size: Value,
        ty: Type,
        volatile: bool,
        span: &Span,
    ) {
        let counter = self.new_local(Type::I64, false);
        self.store(items, counter, Value::Const(0), Type::I64, span);
        let loop_id = self.new_region_id();
        let mut body = Vec::new();
        let i = Value::Temp(self.load(&mut body, counter, ScalarTy::Int(IntTy::Long), span));
        let more = self.new_temp();
        let cmp = InstKind::ICmp { dst: more, pred: IPred::ULt, lhs: i, rhs: size, ty: Type::I64 };
        self.emit(&mut body, cmp, span);
        self.break_unless(&mut body, Value::Temp(more), loop_id, span);
        let addr = self.offset_addr_value(&mut body, base, i, span);
        let store = InstKind::StorePtr { addr, val: Value::Const(0), ty, volatile };
        self.emit(&mut body, store, span);
        let next = self.new_temp();
        let step = InstKind::IBin {
            dst: next,
            op: IBinOp::Add,
            lhs: i,
            rhs: Value::Const(ty.size() as i64),
            ty: Type::I64,
            flags: UbFlags::default(),
        };
        self.emit(&mut body, step, span);
        self.store(&mut body, counter, Value::Temp(next), Type::I64, span);
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body },
            span: span.clone(),
        }));
    }

    /// The address `offset` bytes into a local's storage.
    fn local_offset_addr(
        &mut self,
        items: &mut Vec<Item>,
        local: LocalId,
        offset: Value,
        span: &Span,
    ) -> Value {
        let base = self.place_addr(items, &HirPlace::Slot(local), span);
        self.offset_addr_value(items, base, offset, span)
    }

    fn offset_addr_value(
        &mut self,
        items: &mut Vec<Item>,
        base: Value,
        offset: Value,
        span: &Span,
    ) -> Value {
        if offset == Value::Const(0) {
            return base;
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op: IBinOp::Add,
                lhs: base,
                rhs: offset,
                ty: Type::Ptr,
                flags: UbFlags::default(),
            },
            span,
        );
        Value::Temp(dst)
    }

    fn stmt(&mut self, items: &mut Vec<Item>, stmt: &Stmt) {
        let span = &stmt.span;
        match stmt.kind() {
            StmtKind::FenvAccess(enabled) => self.fenv_access = *enabled,
            // leaving the block's end releases its arrays' storage
            StmtKind::Compound(stmts) => {
                let live = self.vla_live.len();
                let clive = self.cleanup_live.len();
                let mut body = self.block_items(stmts);
                if !matches!(
                    body.last(),
                    Some(Item::Ret(_) | Item::Goto(_) | Item::Break(_))
                ) {
                    self.run_cleanups(&mut body, clive);
                }
                self.cleanup_live.truncate(clive);
                self.release_vlas(&mut body, live, span);
                self.vla_live.truncate(live);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::Block { body },
                    span: span.clone(),
                }));
            }
            StmtKind::Decls(decls) => self.declare_locals(items, decls),
            StmtKind::Expr(expr) => self.void_expr(items, expr),
            StmtKind::Return(expr) => {
                let val = expr.as_ref().map(|e| {
                    let v = self.val(items, e);
                    if e.ty() == ScalarTy::Float16
                        && let Value::Temp(t) = v
                        && self.excess_floats.contains(&t)
                    {
                        self.convert(items, v, ScalarTy::Float, ScalarTy::Float16, e.span())
                    } else {
                        v
                    }
                });
                self.run_cleanups(items, 0);
                items.push(Item::Ret(val));
            }
            StmtKind::ReturnVoid(expr) => {
                self.void_expr(items, expr);
                self.run_cleanups(items, 0);
                items.push(Item::Ret(None));
            }
            StmtKind::ReturnAgg(expr) => {
                let addr = self.agg(items, expr);
                let addr = if self.cleanup_live.is_empty() {
                    addr
                } else {
                    let layout = expr.layout();
                    let slot = self.new_local(agg_storage_ty(layout), false);
                    let dst = self.place_addr(items, &HirPlace::Slot(slot), span);
                    self.copy(items, dst, addr, layout, span);
                    dst
                };
                self.run_cleanups(items, 0);
                items.push(Item::Ret(Some(addr)));
            }
            StmtKind::If { cond, then, els } => {
                let c = self.cond_val(items, cond);
                let mut then_items = Vec::new();
                self.stmt(&mut then_items, then);
                let mut els_items = Vec::new();
                if let Some(els) = els.as_deref() {
                    self.stmt(&mut els_items, els);
                }
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c, then: then_items, els: els_items },
                    span: span.clone(),
                }));
            }
            StmtKind::While { id, cond, body } => {
                self.lower_loop(items, *id, cond, body, false, span)
            }
            StmtKind::DoWhile { id, body, cond } => {
                self.lower_loop(items, *id, cond, body, true, span)
            }
            StmtKind::For { id, init, cond, step, body } => self.lower_for(
                items,
                *id,
                init.as_ref(),
                cond.as_ref(),
                step.as_ref(),
                body,
                span,
            ),
            StmtKind::Switch { id, disc, body } => self.lower_switch(items, *id, disc, body, span),
            // a jump releases the arrays of every scope it leaves (sema
            // rejects jumps into one)
            StmtKind::Break(target) => {
                let (region, live, clive) = match target {
                    BreakTarget::Loop(id) => (
                        self.loop_regions[*id].0,
                        self.loop_vlas[*id],
                        self.loop_cleanups[*id],
                    ),
                    BreakTarget::Switch(id) => (
                        self.switch_regions[*id],
                        self.switch_vlas[*id],
                        self.switch_cleanups[*id],
                    ),
                };
                self.run_cleanups(items, clive);
                self.release_vlas(items, live, span);
                items.push(Item::Break(region));
            }
            StmtKind::Continue(id) => {
                self.run_cleanups(items, self.loop_cleanups[*id]);
                self.release_vlas(items, self.loop_vlas[*id], span);
                items.push(Item::Break(self.loop_regions[*id].1));
            }
            StmtKind::Goto(label) => {
                let target = self.labels[*label].cleanups();
                let keep = self
                    .cleanup_live
                    .iter()
                    .zip(target)
                    .take_while(|((a, _), b)| a == *b)
                    .count();
                self.run_cleanups(items, keep);
                self.release_vlas(items, self.labels[*label].vlas().len(), span);
                items.push(Item::Goto(*label));
            }
            StmtKind::ComputedGoto(expr) => {
                let target = self.val(items, expr);
                // Successors are narrowed by `narrow_indirect_gotos`
                // once the body exists (it sees every flow into `target`).
                items.push(Item::IndirectGoto { target, targets: Vec::new() });
            }
            StmtKind::Label { kind, body } => {
                let is_128 = self.switch_tys.last() == Some(&Type::I128);
                let norm = |v: i128| if is_128 { v } else { i128::from(v as i64) };
                let item = match kind {
                    LabelKind::Named(label) => Item::Label(*label),
                    LabelKind::Case(value) => Item::Case { value: norm(*value) },
                    LabelKind::CaseRange(lo, hi) => {
                        Item::CaseRange { lo: norm(*lo), hi: norm(*hi) }
                    }
                    LabelKind::Default => Item::Default,
                };
                items.push(item);
                if let Some(body) = body {
                    self.stmt(items, body);
                }
            }
            StmtKind::Asm(asm) => {
                let args = asm.args.iter().map(|e| self.val(items, e)).collect();
                if asm.goto_labels.is_empty() {
                    self.emit(
                        items,
                        InstKind::InlineAsm { asm: Box::new(asm.meta.clone()), args },
                        span,
                    );
                } else {
                    let mut targets = Vec::with_capacity(asm.goto_labels.len());
                    for &label in &asm.goto_labels {
                        let target_cleanups = self.labels[label].cleanups();
                        let keep = self
                            .cleanup_live
                            .iter()
                            .zip(target_cleanups)
                            .take_while(|((a, _), b)| a == *b)
                            .count();
                        let mut edge_cleanup = Vec::new();
                        self.run_cleanups(&mut edge_cleanup, keep);
                        self.release_vlas(&mut edge_cleanup, self.labels[label].vlas().len(), span);
                        targets.push((label, edge_cleanup));
                    }
                    items.push(Item::AsmGoto {
                        asm: Box::new(asm.meta.clone()),
                        args,
                        targets,
                        span: span.clone(),
                    });
                }
            }
            StmtKind::Empty => {}
        }
    }

    fn lower_loop(
        &mut self,
        items: &mut Vec<Item>,
        id: LoopId,
        cond: &ValExpr,
        body: &Stmt,
        body_first: bool,
        span: &Span,
    ) {
        let loop_id = self.new_region_id();
        let body_id = self.new_region_id();
        self.loop_regions.insert(id, (loop_id, body_id));
        self.loop_vlas.insert(id, self.vla_live.len());
        self.loop_cleanups.insert(id, self.cleanup_live.len());
        let mut li = Vec::new();
        if body_first {
            self.push_loop_body(&mut li, body_id, body);
        }
        let c = self.cond_val(&mut li, cond);
        self.break_unless(&mut li, c, loop_id, cond.span());
        if !body_first {
            self.push_loop_body(&mut li, body_id, body);
        }
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body: li },
            span: span.clone(),
        }));
    }

    // `for (i; c; s) S` => `block { i; loop L { if !c break L; block B { S }; s }; release }`
    #[allow(clippy::too_many_arguments)]
    fn lower_for(
        &mut self,
        items: &mut Vec<Item>,
        id: LoopId,
        init: Option<&ForInit>,
        cond: Option<&ValExpr>,
        step: Option<&VoidExpr>,
        body: &Stmt,
        span: &Span,
    ) {
        let live = self.vla_live.len();
        let clive = self.cleanup_live.len();
        let mut oi = Vec::new();
        match init {
            Some(ForInit::Decls(decls)) => self.declare_locals(&mut oi, decls),
            Some(ForInit::Expr(expr)) => self.void_expr(&mut oi, expr),
            None => {}
        }

        let loop_id = self.new_region_id();
        let body_id = self.new_region_id();
        self.loop_regions.insert(id, (loop_id, body_id));
        self.loop_vlas.insert(id, self.vla_live.len());
        self.loop_cleanups.insert(id, self.cleanup_live.len());
        let mut li = Vec::new();
        if let Some(cond) = cond {
            let c = self.cond_val(&mut li, cond);
            self.break_unless(&mut li, c, loop_id, cond.span());
        }
        self.push_loop_body(&mut li, body_id, body);
        if let Some(step) = step {
            self.void_expr(&mut li, step);
        }
        oi.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body: li },
            span: span.clone(),
        }));
        self.run_cleanups(&mut oi, clive);
        self.cleanup_live.truncate(clive);
        self.release_vlas(&mut oi, live, span);
        self.vla_live.truncate(live);

        let outer_id = self.new_region_id();
        items.push(Item::Region(Region {
            id: outer_id,
            kind: RegionKind::Block { body: oi },
            span: span.clone(),
        }));
    }

    fn lower_switch(
        &mut self,
        items: &mut Vec<Item>,
        id: SwitchId,
        disc: &ValExpr,
        body: &Stmt,
        span: &Span,
    ) {
        let scrut = self.val(items, disc);
        let switch_id = self.new_region_id();
        self.switch_regions.insert(id, switch_id);
        self.switch_vlas.insert(id, self.vla_live.len());
        self.switch_cleanups.insert(id, self.cleanup_live.len());
        let switch_ty = disc.ty().machine_ty();
        self.switch_tys.push(switch_ty);
        let mut bi = Vec::new();
        self.stmt(&mut bi, body);
        self.switch_tys.pop();
        items.push(Item::Region(Region {
            id: switch_id,
            kind: RegionKind::Switch {
                ty: switch_ty,
                signed: disc.ty().is_signed(),
                scrut,
                body: bi,
            },
            span: span.clone(),
        }));
    }

    fn push_loop_body(&mut self, loop_items: &mut Vec<Item>, body_id: RegionId, body: &Stmt) {
        let mut bi = Vec::new();
        self.stmt(&mut bi, body);
        loop_items.push(Item::Region(Region {
            id: body_id,
            kind: RegionKind::Block { body: bi },
            span: body.span.clone(),
        }));
    }

    fn break_unless(&mut self, items: &mut Vec<Item>, cond: Value, target: RegionId, span: &Span) {
        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond, then: Vec::new(), els: vec![Item::Break(target)] },
            span: span.clone(),
        }));
    }

    fn void_expr(&mut self, items: &mut Vec<Item>, e: &VoidExpr) {
        let span = &e.span;
        match e.kind() {
            VoidExprKind::Discard(val) => {
                self.val(items, val);
            }
            VoidExprKind::DiscardAgg(agg) => {
                self.agg(items, agg);
            }
            VoidExprKind::Cast(inner) => self.void_expr(items, inner),
            VoidExprKind::Trap => self.emit(items, InstKind::Trap, span),
            VoidExprKind::Call { callee, args } => self.call(items, None, callee, args, span),
            VoidExprKind::VaStart(ap) => {
                let ap = self.val(items, ap);
                self.emit(items, InstKind::VaStart { ap }, span);
            }
            // `va_copy` duplicates the whole tag (7.16.1.2), whatever its
            // fields mean to the ABI
            VoidExprKind::VaCopy { dst, src } => {
                let dst = self.val(items, dst);
                let src = self.val(items, src);
                let size = CType::VaListTag.layout().expect("tag is complete").size as usize;
                self.emit(
                    items,
                    InstKind::Copy { dst, src, size, volatile: false },
                    span,
                );
            }
            VoidExprKind::Comma { lhs, rhs } => {
                self.void_expr(items, lhs);
                self.void_expr(items, rhs);
            }
            VoidExprKind::Cond { cond, then, els } => {
                if let Some(arm) = self.constant_arm(cond, then, els) {
                    return self.void_expr(items, arm);
                }
                let c = self.cond_val(items, cond);
                let mut then_items = Vec::new();
                self.void_expr(&mut then_items, then);
                let mut els_items = Vec::new();
                self.void_expr(&mut els_items, els);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c, then: then_items, els: els_items },
                    span: span.clone(),
                }));
            }
            VoidExprKind::StmtExpr(stmts) => {
                let live = self.vla_live.len();
                let clive = self.cleanup_live.len();
                let mut body = self.block_items(stmts);
                if !matches!(
                    body.last(),
                    Some(Item::Ret(_) | Item::Goto(_) | Item::Break(_))
                ) {
                    self.run_cleanups(&mut body, clive);
                }
                self.cleanup_live.truncate(clive);
                self.release_vlas(&mut body, live, span);
                self.vla_live.truncate(live);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::Block { body },
                    span: span.clone(),
                }));
            }
            VoidExprKind::Atomic(op) => match op.as_ref() {
                AtomicVoid::StoreVal { ptr, val, order } => {
                    let addr = self.val(items, ptr);
                    let v = self.val(items, val);
                    self.atomic_store_scalar(items, addr, v, val.ty(), *order, span);
                }
                AtomicVoid::StoreAgg { ptr, val, order } => {
                    let addr = self.val(items, ptr);
                    let src = self.agg(items, val);
                    let size = val.layout().size as usize;
                    if !lock_free_size(size) {
                        let args = [addr, src, atomic_order_arg(*order)];
                        self.libatomic_call(items, LibAtomicFn::Store, size, &args, span);
                        return;
                    }
                    let int_ty = int_ty_for_size(size);
                    let bits = self.load_ptr_raw(items, src, int_ty, span);
                    self.emit(
                        items,
                        InstKind::AtomicStore { addr, val: bits, ty: int_ty, order: *order },
                        span,
                    );
                }
                AtomicVoid::LoadMem { ptr, ret, size, order } => {
                    let addr = self.val(items, ptr);
                    let dst = self.val(items, ret);
                    if !lock_free_size(*size as usize) {
                        let args = [addr, dst, atomic_order_arg(*order)];
                        let size = *size as usize;
                        self.libatomic_call(items, LibAtomicFn::Load, size, &args, span);
                        return;
                    }
                    let int_ty = int_ty_for_size(*size as usize);
                    let bits = self.new_temp();
                    self.emit(
                        items,
                        InstKind::AtomicLoad {
                            dst: bits,
                            addr,
                            ty: int_ty,
                            signed: false,
                            order: *order,
                        },
                        span,
                    );
                    self.store_ptr_raw(items, dst, Value::Temp(bits), int_ty, span);
                }
                AtomicVoid::StoreMem { ptr, val, size, order } => {
                    let addr = self.val(items, ptr);
                    let src = self.val(items, val);
                    if !lock_free_size(*size as usize) {
                        let args = [addr, src, atomic_order_arg(*order)];
                        let size = *size as usize;
                        self.libatomic_call(items, LibAtomicFn::Store, size, &args, span);
                        return;
                    }
                    let int_ty = int_ty_for_size(*size as usize);
                    let bits = self.load_ptr_raw(items, src, int_ty, span);
                    self.emit(
                        items,
                        InstKind::AtomicStore { addr, val: bits, ty: int_ty, order: *order },
                        span,
                    );
                }
                AtomicVoid::XchgMem { ptr, val, ret, size, order } => {
                    let addr = self.val(items, ptr);
                    let src = self.val(items, val);
                    let dst = self.val(items, ret);
                    if !lock_free_size(*size as usize) {
                        let args = [addr, src, dst, atomic_order_arg(*order)];
                        let size = *size as usize;
                        self.libatomic_call(items, LibAtomicFn::Exchange, size, &args, span);
                        return;
                    }
                    let int_ty = int_ty_for_size(*size as usize);
                    let in_bits = self.load_ptr_raw(items, src, int_ty, span);
                    let out_bits =
                        self.atomic_xchg_raw(items, addr, in_bits, int_ty, false, *order, span);
                    self.store_ptr_raw(items, dst, out_bits, int_ty, span);
                }
                AtomicVoid::Fence { order, signal } => {
                    self.emit(
                        items,
                        InstKind::AtomicFence { order: *order, signal: *signal },
                        span,
                    );
                }
            },
        }
    }

    // The callee and the arguments are unsequenced (N3220 6.5.2.2p10); the
    // pointer is evaluated first, keeping generated code stable. Arguments
    // past the callee's fixed parameters carry their (promoted) ABI types.
    fn call(
        &mut self,
        items: &mut Vec<Item>,
        dst: Option<TempId>,
        callee: &checked::Callee,
        args: &[CallArg],
        span: &Span,
    ) {
        let (args, forward_varargs) = match args.split_last() {
            Some((CallArg::Pack, args)) => (args, true),
            _ => (args, false),
        };
        let allocation = match callee {
            checked::Callee::Direct(id, ty)
                if matches!(
                    ty.ret(),
                    Some(ValueTy::Scalar(checked::ScalarCType::Ptr(_)))
                ) =>
            {
                self.checked_funcs[*id].alloc_size
            }
            _ => None,
        };
        let mut chain = None;
        let callee = match callee {
            checked::Callee::Direct(id, ty) => {
                let symbol = self.func_symbols[*id];
                let parent = self.checked_funcs[*id].nested_parent;
                chain = parent.map(|p| self.lexical_frame(items, p, span));
                let sig = lower_func_sig(ty, parent.is_some());
                if !self.checked_funcs[*id].defined()
                    && self.decls[symbol].inline == crate::types::InlineKind::InlineOnly
                {
                    Callee::Symbol(symbol, sig)
                } else {
                    Callee::Direct(symbol, sig)
                }
            }
            checked::Callee::Indirect { ptr, ty } => {
                Callee::Indirect { ptr: self.val(items, ptr), sig: lower_sig(ty) }
            }
        };
        let fixed = callee
            .sig(self.decls)
            .expect("callee is declared")
            .params
            .len()
            - usize::from(chain.is_some());
        // Arguments past the call site's fixed parameters (none, for a
        // call made without a prototype) are its variadic arguments,
        // whatever the entity's final signature says: a mismatched count
        // or type is undefined behaviour at run time, not an error here.
        let varargs = args[fixed.min(args.len())..]
            .iter()
            .map(|a| match a {
                CallArg::Val(v) => abi_param(v.ty()),
                CallArg::Agg(e, ty) => record_param(ty, e.layout()),
                CallArg::Pack => unreachable!("the pack is stripped before lowering arguments"),
            })
            .collect();
        let mut values = self.eval_args(items, args);
        let integer = |index| match args.get(index) {
            Some(CallArg::Val(v)) if v.ty().int().is_some() => Some((values[index], v.ty())),
            _ => None,
        };
        let bounds = dst.zip(allocation).and_then(|(dst, (first, second))| {
            let lhs = integer(first)?;
            let rhs = second.map_or(Some(None), |i| integer(i).map(Some))?;
            Some((dst, self.new_temp(), lhs, rhs))
        });
        let call_dst = bounds.map(|(_, ptr, ..)| ptr).or(dst);
        if let Some(chain) = chain {
            values.insert(0, chain);
        }
        self.emit(
            items,
            InstKind::Call { dst: call_dst, callee, args: values, varargs, forward_varargs },
            span,
        );
        if let Some((dst, ptr, lhs, rhs)) = bounds {
            let size_ty = ScalarTy::Int(IntTy::ULong);
            let lhs = self.convert(items, lhs.0, lhs.1, size_ty, span);
            let size = if let Some(rhs) = rhs {
                let rhs = self.convert(items, rhs.0, rhs.1, size_ty, span);
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst,
                        op: IBinOp::Mul,
                        lhs,
                        rhs,
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    },
                    span,
                );
                Value::Temp(dst)
            } else {
                lhs
            };
            self.emit(
                items,
                InstKind::Allocation { dst, ptr: Value::Temp(ptr), size },
                span,
            );
        }
    }

    // An aggregate argument travels as the address of storage holding its
    // value; the ABI copies it out at the call.
    fn eval_args(&mut self, items: &mut Vec<Item>, args: &[CallArg]) -> Vec<Value> {
        args.iter()
            .map(|a| match a {
                CallArg::Val(v) => {
                    let val = self.val(items, v);
                    if v.ty() == ScalarTy::Float16
                        && let Value::Temp(t) = val
                        && self.excess_floats.contains(&t)
                    {
                        self.convert(items, val, ScalarTy::Float, ScalarTy::Float16, v.span())
                    } else {
                        val
                    }
                }
                CallArg::Agg(e, _) => self.agg(items, e),
                CallArg::Pack => unreachable!("the pack is stripped before lowering arguments"),
            })
            .collect()
    }

    fn val(&mut self, items: &mut Vec<Item>, e: &ValExpr) -> Value {
        let span = e.span();
        let ty = e.ty();
        match e.kind() {
            ValExprKind::IntLit(v) => {
                if ty.machine_ty() == Type::I128 {
                    Value::I128Const(*v)
                } else {
                    Value::Const(*v as i64)
                }
            }
            ValExprKind::FloatLit(v) => Value::FConst(*v),
            ValExprKind::LongDoubleLit(v) => Value::F80Const(*v),
            ValExprKind::Float128Lit(b) => Value::F128Const(*b),
            ValExprKind::Float16Lit(b) => Value::FConst(crate::types::F16(*b).to_f64()),
            ValExprKind::FloatNeg(expr) => {
                let v = self.val(items, expr);
                if ty == ScalarTy::Float16 {
                    let v = self.extend_half(items, v, span);
                    let dst = self.new_temp();
                    self.emit(
                        items,
                        InstKind::FNeg { dst, val: v, ty: Type::F32, mode: FpMode::Strict },
                        span,
                    );
                    self.excess_floats.insert(dst);
                    return Value::Temp(dst);
                }
                if ty == ScalarTy::Float128 {
                    return self
                        .tf_call(
                            items,
                            "__subtf3",
                            &[ScalarTy::Float128, ScalarTy::Float128],
                            Some(ScalarTy::Float128),
                            vec![Value::F128Const(0), v],
                            span,
                        )
                        .expect("tf negation returns a value");
                }
                let dst = self.new_temp();
                let mty = ty.machine_ty();
                self.emit(
                    items,
                    InstKind::FNeg { dst, val: v, ty: mty, mode: FpMode::Strict },
                    span,
                );
                Value::Temp(dst)
            }
            ValExprKind::FloatBin { op, lhs, rhs } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                self.emit_float_bin(items, *op, l, r, ty, span)
            }
            ValExprKind::FloatCmp { pred, lhs, rhs } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                if lhs.ty() == ScalarTy::Float16 {
                    let l = self.extend_half(items, l, span);
                    let r = self.extend_half(items, r, span);
                    let dst = self.new_temp();
                    self.emit(
                        items,
                        InstKind::FCmp {
                            dst,
                            pred: *pred,
                            lhs: l,
                            rhs: r,
                            ty: Type::F32,
                            mode: FpMode::Strict,
                        },
                        span,
                    );
                    return Value::Temp(dst);
                }
                if lhs.ty() == ScalarTy::Float128 {
                    return self.tf_cmp(items, *pred, l, r, span);
                }
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::FCmp {
                        dst,
                        pred: *pred,
                        lhs: l,
                        rhs: r,
                        ty: lhs.ty().machine_ty(),
                        mode: FpMode::Strict,
                    },
                    span,
                );
                Value::Temp(dst)
            }
            ValExprKind::Load(place) => {
                let p = self.place(items, place, span);
                if place.atomic() {
                    let addr = self.place_addr(items, &p, span);
                    self.atomic_load_scalar(items, addr, ty, AtomicOrder::SeqCst, span)
                } else {
                    self.read_place(items, &p, ty, place.volatile(), span)
                }
            }
            ValExprKind::AddrOf(place) | ValExprKind::ArrayDecay(place) => {
                let p = self.place(items, place, span);
                let addr = self.place_addr(items, &p, span);
                if let PlaceKind::Member { size: Some(size), .. } = place.kind() {
                    let dst = self.new_temp();
                    let op = crate::types::InlineOp::Member(*size);
                    self.emit(items, InstKind::Inline { dst, op, arg: Some(addr) }, span);
                    return Value::Temp(dst);
                }
                addr
            }
            ValExprKind::Inline(op, arg) => {
                let arg = arg.as_ref().map(|v| self.val(items, v));
                let dst = self.new_temp();
                self.emit(items, InstKind::Inline { dst, op: *op, arg }, span);
                Value::Temp(dst)
            }
            ValExprKind::FuncAddr(func) => {
                if let Some(&(parent, offset)) = self.frames.trampolines.get(func) {
                    let frame = self.lexical_frame(items, parent, span);
                    return self.offset_addr(items, frame, offset, span);
                }
                let dst = self.new_temp();
                let func = self.func_symbols[*func];
                self.emit(items, InstKind::FuncAddr { dst, func }, span);
                Value::Temp(dst)
            }
            ValExprKind::LabelAddr(_, label) => {
                let dst = self.new_temp();
                self.emit(items, InstKind::LabelAddr { dst, label: *label }, span);
                Value::Temp(dst)
            }
            ValExprKind::FrameAddr => {
                let dst = self.new_temp();
                self.emit(items, InstKind::FrameAddr { dst }, span);
                Value::Temp(dst)
            }
            ValExprKind::Convert(expr) => {
                let v = self.val(items, expr);
                self.convert(items, v, expr.ty(), ty, span)
            }
            ValExprKind::IntUn { op, expr } => {
                let v = self.val(items, expr);
                let is_128 = ty.machine_ty() == Type::I128;
                match op {
                    IntUnOp::Neg => {
                        let zero = if is_128 {
                            Value::I128Const(0)
                        } else {
                            Value::Const(0)
                        };
                        self.emit_int_bin(items, IBinOp::Sub, zero, v, ty, span)
                    }
                    IntUnOp::BitNot => {
                        let ones = if is_128 {
                            Value::I128Const(-1)
                        } else {
                            Value::Const(-1)
                        };
                        self.emit_int_bin(items, IBinOp::Xor, v, ones, ty, span)
                    }
                }
            }
            ValExprKind::LogNot(expr) => {
                let v = self.val(items, expr);
                if expr.ty() == ScalarTy::Float128 {
                    return self.tf_cmp(items, FPred::OEq, v, Value::F128Const(0), span);
                }
                let dst = self.new_temp();
                // `!x` is `x == 0` (6.5.4.3p5): false for a NaN
                let mty = expr.ty().machine_ty();
                let kind = if expr.ty().is_float() {
                    InstKind::FCmp {
                        dst,
                        pred: FPred::OEq,
                        lhs: v,
                        rhs: Value::FConst(0.0),
                        ty: mty,
                        mode: FpMode::Strict,
                    }
                } else {
                    let zero = if mty == Type::I128 {
                        Value::I128Const(0)
                    } else {
                        Value::Const(0)
                    };
                    InstKind::ICmp { dst, pred: IPred::Eq, lhs: v, rhs: zero, ty: mty }
                };
                self.emit(items, kind, span);
                Value::Temp(dst)
            }
            ValExprKind::IntBin { op, lhs, rhs } => {
                let l = self.val(items, lhs);
                let mut r = self.val(items, rhs);
                if matches!(op, IBinOp::Shl | IBinOp::AShr | IBinOp::LShr)
                    && rhs.ty().machine_ty() == Type::I128
                {
                    r = self.apply_conv(items, r, rhs.ty(), Conv::Trunc64(None), span);
                }
                self.emit_int_bin(items, *op, l, r, ty, span)
            }
            ValExprKind::Cmp { pred, lhs, rhs } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                self.emit_int_cmp(items, *pred, l, r, lhs.ty().machine_ty(), span)
            }
            ValExprKind::Overflow(expr) => self.lower_overflow(items, expr, span),
            ValExprKind::Logic { op, lhs, rhs } => {
                self.lower_short_circuit(items, *op, lhs, rhs, ty, span)
            }
            ValExprKind::PtrStep { ptr, index, dir, elem_size, index_first } => {
                let (dir, elem_size, index_first) = (*dir, *elem_size, *index_first);
                // C leaves binary operand order unsequenced (N3220 6.5p3); evaluating
                // operands left-to-right in source order keeps generated code stable.
                let (p, i) = if index_first {
                    let i = self.val(items, index);
                    let p = self.val(items, ptr);
                    (p, i)
                } else {
                    let p = self.val(items, ptr);
                    let i = self.val(items, index);
                    (p, i)
                };
                let i = if index.ty().machine_ty() == Type::I128 {
                    self.trunc_from_128(items, i, span)
                } else {
                    i
                };
                self.emit_ptr_step(items, p, i, dir, elem_size, span)
            }
            ValExprKind::PtrDiff { lhs, rhs, elem_size } => {
                let elem_size = *elem_size;
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                let diff = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst: diff,
                        op: IBinOp::Sub,
                        lhs: l,
                        rhs: r,
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    },
                    span,
                );
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst,
                        op: IBinOp::SDiv,
                        lhs: Value::Temp(diff),
                        rhs: Value::Const(elem_size),
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    },
                    span,
                );
                Value::Temp(dst)
            }
            // C leaves assignment operand order unsequenced (N3220 6.5.16p3);
            // gcc resolves the lhs address before evaluating `rhs`.
            ValExprKind::Assign { lhs, rhs } => {
                let place = self.place(items, lhs, span);
                let v = self.val(items, rhs);
                if lhs.atomic() {
                    let addr = self.place_addr(items, &place, span);
                    self.atomic_store_scalar(items, addr, v, ty, AtomicOrder::SeqCst, span);
                    v
                } else {
                    self.write_place(items, &place, v, ty.machine_ty(), lhs.volatile(), span)
                }
            }
            ValExprKind::Update { lhs, op, yield_val } => {
                if lhs.atomic() {
                    self.lower_atomic_update(items, lhs, op, *yield_val, ty, span)
                } else {
                    self.lower_update(items, lhs, op, *yield_val, ty, span)
                }
            }
            ValExprKind::Comma { lhs, rhs } => {
                self.void_expr(items, lhs);
                self.val(items, rhs)
            }
            ValExprKind::Cond { cond, then, els } => {
                if let Some(arm) = self.constant_arm(cond, then, els) {
                    return self.val(items, arm);
                }
                self.lower_cond(items, cond, then, els, ty, span)
            }
            ValExprKind::Call { callee, args } => {
                let dst = self.new_temp();
                self.call(items, Some(dst), callee, args, span);
                self.normalize_bit_precise(items, Value::Temp(dst), ty, span)
            }
            ValExprKind::StmtExpr { stmts, tail } => {
                let live = self.vla_live.len();
                let clive = self.cleanup_live.len();
                let mty = ty.machine_ty();
                let (mut body, res) = self.block_with_tail(stmts, |g, body| g.val(body, tail));
                let slot = self.new_local(mty, false);
                self.store(&mut body, slot, res, mty, span);
                self.run_cleanups(&mut body, clive);
                self.cleanup_live.truncate(clive);
                self.release_vlas(&mut body, live, span);
                self.vla_live.truncate(live);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::Block { body },
                    span: span.clone(),
                }));
                Value::Temp(self.load(items, slot, ty, span))
            }
            ValExprKind::VaArg(ap) => {
                let ap = self.val(items, ap);
                let dst = self.new_temp();
                // a narrow `_BitInt` is passed unpromoted (6.5.2.2p6), but
                // still in a whole eightbyte, reduced here to its width
                if let ScalarTy::Int(i) = ty
                    && i.is_bitint()
                    && i.bits() < 64
                {
                    let param = AbiParam::i64();
                    self.emit(items, InstKind::VaArg { dst, ap, param }, span);
                    return self.apply_conv(items, Value::Temp(dst), ty, ty.wrap(), span);
                }
                let param = abi_param(ty);
                self.emit(items, InstKind::VaArg { dst, ap, param }, span);
                self.normalize_bit_precise(items, Value::Temp(dst), ty, span)
            }
            ValExprKind::SpeculationSafe { value, fallback } => {
                let value = self.val(items, value);
                if let Some(fallback) = fallback {
                    self.val(items, fallback);
                }
                self.emit(items, InstKind::SpeculationBarrier, span);
                value
            }
            ValExprKind::Alloca { size, align } => {
                let size = self.val(items, size);
                let dst = self.new_temp();
                self.emit(items, InstKind::Alloca { dst, size, align: *align }, span);
                Value::Temp(dst)
            }
            ValExprKind::AtomicLoad { ptr, order } => {
                let addr = self.val(items, ptr);
                let v = self.atomic_load_scalar(items, addr, ty, *order, span);
                self.normalize_bit_precise(items, v, ty, span)
            }
            ValExprKind::AtomicXchg { ptr, val, order } => {
                let addr = self.val(items, ptr);
                let v = self.val(items, val);
                let size = ty.machine_ty().size();
                if !lock_free_size(size) {
                    let src = self.scalar_buf(items, v, ty, span);
                    let ret = self.atomic_buf(items, Self::scalar_layout(ty), span);
                    let args = [addr, src, ret, atomic_order_arg(*order)];
                    self.libatomic_call(items, LibAtomicFn::Exchange, size, &args, span);
                    return self.load_ptr_raw(items, ret, ty.machine_ty(), span);
                }
                let int_ty = if ty.is_float() {
                    int_ty_for_size(ty.machine_ty().size())
                } else {
                    ty.machine_ty()
                };
                let signed = !ty.is_float() && ty.is_signed();
                let bits = self.scalar_to_bits(items, v, ty, span);
                let old = self.atomic_xchg_raw(items, addr, bits, int_ty, signed, *order, span);
                self.bits_to_scalar(items, old, ty, span)
            }
            ValExprKind::AtomicCmpXchg(op) => {
                let AtomicCmpXchgOp { ptr, expected, desired, success, failure } = op.as_ref();
                let addr = self.val(items, ptr);
                let exp_ptr = self.val(items, expected);
                let size = match desired {
                    AtomicDesired::Val(v) => v.ty().machine_ty().size(),
                    AtomicDesired::Agg(agg) => agg.layout().size as usize,
                    AtomicDesired::Mem { size, .. } => *size as usize,
                };
                if !lock_free_size(size) {
                    // libatomic writes the observed value back on failure
                    let des = match desired {
                        AtomicDesired::Val(v) => {
                            let dv = self.val(items, v);
                            self.scalar_buf(items, dv, v.ty(), span)
                        }
                        AtomicDesired::Agg(agg) => self.agg(items, agg),
                        AtomicDesired::Mem { ptr: dp, .. } => self.val(items, dp),
                    };
                    let args = [
                        addr,
                        exp_ptr,
                        des,
                        atomic_order_arg(*success),
                        atomic_order_arg(*failure),
                    ];
                    let f = LibAtomicFn::CompareExchange;
                    return self
                        .libatomic_call(items, f, size, &args, span)
                        .expect("bool result");
                }
                let (int_ty, des_bits) = match desired {
                    AtomicDesired::Val(v) => {
                        let dv = self.val(items, v);
                        let dty = v.ty();
                        let int_ty = if dty.is_float() {
                            int_ty_for_size(dty.machine_ty().size())
                        } else {
                            dty.machine_ty()
                        };
                        (int_ty, self.scalar_to_bits(items, dv, dty, span))
                    }
                    AtomicDesired::Agg(agg) => {
                        let int_ty = int_ty_for_size(agg.layout().size as usize);
                        let src = self.agg(items, agg);
                        (int_ty, self.load_ptr_raw(items, src, int_ty, span))
                    }
                    AtomicDesired::Mem { ptr: dp, size } => {
                        let int_ty = int_ty_for_size(*size as usize);
                        let daddr = self.val(items, dp);
                        (int_ty, self.load_ptr_raw(items, daddr, int_ty, span))
                    }
                };
                let exp = self.load_ptr_raw(items, exp_ptr, int_ty, span);
                let obs = self.new_temp();
                self.emit(
                    items,
                    InstKind::AtomicCmpXchg {
                        dst: obs,
                        addr,
                        expected: exp,
                        desired: des_bits,
                        ty: int_ty,
                        signed: false,
                        success: *success,
                        failure: *failure,
                    },
                    span,
                );
                let ok = self.new_temp();
                self.emit(
                    items,
                    InstKind::ICmp {
                        dst: ok,
                        pred: IPred::Eq,
                        lhs: Value::Temp(obs),
                        rhs: exp,
                        ty: int_ty,
                    },
                    span,
                );
                let mut els_items = Vec::new();
                self.store_ptr_raw(&mut els_items, exp_ptr, Value::Temp(obs), int_ty, span);
                let if_id = self.new_region_id();
                items.push(Item::Region(Region {
                    id: if_id,
                    kind: RegionKind::If {
                        cond: Value::Temp(ok),
                        then: Vec::new(),
                        els: els_items,
                    },
                    span: span.clone(),
                }));
                Value::Temp(ok)
            }
            ValExprKind::AtomicRmw(rmw) => {
                let AtomicRmwChecked { ptr, op, val, scale, fetch_first, order } = rmw.as_ref();
                self.lower_atomic_rmw(items, ptr, *op, val, ty, *scale, *fetch_first, *order, span)
            }
            ValExprKind::SyncCmpXchg(cas) => {
                let SyncCmpXchgOp { ptr, expected, desired, return_bool } = cas.as_ref();
                let addr = self.val(items, ptr);
                let exp = self.val(items, expected);
                let des = self.val(items, desired);
                let mty = expected.ty().machine_ty();
                if !lock_free_size(mty.size()) {
                    let exp_buf = self.scalar_buf(items, exp, expected.ty(), span);
                    let des_buf = self.scalar_buf(items, des, desired.ty(), span);
                    let seq = atomic_order_arg(AtomicOrder::SeqCst);
                    let ok = self
                        .libatomic_call(
                            items,
                            LibAtomicFn::CompareExchange,
                            mty.size(),
                            &[addr, exp_buf, des_buf, seq, seq],
                            span,
                        )
                        .expect("bool result");
                    return if *return_bool {
                        ok
                    } else {
                        self.load_ptr_raw(items, exp_buf, mty, span)
                    };
                }
                let signed = expected.ty().is_signed();
                let obs = self.new_temp();
                self.emit(
                    items,
                    InstKind::AtomicCmpXchg {
                        dst: obs,
                        addr,
                        expected: exp,
                        desired: des,
                        ty: mty,
                        signed,
                        success: AtomicOrder::SeqCst,
                        failure: AtomicOrder::SeqCst,
                    },
                    span,
                );
                if *return_bool {
                    let ok = self.new_temp();
                    self.emit(
                        items,
                        InstKind::ICmp {
                            dst: ok,
                            pred: IPred::Eq,
                            lhs: Value::Temp(obs),
                            rhs: exp,
                            ty: mty,
                        },
                        span,
                    );
                    Value::Temp(ok)
                } else {
                    Value::Temp(obs)
                }
            }
            ValExprKind::BitOp { op, expr } => {
                let x = self.val(items, expr);
                self.lower_bit_op(items, *op, x, expr.ty(), span)
            }
            // nonzero unless both parts are zero (a NaN part is nonzero)
            ValExprKind::ComplexTest { expr, real } => {
                let (re, im) = self.complex_value(items, expr, *real);
                let re = self.test_nonzero(items, re, *real, span);
                let im = self.test_nonzero(items, im.expect("a complex value"), *real, span);
                self.emit_int_bin(items, IBinOp::Or, re, im, ty, span)
            }
            // equal when both parts are; a real operand's imaginary part
            // is zero (6.5.9p4)
            ValExprKind::ComplexCmp { ne, lhs, rhs, real } => {
                let (a, b) = self.complex_operand(items, lhs, *real);
                let (c, d) = self.complex_operand(items, rhs, *real);
                let join = if *ne { IBinOp::Or } else { IBinOp::And };
                let (re, im) = if real.is_float() {
                    let zero = Value::FConst(0.0);
                    let pred = if *ne { FPred::UNe } else { FPred::OEq };
                    (
                        self.emit_fcmp(items, pred, a, c, *real, span),
                        self.emit_fcmp(
                            items,
                            pred,
                            b.unwrap_or(zero),
                            d.unwrap_or(zero),
                            *real,
                            span,
                        ),
                    )
                } else {
                    let zero = Value::Const(0);
                    let pred = if *ne { IPred::Ne } else { IPred::Eq };
                    (
                        self.emit_icmp(items, pred, a, c, *real, span),
                        self.emit_icmp(
                            items,
                            pred,
                            b.unwrap_or(zero),
                            d.unwrap_or(zero),
                            *real,
                            span,
                        ),
                    )
                };
                self.emit_int_bin(items, join, re, im, ty, span)
            }
        }
    }

    fn emit_icmp(
        &mut self,
        items: &mut Vec<Item>,
        pred: IPred,
        lhs: Value,
        rhs: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::ICmp { dst, pred, lhs, rhs, ty: ty.machine_ty() },
            span,
        );
        Value::Temp(dst)
    }

    // Inline SWAR lowering of `__builtin_bswap*`, `__builtin_clz*`,
    // `__builtin_ctz*`, `__builtin_ffs*`, `__builtin_popcount*`, and
    // `__builtin_parity*`, avoiding libgcc helper calls.
    fn lower_bit_op(
        &mut self,
        items: &mut Vec<Item>,
        op: BitOp,
        x: Value,
        arg_ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let u32_ty = ScalarTy::Int(IntTy::UInt);
        let u64_ty = ScalarTy::Int(IntTy::ULong);
        let i32_ty = ScalarTy::Int(IntTy::Int);
        let c = Value::Const;
        let pop32 = |this: &mut Self, items: &mut Vec<Item>, mut v: Value| {
            let s1 = this.emit_int_bin(items, IBinOp::LShr, v, c(1), u32_ty, span);
            let m1 = this.emit_int_bin(items, IBinOp::And, s1, c(0x5555_5555), u32_ty, span);
            v = this.emit_int_bin(items, IBinOp::Sub, v, m1, u32_ty, span);
            let a = this.emit_int_bin(items, IBinOp::And, v, c(0x3333_3333), u32_ty, span);
            let s2 = this.emit_int_bin(items, IBinOp::LShr, v, c(2), u32_ty, span);
            let b = this.emit_int_bin(items, IBinOp::And, s2, c(0x3333_3333), u32_ty, span);
            v = this.emit_int_bin(items, IBinOp::Add, a, b, u32_ty, span);
            let s4 = this.emit_int_bin(items, IBinOp::LShr, v, c(4), u32_ty, span);
            let sum = this.emit_int_bin(items, IBinOp::Add, v, s4, u32_ty, span);
            v = this.emit_int_bin(items, IBinOp::And, sum, c(0x0f0f_0f0f), u32_ty, span);
            let prod = this.emit_int_bin(items, IBinOp::Mul, v, c(0x0101_0101), u32_ty, span);
            this.emit_int_bin(items, IBinOp::LShr, prod, c(24), u32_ty, span)
        };
        let pop64 = |this: &mut Self, items: &mut Vec<Item>, mut v: Value| {
            let s1 = this.emit_int_bin(items, IBinOp::LShr, v, c(1), u64_ty, span);
            let m1 = this.emit_int_bin(
                items,
                IBinOp::And,
                s1,
                c(0x5555_5555_5555_5555u64 as i64),
                u64_ty,
                span,
            );
            v = this.emit_int_bin(items, IBinOp::Sub, v, m1, u64_ty, span);
            let a = this.emit_int_bin(
                items,
                IBinOp::And,
                v,
                c(0x3333_3333_3333_3333u64 as i64),
                u64_ty,
                span,
            );
            let s2 = this.emit_int_bin(items, IBinOp::LShr, v, c(2), u64_ty, span);
            let b = this.emit_int_bin(
                items,
                IBinOp::And,
                s2,
                c(0x3333_3333_3333_3333u64 as i64),
                u64_ty,
                span,
            );
            v = this.emit_int_bin(items, IBinOp::Add, a, b, u64_ty, span);
            let s4 = this.emit_int_bin(items, IBinOp::LShr, v, c(4), u64_ty, span);
            let sum = this.emit_int_bin(items, IBinOp::Add, v, s4, u64_ty, span);
            v = this.emit_int_bin(
                items,
                IBinOp::And,
                sum,
                c(0x0f0f_0f0f_0f0f_0f0fu64 as i64),
                u64_ty,
                span,
            );
            let prod = this.emit_int_bin(
                items,
                IBinOp::Mul,
                v,
                c(0x0101_0101_0101_0101u64 as i64),
                u64_ty,
                span,
            );
            this.emit_int_bin(items, IBinOp::LShr, prod, c(56), u64_ty, span)
        };
        let to_i32 = |this: &mut Self, items: &mut Vec<Item>, v: Value, from: ScalarTy| {
            this.convert(items, v, from, i32_ty, span)
        };
        match op {
            BitOp::Bswap16 => {
                let u = self.convert(items, x, arg_ty, u32_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::And, u, c(0xff), u32_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::Shl, lo, c(8), u32_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::LShr, u, c(8), u32_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::And, hi, c(0xff), u32_ty, span);
                let res = self.emit_int_bin(items, IBinOp::Or, lo, hi, u32_ty, span);
                self.convert(items, res, u32_ty, ScalarTy::Int(IntTy::UShort), span)
            }
            BitOp::Bswap32 => {
                let m = c(0x00ff_00ff);
                let lo = self.emit_int_bin(items, IBinOp::And, x, m, u32_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::Shl, lo, c(8), u32_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::LShr, x, c(8), u32_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::And, hi, m, u32_ty, span);
                let t = self.emit_int_bin(items, IBinOp::Or, lo, hi, u32_ty, span);
                let a = self.emit_int_bin(items, IBinOp::Shl, t, c(16), u32_ty, span);
                let b = self.emit_int_bin(items, IBinOp::LShr, t, c(16), u32_ty, span);
                self.emit_int_bin(items, IBinOp::Or, a, b, u32_ty, span)
            }
            BitOp::Bswap64 => {
                let m8 = c(0x00ff_00ff_00ff_00ffu64 as i64);
                let m16 = c(0x0000_ffff_0000_ffffu64 as i64);
                let lo = self.emit_int_bin(items, IBinOp::And, x, m8, u64_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::Shl, lo, c(8), u64_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::LShr, x, c(8), u64_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::And, hi, m8, u64_ty, span);
                let t1 = self.emit_int_bin(items, IBinOp::Or, lo, hi, u64_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::And, t1, m16, u64_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::Shl, lo, c(16), u64_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::LShr, t1, c(16), u64_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::And, hi, m16, u64_ty, span);
                let t2 = self.emit_int_bin(items, IBinOp::Or, lo, hi, u64_ty, span);
                let a = self.emit_int_bin(items, IBinOp::Shl, t2, c(32), u64_ty, span);
                let b = self.emit_int_bin(items, IBinOp::LShr, t2, c(32), u64_ty, span);
                self.emit_int_bin(items, IBinOp::Or, a, b, u64_ty, span)
            }
            BitOp::Bswap128 => {
                let u128_ty = ScalarTy::Int(IntTy::UInt128);
                let c128 = |v: u128| Value::I128Const(v as i128);
                let m8 = c128(0x00ff_00ff_00ff_00ff_00ff_00ff_00ff_00ffu128);
                let m16 = c128(0x0000_ffff_0000_ffff_0000_ffff_0000_ffffu128);
                let m32 = c128(0x0000_0000_ffff_ffff_0000_0000_ffff_ffffu128);
                let lo = self.emit_int_bin(items, IBinOp::And, x, m8, u128_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::Shl, lo, c(8), u128_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::LShr, x, c(8), u128_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::And, hi, m8, u128_ty, span);
                let t1 = self.emit_int_bin(items, IBinOp::Or, lo, hi, u128_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::And, t1, m16, u128_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::Shl, lo, c(16), u128_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::LShr, t1, c(16), u128_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::And, hi, m16, u128_ty, span);
                let t2 = self.emit_int_bin(items, IBinOp::Or, lo, hi, u128_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::And, t2, m32, u128_ty, span);
                let lo = self.emit_int_bin(items, IBinOp::Shl, lo, c(32), u128_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::LShr, t2, c(32), u128_ty, span);
                let hi = self.emit_int_bin(items, IBinOp::And, hi, m32, u128_ty, span);
                let t3 = self.emit_int_bin(items, IBinOp::Or, lo, hi, u128_ty, span);
                let a = self.emit_int_bin(items, IBinOp::Shl, t3, c(64), u128_ty, span);
                let b = self.emit_int_bin(items, IBinOp::LShr, t3, c(64), u128_ty, span);
                self.emit_int_bin(items, IBinOp::Or, a, b, u128_ty, span)
            }
            BitOp::Popcount32 => {
                let p = pop32(self, items, x);
                to_i32(self, items, p, u32_ty)
            }
            BitOp::Popcount64 => {
                let p = pop64(self, items, x);
                to_i32(self, items, p, u64_ty)
            }
            BitOp::Parity32 => {
                let p = pop32(self, items, x);
                let bit = self.emit_int_bin(items, IBinOp::And, p, c(1), u32_ty, span);
                to_i32(self, items, bit, u32_ty)
            }
            BitOp::Parity64 => {
                let p = pop64(self, items, x);
                let bit = self.emit_int_bin(items, IBinOp::And, p, c(1), u64_ty, span);
                to_i32(self, items, bit, u64_ty)
            }
            BitOp::Clz32 => {
                let mut v = x;
                for shift in [1, 2, 4, 8, 16] {
                    let s = self.emit_int_bin(items, IBinOp::LShr, v, c(shift), u32_ty, span);
                    v = self.emit_int_bin(items, IBinOp::Or, v, s, u32_ty, span);
                }
                let p = pop32(self, items, v);
                let res = self.emit_int_bin(items, IBinOp::Sub, c(32), p, u32_ty, span);
                to_i32(self, items, res, u32_ty)
            }
            BitOp::Clz64 => {
                let mut v = x;
                for shift in [1, 2, 4, 8, 16, 32] {
                    let s = self.emit_int_bin(items, IBinOp::LShr, v, c(shift), u64_ty, span);
                    v = self.emit_int_bin(items, IBinOp::Or, v, s, u64_ty, span);
                }
                let p = pop64(self, items, v);
                let res = self.emit_int_bin(items, IBinOp::Sub, c(64), p, u64_ty, span);
                to_i32(self, items, res, u64_ty)
            }
            BitOp::Ctz32 => {
                let inv = self.emit_int_bin(items, IBinOp::Xor, x, c(0xffff_ffff), u32_ty, span);
                let dec = self.emit_int_bin(items, IBinOp::Sub, x, c(1), u32_ty, span);
                let mask = self.emit_int_bin(items, IBinOp::And, inv, dec, u32_ty, span);
                let p = pop32(self, items, mask);
                to_i32(self, items, p, u32_ty)
            }
            BitOp::Ctz64 => {
                let inv = self.emit_int_bin(items, IBinOp::Xor, x, c(-1), u64_ty, span);
                let dec = self.emit_int_bin(items, IBinOp::Sub, x, c(1), u64_ty, span);
                let mask = self.emit_int_bin(items, IBinOp::And, inv, dec, u64_ty, span);
                let p = pop64(self, items, mask);
                to_i32(self, items, p, u64_ty)
            }
            BitOp::Ffs32 => {
                let u = self.convert(items, x, arg_ty, u32_ty, span);
                let nz = self.emit_icmp(items, IPred::Ne, u, c(0), u32_ty, span);
                let gate = self.emit_int_bin(items, IBinOp::Sub, c(0), nz, i32_ty, span);
                let inv = self.emit_int_bin(items, IBinOp::Xor, u, c(0xffff_ffff), u32_ty, span);
                let dec = self.emit_int_bin(items, IBinOp::Sub, u, c(1), u32_ty, span);
                let trailing = self.emit_int_bin(items, IBinOp::And, inv, dec, u32_ty, span);
                let p = pop32(self, items, trailing);
                let ctz = to_i32(self, items, p, u32_ty);
                let pos = self.emit_int_bin(items, IBinOp::Add, ctz, c(1), i32_ty, span);
                self.emit_int_bin(items, IBinOp::And, gate, pos, i32_ty, span)
            }
            BitOp::Ffs64 => {
                let nz = self.emit_icmp(items, IPred::Ne, x, c(0), u64_ty, span);
                let gate = self.emit_int_bin(items, IBinOp::Sub, c(0), nz, i32_ty, span);
                let inv = self.emit_int_bin(items, IBinOp::Xor, x, c(-1), u64_ty, span);
                let dec = self.emit_int_bin(items, IBinOp::Sub, x, c(1), u64_ty, span);
                let trailing = self.emit_int_bin(items, IBinOp::And, inv, dec, u64_ty, span);
                let p = pop64(self, items, trailing);
                let ctz = to_i32(self, items, p, u64_ty);
                let pos = self.emit_int_bin(items, IBinOp::Add, ctz, c(1), i32_ty, span);
                self.emit_int_bin(items, IBinOp::And, gate, pos, i32_ty, span)
            }
        }
    }

    fn emit_fcmp(
        &mut self,
        items: &mut Vec<Item>,
        pred: FPred,
        lhs: Value,
        rhs: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        if ty == ScalarTy::Float128 {
            return self.tf_cmp(items, pred, lhs, rhs, span);
        }
        let dst = self.new_temp();
        let ty = ty.machine_ty();
        self.emit(
            items,
            InstKind::FCmp { dst, pred, lhs, rhs, ty, mode: FpMode::Strict },
            span,
        );
        Value::Temp(dst)
    }

    // ----- complex values: two parts, held in storage like an array --------

    // The parts of the complex value of real type `real` at `addr`.
    fn complex_parts(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        real: ScalarTy,
        volatile: bool,
        span: &Span,
    ) -> (Value, Value) {
        let ty = real.machine_ty();
        let signed = real.is_signed();
        let im_addr = self.offset_addr(items, addr, ty.size() as u64, span);
        let mut load = |this: &mut Self, addr| {
            let dst = this.new_temp();
            let kind = InstKind::LoadPtr { dst, addr, ty, signed, volatile };
            this.emit(items, kind, span);
            Value::Temp(dst)
        };
        let re = load(self, addr);
        let im = load(self, im_addr);
        (re, im)
    }

    fn store_complex(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        (re, im): (Value, Value),
        real: ScalarTy,
        volatile: bool,
        span: &Span,
    ) {
        let ty = real.machine_ty();
        let im_addr = self.offset_addr(items, addr, ty.size() as u64, span);
        self.emit(
            items,
            InstKind::StorePtr { addr, val: re, ty, volatile },
            span,
        );
        self.emit(
            items,
            InstKind::StorePtr { addr: im_addr, val: im, ty, volatile },
            span,
        );
    }

    // The parts of a complex expression's value; `real` is its real type.
    // The value of a complex operation is computed directly; any other
    // complex expression is read from the storage it evaluates to.
    fn complex_value(
        &mut self,
        items: &mut Vec<Item>,
        e: &AggExpr,
        real: ScalarTy,
    ) -> (Value, Option<Value>) {
        let span = &e.span;
        let (re, im) = match e.kind() {
            AggExprKind::Complex(c) => self.complex_parts_of(items, c, span),
            AggExprKind::Place(place) if !place.atomic() => {
                let p = self.place(items, place, span);
                let addr = self.place_addr(items, &p, span);
                self.complex_parts(items, addr, real, place.volatile(), span)
            }
            _ => {
                let addr = self.agg(items, e);
                self.complex_parts(items, addr, real, false, span)
            }
        };
        (re, Some(im))
    }

    // An operand of a complex operation: a real one has no imaginary part
    // (`None`), so none of its zero ever enters the arithmetic (Annex G.5.1)
    fn complex_operand(
        &mut self,
        items: &mut Vec<Item>,
        operand: &ComplexOperand,
        real: ScalarTy,
    ) -> (Value, Option<Value>) {
        match operand {
            ComplexOperand::Real(v) => (self.val(items, v), None),
            ComplexOperand::Complex(e) => self.complex_value(items, e, real),
        }
    }

    fn fneg(&mut self, items: &mut Vec<Item>, val: Value, ty: ScalarTy, span: &Span) -> Value {
        if ty == ScalarTy::Float128 {
            return self
                .tf_call(
                    items,
                    "__subtf3",
                    &[ScalarTy::Float128, ScalarTy::Float128],
                    Some(ScalarTy::Float128),
                    vec![Value::F128Const(0), val],
                    span,
                )
                .expect("tf negation returns a value");
        }
        let dst = self.new_temp();
        let ty = ty.machine_ty();
        self.emit(
            items,
            InstKind::FNeg { dst, val, ty, mode: FpMode::Strict },
            span,
        );
        Value::Temp(dst)
    }

    fn complex_int_zero(&self, ty: ScalarTy) -> Value {
        if ty.machine_ty() == Type::I128 {
            Value::I128Const(0)
        } else {
            Value::Const(0)
        }
    }

    fn complex_neg_part(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        if ty.is_float() {
            self.fneg(items, val, ty, span)
        } else {
            let zero = self.complex_int_zero(ty);
            self.emit_int_bin(items, IBinOp::Sub, zero, val, ty, span)
        }
    }

    fn complex_bin_part(
        &mut self,
        items: &mut Vec<Item>,
        op: FBinOp,
        real: ScalarTy,
        l: Value,
        r: Value,
        span: &Span,
    ) -> Value {
        if let Some(ity) = real.int() {
            let ibin = match op {
                FBinOp::Add => IBinOp::Add,
                FBinOp::Sub => IBinOp::Sub,
                FBinOp::Mul => IBinOp::Mul,
                FBinOp::Div => {
                    if ity.is_signed() {
                        IBinOp::SDiv
                    } else {
                        IBinOp::UDiv
                    }
                }
            };
            self.emit_int_bin(items, ibin, l, r, real, span)
        } else {
            self.emit_float_bin(items, op, l, r, real, span)
        }
    }

    // `l op r` at real type `real`, part by part, where a real side (no
    // imaginary part) meets only the parts it must (Annex G.5.1).
    fn complex_arith(
        &mut self,
        items: &mut Vec<Item>,
        op: FBinOp,
        real: ScalarTy,
        (a, b): (Value, Option<Value>),
        (c, d): (Value, Option<Value>),
        span: &Span,
    ) -> (Value, Option<Value>) {
        match (op, b, d, real.int()) {
            (FBinOp::Mul, Some(b), Some(d), Some(_)) => {
                let ac = self.emit_int_bin(items, IBinOp::Mul, a, c, real, span);
                let bd = self.emit_int_bin(items, IBinOp::Mul, b, d, real, span);
                let ad = self.emit_int_bin(items, IBinOp::Mul, a, d, real, span);
                let bc = self.emit_int_bin(items, IBinOp::Mul, b, c, real, span);
                let re = self.emit_int_bin(items, IBinOp::Sub, ac, bd, real, span);
                let im = self.emit_int_bin(items, IBinOp::Add, ad, bc, real, span);
                return (re, Some(im));
            }
            (FBinOp::Mul, Some(b), Some(d), None) => {
                let (re, im) = self.complex_mul(items, real, [a, b, c, d], span);
                return (re, Some(im));
            }
            (FBinOp::Div, b, Some(d), Some(ity)) => {
                let b = b.unwrap_or_else(|| self.complex_int_zero(real));
                let (re, im) = self.complex_int_div(items, ity, [a, b, c, d], span);
                return (re, Some(im));
            }
            // gcc divides by a complex float only through libgcc, a real
            // dividend's imaginary part a positive zero
            (FBinOp::Div, b, Some(d), None) => {
                let b = b.unwrap_or(Value::FConst(0.0));
                let addr = self.libgcc_complex_call(items, op, real, [a, b, c, d], span);
                let (re, im) = self.complex_parts(items, addr, real, false, span);
                return (re, Some(im));
            }
            _ => {}
        }
        let re = self.complex_bin_part(items, op, real, a, c, span);
        let im = match (op, b, d) {
            (FBinOp::Add | FBinOp::Sub, Some(b), Some(d)) => {
                Some(self.complex_bin_part(items, op, real, b, d, span))
            }
            (FBinOp::Add | FBinOp::Sub, Some(b), None) => Some(b),
            (FBinOp::Add, None, Some(d)) => Some(d),
            (FBinOp::Sub, None, Some(d)) => Some(self.complex_neg_part(items, d, real, span)),
            (FBinOp::Mul | FBinOp::Div, Some(b), None) => {
                Some(self.complex_bin_part(items, op, real, b, c, span))
            }
            (FBinOp::Mul, None, Some(d)) => {
                Some(self.complex_bin_part(items, op, real, a, d, span))
            }
            (_, None, None) => None,
            (FBinOp::Mul | FBinOp::Div, _, Some(_)) => unreachable!("handled above"),
        };
        (re, im)
    }

    // GCC lowers integer complex division using Smith's algorithm in the
    // part type (testing `|c| < |d|` for signed, `c < d` for unsigned).
    fn complex_int_div(
        &mut self,
        items: &mut Vec<Item>,
        ity: IntTy,
        [a, b, c, d]: [Value; 4],
        span: &Span,
    ) -> (Value, Value) {
        let real = ScalarTy::Int(ity);
        let div_op = if ity.is_signed() {
            IBinOp::SDiv
        } else {
            IBinOp::UDiv
        };
        let cond = if ity.is_signed() {
            let wide = ity.bits() == 128;
            let slot_ty = if wide { Type::I128 } else { Type::I64 };
            let unsigned_ty = ScalarTy::Int(if wide {
                IntTy::UInt128
            } else {
                IntTy::ULongLong
            });
            let abs_part = |this: &mut Self, items: &mut Vec<Item>, x: Value| {
                let zero = this.complex_int_zero(real);
                let slot = this.new_local(slot_ty, false);
                let is_neg = this.emit_icmp(items, IPred::SLt, x, zero, real, span);
                let mut neg_branch = Vec::new();
                let neg = this.new_temp();
                this.emit(
                    &mut neg_branch,
                    InstKind::IBin {
                        dst: neg,
                        op: IBinOp::Sub,
                        lhs: zero,
                        rhs: x,
                        ty: slot_ty,
                        flags: UbFlags::default(),
                    },
                    span,
                );
                this.store(&mut neg_branch, slot, Value::Temp(neg), slot_ty, span);
                let mut pos_branch = Vec::new();
                this.store(&mut pos_branch, slot, x, slot_ty, span);
                let id = this.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: is_neg, then: neg_branch, els: pos_branch },
                    span: span.clone(),
                }));
                Value::Temp(this.load(items, slot, unsigned_ty, span))
            };
            let abs_c = abs_part(self, items, c);
            let abs_d = abs_part(self, items, d);
            self.emit_icmp(items, IPred::ULt, abs_c, abs_d, unsigned_ty, span)
        } else {
            self.emit_icmp(items, IPred::ULt, c, d, real, span)
        };
        let slot = self.new_local(agg_storage_ty(complex_layout(real)), false);
        let mut then_items = Vec::new();
        let r = self.emit_int_bin(&mut then_items, div_op, c, d, real, span);
        let cr = self.emit_int_bin(&mut then_items, IBinOp::Mul, c, r, real, span);
        let denom = self.emit_int_bin(&mut then_items, IBinOp::Add, d, cr, real, span);
        let ar = self.emit_int_bin(&mut then_items, IBinOp::Mul, a, r, real, span);
        let re_num = self.emit_int_bin(&mut then_items, IBinOp::Add, ar, b, real, span);
        let re = self.emit_int_bin(&mut then_items, div_op, re_num, denom, real, span);
        let br = self.emit_int_bin(&mut then_items, IBinOp::Mul, b, r, real, span);
        let im_num = self.emit_int_bin(&mut then_items, IBinOp::Sub, br, a, real, span);
        let im = self.emit_int_bin(&mut then_items, div_op, im_num, denom, real, span);
        let dst = self.place_addr(&mut then_items, &HirPlace::Slot(slot), span);
        self.store_complex(&mut then_items, dst, (re, im), real, false, span);

        let mut els_items = Vec::new();
        let r = self.emit_int_bin(&mut els_items, div_op, d, c, real, span);
        let dr = self.emit_int_bin(&mut els_items, IBinOp::Mul, d, r, real, span);
        let denom = self.emit_int_bin(&mut els_items, IBinOp::Add, c, dr, real, span);
        let br = self.emit_int_bin(&mut els_items, IBinOp::Mul, b, r, real, span);
        let re_num = self.emit_int_bin(&mut els_items, IBinOp::Add, a, br, real, span);
        let re = self.emit_int_bin(&mut els_items, div_op, re_num, denom, real, span);
        let ar = self.emit_int_bin(&mut els_items, IBinOp::Mul, a, r, real, span);
        let im_num = self.emit_int_bin(&mut els_items, IBinOp::Sub, b, ar, real, span);
        let im = self.emit_int_bin(&mut els_items, div_op, im_num, denom, real, span);
        let dst = self.place_addr(&mut els_items, &HirPlace::Slot(slot), span);
        self.store_complex(&mut els_items, dst, (re, im), real, false, span);

        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond, then: then_items, els: els_items },
            span: span.clone(),
        }));
        let addr = self.place_addr(items, &HirPlace::Slot(slot), span);
        self.complex_parts(items, addr, real, false, span)
    }

    // `(a+bi)(c+di)` (Annex G.5.1), as gcc computes it: the textbook
    // formula, and only when both parts of that come out NaN (either one
    // is NaN: the helper checks both) libgcc's `__mul?c3`, which recovers
    // the infinities the formula lost.
    fn complex_mul(
        &mut self,
        items: &mut Vec<Item>,
        real: ScalarTy,
        [a, b, c, d]: [Value; 4],
        span: &Span,
    ) -> (Value, Value) {
        let ac = self.emit_float_bin(items, FBinOp::Mul, a, c, real, span);
        let bd = self.emit_float_bin(items, FBinOp::Mul, b, d, real, span);
        let ad = self.emit_float_bin(items, FBinOp::Mul, a, d, real, span);
        let bc = self.emit_float_bin(items, FBinOp::Mul, b, c, real, span);
        let x = self.emit_float_bin(items, FBinOp::Sub, ac, bd, real, span);
        let y = self.emit_float_bin(items, FBinOp::Add, ad, bc, real, span);
        let x_nan = self.emit_fcmp(items, FPred::UNe, x, x, real, span);
        let y_nan = self.emit_fcmp(items, FPred::UNe, y, y, real, span);
        let int = ScalarTy::Int(IntTy::Int);
        let nan = self.emit_int_bin(items, IBinOp::Or, x_nan, y_nan, int, span);
        let slot = self.new_local(agg_storage_ty(complex_layout(real)), false);
        let mut recover = Vec::new();
        let res = self.libgcc_complex_call(&mut recover, FBinOp::Mul, real, [a, b, c, d], span);
        let parts = self.complex_parts(&mut recover, res, real, false, span);
        let dst = self.place_addr(&mut recover, &HirPlace::Slot(slot), span);
        self.store_complex(&mut recover, dst, parts, real, false, span);
        let mut plain = Vec::new();
        let dst = self.place_addr(&mut plain, &HirPlace::Slot(slot), span);
        self.store_complex(&mut plain, dst, (x, y), real, false, span);
        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond: nan, then: recover, els: plain },
            span: span.clone(),
        }));
        let addr = self.place_addr(items, &HirPlace::Slot(slot), span);
        self.complex_parts(items, addr, real, false, span)
    }

    // The parts of a complex operation's value.
    fn complex_parts_of(
        &mut self,
        items: &mut Vec<Item>,
        c: &ComplexExpr,
        span: &Span,
    ) -> (Value, Value) {
        let real = c.real();
        match c.kind() {
            ComplexKind::Make { re, im } => (self.val(items, re), self.val(items, im)),
            ComplexKind::Convert { expr, from } => {
                let (re, im) = self.complex_value(items, expr, *from);
                let re = self.convert(items, re, *from, real, span);
                let im = self.convert(items, im.expect("a complex value"), *from, real, span);
                (re, im)
            }
            ComplexKind::Neg(expr) => {
                let (re, im) = self.complex_value(items, expr, real);
                let re = self.complex_neg_part(items, re, real, span);
                (
                    re,
                    self.complex_neg_part(items, im.expect("a complex value"), real, span),
                )
            }
            ComplexKind::Conj(expr) => {
                let (re, im) = self.complex_value(items, expr, real);
                (
                    re,
                    self.complex_neg_part(items, im.expect("a complex value"), real, span),
                )
            }
            ComplexKind::Bin { op, lhs, rhs } => {
                let l = self.complex_operand(items, lhs, real);
                let r = self.complex_operand(items, rhs, real);
                let (re, im) = self.complex_arith(items, *op, real, l, r, span);
                (re, im.expect("a complex operand keeps an imaginary part"))
            }
            ComplexKind::Update { lhs, op, comp, rhs, yield_val } if lhs.atomic() => {
                let (c, d) = self.complex_operand(items, rhs, *comp);
                let place = self.place(items, lhs, span);
                let addr = self.place_addr(items, &place, span);
                let saved: Vec<_> = [Some(c), d].into_iter().flatten().collect();
                let (op, comp) = (*op, *comp);
                let layout = complex_layout(real);
                let step = |this: &mut Self, body: &mut Vec<Item>, exp, des, rhs: &[Value]| {
                    let (a, b) = this.complex_parts(body, exp, real, false, span);
                    let l = (
                        this.convert(body, a, real, comp, span),
                        Some(this.convert(body, b, real, comp, span)),
                    );
                    let r = (rhs[0], rhs.get(1).copied());
                    let (re, im) = this.complex_arith(body, op, comp, l, r, span);
                    let re = this.convert(body, re, comp, real, span);
                    let im = im.expect("a complex place keeps an imaginary part");
                    let im = this.convert(body, im, comp, real, span);
                    this.store_complex(body, des, (re, im), real, false, span);
                };
                let (exp, des) =
                    self.atomic_buf_update(items, addr, layout, &saved, comp, step, span);
                let from = match yield_val {
                    UpdateYield::Old => exp,
                    UpdateYield::New => des,
                };
                self.complex_parts(items, from, real, false, span)
            }
            // as `lower_update` orders a scalar one: the rhs first, then
            // the place, read once and written once
            ComplexKind::Update { lhs, op, comp, rhs, yield_val } => {
                let r = self.complex_operand(items, rhs, *comp);
                let place = self.place(items, lhs, span);
                let addr = self.place_addr(items, &place, span);
                let volatile = lhs.volatile();
                let (a, b) = self.complex_parts(items, addr, real, volatile, span);
                let l = (
                    self.convert(items, a, real, *comp, span),
                    Some(self.convert(items, b, real, *comp, span)),
                );
                let (re, im) = self.complex_arith(items, *op, *comp, l, r, span);
                let re = self.convert(items, re, *comp, real, span);
                let im = im.expect("a complex place keeps an imaginary part");
                let im = self.convert(items, im, *comp, real, span);
                self.store_complex(items, addr, (re, im), real, volatile, span);
                match yield_val {
                    UpdateYield::Old => (a, b),
                    UpdateYield::New => (re, im),
                }
            }
        }
    }

    // A fresh temporary holding the complex value `parts`: its address.
    fn complex_temp(
        &mut self,
        items: &mut Vec<Item>,
        parts: (Value, Value),
        real: ScalarTy,
        span: &Span,
    ) -> Value {
        let slot = self.new_local(agg_storage_ty(complex_layout(real)), false);
        let addr = self.place_addr(items, &HirPlace::Slot(slot), span);
        self.store_complex(items, addr, parts, real, false, span);
        addr
    }

    fn lower_short_circuit(
        &mut self,
        items: &mut Vec<Item>,
        op: LogicOp,
        lhs: &ValExpr,
        rhs: &ValExpr,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let mty = ty.machine_ty();
        let join = self.new_local(mty, false);
        let l = self.cond_val(items, lhs);

        let mut rhs_items = Vec::new();
        let r = self.val(&mut rhs_items, rhs);
        let norm = self.test_nonzero(&mut rhs_items, r, rhs.ty(), span);
        self.store(&mut rhs_items, join, norm, mty, span);

        let mut short_items = Vec::new();
        let short_val = match op {
            LogicOp::And => 0,
            LogicOp::Or => 1,
        };
        self.store(&mut short_items, join, Value::Const(short_val), mty, span);

        let (then, els) = match op {
            LogicOp::And => (rhs_items, short_items),
            LogicOp::Or => (short_items, rhs_items),
        };
        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond: l, then, els },
            span: span.clone(),
        }));
        Value::Temp(self.load(items, join, ty, span))
    }

    // Evaluate the rhs first, then resolve the place once (N3220
    // 6.5.16.2p3) and load its value, compute, convert back to the place's
    // type, store once, and yield the old or new value. The rhs-first order
    // is gcc's: `a[i++] += f()` runs `f` before the subscript, and a rhs
    // that writes the lhs object is observed by the load (`x[0] |= f()`).
    // For `++`/`--` the rhs is a literal, so nothing observable moves.
    fn lower_update(
        &mut self,
        items: &mut Vec<Item>,
        lhs: &Place,
        op: &UpdateOp,
        yield_val: UpdateYield,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let operand = match op {
            UpdateOp::Int { rhs, .. } | UpdateOp::Float { rhs, .. } => self.val(items, rhs),
            UpdateOp::PtrStep { index, .. } => self.val(items, index),
            // a real place with a complex rhs: the real part of the complex
            // result converts back (6.5.16.2p3)
            UpdateOp::Complex { op, comp, rhs } => {
                let rhs = self.complex_value(items, rhs, *comp);
                let place = self.place(items, lhs, span);
                let cur = self.read_place(items, &place, ty, lhs.volatile(), span);
                let lhs_c = (self.convert(items, cur, ty, *comp, span), None);
                let (re, _) = self.complex_arith(items, *op, *comp, lhs_c, rhs, span);
                let next = self.convert(items, re, *comp, ty, span);
                let mty = ty.machine_ty();
                let stored = self.write_place(items, &place, next, mty, lhs.volatile(), span);
                return match yield_val {
                    UpdateYield::Old => cur,
                    UpdateYield::New => stored,
                };
            }
        };
        let place = self.place(items, lhs, span);
        let cur = self.read_place(items, &place, ty, lhs.volatile(), span);
        let next = self.apply_update_op(items, cur, operand, op, ty, span);
        let stored = self.write_place(items, &place, next, ty.machine_ty(), lhs.volatile(), span);
        match yield_val {
            UpdateYield::Old => cur,
            UpdateYield::New => stored,
        }
    }

    fn bits_to_scalar(
        &mut self,
        items: &mut Vec<Item>,
        bits: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        if !ty.is_float() {
            return bits;
        }
        let mty = ty.machine_ty();
        let int_ty = int_ty_for_size(mty.size());
        let tmp = self.new_local(Type::Agg { size: mty.size(), align: mty.align() }, false);
        let addr = self.place_addr(items, &HirPlace::Slot(tmp), span);
        self.emit(
            items,
            InstKind::StorePtr { addr, val: bits, ty: int_ty, volatile: false },
            span,
        );
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::LoadPtr { dst, addr, ty: mty, signed: false, volatile: false },
            span,
        );
        Value::Temp(dst)
    }

    fn scalar_to_bits(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        if !ty.is_float() {
            return val;
        }
        let mty = ty.machine_ty();
        let int_ty = int_ty_for_size(mty.size());
        let tmp = self.new_local(Type::Agg { size: mty.size(), align: mty.align() }, false);
        let addr = self.place_addr(items, &HirPlace::Slot(tmp), span);
        self.emit(
            items,
            InstKind::StorePtr { addr, val, ty: mty, volatile: false },
            span,
        );
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::LoadPtr { dst, addr, ty: int_ty, signed: false, volatile: false },
            span,
        );
        Value::Temp(dst)
    }

    fn load_ptr_raw(&mut self, items: &mut Vec<Item>, addr: Value, ty: Type, span: &Span) -> Value {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::LoadPtr { dst, addr, ty, signed: false, volatile: false },
            span,
        );
        Value::Temp(dst)
    }

    fn store_ptr_raw(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        val: Value,
        ty: Type,
        span: &Span,
    ) {
        self.emit(
            items,
            InstKind::StorePtr { addr, val, ty, volatile: false },
            span,
        );
    }

    // `f(size, rest..)` into libatomic; the compare-exchange's `bool` result
    fn libatomic_call(
        &mut self,
        items: &mut Vec<Item>,
        f: LibAtomicFn,
        size: usize,
        rest: &[Value],
        span: &Span,
    ) -> Option<Value> {
        let sig = f.sig();
        let dst = sig.ret.is_some().then(|| self.new_temp());
        let mut args = vec![Value::Const(size as i64)];
        args.extend_from_slice(rest);
        let callee = Callee::Direct(self.runtime.id(f.decl()), sig);
        self.emit(
            items,
            InstKind::Call { dst, callee, args, varargs: Vec::new(), forward_varargs: false },
            span,
        );
        dst.map(Value::Temp)
    }

    fn atomic_fenv(&mut self, items: &mut Vec<Item>, op: AtomicFenv, env: Value, span: &Span) {
        let sig = Signature { params: vec![AbiParam::ptr()], ret: None, variadic: false };
        let id = self.runtime.id(external_decl(op.name(), sig.clone()));
        let callee = Callee::Direct(id, sig);
        self.emit(
            items,
            InstKind::Call {
                dst: None,
                callee,
                args: vec![env],
                varargs: Vec::new(),
                forward_varargs: false,
            },
            span,
        );
    }

    // Save the caller's environment and mask traps while trying the update.
    // The backend saves the 28-byte x87 environment and two MXCSR words.
    fn hold_atomic_fenv(&mut self, items: &mut Vec<Item>, span: &Span) -> Value {
        let slot = self.new_local(Type::Agg { size: 36, align: 4 }, false);
        let env = self.place_addr(items, &HirPlace::Slot(slot), span);
        self.atomic_fenv(items, AtomicFenv::Hold, env, span);
        env
    }

    // A libgcc soft-float helper call for `_Float128` arithmetic,
    // comparison, or conversion: `params`/`ret` are the C scalar types
    // of the helper's arguments and result.
    fn tf_call(
        &mut self,
        items: &mut Vec<Item>,
        name: &str,
        params: &[ScalarTy],
        ret: Option<ScalarTy>,
        args: Vec<Value>,
        span: &Span,
    ) -> Option<Value> {
        let sig = Signature {
            params: params.iter().map(|t| abi_param(*t)).collect(),
            ret: ret.map(abi_param),
            variadic: false,
        };
        let callee = Callee::Direct(self.runtime.id(external_decl(name, sig.clone())), sig);
        let dst = ret.map(|_| self.new_temp());
        self.emit(
            items,
            InstKind::Call { dst, callee, args, varargs: Vec::new(), forward_varargs: false },
            span,
        );
        dst.map(Value::Temp)
    }

    // Widen a `_Float16` value to `float` for evaluation (FLT_EVAL_METHOD
    // is 0, but _Float16 arithmetic evaluates in float, as gcc does):
    // constants and already-excess temps pass through, true binary16
    // temps go through `__extendhfsf2`.
    fn extend_half(&mut self, items: &mut Vec<Item>, val: Value, span: &Span) -> Value {
        match val {
            Value::FConst(_) => val,
            Value::Temp(t) if self.excess_floats.contains(&t) => val,
            _ => {
                let r = self
                    .tf_call(
                        items,
                        "__extendhfsf2",
                        &[ScalarTy::Float16],
                        Some(ScalarTy::Float),
                        vec![val],
                        span,
                    )
                    .expect("extend returns a value");
                if let Value::Temp(t) = r {
                    self.excess_floats.insert(t);
                }
                r
            }
        }
    }

    // Conversions to or from `_Float16` through libgcc's half helpers,
    // with constant folds where the value is already known. Excess
    // float temps (binop results not yet narrowed) convert as floats.
    fn convert_float16(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        from: ScalarTy,
        to: ScalarTy,
        span: &Span,
    ) -> Value {
        if to == ScalarTy::Float16 {
            return match val {
                Value::FConst(x) => Value::FConst(crate::types::F16::from_f64(x).to_f64()),
                Value::F80Const(x) => Value::FConst(crate::types::F16::from_f80(x).to_f64()),
                Value::F128Const(b) => Value::FConst(
                    crate::types::F16::from_f64(crate::types::F128(b).to_f64()).to_f64(),
                ),
                Value::Const(c) => {
                    let (neg, mag) = match from.int() {
                        Some(i) if i.is_signed() && c < 0 => (true, c.unsigned_abs()),
                        _ => (false, c as u64),
                    };
                    Value::FConst(crate::types::F16::from_int(neg, mag).to_f64())
                }
                Value::I128Const(c) => {
                    let (neg, mag) = match from.int() {
                        Some(i) if i.is_signed() && c < 0 => (true, c.unsigned_abs()),
                        _ => (false, c as u128),
                    };
                    Value::FConst(crate::types::F16::from_int128(neg, mag).to_f64())
                }
                Value::Temp(_) => {
                    let (v, fromf) = if from.is_float() {
                        (val, from)
                    } else {
                        (
                            self.convert(items, val, from, ScalarTy::Float, span),
                            ScalarTy::Float,
                        )
                    };
                    let (name, pty) = match fromf {
                        ScalarTy::Float128 => ("__truncdfhf2", ScalarTy::Double),
                        ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => {
                            ("__truncdfhf2", fromf)
                        }
                        ScalarTy::LongDouble | ScalarTy::Float64x => ("__truncxfhf2", fromf),
                        _ => ("__truncsfhf2", ScalarTy::Float),
                    };
                    let v = if fromf == ScalarTy::Float128 {
                        self.convert(items, v, ScalarTy::Float128, ScalarTy::Double, span)
                    } else if from == ScalarTy::Float128 {
                        self.convert(items, v, ScalarTy::Float128, ScalarTy::Double, span)
                    } else {
                        v
                    };
                    self.tf_call(items, name, &[pty], Some(ScalarTy::Float16), vec![v], span)
                        .expect("trunc to _Float16 returns a value")
                }
            };
        }
        let widened = self.extend_half(items, val, span);
        if to == ScalarTy::Float {
            widened
        } else {
            self.convert(items, widened, ScalarTy::Float, to, span)
        }
    }

    // A `_Float128` comparison through libgcc's `__*tf2` helpers:
    // they return a three-way -1/0/1 (except `__netf2`, a boolean),
    // converted here to the 0/1 an `FCmp` temp holds.
    fn tf_cmp(
        &mut self,
        items: &mut Vec<Item>,
        pred: FPred,
        l: Value,
        r: Value,
        span: &Span,
    ) -> Value {
        let tf = ScalarTy::Float128;
        let i32ty = ScalarTy::Int(IntTy::Int);
        match pred {
            FPred::OEq => self.tf_cmp0(items, IPred::Eq, "__eqtf2", l, r, span),
            FPred::UNe => self
                .tf_call(items, "__netf2", &[tf, tf], Some(i32ty), vec![l, r], span)
                .expect("tf comparison returns a value"),
            FPred::OLt | FPred::QLt => self.tf_cmp0(items, IPred::SLt, "__lttf2", l, r, span),
            FPred::OLe | FPred::QLe => self.tf_cmp0(items, IPred::SLe, "__letf2", l, r, span),
            FPred::OGt | FPred::QGt => self.tf_cmp0(items, IPred::SGt, "__gttf2", l, r, span),
            FPred::OGe | FPred::QGe => self.tf_cmp0(items, IPred::SGe, "__getf2", l, r, span),
            FPred::ONe => {
                // ordered-and-unequal: unequal and ordered (`__eqtf2(l,l)` is 0)
                let ne = self
                    .tf_call(items, "__netf2", &[tf, tf], Some(i32ty), vec![l, r], span)
                    .expect("tf comparison returns a value");
                let ordered = self.tf_cmp0(items, IPred::Eq, "__eqtf2", l, l, span);
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst,
                        op: IBinOp::And,
                        lhs: ne,
                        rhs: ordered,
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    },
                    span,
                );
                Value::Temp(dst)
            }
            FPred::Uno => self.tf_cmp0(items, IPred::Ne, "__eqtf2", l, l, span),
        }
    }

    fn tf_cmp0(
        &mut self,
        items: &mut Vec<Item>,
        pred: IPred,
        helper: &str,
        l: Value,
        r: Value,
        span: &Span,
    ) -> Value {
        let tf = ScalarTy::Float128;
        let v = self
            .tf_call(
                items,
                helper,
                &[tf, tf],
                Some(ScalarTy::Int(IntTy::Int)),
                vec![l, r],
                span,
            )
            .expect("tf comparison returns a value");
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::ICmp { dst, pred, lhs: v, rhs: Value::Const(0), ty: Type::I64 },
            span,
        );
        Value::Temp(dst)
    }

    // Conversions to or from `_Float128` through libgcc's conversion
    // helpers, with constant folds where the value is already known.
    fn convert_float128(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        from: ScalarTy,
        to: ScalarTy,
        span: &Span,
    ) -> Value {
        let tf = ScalarTy::Float128;
        if to == tf {
            return match val {
                Value::F128Const(_) => val,
                Value::FConst(x) => Value::F128Const(crate::types::F128::from_f64(x).0),
                Value::F80Const(x) => Value::F128Const(crate::types::F128::from_f80(x).0),
                Value::Const(c) => {
                    let (neg, mag) = match from.int() {
                        Some(i) if i.is_signed() && c < 0 => (true, c.unsigned_abs()),
                        _ => (false, c as u64),
                    };
                    Value::F128Const(crate::types::F128::from_int(neg, mag).0)
                }
                Value::I128Const(c) => {
                    let (neg, mag) = match from.int() {
                        Some(i) if i.is_signed() && c < 0 => (true, c.unsigned_abs()),
                        _ => (false, c as u128),
                    };
                    Value::F128Const(crate::types::F128::from_int128(neg, mag).0)
                }
                Value::Temp(_) => {
                    let name = match from {
                        ScalarTy::Int(i) if i.bits() <= 32 => {
                            if i.is_signed() {
                                "__floatsitf"
                            } else {
                                "__floatunsitf"
                            }
                        }
                        ScalarTy::Int(i) if i.bits() == 128 => {
                            if i.is_signed() {
                                "__floattitf"
                            } else {
                                "__floatuntitf"
                            }
                        }
                        ScalarTy::Int(i) => {
                            if i.is_signed() {
                                "__floatditf"
                            } else {
                                "__floatunditf"
                            }
                        }
                        ScalarTy::Float | ScalarTy::Float32 => "__extendsftf2",
                        ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => {
                            "__extenddftf2"
                        }
                        _ => "__extendxftf2",
                    };
                    self.tf_call(items, name, &[from], Some(tf), vec![val], span)
                        .expect("conversion to _Float128 returns a value")
                }
            };
        }
        // from _Float128
        if let Value::F128Const(b) = val {
            let x = crate::types::F128(b);
            return match to {
                ScalarTy::Float | ScalarTy::Float32 => Value::FConst(f64::from(x.to_f32())),
                ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => {
                    Value::FConst(x.to_f64())
                }
                ScalarTy::LongDouble | ScalarTy::Float64x => Value::F80Const(x.to_f80()),
                ScalarTy::Int(i) if i.bits() == 128 => Value::I128Const(
                    x.trunc_int128()
                        .and_then(|(neg, mag)| i.from_signed_mag(neg, mag))
                        .unwrap_or(0),
                ),
                ScalarTy::Int(i) => match x.trunc_i128() {
                    Some(t) if i.bits() >= 64 => Value::Const(t as i64),
                    _ => Value::Const(0),
                },
                _ => {
                    let _ = x;
                    unreachable!("convert_float128 target is scalar")
                }
            };
        }
        let (name, ret) = match to {
            ScalarTy::Float | ScalarTy::Float32 => ("__trunctfsf2", to),
            ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => ("__trunctfdf2", to),
            ScalarTy::LongDouble | ScalarTy::Float64x => ("__trunctfxf2", to),
            ScalarTy::Int(i) if i.bits() <= 32 => (
                if i.is_signed() {
                    "__fixtfsi"
                } else {
                    "__fixunstfsi"
                },
                to,
            ),
            ScalarTy::Int(i) if i.bits() == 128 => (
                if i.is_signed() {
                    "__fixtfti"
                } else {
                    "__fixunstfti"
                },
                to,
            ),
            ScalarTy::Int(i) => (
                if i.is_signed() {
                    "__fixtfdi"
                } else {
                    "__fixunstfdi"
                },
                to,
            ),
            _ => unreachable!("convert_float128 target is scalar"),
        };
        self.tf_call(items, name, &[tf], Some(ret), vec![val], span)
            .expect("conversion from _Float128 returns a value")
    }

    // libgcc's complex `*` or `/` of `a+bi` and `c+di`: the address of
    // the storage its result returns in
    fn libgcc_complex_call(
        &mut self,
        items: &mut Vec<Item>,
        op: FBinOp,
        real: ScalarTy,
        args: [Value; 4],
        span: &Span,
    ) -> Value {
        let decl = libgcc_complex_decl(op, real);
        let sig = decl.sig.clone();
        let callee = Callee::Direct(self.runtime.id(decl), sig);
        let dst = self.new_temp();
        let call = InstKind::Call {
            dst: Some(dst),
            callee,
            args: args.to_vec(),
            varargs: Vec::new(),
            forward_varargs: false,
        };
        self.emit(items, call, span);
        Value::Temp(dst)
    }

    // the address of a fresh buffer for an atomic object's value
    fn atomic_buf(&mut self, items: &mut Vec<Item>, layout: Layout, span: &Span) -> Value {
        let slot = self.new_local(agg_storage_ty(layout), false);
        self.place_addr(items, &HirPlace::Slot(slot), span)
    }

    // A generic load of the `layout`-sized object at `addr` into a fresh
    // buffer, whose address it yields.
    fn generic_load(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        layout: Layout,
        order: AtomicOrder,
        span: &Span,
    ) -> Value {
        let buf = self.atomic_buf(items, layout, span);
        let args = [addr, buf, atomic_order_arg(order)];
        self.libatomic_call(items, LibAtomicFn::Load, layout.size as usize, &args, span);
        buf
    }

    fn scalar_layout(ty: ScalarTy) -> Layout {
        let size = ty.machine_ty().size() as u64;
        Layout { size, align: size }
    }

    // A scalar `val` of type `ty` in a fresh buffer, for a generic call.
    fn scalar_buf(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let buf = self.atomic_buf(items, Self::scalar_layout(ty), span);
        if let Value::F80Const(x) = val {
            // GCC at -O2 passes a constant long double to libatomic as a
            // significand word and a zero-extended sign/exponent word.
            self.store_ptr_raw(items, buf, Value::Const(x.mant as i64), Type::I64, span);
            let high = self.offset_addr(items, buf, 8, span);
            self.store_ptr_raw(
                items,
                high,
                Value::Const(i64::from(x.sign_exp)),
                Type::I64,
                span,
            );
        } else {
            self.store_ptr_raw(items, buf, val, ty.machine_ty(), span);
        }
        buf
    }

    #[allow(clippy::too_many_arguments)]
    fn atomic_xchg_raw(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        val: Value,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
        span: &Span,
    ) -> Value {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::AtomicXchg { dst, addr, val, ty, signed, order },
            span,
        );
        Value::Temp(dst)
    }

    fn atomic_load_scalar(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        ty: ScalarTy,
        order: AtomicOrder,
        span: &Span,
    ) -> Value {
        if !lock_free_size(ty.machine_ty().size()) {
            let buf = self.generic_load(items, addr, Self::scalar_layout(ty), order, span);
            return self.load_ptr_raw(items, buf, ty.machine_ty(), span);
        }
        let int_ty = if ty.is_float() {
            int_ty_for_size(ty.machine_ty().size())
        } else {
            ty.machine_ty()
        };
        let signed = !ty.is_float() && ty.is_signed();
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::AtomicLoad { dst, addr, ty: int_ty, signed, order },
            span,
        );
        self.bits_to_scalar(items, Value::Temp(dst), ty, span)
    }

    fn atomic_store_scalar(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        val: Value,
        ty: ScalarTy,
        order: AtomicOrder,
        span: &Span,
    ) {
        let size = ty.machine_ty().size();
        if !lock_free_size(size) {
            let buf = self.scalar_buf(items, val, ty, span);
            let args = [addr, buf, atomic_order_arg(order)];
            self.libatomic_call(items, LibAtomicFn::Store, size, &args, span);
            return;
        }
        let int_ty = if ty.is_float() {
            int_ty_for_size(ty.machine_ty().size())
        } else {
            ty.machine_ty()
        };
        let bits = self.scalar_to_bits(items, val, ty, span);
        self.emit(
            items,
            InstKind::AtomicStore { addr, val: bits, ty: int_ty, order },
            span,
        );
    }

    fn apply_update_op(
        &mut self,
        items: &mut Vec<Item>,
        cur: Value,
        operand: Value,
        op: &UpdateOp,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        match op {
            UpdateOp::Int { op, comp_ty, rhs } => {
                let comp_scalar = ScalarTy::Int(*comp_ty);
                let cur_c = self.apply_conv(items, cur, ty, ty.conversion(comp_scalar), span);
                let rhs_val = if matches!(op, IBinOp::Shl | IBinOp::AShr | IBinOp::LShr)
                    && rhs.ty().machine_ty() == Type::I128
                {
                    self.apply_conv(items, operand, rhs.ty(), Conv::Trunc64(None), span)
                } else {
                    operand
                };
                let res = self.emit_int_bin(items, *op, cur_c, rhs_val, comp_scalar, span);
                self.apply_conv(items, res, comp_scalar, comp_scalar.conversion(ty), span)
            }
            UpdateOp::PtrStep { dir, elem_size, index } => {
                let idx = if index.ty().machine_ty() == Type::I128 {
                    self.trunc_from_128(items, operand, span)
                } else {
                    operand
                };
                self.emit_ptr_step(items, cur, idx, *dir, *elem_size, span)
            }
            UpdateOp::Float { op, comp_ty, .. } => {
                let cur_c = self.convert(items, cur, ty, *comp_ty, span);
                let res = self.emit_float_bin(items, *op, cur_c, operand, *comp_ty, span);
                self.convert(items, res, *comp_ty, ty, span)
            }
            UpdateOp::Complex { .. } => unreachable!("`lower_update` computes complex updates"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_atomic_rmw(
        &mut self,
        items: &mut Vec<Item>,
        ptr: &ValExpr,
        op: AtomicFetchOp,
        val: &ValExpr,
        ty: ScalarTy,
        scale: i64,
        fetch_first: bool,
        order: AtomicOrder,
        span: &Span,
    ) -> Value {
        let addr = self.val(items, ptr);
        let raw_v = self.val(items, val);
        let v = self.scale_index(items, raw_v, scale, span);
        let mty = ty.machine_ty();
        if !lock_free_size(mty.size()) {
            return self.generic_atomic_rmw(items, addr, v, op, ty, fetch_first, order, span);
        }
        let signed = ty.is_signed();
        if op != AtomicFetchOp::Nand && ty != ScalarTy::Int(IntTy::Bool) {
            let (rmw_op, ibin) = match op {
                AtomicFetchOp::Add => (AtomicRmwOp::Add, IBinOp::Add),
                AtomicFetchOp::Sub => (AtomicRmwOp::Sub, IBinOp::Sub),
                AtomicFetchOp::And => (AtomicRmwOp::And, IBinOp::And),
                AtomicFetchOp::Or => (AtomicRmwOp::Or, IBinOp::Or),
                AtomicFetchOp::Xor => (AtomicRmwOp::Xor, IBinOp::Xor),
                AtomicFetchOp::Nand => unreachable!(),
            };
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::AtomicRmw {
                    dst: Some(dst),
                    op: rmw_op,
                    addr,
                    val: v,
                    ty: mty,
                    signed,
                    order,
                },
                span,
            );
            let old = Value::Temp(dst);
            return if fetch_first {
                old
            } else {
                self.emit_int_bin(items, ibin, old, v, ty, span)
            };
        }
        // CAS loop for `nand` and `_Bool` fetch ops.
        let addr_slot = self.new_local(Type::Ptr, false);
        let val_slot = self.new_local(mty, false);
        let exp_slot = self.new_local(mty, false);
        let res_slot = self.new_local(mty, false);
        self.store(items, addr_slot, addr, Type::Ptr, span);
        self.store(items, val_slot, v, mty, span);
        let init_exp = self.new_temp();
        self.emit(
            items,
            InstKind::AtomicLoad {
                dst: init_exp,
                addr,
                ty: mty,
                signed,
                order: AtomicOrder::Relaxed,
            },
            span,
        );
        self.store(items, exp_slot, Value::Temp(init_exp), mty, span);
        let loop_id = self.new_region_id();
        let mut body = Vec::new();
        let l_addr = Value::Temp(self.load(&mut body, addr_slot, ScalarTy::Ptr, span));
        let l_val = Value::Temp(self.load(&mut body, val_slot, ty, span));
        let exp = Value::Temp(self.load(&mut body, exp_slot, ty, span));
        let raw_next = match op {
            AtomicFetchOp::Add => self.emit_int_bin(&mut body, IBinOp::Add, exp, l_val, ty, span),
            AtomicFetchOp::Sub => self.emit_int_bin(&mut body, IBinOp::Sub, exp, l_val, ty, span),
            AtomicFetchOp::And => self.emit_int_bin(&mut body, IBinOp::And, exp, l_val, ty, span),
            AtomicFetchOp::Or => self.emit_int_bin(&mut body, IBinOp::Or, exp, l_val, ty, span),
            AtomicFetchOp::Xor => self.emit_int_bin(&mut body, IBinOp::Xor, exp, l_val, ty, span),
            AtomicFetchOp::Nand => {
                let a = self.emit_int_bin(&mut body, IBinOp::And, exp, l_val, ty, span);
                self.emit_int_bin(&mut body, IBinOp::Xor, a, Value::Const(-1), ty, span)
            }
        };
        let next = if ty == ScalarTy::Int(IntTy::Bool) {
            self.apply_conv(&mut body, raw_next, ty, Conv::Test, span)
        } else {
            raw_next
        };
        let obs = self.new_temp();
        self.emit(
            &mut body,
            InstKind::AtomicCmpXchg {
                dst: obs,
                addr: l_addr,
                expected: exp,
                desired: next,
                ty: mty,
                signed,
                success: order,
                failure: AtomicOrder::Relaxed,
            },
            span,
        );
        let ok = self.new_temp();
        self.emit(
            &mut body,
            InstKind::ICmp {
                dst: ok,
                pred: IPred::Eq,
                lhs: Value::Temp(obs),
                rhs: exp,
                ty: mty,
            },
            span,
        );
        let mut then_items = Vec::new();
        let out_val = if fetch_first { exp } else { next };
        self.store(&mut then_items, res_slot, out_val, mty, span);
        then_items.push(Item::Break(loop_id));
        let mut els_items = Vec::new();
        self.store(&mut els_items, exp_slot, Value::Temp(obs), mty, span);
        let if_id = self.new_region_id();
        body.push(Item::Region(Region {
            id: if_id,
            kind: RegionKind::If { cond: Value::Temp(ok), then: then_items, els: els_items },
            span: span.clone(),
        }));
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body },
            span: span.clone(),
        }));
        Value::Temp(self.load(items, res_slot, ty, span))
    }

    // SeqCst atomic compound assignment / inc / dec (C17 6.5.16.2p3, 6.5.2.4p2):
    // uses `AtomicRmw` for add/sub/and/or/xor on non-bool integers and pointers,
    // and a `lock cmpxchg` CAS loop for everything else (including floats & bool).
    fn lower_atomic_update(
        &mut self,
        items: &mut Vec<Item>,
        lhs: &Place,
        op: &UpdateOp,
        yield_val: UpdateYield,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let operand = match op {
            UpdateOp::Int { rhs, .. } | UpdateOp::Float { rhs, .. } => self.val(items, rhs),
            UpdateOp::PtrStep { index, .. } => self.val(items, index),
            // a complex rhs: the real part of the complex result converts
            // back, as `lower_update` has it
            UpdateOp::Complex { op, comp, rhs } => {
                let (c, d) = self.complex_value(items, rhs, *comp);
                let place = self.place(items, lhs, span);
                let addr = self.place_addr(items, &place, span);
                let saved = [c, d.expect("a complex value")];
                let (op, comp) = (*op, *comp);
                let mty = ty.machine_ty();
                let step = |this: &mut Self, body: &mut Vec<Item>, exp, des, rhs: &[Value]| {
                    let cur = this.load_ptr_typed(body, exp, ty, span);
                    let cur = (this.convert(body, cur, ty, comp, span), None);
                    let r = (rhs[0], Some(rhs[1]));
                    let (re, _) = this.complex_arith(body, op, comp, cur, r, span);
                    let next = this.convert(body, re, comp, ty, span);
                    this.store_ptr_raw(body, des, next, mty, span);
                };
                let layout = Self::scalar_layout(ty);
                let (exp, des) =
                    self.atomic_buf_update(items, addr, layout, &saved, comp, step, span);
                let from = match yield_val {
                    UpdateYield::Old => exp,
                    UpdateYield::New => des,
                };
                return self.load_ptr_typed(items, from, ty, span);
            }
        };
        let place = self.place(items, lhs, span);
        let addr = self.place_addr(items, &place, span);
        // Direct RMW fast path for lock-free integer add/sub/and/or/xor
        // (excluding `_Bool`) and pointer `+=`/`-=`/`++`/`--`. A bit-precise
        // type narrower than its container adds and subtracts in the CAS
        // loop, which wraps the sum to its width.
        let partial = matches!(ty, ScalarTy::Int(i @ IntTy::BitPrecise { width, .. })
            if u32::from(width) != i.bits());
        if !ty.is_float()
            && ty != ScalarTy::Int(IntTy::Bool)
            && lock_free_size(ty.machine_ty().size())
        {
            let direct = match op {
                UpdateOp::Int { op: ibin, .. } => match ibin {
                    IBinOp::Add if !partial => Some((AtomicRmwOp::Add, operand)),
                    IBinOp::Sub if !partial => Some((AtomicRmwOp::Sub, operand)),
                    IBinOp::And => Some((AtomicRmwOp::And, operand)),
                    IBinOp::Or => Some((AtomicRmwOp::Or, operand)),
                    IBinOp::Xor => Some((AtomicRmwOp::Xor, operand)),
                    _ => None,
                },
                UpdateOp::PtrStep { dir, elem_size, index } => {
                    let idx = if index.ty().machine_ty() == Type::I128 {
                        self.trunc_from_128(items, operand, span)
                    } else {
                        operand
                    };
                    let delta = self.scale_index(items, idx, *elem_size, span);
                    let rmw = match dir {
                        PtrStepDir::Add => AtomicRmwOp::Add,
                        PtrStepDir::Sub => AtomicRmwOp::Sub,
                    };
                    Some((rmw, delta))
                }
                UpdateOp::Float { .. } | UpdateOp::Complex { .. } => None,
            };
            if let Some((rmw_op, val)) = direct {
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::AtomicRmw {
                        dst: Some(dst),
                        op: rmw_op,
                        addr,
                        val,
                        ty: ty.machine_ty(),
                        signed: ty.is_signed(),
                        order: AtomicOrder::SeqCst,
                    },
                    span,
                );
                let old = Value::Temp(dst);
                return match yield_val {
                    UpdateYield::Old => old,
                    UpdateYield::New => self.apply_update_op(items, old, operand, op, ty, span),
                };
            }
        }
        // General CAS loop: store loop-invariant values in unaddressed locals so
        // no temp crosses the loop back-edge (`mem2reg` promotes them to SSA).
        let op_ty = match op {
            UpdateOp::Int { rhs, .. } | UpdateOp::Float { rhs, .. } => rhs.ty(),
            UpdateOp::PtrStep { index, .. } => index.ty(),
            UpdateOp::Complex { .. } => unreachable!("a complex update returned above"),
        };
        if !lock_free_size(ty.machine_ty().size()) {
            return self
                .generic_atomic_update(items, addr, operand, op_ty, op, yield_val, ty, span);
        }
        let int_ty = if ty.is_float() {
            int_ty_for_size(ty.machine_ty().size())
        } else {
            ty.machine_ty()
        };
        let int_scalar = if ty.is_float() {
            ScalarTy::Int(if int_ty == Type::I32 {
                IntTy::UInt
            } else {
                IntTy::ULongLong
            })
        } else {
            ty
        };
        let signed = !ty.is_float() && ty.is_signed();

        let addr_slot = self.new_local(Type::Ptr, false);
        let op_slot = self.new_local(op_ty.machine_ty(), false);
        let exp_slot = self.new_local(int_ty, false);
        let res_slot = self.new_local(ty.machine_ty(), false);
        self.store(items, addr_slot, addr, Type::Ptr, span);
        self.store(items, op_slot, operand, op_ty.machine_ty(), span);
        let init_exp = self.new_temp();
        self.emit(
            items,
            InstKind::AtomicLoad {
                dst: init_exp,
                addr,
                ty: int_ty,
                signed,
                order: AtomicOrder::Relaxed,
            },
            span,
        );
        self.store(items, exp_slot, Value::Temp(init_exp), int_ty, span);
        let env = matches!(op, UpdateOp::Float { .. }).then(|| self.hold_atomic_fenv(items, span));

        let loop_id = self.new_region_id();
        let mut body = Vec::new();
        let l_addr = Value::Temp(self.load(&mut body, addr_slot, ScalarTy::Ptr, span));
        let l_op = Value::Temp(self.load(&mut body, op_slot, op_ty, span));
        let exp = Value::Temp(self.load(&mut body, exp_slot, int_scalar, span));
        let cur = self.bits_to_scalar(&mut body, exp, ty, span);
        let next = self.apply_update_op(&mut body, cur, l_op, op, ty, span);
        let next_bits = self.scalar_to_bits(&mut body, next, ty, span);
        let obs = self.new_temp();
        self.emit(
            &mut body,
            InstKind::AtomicCmpXchg {
                dst: obs,
                addr: l_addr,
                expected: exp,
                desired: next_bits,
                ty: int_ty,
                signed,
                success: AtomicOrder::SeqCst,
                failure: AtomicOrder::Relaxed,
            },
            span,
        );
        let ok = self.new_temp();
        self.emit(
            &mut body,
            InstKind::ICmp {
                dst: ok,
                pred: IPred::Eq,
                lhs: Value::Temp(obs),
                rhs: exp,
                ty: int_ty,
            },
            span,
        );
        let mut then_items = Vec::new();
        let out_val = match yield_val {
            UpdateYield::Old => cur,
            UpdateYield::New => next,
        };
        self.store(&mut then_items, res_slot, out_val, ty.machine_ty(), span);
        then_items.push(Item::Break(loop_id));
        let mut els_items = Vec::new();
        self.store(&mut els_items, exp_slot, Value::Temp(obs), int_ty, span);
        if let Some(env) = env {
            self.atomic_fenv(&mut els_items, AtomicFenv::Clear, env, span);
        }
        let if_id = self.new_region_id();
        body.push(Item::Region(Region {
            id: if_id,
            kind: RegionKind::If { cond: Value::Temp(ok), then: then_items, els: els_items },
            span: span.clone(),
        }));
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body },
            span: span.clone(),
        }));
        if let Some(env) = env {
            self.atomic_fenv(items, AtomicFenv::Update, env, span);
        }
        Value::Temp(self.load(items, res_slot, ty, span))
    }

    // `lower_atomic_update`'s CAS loop on an object libatomic accesses
    // (`_Atomic long double`). The expected value lives in a buffer that a
    // failed compare-exchange refreshes; the comparison is bytewise, so the
    // buffer's padding is always the object's own.
    #[allow(clippy::too_many_arguments)]
    fn generic_atomic_update(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        operand: Value,
        op_ty: ScalarTy,
        op: &UpdateOp,
        yield_val: UpdateYield,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let layout = Self::scalar_layout(ty);
        let size = layout.size as usize;
        let mty = ty.machine_ty();
        let addr_slot = self.new_local(Type::Ptr, false);
        let op_slot = self.new_local(op_ty.machine_ty(), false);
        let res_slot = self.new_local(mty, false);
        let exp_slot = self.new_local(agg_storage_ty(layout), false);
        let des_slot = self.new_local(agg_storage_ty(layout), false);
        self.store(items, addr_slot, addr, Type::Ptr, span);
        self.store(items, op_slot, operand, op_ty.machine_ty(), span);
        let exp = self.place_addr(items, &HirPlace::Slot(exp_slot), span);
        let seq = atomic_order_arg(AtomicOrder::SeqCst);
        self.libatomic_call(items, LibAtomicFn::Load, size, &[addr, exp, seq], span);
        let env = matches!(op, UpdateOp::Float { .. }).then(|| self.hold_atomic_fenv(items, span));

        let loop_id = self.new_region_id();
        let mut body = Vec::new();
        let l_addr = Value::Temp(self.load(&mut body, addr_slot, ScalarTy::Ptr, span));
        let l_op = Value::Temp(self.load(&mut body, op_slot, op_ty, span));
        let exp = self.place_addr(&mut body, &HirPlace::Slot(exp_slot), span);
        let des = self.place_addr(&mut body, &HirPlace::Slot(des_slot), span);
        let cur = self.load_ptr_raw(&mut body, exp, mty, span);
        let next = self.apply_update_op(&mut body, cur, l_op, op, ty, span);
        self.store_ptr_raw(&mut body, des, next, mty, span);
        let args = [l_addr, exp, des, seq, seq];
        let ok = self
            .libatomic_call(&mut body, LibAtomicFn::CompareExchange, size, &args, span)
            .expect("bool result");
        let mut then_items = Vec::new();
        let out_val = match yield_val {
            UpdateYield::Old => cur,
            UpdateYield::New => next,
        };
        self.store(&mut then_items, res_slot, out_val, mty, span);
        then_items.push(Item::Break(loop_id));
        let mut els_items = Vec::new();
        if let Some(env) = env {
            self.atomic_fenv(&mut els_items, AtomicFenv::Clear, env, span);
        }
        let if_id = self.new_region_id();
        body.push(Item::Region(Region {
            id: if_id,
            kind: RegionKind::If { cond: ok, then: then_items, els: els_items },
            span: span.clone(),
        }));
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body },
            span: span.clone(),
        }));
        if let Some(env) = env {
            self.atomic_fenv(items, AtomicFenv::Update, env, span);
        }
        Value::Temp(self.load(items, res_slot, ty, span))
    }

    #[allow(clippy::too_many_arguments)]
    fn generic_atomic_rmw(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        v: Value,
        op: AtomicFetchOp,
        ty: ScalarTy,
        fetch_first: bool,
        order: AtomicOrder,
        span: &Span,
    ) -> Value {
        let layout = Self::scalar_layout(ty);
        let size = layout.size as usize;
        let mty = ty.machine_ty();
        let addr_slot = self.new_local(Type::Ptr, false);
        let val_slot = self.new_local(mty, false);
        let res_slot = self.new_local(mty, false);
        let exp_slot = self.new_local(agg_storage_ty(layout), false);
        let des_slot = self.new_local(agg_storage_ty(layout), false);
        self.store(items, addr_slot, addr, Type::Ptr, span);
        self.store(items, val_slot, v, mty, span);
        let exp = self.place_addr(items, &HirPlace::Slot(exp_slot), span);
        let relaxed = atomic_order_arg(AtomicOrder::Relaxed);
        self.libatomic_call(items, LibAtomicFn::Load, size, &[addr, exp, relaxed], span);

        let loop_id = self.new_region_id();
        let mut body = Vec::new();
        let l_addr = Value::Temp(self.load(&mut body, addr_slot, ScalarTy::Ptr, span));
        let l_val = Value::Temp(self.load(&mut body, val_slot, ty, span));
        let exp = self.place_addr(&mut body, &HirPlace::Slot(exp_slot), span);
        let des = self.place_addr(&mut body, &HirPlace::Slot(des_slot), span);
        let cur = self.load_ptr_raw(&mut body, exp, mty, span);
        let next = match op {
            AtomicFetchOp::Add => self.emit_int_bin(&mut body, IBinOp::Add, cur, l_val, ty, span),
            AtomicFetchOp::Sub => self.emit_int_bin(&mut body, IBinOp::Sub, cur, l_val, ty, span),
            AtomicFetchOp::And => self.emit_int_bin(&mut body, IBinOp::And, cur, l_val, ty, span),
            AtomicFetchOp::Or => self.emit_int_bin(&mut body, IBinOp::Or, cur, l_val, ty, span),
            AtomicFetchOp::Xor => self.emit_int_bin(&mut body, IBinOp::Xor, cur, l_val, ty, span),
            AtomicFetchOp::Nand => {
                let a = self.emit_int_bin(&mut body, IBinOp::And, cur, l_val, ty, span);
                let all_ones = if mty == Type::I128 {
                    Value::I128Const(-1)
                } else {
                    Value::Const(-1)
                };
                self.emit_int_bin(&mut body, IBinOp::Xor, a, all_ones, ty, span)
            }
        };
        self.store_ptr_raw(&mut body, des, next, mty, span);
        let args = [l_addr, exp, des, atomic_order_arg(order), relaxed];
        let ok = self
            .libatomic_call(&mut body, LibAtomicFn::CompareExchange, size, &args, span)
            .expect("bool result");
        let mut then_items = Vec::new();
        let out_val = if fetch_first { cur } else { next };
        self.store(&mut then_items, res_slot, out_val, mty, span);
        then_items.push(Item::Break(loop_id));
        let if_id = self.new_region_id();
        body.push(Item::Region(Region {
            id: if_id,
            kind: RegionKind::If { cond: ok, then: then_items, els: Vec::new() },
            span: span.clone(),
        }));
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body },
            span: span.clone(),
        }));
        Value::Temp(self.load(items, res_slot, ty, span))
    }

    // A SeqCst update of the `layout`-sized atomic object at `addr` that
    // computes on whole values in buffers (a complex object, or a real one
    // with a complex right operand): a compare-exchange loop on the
    // object's bytes, inline for a lock-free size and through libatomic
    // otherwise. The right operand's values `saved` (of type `saved_ty`)
    // stay in locals across the loop; `step` reads the expected value at
    // `exp` and writes the new one to `des`. Yields both buffers'
    // addresses: once the exchange succeeds, the old value and the new.
    #[allow(clippy::too_many_arguments)]
    fn atomic_buf_update(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        layout: Layout,
        saved: &[Value],
        saved_ty: ScalarTy,
        step: impl FnOnce(&mut Self, &mut Vec<Item>, Value, Value, &[Value]),
        span: &Span,
    ) -> (Value, Value) {
        let size = layout.size as usize;
        let lock_free = lock_free_size(size);
        let buf = match lock_free {
            true => Layout { size: layout.size, align: layout.size },
            false => layout,
        };
        let addr_slot = self.new_local(Type::Ptr, false);
        self.store(items, addr_slot, addr, Type::Ptr, span);
        let mty = saved_ty.machine_ty();
        let saved_slots: Vec<_> = saved
            .iter()
            .map(|&v| {
                let slot = self.new_local(mty, false);
                self.store(items, slot, v, mty, span);
                slot
            })
            .collect();
        let exp_slot = self.new_local(agg_storage_ty(buf), false);
        let des_slot = self.new_local(agg_storage_ty(buf), false);
        let exp = self.place_addr(items, &HirPlace::Slot(exp_slot), span);
        let seq = atomic_order_arg(AtomicOrder::SeqCst);
        let int_ty = lock_free.then(|| int_ty_for_size(size));
        match int_ty {
            Some(int_ty) => {
                let bits = self.new_temp();
                self.emit(
                    items,
                    InstKind::AtomicLoad {
                        dst: bits,
                        addr,
                        ty: int_ty,
                        signed: false,
                        order: AtomicOrder::Relaxed,
                    },
                    span,
                );
                self.store_ptr_raw(items, exp, Value::Temp(bits), int_ty, span);
            }
            None => {
                self.libatomic_call(items, LibAtomicFn::Load, size, &[addr, exp, seq], span);
            }
        }
        let env = saved_ty
            .is_float()
            .then(|| self.hold_atomic_fenv(items, span));

        let loop_id = self.new_region_id();
        let mut body = Vec::new();
        let l_addr = Value::Temp(self.load(&mut body, addr_slot, ScalarTy::Ptr, span));
        let l_saved: Vec<_> = saved_slots
            .iter()
            .map(|&slot| Value::Temp(self.load(&mut body, slot, saved_ty, span)))
            .collect();
        let exp = self.place_addr(&mut body, &HirPlace::Slot(exp_slot), span);
        let des = self.place_addr(&mut body, &HirPlace::Slot(des_slot), span);
        step(self, &mut body, exp, des, &l_saved);
        let mut els_items = Vec::new();
        let ok = match int_ty {
            Some(int_ty) => {
                let e = self.load_ptr_raw(&mut body, exp, int_ty, span);
                let d = self.load_ptr_raw(&mut body, des, int_ty, span);
                let obs = self.new_temp();
                self.emit(
                    &mut body,
                    InstKind::AtomicCmpXchg {
                        dst: obs,
                        addr: l_addr,
                        expected: e,
                        desired: d,
                        ty: int_ty,
                        signed: false,
                        success: AtomicOrder::SeqCst,
                        failure: AtomicOrder::Relaxed,
                    },
                    span,
                );
                let ok = self.new_temp();
                self.emit(
                    &mut body,
                    InstKind::ICmp {
                        dst: ok,
                        pred: IPred::Eq,
                        lhs: Value::Temp(obs),
                        rhs: e,
                        ty: int_ty,
                    },
                    span,
                );
                self.store_ptr_raw(&mut els_items, exp, Value::Temp(obs), int_ty, span);
                Value::Temp(ok)
            }
            // libatomic refreshes the expected buffer on failure
            None => {
                let args = [l_addr, exp, des, seq, seq];
                let f = LibAtomicFn::CompareExchange;
                self.libatomic_call(&mut body, f, size, &args, span)
                    .expect("bool result")
            }
        };
        if let Some(env) = env {
            self.atomic_fenv(&mut els_items, AtomicFenv::Clear, env, span);
        }
        let if_id = self.new_region_id();
        body.push(Item::Region(Region {
            id: if_id,
            kind: RegionKind::If { cond: ok, then: vec![Item::Break(loop_id)], els: els_items },
            span: span.clone(),
        }));
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body },
            span: span.clone(),
        }));
        if let Some(env) = env {
            self.atomic_fenv(items, AtomicFenv::Update, env, span);
        }
        let exp = self.place_addr(items, &HirPlace::Slot(exp_slot), span);
        let des = self.place_addr(items, &HirPlace::Slot(des_slot), span);
        (exp, des)
    }

    // the scalar of type `ty` at `addr`, extended as its type is
    fn load_ptr_typed(
        &mut self,
        items: &mut Vec<Item>,
        addr: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let dst = self.new_temp();
        let signed = ty.is_signed();
        let kind = InstKind::LoadPtr { dst, addr, ty: ty.machine_ty(), signed, volatile: false };
        self.emit(items, kind, span);
        Value::Temp(dst)
    }

    fn lower_cond(
        &mut self,
        items: &mut Vec<Item>,
        cond: &ValExpr,
        then: &ValExpr,
        els: &ValExpr,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let mty = ty.machine_ty();
        let join = self.new_local(mty, false);
        let c = self.cond_val(items, cond);

        let mut then_items = Vec::new();
        let t = self.val(&mut then_items, then);
        self.store(&mut then_items, join, t, mty, span);

        let mut els_items = Vec::new();
        let v = self.val(&mut els_items, els);
        self.store(&mut els_items, join, v, mty, span);

        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond: c, then: then_items, els: els_items },
            span: span.clone(),
        }));
        Value::Temp(self.load(items, join, ty, span))
    }
}

/// Storage type of a local array: its layout, except the SysV psABI (§3.1.2)
/// gives a local or global array of 16+ bytes at least 16-byte alignment.
fn array_storage_ty(layout: Layout) -> Type {
    let size = layout.size as usize;
    let align = layout.align as usize;
    let align = if size >= 16 { align.max(16) } else { align };
    Type::Agg { size, align }
}

/// Storage type of a structure or union object: exactly its layout.
fn agg_storage_ty(layout: Layout) -> Type {
    Type::Agg { size: layout.size as usize, align: layout.align as usize }
}

fn int_ty_for_size(size: usize) -> Type {
    match size {
        1 => Type::I8,
        2 => Type::I16,
        4 => Type::I32,
        8 => Type::I64,
        other => unreachable!("unsupported lock-free atomic size {other}"),
    }
}
