//! Elaboration: HIR → the BB-form IR. Purely mechanical (hir_design.org §8.5):
//! regions become blocks, `Break` becomes a branch to the target region's exit
//! block, the canonical `loop` becomes a header block plus back edge, and a
//! `switch` region's `Case`/`Default` markers become a `Switch` terminator. All
//! desugaring already happened at hir-gen; elaborating verified HIR cannot
//! fail, so this stage is infallible — malformed input is a compiler bug the
//! HIR/IR verifiers catch on either side.

use std::collections::HashMap;

use super::types::*;
use crate::hir;

pub fn lower(prog: hir::Program) -> Program {
    let funcs = prog.funcs.iter().map(|f| {
        let mut f = function(f);
        let mut cut = false;
        for block in &mut f.blocks {
            let stop = block.insts.iter().position(|inst| matches!(&inst.kind,
                InstKind::Call { callee: Callee::Direct(id, _), .. } if prog.decls[*id].emission.noreturn));
            if let Some(stop) = stop {
                block.insts.truncate(stop + 1);
                block.term = Terminator::Unreachable;
                cut = true;
            }
        }
        if cut {
            super::analysis::remove_unreachable(&mut f);
        }
        f
    }).collect();
    Program {
        decls: prog.decls,
        globals: prog.globals,
        funcs,
        file_asm: prog.file_asm,
    }
}

fn function(func: &hir::Function) -> Function {
    // Entry block. Its terminator defaults to `ret void`, which an explicit
    // `Ret` item overwrites; `main`'s implicit `ret 0` is already explicit in
    // the HIR (hir-gen), so no special case survives to this stage.
    let entry = Block {
        id: BlockId(0),
        params: Vec::new(),
        insts: Vec::new(),
        term: Terminator::Ret(None),
    };
    let mut e = Elab {
        blocks: vec![entry],
        current: 0,
        terminated: false,
        exits: HashMap::new(),
        labels: HashMap::new(),
        switches: Vec::new(),
    };
    // A label may be a forward `goto` target, so give every one a block first.
    e.collect_labels(&func.body);
    e.region(&func.body);

    let label_blocks = func
        .addr_taken_labels
        .iter()
        .map(|&l| (l, e.labels[&l]))
        .collect();
    Function {
        id: func.id,
        slots: func
            .locals
            .iter()
            .map(|l| Slot { ty: l.ty, volatile: l.volatile })
            .collect(),
        blocks: e.blocks,
        label_blocks,
        span: func.body.span.clone(),
    }
}

// A switch region's dispatch table, gathered from its `Case`/`Default`
// markers (at any nesting depth) while its body is on the walk stack.
struct SwitchFrame {
    scrut: Value,
    ty: Type,
    signed: bool,
    cases: Vec<(i128, i128, BlockId)>,
    default: Option<BlockId>,
}

struct Elab {
    blocks: Vec<Block>,
    // Index into `blocks` of the block instructions currently append to.
    current: usize,
    // Whether the current block already has a terminator, so unreachable
    // items are elaborated into dead blocks rather than dropped (they can
    // still contain jump targets).
    terminated: bool,
    // Region id → its exit block, created lazily by the first `Break` to it:
    // a region nothing breaks out of adds no block.
    exits: HashMap<hir::RegionId, BlockId>,
    labels: HashMap<hir::LabelId, BlockId>,
    // enclosing switch frames, innermost last
    switches: Vec<SwitchFrame>,
}

impl Elab {
    /// Append a fresh, open block (default `ret void` terminator) and return its id.
    fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.blocks.len() as u32);
        self.blocks.push(Block {
            id,
            params: Vec::new(),
            insts: Vec::new(),
            term: Terminator::Ret(None),
        });
        id
    }

    /// Make `bb` the block that subsequent instructions append to.
    fn switch_to(&mut self, bb: BlockId) {
        self.current = bb.0 as usize;
        self.terminated = false;
    }

    /// Set the current block's terminator and mark it closed.
    fn set_term(&mut self, term: Terminator) {
        self.blocks[self.current].term = term;
        self.terminated = true;
    }

    /// The exit block of a region, created on first demand.
    fn exit_for(&mut self, id: hir::RegionId) -> BlockId {
        if let Some(&bb) = self.exits.get(&id) {
            return bb;
        }
        let bb = self.new_block();
        self.exits.insert(id, bb);
        bb
    }

    /// Pre-create a block for every label in the region tree.
    fn collect_labels(&mut self, region: &hir::Region) {
        let (body, arms): (&[hir::Item], &[&[hir::Item]]) = match &region.kind {
            hir::RegionKind::Block { body }
            | hir::RegionKind::Loop { body }
            | hir::RegionKind::Switch { body, .. } => (body, &[]),
            hir::RegionKind::If { then, els, .. } => (&[], &[then, els]),
        };
        for item in body.iter().chain(arms.iter().flat_map(|a| a.iter())) {
            match item {
                hir::Item::Label(l) => {
                    let bb = self.new_block();
                    self.labels.insert(*l, bb);
                }
                hir::Item::Region(r) => self.collect_labels(r),
                _ => {}
            }
        }
    }

    fn region(&mut self, region: &hir::Region) {
        match &region.kind {
            hir::RegionKind::Block { body } => {
                self.items(body);
                self.end_region(region.id);
            }
            hir::RegionKind::Loop { body } => {
                // The canonical loop: one header the back edge re-enters. Its
                // exit test is an `If { els: [Break] }` inside the body.
                let header = self.new_block();
                if !self.terminated {
                    self.set_term(Terminator::br(header));
                }
                self.switch_to(header);
                self.items(body);
                if !self.terminated {
                    self.set_term(Terminator::br(header)); // the back edge
                }
                self.end_region(region.id);
            }
            hir::RegionKind::If { cond, then, els } => {
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let cont_bb = self.new_block();
                self.set_term(Terminator::cond_br(value(cond), then_bb, else_bb));

                self.switch_to(then_bb);
                self.items(then);
                if !self.terminated {
                    self.set_term(Terminator::br(cont_bb));
                }

                self.switch_to(else_bb);
                self.items(els);
                if !self.terminated {
                    self.set_term(Terminator::br(cont_bb));
                }

                self.switch_to(cont_bb);
            }
            hir::RegionKind::Switch { ty, signed, scrut, body } => {
                // The markers in the body register themselves in the frame as
                // they are reached; the `Switch` terminator is built afterwards
                // from the frame. Items before the first marker are unreachable
                // but still elaborated — into `body_entry`, which nothing
                // branches to.
                let dispatch_bb = self.new_block();
                let exit_bb = self.exit_for(region.id); // `Break`'s target
                let body_entry = self.new_block();
                self.set_term(Terminator::br(dispatch_bb));

                self.switch_to(body_entry);
                self.switches.push(SwitchFrame {
                    scrut: value(scrut),
                    ty: *ty,
                    signed: *signed,
                    cases: Vec::new(),
                    default: None,
                });
                self.items(body);
                if !self.terminated {
                    self.set_term(Terminator::br(exit_bb)); // fall off the end
                }
                let frame = self.switches.pop().unwrap();

                // The dispatch block's terminator: an abstract switch, or a
                // plain branch to the default (or the exit) when the switch
                // has no cases at all. The backend chooses the strategy.
                self.switch_to(dispatch_bb);
                let default = frame.default.unwrap_or(exit_bb);
                if frame.cases.is_empty() {
                    self.set_term(Terminator::br(default));
                } else {
                    self.set_term(Terminator::Switch {
                        scrut: frame.scrut,
                        ty: frame.ty,
                        signed: frame.signed,
                        cases: frame
                            .cases
                            .into_iter()
                            .map(|(lo, hi, target)| (lo, hi, BlockCall::new(target)))
                            .collect(),
                        default: BlockCall::new(default),
                    });
                }

                self.switch_to(exit_bb);
            }
        }
    }

    /// Close out a `Block`/`Loop` region: if anything broke out of it, route
    /// the fallthrough into its exit block and continue there; otherwise
    /// control just keeps flowing in the current block.
    fn end_region(&mut self, id: hir::RegionId) {
        if let Some(&exit) = self.exits.get(&id) {
            if !self.terminated {
                self.set_term(Terminator::br(exit));
            }
            self.switch_to(exit);
        }
    }

    fn items(&mut self, items: &[hir::Item]) {
        for item in items {
            // Labels and case/default markers are entered by non-fallthrough
            // edges, so they reopen a terminated stream themselves; anything
            // else after a terminator is unreachable — but may still contain a
            // jump target, so it is elaborated into a fresh dead block.
            let is_target = matches!(
                item,
                hir::Item::Label(_)
                    | hir::Item::Case { .. }
                    | hir::Item::CaseRange { .. }
                    | hir::Item::Default
            );
            if self.terminated && !is_target {
                let dead = self.new_block();
                self.switch_to(dead);
            }
            match item {
                hir::Item::Inst(inst) => self.inst(inst),
                hir::Item::Region(region) => self.region(region),
                hir::Item::Break(rid) => {
                    let exit = self.exit_for(*rid);
                    self.set_term(Terminator::br(exit));
                }
                hir::Item::Goto(l) => {
                    let target = self.labels[l];
                    self.set_term(Terminator::br(target));
                }
                hir::Item::IndirectGoto { target, targets } => {
                    let targets = targets
                        .iter()
                        .map(|l| BlockCall::new(self.labels[l]))
                        .collect();
                    self.set_term(Terminator::IndirectBr { target: value(target), targets });
                }
                hir::Item::AsmGoto { asm, args, targets, span } => {
                    let asm_bb = BlockId(self.current as u32);
                    let fallthrough = self.new_block();
                    let mut edge_targets = Vec::with_capacity(targets.len());
                    for (l, cleanup) in targets {
                        if cleanup.is_empty() {
                            edge_targets.push(BlockCall::new(self.labels[l]));
                        } else {
                            let tramp = self.new_block();
                            self.switch_to(tramp);
                            self.items(cleanup);
                            if !self.terminated {
                                self.set_term(Terminator::br(self.labels[l]));
                            }
                            edge_targets.push(BlockCall::new(tramp));
                        }
                    }
                    self.switch_to(asm_bb);
                    self.set_term(Terminator::AsmGoto {
                        asm: asm.clone(),
                        args: args.iter().map(value).collect(),
                        fallthrough: BlockCall::new(fallthrough),
                        targets: edge_targets,
                        span: span.clone(),
                    });
                    self.switch_to(fallthrough);
                }
                hir::Item::Label(l) => {
                    let bb = self.labels[l];
                    // the preceding code falls into the label unless it jumped
                    if !self.terminated {
                        self.set_term(Terminator::br(bb));
                    }
                    self.switch_to(bb);
                }
                hir::Item::Case { value } => {
                    let bb = self.new_block();
                    let frame = self
                        .switches
                        .last_mut()
                        .expect("the HIR verifier kept `case` inside a switch");
                    frame.cases.push((*value, *value, bb));
                    // fall through from the preceding code into this case
                    if !self.terminated {
                        self.set_term(Terminator::br(bb));
                    }
                    self.switch_to(bb);
                }
                hir::Item::CaseRange { lo, hi } => {
                    let bb = self.new_block();
                    let frame = self
                        .switches
                        .last_mut()
                        .expect("the HIR verifier kept `case` inside a switch");
                    frame.cases.push((*lo, *hi, bb));
                    if !self.terminated {
                        self.set_term(Terminator::br(bb));
                    }
                    self.switch_to(bb);
                }
                hir::Item::Default => {
                    let bb = self.new_block();
                    let frame = self
                        .switches
                        .last_mut()
                        .expect("the HIR verifier kept `default` inside a switch");
                    frame.default = Some(bb);
                    if !self.terminated {
                        self.set_term(Terminator::br(bb));
                    }
                    self.switch_to(bb);
                }
                hir::Item::Ret(v) => {
                    self.set_term(Terminator::Ret(v.as_ref().map(value)));
                }
            }
        }
    }

    // One HIR instruction is one IR instruction: temps are registers, locals
    // are stack slots. BB IR tracks volatility on slots. Per-access flags
    // are still confined to HIR.
    fn inst(&mut self, inst: &hir::Inst) {
        let kind = match &inst.kind {
            hir::InstKind::IBin { dst, op, lhs, rhs, ty, flags } => InstKind::IBin {
                dst: RegId(dst.0),
                op: *op,
                lhs: value(lhs),
                rhs: value(rhs),
                ty: *ty,
                flags: *flags,
            },
            hir::InstKind::ICmp { dst, pred, lhs, rhs, ty } => InstKind::ICmp {
                dst: RegId(dst.0),
                pred: *pred,
                lhs: value(lhs),
                rhs: value(rhs),
                ty: *ty,
            },
            hir::InstKind::FBin { dst, op, lhs, rhs, ty, mode } => InstKind::FBin {
                dst: RegId(dst.0),
                op: *op,
                lhs: value(lhs),
                rhs: value(rhs),
                ty: *ty,
                mode: *mode,
            },
            hir::InstKind::FCmp { dst, pred, lhs, rhs, ty, mode } => InstKind::FCmp {
                dst: RegId(dst.0),
                pred: *pred,
                lhs: value(lhs),
                rhs: value(rhs),
                ty: *ty,
                mode: *mode,
            },
            hir::InstKind::FNeg { dst, val, ty, mode } => {
                InstKind::FNeg { dst: RegId(dst.0), val: value(val), ty: *ty, mode: *mode }
            }
            hir::InstKind::Convert { dst, kind, val } => {
                InstKind::Convert { dst: RegId(dst.0), kind: *kind, val: value(val) }
            }
            hir::InstKind::LoadLocal { dst, local, ty, signed, .. } => InstKind::Load {
                dst: RegId(dst.0),
                slot: SlotId(local.0),
                ty: *ty,
                signed: *signed,
            },
            hir::InstKind::StoreLocal { local, val, ty, .. } => {
                InstKind::Store { slot: SlotId(local.0), val: value(val), ty: *ty }
            }
            hir::InstKind::AddrLocal { dst, local } => {
                InstKind::SlotAddr { dst: RegId(dst.0), slot: SlotId(local.0) }
            }
            hir::InstKind::FrameAddr { dst } => InstKind::FrameAddr { dst: RegId(dst.0) },
            hir::InstKind::FuncAddr { dst, func } => {
                InstKind::FuncAddr { dst: RegId(dst.0), func: *func }
            }
            hir::InstKind::LabelAddr { dst, label } => {
                InstKind::BlockAddr { dst: RegId(dst.0), block: self.labels[label] }
            }
            hir::InstKind::AddrGlobal { dst, global } => {
                InstKind::GlobalAddr { dst: RegId(dst.0), global: *global }
            }
            hir::InstKind::LoadPtr { dst, addr, ty, signed, volatile } => InstKind::LoadPtr {
                dst: RegId(dst.0),
                addr: value(addr),
                ty: *ty,
                signed: *signed,
                volatile: *volatile,
            },
            hir::InstKind::StorePtr { addr, val, ty, volatile } => InstKind::StorePtr {
                addr: value(addr),
                val: value(val),
                ty: *ty,
                volatile: *volatile,
            },
            hir::InstKind::Copy { dst, src, size, .. } => {
                InstKind::Copy { dst: value(dst), src: value(src), size: *size }
            }
            hir::InstKind::VaStart { ap } => InstKind::VaStart { ap: value(ap) },
            hir::InstKind::Trap => InstKind::Trap,
            hir::InstKind::InlineAsm { asm, args } => {
                InstKind::InlineAsm { asm: asm.clone(), args: args.iter().map(value).collect() }
            }
            hir::InstKind::AtomicLoad { dst, addr, ty, signed, order } => InstKind::AtomicLoad {
                dst: RegId(dst.0),
                addr: value(addr),
                ty: *ty,
                signed: *signed,
                order: *order,
            },
            hir::InstKind::AtomicStore { addr, val, ty, order } => {
                InstKind::AtomicStore { addr: value(addr), val: value(val), ty: *ty, order: *order }
            }
            hir::InstKind::AtomicXchg { dst, addr, val, ty, signed, order } => {
                InstKind::AtomicXchg {
                    dst: RegId(dst.0),
                    addr: value(addr),
                    val: value(val),
                    ty: *ty,
                    signed: *signed,
                    order: *order,
                }
            }
            hir::InstKind::AtomicCmpXchg {
                dst,
                addr,
                expected,
                desired,
                ty,
                signed,
                success,
                failure,
            } => InstKind::AtomicCmpXchg {
                dst: RegId(dst.0),
                addr: value(addr),
                expected: value(expected),
                desired: value(desired),
                ty: *ty,
                signed: *signed,
                success: *success,
                failure: *failure,
            },
            hir::InstKind::AtomicRmw { dst, op, addr, val, ty, signed, order } => {
                InstKind::AtomicRmw {
                    dst: dst.map(|d| RegId(d.0)),
                    op: *op,
                    addr: value(addr),
                    val: value(val),
                    ty: *ty,
                    signed: *signed,
                    order: *order,
                }
            }
            hir::InstKind::SpeculationBarrier => InstKind::SpeculationBarrier,
            hir::InstKind::AtomicFence { order, signal } => {
                InstKind::AtomicFence { order: *order, signal: *signal }
            }
            hir::InstKind::Inline { dst, op, arg } => {
                InstKind::Inline { dst: RegId(dst.0), op: *op, arg: arg.as_ref().map(value) }
            }
            hir::InstKind::Allocation { dst, ptr, size } => {
                InstKind::Allocation { dst: RegId(dst.0), ptr: value(ptr), size: value(size) }
            }
            hir::InstKind::VaArg { dst, ap, param } => {
                InstKind::VaArg { dst: RegId(dst.0), ap: value(ap), param: *param }
            }
            hir::InstKind::Alloca { dst, size, align } => {
                InstKind::Alloca { dst: RegId(dst.0), size: value(size), align: *align }
            }
            hir::InstKind::StackSave { dst } => InstKind::StackSave { dst: RegId(dst.0) },
            hir::InstKind::StackRestore { val } => InstKind::StackRestore { val: value(val) },
            hir::InstKind::Call { dst, callee, args, varargs, forward_varargs } => InstKind::Call {
                dst: dst.map(|d| RegId(d.0)),
                callee: match callee {
                    hir::Callee::Direct(id, sig) => Callee::Direct(*id, sig.clone()),
                    hir::Callee::Symbol(id, sig) => Callee::Symbol(*id, sig.clone()),
                    hir::Callee::Indirect { ptr, sig } => {
                        Callee::Indirect { ptr: value(ptr), sig: sig.clone() }
                    }
                },
                args: args.iter().map(value).collect(),
                varargs: varargs.clone(),
                forward_varargs: *forward_varargs,
            },
        };
        self.blocks[self.current].insts.push(Inst {
            kind,
            span: inst.span.clone(),
            fenv_access: inst.fenv_access,
        });
    }
}

fn value(v: &hir::Value) -> Value {
    match v {
        hir::Value::Const(c) => Value::Const(*c),
        hir::Value::I128Const(c) => Value::I128Const(*c),
        hir::Value::Temp(t) => Value::Reg(RegId(t.0)),
        hir::Value::FConst(x) => Value::FConst(*x),
        hir::Value::F80Const(x) => Value::F80Const(*x),
        hir::Value::F128Const(b) => Value::F128Const(*b),
    }
}
