//! x86-64 machine instructions, instruction-stream consumer interface,
//! textual assembly renderer, and byte encoder.
//!
//! Operand types restrict each opcode to legal x86-64 forms: allocatable
//! registers exclude `rsp`/`rbp` so ordinary instructions cannot clobber frame
//! state. Address operands handle ModRM and SIB escapes explicitly. Scalar
//! widths and load extensions are closed enums rather than raw byte counts.

use std::fmt;
use std::num::NonZeroI32;

pub use super::abi::{Extend, FloatWidth, NarrowWidth, ScalarWidth};
use crate::ir::BlockId;
use crate::types::{AtomicRmwOp, DataChunk, Linkage, Type};

/// General-purpose value registers. Frame registers rsp and rbp have their
/// own instruction and address forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
    R11 = 11,
    R12 = 12,
    R13 = 13,
    R14 = 14,
    R15 = 15,
}

impl Reg {
    pub const ALL: [Reg; 14] = [
        Reg::Rax,
        Reg::Rcx,
        Reg::Rdx,
        Reg::Rbx,
        Reg::Rsi,
        Reg::Rdi,
        Reg::R8,
        Reg::R9,
        Reg::R10,
        Reg::R11,
        Reg::R12,
        Reg::R13,
        Reg::R14,
        Reg::R15,
    ];

    /// Hardware register number; values >= 8 set REX.R or REX.B.
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub fn name64(self) -> &'static str {
        match self {
            Reg::Rax => "rax",
            Reg::Rcx => "rcx",
            Reg::Rdx => "rdx",
            Reg::Rsi => "rsi",
            Reg::Rdi => "rdi",
            Reg::R8 => "r8",
            Reg::R9 => "r9",
            Reg::R11 => "r11",
            Reg::Rbx => "rbx",
            Reg::R10 => "r10",
            Reg::R12 => "r12",
            Reg::R13 => "r13",
            Reg::R14 => "r14",
            Reg::R15 => "r15",
        }
    }

    pub fn name32(self) -> &'static str {
        match self {
            Reg::Rax => "eax",
            Reg::Rcx => "ecx",
            Reg::Rdx => "edx",
            Reg::Rsi => "esi",
            Reg::Rdi => "edi",
            Reg::R8 => "r8d",
            Reg::R9 => "r9d",
            Reg::R11 => "r11d",
            Reg::Rbx => "ebx",
            Reg::R10 => "r10d",
            Reg::R12 => "r12d",
            Reg::R13 => "r13d",
            Reg::R14 => "r14d",
            Reg::R15 => "r15d",
        }
    }

    pub fn name16(self) -> &'static str {
        match self {
            Reg::Rax => "ax",
            Reg::Rcx => "cx",
            Reg::Rdx => "dx",
            Reg::Rsi => "si",
            Reg::Rdi => "di",
            Reg::R8 => "r8w",
            Reg::R9 => "r9w",
            Reg::R11 => "r11w",
            Reg::Rbx => "bx",
            Reg::R10 => "r10w",
            Reg::R12 => "r12w",
            Reg::R13 => "r13w",
            Reg::R14 => "r14w",
            Reg::R15 => "r15w",
        }
    }

    pub fn name8(self) -> &'static str {
        match self {
            Reg::Rax => "al",
            Reg::Rcx => "cl",
            Reg::Rdx => "dl",
            Reg::Rsi => "sil",
            Reg::Rdi => "dil",
            Reg::R8 => "r8b",
            Reg::R9 => "r9b",
            Reg::R11 => "r11b",
            Reg::Rbx => "bl",
            Reg::R10 => "r10b",
            Reg::R12 => "r12b",
            Reg::R13 => "r13b",
            Reg::R14 => "r14b",
            Reg::R15 => "r15b",
        }
    }
}

/// A set of value GPRs keyed by their hardware register numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegSet(u16);

impl RegSet {
    pub const EMPTY: Self = Self(0);

    pub const fn from_regs(regs: &[Reg]) -> Self {
        let mut bits = 0;
        let mut i = 0;
        while i < regs.len() {
            bits |= 1 << regs[i].code();
            i += 1;
        }
        Self(bits)
    }

    pub const fn contains(self, reg: Reg) -> bool {
        self.0 & (1 << reg.code()) != 0
    }

    pub const fn union(self, reg: Reg) -> Self {
        Self(self.0 | (1 << reg.code()))
    }

    pub fn iter(self) -> impl Iterator<Item = Reg> {
        Reg::ALL.into_iter().filter(move |&reg| self.contains(reg))
    }
}

/// SSE registers `xmm0`–`xmm7`: the SysV float argument/return registers,
/// also used as float scratch. (No REX bits needed: codes stay below 8.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Xmm {
    X0,
    X1,
    X2,
    X3,
    X4,
    X5,
    X6,
    X7,
}

impl Xmm {
    pub const ALL: [Xmm; 8] = [
        Xmm::X0,
        Xmm::X1,
        Xmm::X2,
        Xmm::X3,
        Xmm::X4,
        Xmm::X5,
        Xmm::X6,
        Xmm::X7,
    ];

    pub fn code(self) -> u8 {
        self as u8
    }
}

impl fmt::Display for Xmm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "xmm{}", self.code())
    }
}

/// Scalar SSE arithmetic (`F3`/`F2 0F op /r`: `addss`/`addsd`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FAluOp {
    Add,
    Sub,
    Mul,
    Div,
}

impl FAluOp {
    fn encoding(self) -> (u8, &'static str) {
        match self {
            FAluOp::Add => (0x58, "add"),
            FAluOp::Mul => (0x59, "mul"),
            FAluOp::Sub => (0x5C, "sub"),
            FAluOp::Div => (0x5E, "div"),
        }
    }
}

impl FAluOp {
    // `f<op>p st(1), st` (`DE /r`-style register form): st(1) = st(1) op
    // st(0), then pop — Intel operand order, which GNU as's Intel mode keeps
    fn x87_popping(self) -> (u8, &'static str) {
        match self {
            FAluOp::Add => (0xC1, "faddp"),
            FAluOp::Mul => (0xC9, "fmulp"),
            FAluOp::Sub => (0xE9, "fsubp"),
            FAluOp::Div => (0xF9, "fdivp"),
        }
    }
}

/// An x87 memory operand's format: the IEEE reals `fld`/`fstp` move
/// (converting to and from the 80-bit register format), and the 64-bit
/// integer `fild`/`fistp` move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum X87Mem {
    F32,
    F64,
    F80,
    I64,
}

impl X87Mem {
    pub fn from_float(width: FloatWidth) -> Self {
        match width {
            FloatWidth::F32 => Self::F32,
            FloatWidth::F64 => Self::F64,
            // `_Float128` never travels the x87 stack; conversions to it
            // are libgcc calls, so this is unreachable in practice. A
            // 16-byte vector never travels it either.
            FloatWidth::F128 => Self::F80,
            FloatWidth::F16 => Self::F32,
        }
    }

    // (opcode, ModRM reg field, mnemonic, size) of the load and of the
    // store-and-pop forms
    fn load(self) -> (u8, u8, &'static str, &'static str) {
        match self {
            Self::F32 => (0xD9, 0, "fld", "dword"),
            Self::F64 => (0xDD, 0, "fld", "qword"),
            Self::F80 => (0xDB, 5, "fld", "tbyte"),
            Self::I64 => (0xDF, 5, "fild", "qword"),
        }
    }

    fn store_pop(self) -> (u8, u8, &'static str, &'static str) {
        match self {
            Self::F32 => (0xD9, 3, "fstp", "dword"),
            Self::F64 => (0xDD, 3, "fstp", "qword"),
            Self::F80 => (0xDB, 7, "fstp", "tbyte"),
            Self::I64 => (0xDF, 7, "fistp", "qword"),
        }
    }
}

// The scalar-single / scalar-double mandatory prefix and mnemonic suffix.
fn sse_prefix(width: FloatWidth) -> (u8, &'static str) {
    match width {
        FloatWidth::F32 => (0xF3, "ss"),
        FloatWidth::F64 => (0xF2, "sd"),
        // whole-XMM moves: `_Float128` scalars and 16-byte vectors alike
        FloatWidth::F128 | FloatWidth::F16 => (0x66, "ups"),
    }
}

const RSP_CODE: u8 = 4;
const RBP_CODE: u8 = 5;

/// Legal scalar load forms: narrow loads carry an extension mode; 64-bit loads
/// fill the register without extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadMode {
    Narrow { width: NarrowWidth, ext: Extend },
    Qword,
}

impl LoadMode {
    pub fn from_width(width: ScalarWidth, ext: Extend) -> Self {
        match width {
            ScalarWidth::B1 => Self::Narrow { width: NarrowWidth::B1, ext },
            ScalarWidth::B2 => Self::Narrow { width: NarrowWidth::B2, ext },
            ScalarWidth::B4 => Self::Narrow { width: NarrowWidth::B4, ext },
            ScalarWidth::B8 => Self::Qword,
        }
    }

    pub fn from_int_ptr_type(ty: Type, signed: bool) -> Option<Self> {
        let width = ScalarWidth::from_int_ptr_type(ty)?;
        let ext = if signed { Extend::Sign } else { Extend::Zero };
        Some(Self::from_width(width, ext))
    }
}

/// Negative byte displacement below `rbp` for spills and local objects,
/// constructed only by `FrameLayout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameOffset(i32);

impl FrameOffset {
    pub(super) fn new(disp: i32) -> Self {
        assert!(disp < 0, "frame offset must be negative, got {disp}");
        Self(disp)
    }

    pub fn disp(self) -> i32 {
        self.0
    }
}

/// Positive byte displacement above `rbp` for an incoming stack parameter
/// (starting at `[rbp+16]` above saved `rbp` and return address), constructed
/// only by `FrameLayout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IncomingOffset(i32);

impl IncomingOffset {
    pub(super) fn new(disp: i32) -> Self {
        assert!(
            disp >= 16,
            "incoming stack offset must be >= 16, got {disp}"
        );
        Self(disp)
    }

    pub fn disp(self) -> i32 {
        self.0
    }
}

/// Non-negative byte displacement above `rsp` for an outgoing call argument
/// slot, constructed only by `FrameLayout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutgoingOffset(i32);

impl OutgoingOffset {
    pub(super) fn new(disp: i32) -> Self {
        assert!(
            disp >= 0,
            "outgoing stack offset must be non-negative, got {disp}"
        );
        Self(disp)
    }

    pub fn disp(self) -> i32 {
        self.0
    }
}

/// Positive, aligned stack frame allocation size, constructed only by `FrameLayout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSize(NonZeroI32);

impl FrameSize {
    pub(super) fn new(bytes: NonZeroI32) -> Self {
        assert!(
            bytes.get() > 0,
            "frame size must be positive, got {}",
            bytes.get()
        );
        Self(bytes)
    }

    pub fn bytes(self) -> i32 {
        self.0.get()
    }
}

/// Intra-function jump target label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LabelId(pub u32);

impl From<BlockId> for LabelId {
    fn from(bb: BlockId) -> Self {
        Self(bb.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrBase {
    Reg(Reg),
    Rbp,
    Rsp,
}

impl AddrBase {
    fn code(self) -> u8 {
        match self {
            Self::Reg(reg) => reg.code(),
            Self::Rbp => RBP_CODE,
            Self::Rsp => RSP_CODE,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Reg(reg) => reg.name64(),
            Self::Rbp => "rbp",
            Self::Rsp => "rsp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Scale {
    One = 0,
    Two = 1,
    Four = 2,
    Eight = 3,
}

/// Legal memory operand. An indexed operand uses a value GPR for its index
/// so rsp cannot collide with the SIB encoding for an absent index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mem {
    Frame(FrameOffset),
    Incoming(IncomingOffset),
    Outgoing(OutgoingOffset),
    Indirect(Reg),
    Indexed { base: AddrBase, index: Reg, scale: Scale, disp: i32 },
    // register base with displacement and no index: `[reg + disp]`
    BaseDisp { base: Reg, disp: i32 },
}

impl Mem {
    fn base_code(self) -> u8 {
        match self {
            Self::Frame(_) | Self::Incoming(_) => RBP_CODE,
            Self::Outgoing(_) => RSP_CODE,
            Self::Indirect(reg) => reg.code(),
            Self::Indexed { base, .. } => base.code(),
            Self::BaseDisp { base, .. } => base.code(),
        }
    }
}

impl fmt::Display for Mem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame(off) => write!(f, "[rbp{:+}]", off.disp()),
            Self::Incoming(off) => write!(f, "[rbp+{}]", off.disp()),
            Self::Outgoing(off) => write!(f, "[rsp+{}]", off.disp()),
            Self::Indirect(reg) => write!(f, "[{}]", reg.name64()),
            Self::BaseDisp { base, disp } => write!(f, "[{}{:+}]", base.name64(), disp),
            Self::Indexed { base, index, scale, disp } => {
                write!(
                    f,
                    "[{}+{}*{}{disp:+}]",
                    base.name(),
                    index.name64(),
                    1u8 << *scale as u8
                )
            }
        }
    }
}

/// x86-64 ALU operations sharing the `OP r/m64, r64` encoding form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AluOp {
    Add,
    Adc,
    Sub,
    Sbb,
    And,
    Or,
    Xor,
    Cmp,
}

impl AluOp {
    fn imm_extension(self) -> u8 {
        match self {
            Self::Add => 0,
            Self::Or => 1,
            Self::Adc => 2,
            Self::Sbb => 3,
            Self::And => 4,
            Self::Sub => 5,
            Self::Xor => 6,
            Self::Cmp => 7,
        }
    }

    fn encoding(self) -> (u8, &'static str) {
        match self {
            AluOp::Add => (0x01, "add"),
            AluOp::Adc => (0x11, "adc"),
            AluOp::Sub => (0x29, "sub"),
            AluOp::Sbb => (0x19, "sbb"),
            AluOp::And => (0x21, "and"),
            AluOp::Or => (0x09, "or"),
            AluOp::Xor => (0x31, "xor"),
            AluOp::Cmp => (0x39, "cmp"),
        }
    }
}

/// Shifts by `cl` (`D3 /ext`) or by a constant (`C1 /ext ib`, `D1 /ext` for 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftOp {
    Shl,
    Sar,
    Shr,
}

impl ShiftOp {
    fn encoding(self) -> (u8, &'static str) {
        match self {
            ShiftOp::Shl => (4, "shl"),
            ShiftOp::Shr => (5, "shr"),
            ShiftOp::Sar => (7, "sar"),
        }
    }
}

/// Condition codes for `setcc` (`0F 90+cc`) and `jcc` (`0F 80+cc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cc {
    E,
    Ne,
    L,
    Ge,
    Le,
    G,
    B,
    Ae,
    Be,
    A,
    // parity: floating comparisons set PF exactly when unordered (NaN)
    P,
    Np,
}

impl Cc {
    fn encoding(self) -> (u8, &'static str) {
        match self {
            Cc::E => (0x4, "e"),
            Cc::Ne => (0x5, "ne"),
            Cc::P => (0xA, "p"),
            Cc::Np => (0xB, "np"),
            Cc::B => (0x2, "b"),
            Cc::Ae => (0x3, "ae"),
            Cc::Be => (0x6, "be"),
            Cc::A => (0x7, "a"),
            Cc::L => (0xC, "l"),
            Cc::Ge => (0xD, "ge"),
            Cc::Le => (0xE, "le"),
            Cc::G => (0xF, "g"),
        }
    }
}

/// One selected x86-64 machine instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MInst {
    FrameEvent(FrameEvent),
    PushRbp,
    MovRbpRsp,
    SubRsp(FrameSize),
    AndRsp(i32),
    // `mov reg, rsp` / `mov rsp, reg`: the dynamic stack (alloca, stack
    // save and restore); the frame stays rbp-addressed
    ReadRsp(Reg),
    ReadRbp(Reg),
    WriteRsp(Reg),
    Leave,
    Ret,
    MovImm { dst: Reg, imm: i64 },
    MovRR { dst: Reg, src: Reg },
    FMov { dst: Xmm, src: Xmm, width: FloatWidth },
    Load { dst: Reg, addr: Mem, mode: LoadMode },
    Store { addr: Mem, src: Reg, width: ScalarWidth },
    // `mov <width> ptr addr, imm`: the low bytes of `imm`; a qword
    // store sign-extends it
    StoreImm { addr: Mem, imm: i32, width: ScalarWidth },
    LeaFrame { dst: Reg, offset: FrameOffset },
    // `mov dst, [rip + sym@GOTPCREL]`: a symbol's address through the GOT,
    // valid for defined and undefined symbols alike (the linker relaxes it
    // to a `lea` when the definition is local) — a function's, or a data
    // object's not defined in this translation unit
    LoadGot { dst: Reg, sym: String },
    // `lea dst, [rip + sym]`: the address of a data object defined here
    LeaSymbol { dst: Reg, sym: String },
    // `lea dst, [rip + .Ltarget]`: the address of a label within this function
    LeaLabel { dst: Reg, target: LabelId },
    // RIP-relative table address; entries are signed offsets from the table base.
    LeaJumpTable { dst: Reg, label: LabelId, targets: Vec<LabelId> },
    // `mov dst, qword ptr fs:[0]`: load the thread pointer
    LoadThreadPtr { dst: Reg },
    // `add dst, sym@tpoff`: Local-Exec TLS offset (TU-defined TLS object)
    AddTlsOffset { dst: Reg, sym: String },
    // `mov dst, qword ptr [rip + sym@gottpoff]`: Initial-Exec TLS offset (`extern` TLS)
    LoadGotTls { dst: Reg, sym: String },
    // The TLS descriptor call preserves all registers except the result in RAX.
    CallTlsDesc { sym: String },
    LeaRsp { dst: Reg, offset: OutgoingOffset },
    Alu { op: AluOp, dst: Reg, src: Reg },
    Alu32 { op: AluOp, dst: Reg, src: Reg },
    AluImm { op: AluOp, dst: Reg, imm: i32 },
    AluImm32 { op: AluOp, dst: Reg, imm: i32 },
    IMul { dst: Reg, src: Reg },
    IMul32 { dst: Reg, src: Reg },
    // `imul dst, src, imm`: three-operand multiply by a sign-extended imm32
    IMulImm { dst: Reg, src: Reg, imm: i32 },
    IMulImm32 { dst: Reg, src: Reg, imm: i32 },
    Mul { src: Reg },
    Neg { dst: Reg },
    Neg32 { dst: Reg },
    Cqo,
    Cdq,
    Idiv { src: Reg },
    Idiv32 { src: Reg },
    Div { src: Reg },
    Div32 { src: Reg },
    Shift { op: ShiftOp, dst: Reg },
    Shift32 { op: ShiftOp, dst: Reg },
    // `OP r64, imm8`: a constant count, 0..=63
    ShiftImm { op: ShiftOp, dst: Reg, amount: u8 },
    // `OP r32, imm8`: a constant count, 0..=31
    ShiftImm32 { op: ShiftOp, dst: Reg, amount: u8 },
    ShldCl { dst: Reg, src: Reg },
    ShrdCl { dst: Reg, src: Reg },
    ShldImm { dst: Reg, src: Reg, amount: u8 },
    ShrdImm { dst: Reg, src: Reg, amount: u8 },
    CmovCc { cc: Cc, dst: Reg, src: Reg },
    SetCc { cc: Cc, dst: Reg },
    Extend { dst: Reg, src: Reg, width: NarrowWidth, ext: Extend },
    Label(LabelId),
    Jmp(LabelId),
    JmpIndirect { target: Reg },
    JmpMem { addr: Mem },
    JmpCc { cc: Cc, target: LabelId },
    Test { a: Reg, b: Reg },
    TestImm { reg: Reg, imm: i32 },
    Call { callee: String },
    // `movss`/`movsd` between an xmm register and memory
    FLoad { dst: Xmm, addr: Mem, width: FloatWidth },
    FStore { addr: Mem, src: Xmm, width: FloatWidth },
    // `movq xmm, r64` / `movq r64, xmm`: raw bits across register files
    MovqToXmm { dst: Xmm, src: Reg },
    MovqFromXmm { dst: Reg, src: Xmm },
    FAlu { op: FAluOp, width: FloatWidth, dst: Xmm, src: Xmm },
    // `comis*` signals on any NaN, `ucomis*` only on a signaling NaN.
    Comi { width: FloatWidth, a: Xmm, b: Xmm, signaling: bool },
    // `cvtsi2ss`/`cvtsi2sd xmm, r64` (signed 64-bit source)
    CvtIntToF { width: FloatWidth, dst: Xmm, src: Reg },
    // `cvttss2si`/`cvttsd2si r64, xmm` (truncating, 64-bit result)
    CvtFToInt { width: FloatWidth, dst: Reg, src: Xmm },
    // `cvtss2sd` (`to: F64`) / `cvtsd2ss` (`to: F32`)
    CvtFToF { to: FloatWidth, dst: Xmm, src: Xmm },
    // `rep movsb`: copy `rcx` bytes from `[rsi]` to `[rdi]`
    RepMovsb,
    // `ud2`: the `__builtin_unreachable` trap
    Ud2,
    // Assembled inline assembly bytes with relocations and label fixups
    RawAsm(Box<RawAsm>),
    // `mfence`: full memory barrier for seq_cst thread fences
    Mfence,
    Lfence,
    // `xchg <width> ptr addr, reg`: implicit lock atomic exchange
    XchgMem { addr: Mem, reg: Reg, width: ScalarWidth },
    // `lock xadd <width> ptr addr, reg`: atomic fetch-and-add
    LockXadd { addr: Mem, reg: Reg, width: ScalarWidth },
    // `lock cmpxchg <width> ptr addr, src`: compare `rax` with `[addr]`
    LockCmpXchg { addr: Mem, src: Reg, width: ScalarWidth },
    // `lock <add|sub|and|or|xor> <width> ptr addr, src`: void atomic RMW
    LockAlu { op: AtomicRmwOp, addr: Mem, src: Reg, width: ScalarWidth },
    // `lea dst, addr` for any memory operand
    Lea { dst: Reg, addr: Mem },
    // 32-bit `lea dst32, addr`, zero-extending into the upper 32 bits
    Lea32 { dst: Reg, addr: Mem },
    // `call target`: through a function pointer held in a register
    CallIndirect { target: Reg },
    // x87 (`long double`): push a memory operand / store it and pop
    Fld { addr: Mem, fmt: X87Mem },
    Fstp { addr: Mem, fmt: X87Mem },
    // `f<op>p st(1), st`: st(1) = st(1) op st(0), pop
    FArithP { op: FAluOp },
    Fchs,
    // Compare st with st(1), set ZF/PF/CF as for Comi, then pop.
    Fcomip,
    Fucomip,
    // `fstp st(0)`: discard the top of the register stack
    FPop,
    // store / load the x87 control word (rounding control lives there)
    Fnstcw { addr: Mem },
    Fldcw { addr: Mem },
    Fnstenv { addr: Mem },
    Fldenv { addr: Mem },
    FnstswAx,
    Fnclex,
    Stmxcsr { addr: Mem },
    Ldmxcsr { addr: Mem },
}

/// Zero-byte unwind anchors. An event after an instruction takes effect at
/// the next byte. An epilogue saves the body unwind state on entry and
/// restores that state in layout order after its ret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameEvent {
    PushRbp,
    EstablishRbp,
    Save(Reg, FrameOffset),
    BeginEpilogue,
    Restore(Reg),
    Leave,
    EndEpilogue,
}

/// Selected machine code for one function — the artifact shared by assembly
/// rendering and byte encoding.
#[derive(Debug, Clone)]
pub struct MFunc {
    pub name: String,
    pub linkage: Linkage,
    pub weak: bool,
    pub visibility: crate::types::Visibility,
    pub emission: crate::types::EmissionAttrs,
    pub exported_labels: Vec<(crate::types::LabelId, LabelId)>,
    pub insts: Vec<MInst>,
}

impl MFunc {
    /// Feed every selected instruction to `sink` in order and return its output.
    pub fn consume<S: InstSink>(&self, mut sink: S) -> S::Output {
        for inst in &self.insts {
            sink.emit(inst);
        }
        sink.finish()
    }

    /// Allocated stack frame size, derived directly from the prologue `sub rsp`
    /// so frame size cannot diverge from the instruction stream.
    pub fn frame_size(&self) -> Option<FrameSize> {
        self.insts.iter().find_map(|i| match *i {
            MInst::SubRsp(size) => Some(size),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataRelocTarget {
    Symbol(String),
    Label {
        func_name: String,
        label: crate::types::LabelId,
    },
    LabelDiff {
        func_name: String,
        lhs: crate::types::LabelId,
        rhs: crate::types::LabelId,
        width: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRelocRecord {
    pub offset: usize,
    pub target: DataRelocTarget,
    pub addend: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataSection {
    Data,
    Rodata,
    Bss,
    Tdata,
    Tbss,
    Common { tls: bool },
}

#[derive(Debug, Clone)]
pub struct EncodedData {
    pub name: String,
    pub linkage: Linkage,
    pub weak: bool,
    pub visibility: crate::types::Visibility,
    pub emission: crate::types::EmissionAttrs,
    pub section: DataSection,
    pub align: usize,
    pub size: usize,
    pub chunks: Vec<DataChunk>,
    pub relocs: Vec<DataRelocRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawAsm {
    pub text: String,
    pub bytes: Vec<u8>,
    pub relocs: Vec<Reloc>,
    pub fixups: Vec<(usize, LabelId)>,
}

#[derive(Debug, Clone)]
pub struct AsmDefinedSym {
    pub name: String,
    pub offset: usize,
    pub size: u64,
    pub linkage: Linkage,
    pub weak: bool,
    pub visibility: crate::types::Visibility,
    pub function: bool,
}

#[derive(Debug, Clone)]
pub struct AsmFragment {
    pub section: String,
    pub sh_type: u32,
    pub sh_flags: u64,
    pub align: u64,
    pub bytes: Vec<u8>,
    pub relocs: Vec<Reloc>,
    pub symbols: Vec<AsmDefinedSym>,
}

/// Selected machine code for a whole translation unit.
#[derive(Debug, Clone)]
pub struct MProgram {
    pub funcs: Vec<MFunc>,
    pub data: Vec<EncodedData>,
    pub aliases: Vec<SymbolAlias>,
    pub asm_fragments: Vec<AsmFragment>,
    // Names of undefined weak symbols (STB_WEAK with no definition here):
    // references to them must stay weak so the linker resolves a missing
    // definition to zero instead of erroring.
    pub weak_undefined: Vec<String>,
    // Non-default visibilities of undefined external symbols.
    pub undef_visibility: Vec<(String, crate::types::Visibility)>,
}

#[derive(Debug, Clone)]
pub struct SymbolAlias {
    pub name: String,
    pub target: String,
    pub linkage: Linkage,
    pub weak: bool,
    pub visibility: crate::types::Visibility,
    pub function: bool,
    pub ifunc: bool,
    pub symver: bool,
    pub weakref: bool,
}

/// Single consumer interface over a function's selected instruction stream.
/// Both textual assembly rendering and machine-code encoding implement this
/// trait with exhaustive `MInst` matching.
pub trait InstSink {
    type Output;

    fn emit(&mut self, inst: &MInst);
    fn finish(self) -> Self::Output;
}

// ----- encoded artifacts ---------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelocKind {
    PltRel32,
    GotPcRelX,
    PcRel32,
    Tpoff32,
    GotTpoff,
    Abs32,
    Abs32S,
    Abs64,
    TlsDesc,
    TlsDescCall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reloc {
    pub offset: usize,
    pub symbol: String,
    pub kind: RelocKind,
    pub addend: i64,
}

#[derive(Debug, Clone)]
pub struct EncodedFunc {
    pub name: String,
    pub linkage: Linkage,
    pub weak: bool,
    pub visibility: crate::types::Visibility,
    pub emission: crate::types::EmissionAttrs,
    pub bytes: Vec<u8>,
    pub relocs: Vec<Reloc>,
    pub jump_tables: Vec<EncodedJumpTable>,
    pub label_offsets: Vec<(crate::types::LabelId, usize)>,
    pub frame_events: Vec<(usize, FrameEvent)>,
}

#[derive(Debug, Clone)]
pub struct EncodedJumpTable {
    pub displacement: usize,
    pub targets: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct EncodedProgram {
    pub funcs: Vec<EncodedFunc>,
    pub data: Vec<EncodedData>,
    pub aliases: Vec<SymbolAlias>,
    pub asm_fragments: Vec<AsmFragment>,
    pub weak_undefined: Vec<String>,
    pub undef_visibility: Vec<(String, crate::types::Visibility)>,
}

// ----- byte encoder --------------------------------------------------------

// Shared low-level x86-64 byte/REX/ModRM/SIB emitter reused by both
// `Encoder` and the in-house AT&T assembler (`asm.rs`).
#[derive(Default)]
pub(super) struct CodeBuf(pub(super) Vec<u8>);

impl CodeBuf {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn b(&mut self, byte: u8) {
        self.0.push(byte);
    }

    pub(super) fn bytes(&mut self, slice: &[u8]) {
        self.0.extend_from_slice(slice);
    }

    pub(super) fn le16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub(super) fn le32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub(super) fn le64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub(super) fn rex_bits(&mut self, wide: bool, reg: u8, index: u8, rm: u8, force: bool) {
        let rex = 0x40 | ((wide as u8) << 3) | ((reg >> 3) << 2) | ((index >> 3) << 1) | (rm >> 3);
        if rex != 0x40 || force {
            self.b(rex);
        }
    }

    pub(super) fn modrm(&mut self, mode: u8, reg: u8, rm: u8) {
        self.b((mode << 6) | ((reg & 7) << 3) | (rm & 7));
    }

    pub(super) fn disp_mode(base: u8, disp: i32) -> u8 {
        // rbp and r13 need an explicit zero displacement to avoid the
        // mod=00 special case, with or without a SIB byte.
        if disp == 0 && base & 7 != 5 {
            0
        } else if i8::try_from(disp).is_ok() {
            1
        } else {
            2
        }
    }

    pub(super) fn displacement(&mut self, mode: u8, disp: i32) {
        match mode {
            1 => self.b(disp as u8),
            2 => self.le32(disp),
            _ => {}
        }
    }

    pub(super) fn mem_base(&mut self, reg: u8, base: u8, disp: i32) {
        let mode = Self::disp_mode(base, disp);
        self.modrm(mode, reg, base);
        if base & 7 == 4 {
            self.b(0x24); // rsp/r12 base with no index
        }
        self.displacement(mode, disp);
    }

    pub(super) fn mem_indexed_raw(&mut self, reg: u8, base: u8, index: u8, scale: u8, disp: i32) {
        let mode = Self::disp_mode(base, disp);
        self.modrm(mode, reg, 4);
        self.b((scale << 6) | ((index & 7) << 3) | (base & 7));
        self.displacement(mode, disp);
    }
}

impl std::ops::Deref for CodeBuf {
    type Target = Vec<u8>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for CodeBuf {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

struct Encoder {
    name: String,
    linkage: Linkage,
    weak: bool,
    visibility: crate::types::Visibility,
    out: CodeBuf,
    labels: Vec<Option<usize>>,
    fixups: Vec<(usize, LabelId)>,
    relocs: Vec<Reloc>,
    jump_tables: Vec<(usize, Vec<LabelId>)>,
    exported_labels: Vec<(crate::types::LabelId, LabelId)>,
    frame_events: Vec<(usize, FrameEvent)>,
}

impl Encoder {
    fn new(name: &str, linkage: Linkage, weak: bool, visibility: crate::types::Visibility) -> Self {
        Self {
            name: name.to_string(),
            linkage,
            weak,
            visibility,
            out: CodeBuf::default(),
            labels: Vec::new(),
            fixups: Vec::new(),
            relocs: Vec::new(),
            jump_tables: Vec::new(),
            exported_labels: Vec::new(),
            frame_events: Vec::new(),
        }
    }

    fn b(&mut self, byte: u8) {
        self.out.b(byte);
    }

    fn le32(&mut self, v: i32) {
        self.out.le32(v);
    }

    fn rex(&mut self, wide: bool, reg: u8, rm: u8, force: bool) {
        self.out.rex_bits(wide, reg, 0, rm, force);
    }

    fn rex_mem(&mut self, wide: bool, reg: u8, addr: Mem, force: bool) {
        let index = match addr {
            Mem::Indexed { index, .. } => index.code(),
            _ => 0,
        };
        self.out.rex_bits(wide, reg, index, addr.base_code(), force);
    }

    fn rex_w(&mut self, reg: u8, rm: u8) {
        self.rex(true, reg, rm, false);
    }

    fn modrm(&mut self, mode: u8, reg: u8, rm: u8) {
        self.out.modrm(mode, reg, rm);
    }

    fn mem_base(&mut self, reg: u8, base: u8, disp: i32) {
        self.out.mem_base(reg, base, disp);
    }

    fn mem_indexed(&mut self, reg: u8, base: u8, index: Reg, scale: Scale, disp: i32) {
        self.out
            .mem_indexed_raw(reg, base, index.code(), scale as u8, disp);
    }

    fn mem(&mut self, reg: u8, addr: Mem) {
        match addr {
            Mem::Frame(off) => self.mem_base(reg, RBP_CODE, off.disp()),
            Mem::Incoming(off) => self.mem_base(reg, RBP_CODE, off.disp()),
            Mem::Outgoing(off) => self.mem_base(reg, RSP_CODE, off.disp()),
            Mem::Indirect(base) => self.mem_base(reg, base.code(), 0),
            Mem::BaseDisp { base, disp } => self.mem_base(reg, base.code(), disp),
            Mem::Indexed { base, index, scale, disp } => {
                self.mem_indexed(reg, base.code(), index, scale, disp)
            }
        }
    }

    // An x87 memory form uses REX only for extended address registers.
    fn x87_mem(&mut self, opcode: u8, ext: u8, addr: Mem) {
        self.rex_mem(false, 0, addr, false);
        self.b(opcode);
        self.mem(ext, addr);
    }

    // Legacy prefixes (`lock`, `0x66`) and REX for a sized `r/m, r` op.
    fn mem_reg_prefix(&mut self, lock: bool, width: ScalarWidth, reg: Reg, addr: Mem) {
        if lock {
            self.b(0xF0);
        }
        if width == ScalarWidth::B2 {
            self.b(0x66);
        }
        self.rex_mem(
            width == ScalarWidth::B8,
            reg.code(),
            addr,
            width == ScalarWidth::B1 && reg.code() >= 4,
        );
    }
}

// Shared x86-64 `movzx`/`movsx`/`movsxd` opcode bytes for narrow loads and
// register extensions (B4 + Zero uses 32-bit `mov` separately).
fn movx_opcode(width: NarrowWidth, ext: Extend) -> &'static [u8] {
    match (width, ext) {
        (NarrowWidth::B1, Extend::Zero) => &[0x0F, 0xB6],
        (NarrowWidth::B1, Extend::Sign) => &[0x0F, 0xBE],
        (NarrowWidth::B2, Extend::Zero) => &[0x0F, 0xB7],
        (NarrowWidth::B2, Extend::Sign) => &[0x0F, 0xBF],
        (NarrowWidth::B4, Extend::Sign) => &[0x63],
        (NarrowWidth::B4, Extend::Zero) => unreachable!("B4+Zero encodes as 32-bit mov"),
    }
}

impl InstSink for Encoder {
    type Output = EncodedFunc;

    fn emit(&mut self, inst: &MInst) {
        match *inst {
            MInst::FrameEvent(event) => self.frame_events.push((self.out.len(), event)),
            MInst::PushRbp => self.b(0x55),
            MInst::MovRbpRsp => {
                self.rex_w(RSP_CODE, RBP_CODE);
                self.b(0x89);
                self.modrm(0b11, RSP_CODE, RBP_CODE);
            }
            MInst::SubRsp(size) => {
                self.rex_w(0, RSP_CODE);
                self.b(0x81);
                self.modrm(0b11, 5, RSP_CODE);
                self.le32(size.bytes());
            }
            MInst::AndRsp(mask) => {
                self.rex_w(0, RSP_CODE);
                self.b(0x81);
                self.modrm(0b11, 4, RSP_CODE);
                self.le32(mask);
            }
            MInst::ReadRsp(dst) => {
                self.rex_w(RSP_CODE, dst.code());
                self.b(0x89);
                self.modrm(0b11, RSP_CODE, dst.code());
            }
            MInst::ReadRbp(dst) => {
                self.rex_w(RBP_CODE, dst.code());
                self.b(0x89);
                self.modrm(0b11, RBP_CODE, dst.code());
            }
            MInst::WriteRsp(src) => {
                self.rex_w(src.code(), RSP_CODE);
                self.b(0x89);
                self.modrm(0b11, src.code(), RSP_CODE);
            }
            MInst::Leave => self.b(0xC9),
            MInst::RepMovsb => {
                self.b(0xF3);
                self.b(0xA4);
            }
            MInst::Ud2 => {
                self.b(0x0F);
                self.b(0x0B);
            }
            MInst::RawAsm(ref raw) => {
                let base = self.out.len();
                self.out.extend_from_slice(&raw.bytes);
                for r in &raw.relocs {
                    self.relocs.push(Reloc {
                        offset: base + r.offset,
                        symbol: r.symbol.clone(),
                        kind: r.kind,
                        addend: r.addend,
                    });
                }
                for &(off, label) in &raw.fixups {
                    self.fixups.push((base + off, label));
                }
            }
            MInst::Mfence => {
                self.out.extend_from_slice(&[0x0F, 0xAE, 0xF0]);
            }
            MInst::Lfence => {
                self.out.extend_from_slice(&[0x0F, 0xAE, 0xE8]);
            }
            MInst::XchgMem { addr, reg, width } => {
                self.mem_reg_prefix(false, width, reg, addr);
                self.b(if width == ScalarWidth::B1 { 0x86 } else { 0x87 });
                self.mem(reg.code(), addr);
            }
            MInst::LockXadd { addr, reg, width } => {
                self.mem_reg_prefix(true, width, reg, addr);
                let op = if width == ScalarWidth::B1 {
                    [0x0F, 0xC0]
                } else {
                    [0x0F, 0xC1]
                };
                self.out.extend_from_slice(&op);
                self.mem(reg.code(), addr);
            }
            MInst::LockCmpXchg { addr, src, width } => {
                self.mem_reg_prefix(true, width, src, addr);
                let op = if width == ScalarWidth::B1 {
                    [0x0F, 0xB0]
                } else {
                    [0x0F, 0xB1]
                };
                self.out.extend_from_slice(&op);
                self.mem(src.code(), addr);
            }
            MInst::LockAlu { op, addr, src, width } => {
                self.mem_reg_prefix(true, width, src, addr);
                let base = match op {
                    AtomicRmwOp::Add => 0x00,
                    AtomicRmwOp::Or => 0x08,
                    AtomicRmwOp::And => 0x20,
                    AtomicRmwOp::Sub => 0x28,
                    AtomicRmwOp::Xor => 0x30,
                };
                self.b(base + u8::from(width != ScalarWidth::B1));
                self.mem(src.code(), addr);
            }
            MInst::Ret => self.b(0xC3),
            MInst::MovImm { dst, imm } => {
                if let Ok(imm32) = i32::try_from(imm) {
                    // `mov r/m64, imm32` sign-extends the 32-bit immediate.
                    self.rex_w(0, dst.code());
                    self.b(0xC7);
                    self.modrm(0b11, 0, dst.code());
                    self.le32(imm32);
                } else {
                    self.rex_w(0, dst.code());
                    self.b(0xB8 + (dst.code() & 7));
                    self.out.extend_from_slice(&imm.to_le_bytes());
                }
            }
            MInst::MovRR { dst, src } => {
                self.rex_w(src.code(), dst.code());
                self.b(0x89);
                self.modrm(0b11, src.code(), dst.code());
            }
            MInst::FMov { dst, src, width } => {
                self.b(sse_prefix(width).0);
                self.rex(false, dst.code(), src.code(), false);
                self.out.extend_from_slice(&[0x0F, 0x10]);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::Load { dst, addr, mode } => {
                // Unsigned 32-bit loads target a 32-bit register so the CPU
                // zero-extends into the upper 32 bits without REX.W.
                let wide = !matches!(
                    mode,
                    LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Zero }
                );
                self.rex_mem(wide, dst.code(), addr, false);
                match mode {
                    LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Zero }
                    | LoadMode::Qword => self.b(0x8B),
                    LoadMode::Narrow { width, ext } => {
                        self.out.extend_from_slice(movx_opcode(width, ext));
                    }
                }
                self.mem(dst.code(), addr);
            }
            MInst::Store { addr, src, width } => {
                // Legacy operand-size prefix precedes REX.
                if width == ScalarWidth::B2 {
                    self.b(0x66);
                }
                // Addressing `sil`/`dil` requires an explicit REX prefix even
                // when no REX.W/R/B bits are set.
                self.rex_mem(
                    width == ScalarWidth::B8,
                    src.code(),
                    addr,
                    width == ScalarWidth::B1 && src.code() >= 4,
                );
                self.b(if width == ScalarWidth::B1 { 0x88 } else { 0x89 });
                self.mem(src.code(), addr);
            }
            MInst::StoreImm { addr, imm, width } => {
                if width == ScalarWidth::B2 {
                    self.b(0x66);
                }
                self.rex_mem(width == ScalarWidth::B8, 0, addr, false);
                self.b(if width == ScalarWidth::B1 { 0xC6 } else { 0xC7 });
                self.mem(0, addr);
                match width {
                    ScalarWidth::B1 => self.b(imm as u8),
                    ScalarWidth::B2 => self.out.extend_from_slice(&(imm as u16).to_le_bytes()),
                    ScalarWidth::B4 | ScalarWidth::B8 => self.le32(imm),
                }
            }
            MInst::LeaFrame { dst, offset } => {
                self.rex_w(dst.code(), RBP_CODE);
                self.b(0x8D);
                self.mem_base(dst.code(), RBP_CODE, offset.disp());
            }
            MInst::Lea { dst, addr } => {
                self.rex_mem(true, dst.code(), addr, false);
                self.b(0x8D);
                self.mem(dst.code(), addr);
            }
            MInst::Lea32 { dst, addr } => {
                self.rex_mem(false, dst.code(), addr, false);
                self.b(0x8D);
                self.mem(dst.code(), addr);
            }
            MInst::LoadGot { dst, ref sym } => {
                // ModRM mod=00 rm=101 is `[rip + disp32]`
                self.rex_w(dst.code(), 0);
                self.b(0x8B);
                self.modrm(0b00, dst.code(), RBP_CODE);
                self.relocs.push(Reloc {
                    offset: self.out.len(),
                    symbol: sym.clone(),
                    kind: RelocKind::GotPcRelX,
                    addend: -4,
                });
                self.le32(0);
            }
            MInst::LeaSymbol { dst, ref sym } => {
                self.rex_w(dst.code(), 0);
                self.b(0x8D);
                self.modrm(0b00, dst.code(), RBP_CODE);
                self.relocs.push(Reloc {
                    offset: self.out.len(),
                    symbol: sym.clone(),
                    kind: RelocKind::PcRel32,
                    addend: -4,
                });
                self.le32(0);
            }
            MInst::LeaLabel { dst, target } => {
                self.rex_w(dst.code(), 0);
                self.b(0x8D);
                self.modrm(0b00, dst.code(), RBP_CODE);
                self.fixups.push((self.out.len(), target));
                self.le32(0);
            }
            MInst::LeaJumpTable { dst, ref targets, .. } => {
                self.rex_w(dst.code(), 0);
                self.b(0x8D);
                self.modrm(0b00, dst.code(), RBP_CODE);
                self.jump_tables.push((self.out.len(), targets.clone()));
                self.le32(0);
            }
            MInst::LoadThreadPtr { dst } => {
                // `mov dst, qword ptr fs:[0]`: FS segment override + SIB disp32-only (0x25)
                self.b(0x64);
                self.rex_w(dst.code(), 0);
                self.b(0x8B);
                self.modrm(0b00, dst.code(), RSP_CODE);
                self.b(0x25);
                self.le32(0);
            }
            MInst::AddTlsOffset { dst, ref sym } => {
                // `add r/m64, imm32` (sign-extended): TP-relative offsets are negative
                self.rex_w(0, dst.code());
                self.b(0x81);
                self.modrm(0b11, 0, dst.code());
                self.relocs.push(Reloc {
                    offset: self.out.len(),
                    symbol: sym.clone(),
                    kind: RelocKind::Tpoff32,
                    addend: 0,
                });
                self.le32(0);
            }
            MInst::LoadGotTls { dst, ref sym } => {
                // `mov dst, qword ptr [rip + sym@GOTTPOFF]`: canonical IE form
                self.rex_w(dst.code(), 0);
                self.b(0x8B);
                self.modrm(0b00, dst.code(), RBP_CODE);
                self.relocs.push(Reloc {
                    offset: self.out.len(),
                    symbol: sym.clone(),
                    kind: RelocKind::GotTpoff,
                    addend: -4,
                });
                self.le32(0);
            }
            MInst::CallTlsDesc { ref sym } => {
                self.out.extend_from_slice(&[0x48, 0x8d, 0x05]); // lea rax, [rip+disp32]
                self.relocs.push(Reloc {
                    offset: self.out.len(),
                    symbol: sym.clone(),
                    kind: RelocKind::TlsDesc,
                    addend: -4,
                });
                self.le32(0);
                self.relocs.push(Reloc {
                    offset: self.out.len(),
                    symbol: sym.clone(),
                    kind: RelocKind::TlsDescCall,
                    addend: 0,
                });
                self.out.extend_from_slice(&[0xff, 0x10]); // call [rax]
            }
            MInst::LeaRsp { dst, offset } => {
                self.rex_w(dst.code(), RSP_CODE);
                self.b(0x8D);
                self.mem_base(dst.code(), RSP_CODE, offset.disp());
            }
            MInst::Alu { op, dst, src } => {
                self.rex_w(src.code(), dst.code());
                self.b(op.encoding().0);
                self.modrm(0b11, src.code(), dst.code());
            }
            MInst::Alu32 { op, dst, src } => {
                self.rex(false, src.code(), dst.code(), false);
                self.b(op.encoding().0);
                self.modrm(0b11, src.code(), dst.code());
            }
            MInst::AluImm { op, dst, imm } => {
                let ext = op.imm_extension();
                self.rex_w(0, dst.code());
                if let Ok(short) = i8::try_from(imm) {
                    self.b(0x83);
                    self.modrm(3, ext, dst.code());
                    self.b(short as u8);
                } else {
                    if dst == Reg::Rax {
                        self.b(0x05 + 8 * ext);
                    } else {
                        self.b(0x81);
                        self.modrm(3, ext, dst.code());
                    }
                    self.le32(imm);
                }
            }
            MInst::AluImm32 { op, dst, imm } => {
                let ext = op.imm_extension();
                self.rex(false, 0, dst.code(), false);
                if let Ok(short) = i8::try_from(imm) {
                    self.b(0x83);
                    self.modrm(3, ext, dst.code());
                    self.b(short as u8);
                } else {
                    if dst == Reg::Rax {
                        self.b(0x05 + 8 * ext);
                    } else {
                        self.b(0x81);
                        self.modrm(3, ext, dst.code());
                    }
                    self.le32(imm);
                }
            }
            MInst::IMul { dst, src } => {
                self.rex_w(dst.code(), src.code());
                self.b(0x0F);
                self.b(0xAF);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::IMul32 { dst, src } => {
                self.rex(false, dst.code(), src.code(), false);
                self.b(0x0F);
                self.b(0xAF);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::IMulImm { dst, src, imm } => {
                self.rex_w(dst.code(), src.code());
                if let Ok(short) = i8::try_from(imm) {
                    self.b(0x6B);
                    self.modrm(0b11, dst.code(), src.code());
                    self.b(short as u8);
                } else {
                    self.b(0x69);
                    self.modrm(0b11, dst.code(), src.code());
                    self.le32(imm);
                }
            }
            MInst::IMulImm32 { dst, src, imm } => {
                self.rex(false, dst.code(), src.code(), false);
                if let Ok(short) = i8::try_from(imm) {
                    self.b(0x6B);
                    self.modrm(0b11, dst.code(), src.code());
                    self.b(short as u8);
                } else {
                    self.b(0x69);
                    self.modrm(0b11, dst.code(), src.code());
                    self.le32(imm);
                }
            }
            MInst::Mul { src } => {
                self.rex_w(0, src.code());
                self.b(0xF7);
                self.modrm(0b11, 4, src.code());
            }
            MInst::Neg { dst } => {
                self.rex_w(0, dst.code());
                self.b(0xF7);
                self.modrm(0b11, 3, dst.code());
            }
            MInst::Neg32 { dst } => {
                self.rex(false, 0, dst.code(), false);
                self.b(0xF7);
                self.modrm(0b11, 3, dst.code());
            }
            MInst::Cqo => {
                self.b(0x48);
                self.b(0x99);
            }
            MInst::Cdq => {
                self.b(0x99);
            }
            MInst::Idiv { src } => {
                self.rex_w(0, src.code());
                self.b(0xF7);
                self.modrm(0b11, 7, src.code());
            }
            MInst::Idiv32 { src } => {
                self.rex(false, 0, src.code(), false);
                self.b(0xF7);
                self.modrm(0b11, 7, src.code());
            }
            MInst::Div { src } => {
                self.rex_w(0, src.code());
                self.b(0xF7);
                self.modrm(0b11, 6, src.code());
            }
            MInst::Div32 { src } => {
                self.rex(false, 0, src.code(), false);
                self.b(0xF7);
                self.modrm(0b11, 6, src.code());
            }
            MInst::Shift { op, dst } => {
                self.rex_w(0, dst.code());
                self.b(0xD3);
                self.modrm(0b11, op.encoding().0, dst.code());
            }
            MInst::Shift32 { op, dst } => {
                self.rex(false, 0, dst.code(), false);
                self.b(0xD3);
                self.modrm(0b11, op.encoding().0, dst.code());
            }
            MInst::ShiftImm { op, dst, amount } => {
                debug_assert!(amount < 64, "shift count {amount} out of range");
                self.rex_w(0, dst.code());
                self.b(if amount == 1 { 0xD1 } else { 0xC1 });
                self.modrm(0b11, op.encoding().0, dst.code());
                if amount != 1 {
                    self.b(amount);
                }
            }
            MInst::ShiftImm32 { op, dst, amount } => {
                debug_assert!(amount < 32, "shift count {amount} out of range");
                self.rex(false, 0, dst.code(), false);
                self.b(if amount == 1 { 0xD1 } else { 0xC1 });
                self.modrm(0b11, op.encoding().0, dst.code());
                if amount != 1 {
                    self.b(amount);
                }
            }
            MInst::ShldCl { dst, src } => {
                self.rex_w(src.code(), dst.code());
                self.b(0x0F);
                self.b(0xA5);
                self.modrm(0b11, src.code(), dst.code());
            }
            MInst::ShrdCl { dst, src } => {
                self.rex_w(src.code(), dst.code());
                self.b(0x0F);
                self.b(0xAD);
                self.modrm(0b11, src.code(), dst.code());
            }
            MInst::ShldImm { dst, src, amount } => {
                debug_assert!(amount < 64, "shld count {amount} out of range");
                self.rex_w(src.code(), dst.code());
                self.b(0x0F);
                self.b(0xA4);
                self.modrm(0b11, src.code(), dst.code());
                self.b(amount);
            }
            MInst::ShrdImm { dst, src, amount } => {
                debug_assert!(amount < 64, "shrd count {amount} out of range");
                self.rex_w(src.code(), dst.code());
                self.b(0x0F);
                self.b(0xAC);
                self.modrm(0b11, src.code(), dst.code());
                self.b(amount);
            }
            MInst::CmovCc { cc, dst, src } => {
                self.rex_w(dst.code(), src.code());
                self.b(0x0F);
                self.b(0x40 + cc.encoding().0);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::SetCc { cc, dst } => {
                self.rex(false, 0, dst.code(), dst.code() >= 4);
                self.b(0x0F);
                self.b(0x90 + cc.encoding().0);
                self.modrm(0b11, 0, dst.code());
            }
            MInst::Extend { dst, src, width, ext } => match (width, ext) {
                (NarrowWidth::B4, Extend::Zero) => {
                    // A 32-bit register write implicitly zero-extends to 64 bits.
                    self.rex(false, src.code(), dst.code(), false);
                    self.b(0x89);
                    self.modrm(0b11, src.code(), dst.code());
                }
                (width, ext) => {
                    self.rex_w(dst.code(), src.code());
                    self.out.extend_from_slice(movx_opcode(width, ext));
                    self.modrm(0b11, dst.code(), src.code());
                }
            },
            MInst::Label(LabelId(n)) => {
                let n = n as usize;
                if n >= self.labels.len() {
                    self.labels.resize(n + 1, None);
                }
                assert!(
                    self.labels[n].is_none(),
                    "duplicate label bb{n} in function `{}`",
                    self.name
                );
                self.labels[n] = Some(self.out.len());
            }
            MInst::Jmp(target) => {
                self.b(0xE9);
                self.fixups.push((self.out.len(), target));
                self.le32(0);
            }
            MInst::JmpIndirect { target } => {
                self.rex(false, 0, target.code(), false);
                self.b(0xff);
                self.modrm(3, 4, target.code());
            }
            MInst::JmpMem { addr } => {
                self.rex_mem(false, 0, addr, false);
                self.b(0xff);
                self.mem(4, addr);
            }
            MInst::JmpCc { cc, target } => {
                self.b(0x0F);
                self.b(0x80 + cc.encoding().0);
                self.fixups.push((self.out.len(), target));
                self.le32(0);
            }
            MInst::Test { a, b } => {
                self.rex_w(b.code(), a.code());
                self.b(0x85);
                self.modrm(0b11, b.code(), a.code());
            }
            MInst::TestImm { reg, imm } => {
                self.rex_w(0, reg.code());
                if reg == Reg::Rax {
                    self.b(0xa9);
                } else {
                    self.b(0xf7);
                    self.modrm(3, 0, reg.code());
                }
                self.le32(imm);
            }
            MInst::Call { ref callee } => {
                self.b(0xE8);
                // x86-64 rel32 is relative to the end of its 4-byte field.
                self.relocs.push(Reloc {
                    offset: self.out.len(),
                    symbol: callee.clone(),
                    kind: RelocKind::PltRel32,
                    addend: -4,
                });
                self.le32(0);
            }
            // SSE forms: the mandatory prefix precedes REX, then `0F op`.
            MInst::FLoad { dst, addr, width } if width == FloatWidth::F16 => {
                // no SSE half load exists: zero the register, insert the word
                self.b(0x66);
                self.rex(false, dst.code(), dst.code(), false);
                self.out.extend_from_slice(&[0x0F, 0xEF]);
                self.modrm(0b11, dst.code(), dst.code());
                self.b(0x66);
                self.rex_mem(false, dst.code(), addr, false);
                self.out.extend_from_slice(&[0x0F, 0xC4]);
                self.mem(dst.code(), addr);
                self.b(0);
            }
            MInst::FLoad { dst, addr, width } => {
                self.b(sse_prefix(width).0);
                self.rex_mem(false, dst.code(), addr, false);
                self.out.extend_from_slice(&[0x0F, 0x10]);
                self.mem(dst.code(), addr);
            }
            MInst::FStore { addr, src, width } if width == FloatWidth::F16 => {
                // no store-word form exists: extract to the (reserved,
                // never-allocated) rax and store its low word
                self.b(0x66);
                self.rex(false, 0, src.code(), false);
                self.out.extend_from_slice(&[0x0F, 0xC5]);
                self.modrm(0b11, 0, src.code());
                self.b(0);
                self.b(0x66);
                self.rex_mem(false, 0, addr, false);
                self.out.push(0x89);
                self.mem(0, addr);
            }
            MInst::FStore { addr, src, width } => {
                self.b(sse_prefix(width).0);
                self.rex_mem(false, src.code(), addr, false);
                self.out.extend_from_slice(&[0x0F, 0x11]);
                self.mem(src.code(), addr);
            }
            MInst::MovqToXmm { dst, src } => {
                self.b(0x66);
                self.rex_w(dst.code(), src.code());
                self.out.extend_from_slice(&[0x0F, 0x6E]);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::MovqFromXmm { dst, src } => {
                self.b(0x66);
                self.rex_w(src.code(), dst.code());
                self.out.extend_from_slice(&[0x0F, 0x7E]);
                self.modrm(0b11, src.code(), dst.code());
            }
            MInst::FAlu { op, width, dst, src } => {
                self.b(sse_prefix(width).0);
                self.rex(false, dst.code(), src.code(), false);
                self.out.extend_from_slice(&[0x0F, op.encoding().0]);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::Comi { width, a, b, signaling } => {
                if width == FloatWidth::F64 {
                    self.b(0x66);
                }
                self.rex(false, a.code(), b.code(), false);
                self.out
                    .extend_from_slice(&[0x0F, if signaling { 0x2F } else { 0x2E }]);
                self.modrm(0b11, a.code(), b.code());
            }
            MInst::CvtIntToF { width, dst, src } => {
                self.b(sse_prefix(width).0);
                self.rex_w(dst.code(), src.code());
                self.out.extend_from_slice(&[0x0F, 0x2A]);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::CvtFToInt { width, dst, src } => {
                self.b(sse_prefix(width).0);
                self.rex_w(dst.code(), src.code());
                self.out.extend_from_slice(&[0x0F, 0x2C]);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::CvtFToF { to, dst, src } => {
                // the prefix names the *source* precision
                let from = match to {
                    FloatWidth::F32 => FloatWidth::F64,
                    FloatWidth::F64 => FloatWidth::F32,
                    FloatWidth::F128 | FloatWidth::F16 => FloatWidth::F64,
                };
                self.b(sse_prefix(from).0);
                self.rex(false, dst.code(), src.code(), false);
                self.out.extend_from_slice(&[0x0F, 0x5A]);
                self.modrm(0b11, dst.code(), src.code());
            }
            MInst::CallIndirect { target } => {
                // `FF /2`: call r/m64 (64-bit operand size by default)
                self.rex(false, 0, target.code(), false);
                self.b(0xFF);
                self.modrm(0b11, 2, target.code());
            }
            MInst::Fld { addr, fmt } => {
                let (opcode, ext, ..) = fmt.load();
                self.x87_mem(opcode, ext, addr);
            }
            MInst::Fstp { addr, fmt } => {
                let (opcode, ext, ..) = fmt.store_pop();
                self.x87_mem(opcode, ext, addr);
            }
            MInst::Fnstcw { addr } => self.x87_mem(0xD9, 7, addr),
            MInst::Fldcw { addr } => self.x87_mem(0xD9, 5, addr),
            MInst::Fnstenv { addr } => self.x87_mem(0xD9, 6, addr),
            MInst::Fldenv { addr } => self.x87_mem(0xD9, 4, addr),
            MInst::FnstswAx => self.out.extend_from_slice(&[0xDF, 0xE0]),
            MInst::Fnclex => self.out.extend_from_slice(&[0xDB, 0xE2]),
            MInst::Stmxcsr { addr } | MInst::Ldmxcsr { addr } => {
                let ext = if matches!(inst, MInst::Stmxcsr { .. }) {
                    3
                } else {
                    2
                };
                self.rex_mem(false, ext, addr, false);
                self.out.extend_from_slice(&[0x0F, 0xAE]);
                self.mem(ext, addr);
            }
            MInst::FArithP { op } => self.out.extend_from_slice(&[0xDE, op.x87_popping().0]),
            MInst::Fchs => self.out.extend_from_slice(&[0xD9, 0xE0]),
            MInst::Fcomip => self.out.extend_from_slice(&[0xDF, 0xF1]),
            MInst::Fucomip => self.out.extend_from_slice(&[0xDF, 0xE9]),
            MInst::FPop => self.out.extend_from_slice(&[0xDD, 0xD8]),
        }
    }

    fn finish(mut self) -> EncodedFunc {
        for &(pos, LabelId(target)) in &self.fixups {
            let target_pos = self
                .labels
                .get(target as usize)
                .and_then(|&o| o)
                .expect("every jump target label was emitted");
            let disp = (target_pos as isize)
                .checked_sub(pos as isize + 4)
                .and_then(|d| i32::try_from(d).ok())
                .expect("jump displacement exceeded rel32 range");
            self.out[pos..pos + 4].copy_from_slice(&disp.to_le_bytes());
        }
        let jump_tables = self
            .jump_tables
            .into_iter()
            .map(|(displacement, labels)| {
                let targets = labels
                    .into_iter()
                    .map(|LabelId(id)| {
                        self.labels
                            .get(id as usize)
                            .copied()
                            .flatten()
                            .expect("every jump-table target label was emitted")
                    })
                    .collect();
                EncodedJumpTable { displacement, targets }
            })
            .collect();
        let exported_labels = std::mem::take(&mut self.exported_labels);
        let label_offsets = exported_labels
            .into_iter()
            .map(|(c_label, LabelId(id))| {
                let off = self
                    .labels
                    .get(id as usize)
                    .copied()
                    .flatten()
                    .expect("every exported label was emitted");
                (c_label, off)
            })
            .collect();
        EncodedFunc {
            name: self.name,
            linkage: self.linkage,
            weak: self.weak,
            visibility: self.visibility,
            emission: Default::default(),
            bytes: self.out.0,
            relocs: self.relocs,
            jump_tables,
            label_offsets,
            frame_events: self.frame_events,
        }
    }
}

fn patch_data_chunks(chunks: &mut Vec<DataChunk>, offset: usize, patch: &[u8]) {
    let end = offset + patch.len();
    let mut out = Vec::with_capacity(chunks.len() + 2);
    let mut pos = 0usize;
    for chunk in std::mem::take(chunks) {
        let len = chunk.len();
        let chunk_end = pos + len;
        if chunk_end <= offset || pos >= end {
            out.push(chunk);
        } else {
            let ov_start = offset.max(pos);
            let ov_end = end.min(chunk_end);
            let pre = ov_start - pos;
            let suf = chunk_end - ov_end;
            match chunk {
                DataChunk::Zero(_) => {
                    if pre > 0 {
                        out.push(DataChunk::Zero(pre));
                    }
                    out.push(DataChunk::Bytes(
                        patch[ov_start - offset..ov_end - offset].to_vec(),
                    ));
                    if suf > 0 {
                        out.push(DataChunk::Zero(suf));
                    }
                }
                DataChunk::Bytes(mut bytes) => {
                    bytes[pre..pre + (ov_end - ov_start)]
                        .copy_from_slice(&patch[ov_start - offset..ov_end - offset]);
                    out.push(DataChunk::Bytes(bytes));
                }
            }
        }
        pos = chunk_end;
    }
    *chunks = out;
}

pub fn encode_program(program: MProgram) -> EncodedProgram {
    let funcs: Vec<EncodedFunc> = program
        .funcs
        .iter()
        .map(|f| {
            let mut enc = Encoder::new(&f.name, f.linkage, f.weak, f.visibility);
            enc.exported_labels = f.exported_labels.clone();
            let mut encoded = f.consume(enc);
            encoded.emission = f.emission.clone();
            encoded
        })
        .collect();
    let mut data = program.data;
    let has_diffs = data.iter().any(|d| {
        d.relocs
            .iter()
            .any(|r| matches!(r.target, DataRelocTarget::LabelDiff { .. }))
    });
    if has_diffs {
        let label_map: std::collections::HashMap<(&str, crate::types::LabelId), usize> = funcs
            .iter()
            .flat_map(|f| {
                f.label_offsets
                    .iter()
                    .map(move |&(l, off)| ((f.name.as_str(), l), off))
            })
            .collect();
        for item in &mut data {
            let mut kept = Vec::with_capacity(item.relocs.len());
            for reloc in std::mem::take(&mut item.relocs) {
                if let DataRelocTarget::LabelDiff { func_name, lhs, rhs, width } = reloc.target {
                    let lhs_off = label_map[&(func_name.as_str(), lhs)] as i64;
                    let rhs_off = label_map[&(func_name.as_str(), rhs)] as i64;
                    let val = lhs_off.wrapping_sub(rhs_off).wrapping_add(reloc.addend);
                    patch_data_chunks(
                        &mut item.chunks,
                        reloc.offset,
                        &val.to_le_bytes()[..usize::from(width)],
                    );
                } else {
                    kept.push(reloc);
                }
            }
            item.relocs = kept;
        }
    }
    EncodedProgram {
        funcs,
        data,
        aliases: program.aliases,
        asm_fragments: program.asm_fragments,
        weak_undefined: program.weak_undefined,
        undef_visibility: program.undef_visibility,
    }
}

// ----- textual assembly renderer -------------------------------------------

struct AsmRenderer {
    out: String,
    func_index: usize,
}

impl AsmRenderer {
    fn new(name: &str, func_index: usize) -> Self {
        Self { out: format!("{name}:\n"), func_index }
    }
}

fn width_reg(width: ScalarWidth, reg: Reg) -> (&'static str, &'static str) {
    match width {
        ScalarWidth::B1 => ("byte", reg.name8()),
        ScalarWidth::B2 => ("word", reg.name16()),
        ScalarWidth::B4 => ("dword", reg.name32()),
        ScalarWidth::B8 => ("qword", reg.name64()),
    }
}

impl InstSink for AsmRenderer {
    type Output = String;

    fn emit(&mut self, inst: &MInst) {
        use std::fmt::Write;
        let idx = self.func_index;
        if let MInst::Label(LabelId(n)) = inst {
            let _ = writeln!(self.out, ".LBB{idx}_{n}:");
            return;
        }
        if matches!(inst, MInst::FrameEvent(_)) {
            return;
        }
        self.out.push_str("    ");
        match inst {
            MInst::FrameEvent(_) => unreachable!("handled above"),
            MInst::PushRbp => self.out.push_str("push rbp"),
            MInst::MovRbpRsp => self.out.push_str("mov rbp, rsp"),
            MInst::SubRsp(size) => {
                let _ = write!(self.out, "sub rsp, {}", size.bytes());
            }
            MInst::AndRsp(mask) => {
                let _ = write!(self.out, "and rsp, {mask}");
            }
            MInst::ReadRsp(dst) => {
                let _ = write!(self.out, "mov {}, rsp", dst.name64());
            }
            MInst::ReadRbp(dst) => {
                let _ = write!(self.out, "mov {}, rbp", dst.name64());
            }
            MInst::WriteRsp(src) => {
                let _ = write!(self.out, "mov rsp, {}", src.name64());
            }
            MInst::Leave => self.out.push_str("leave"),
            MInst::RepMovsb => self.out.push_str("rep movsb"),
            MInst::Ud2 => self.out.push_str("ud2"),
            MInst::RawAsm(raw) => {
                let _ = write!(self.out, "#APP\n    {}\n    #NO_APP", raw.text);
            }
            MInst::Mfence => self.out.push_str("mfence"),
            MInst::Lfence => self.out.push_str("lfence"),
            MInst::XchgMem { addr, reg, width } => {
                let (size_name, r) = width_reg(*width, *reg);
                let _ = write!(self.out, "xchg {size_name} ptr {addr}, {r}");
            }
            MInst::LockXadd { addr, reg, width } => {
                let (size_name, r) = width_reg(*width, *reg);
                let _ = write!(self.out, "lock xadd {size_name} ptr {addr}, {r}");
            }
            MInst::LockCmpXchg { addr, src, width } => {
                let (size_name, r) = width_reg(*width, *src);
                let _ = write!(self.out, "lock cmpxchg {size_name} ptr {addr}, {r}");
            }
            MInst::LockAlu { op, addr, src, width } => {
                let (size_name, r) = width_reg(*width, *src);
                let _ = write!(self.out, "lock {op} {size_name} ptr {addr}, {r}");
            }
            MInst::Ret => self.out.push_str("ret"),
            MInst::MovImm { dst, imm } => {
                let _ = write!(self.out, "mov {}, {imm}", dst.name64());
            }
            MInst::MovRR { dst, src } => {
                let _ = write!(self.out, "mov {}, {}", dst.name64(), src.name64());
            }
            MInst::FMov { dst, src, width } => {
                let _ = write!(self.out, "mov{} {dst}, {src}", sse_prefix(*width).1);
            }
            MInst::Load { dst, addr, mode } => {
                let (op, width, reg) = match mode {
                    LoadMode::Narrow { width: NarrowWidth::B1, ext: Extend::Zero } => {
                        ("movzx", "byte", dst.name64())
                    }
                    LoadMode::Narrow { width: NarrowWidth::B1, ext: Extend::Sign } => {
                        ("movsx", "byte", dst.name64())
                    }
                    LoadMode::Narrow { width: NarrowWidth::B2, ext: Extend::Zero } => {
                        ("movzx", "word", dst.name64())
                    }
                    LoadMode::Narrow { width: NarrowWidth::B2, ext: Extend::Sign } => {
                        ("movsx", "word", dst.name64())
                    }
                    LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Zero } => {
                        ("mov", "dword", dst.name32())
                    }
                    LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Sign } => {
                        ("movsxd", "dword", dst.name64())
                    }
                    LoadMode::Qword => ("mov", "qword", dst.name64()),
                };
                let _ = write!(self.out, "{op} {reg}, {width} ptr {addr}");
            }
            MInst::Store { addr, src, width } => {
                let (size_name, reg) = match width {
                    ScalarWidth::B1 => ("byte", src.name8()),
                    ScalarWidth::B2 => ("word", src.name16()),
                    ScalarWidth::B4 => ("dword", src.name32()),
                    ScalarWidth::B8 => ("qword", src.name64()),
                };
                let _ = write!(self.out, "mov {size_name} ptr {addr}, {reg}");
            }
            &MInst::StoreImm { addr, imm, width } => {
                let (size_name, imm) = match width {
                    ScalarWidth::B1 => ("byte", i32::from(imm as i8)),
                    ScalarWidth::B2 => ("word", i32::from(imm as i16)),
                    ScalarWidth::B4 => ("dword", imm),
                    ScalarWidth::B8 => ("qword", imm),
                };
                let _ = write!(self.out, "mov {size_name} ptr {addr}, {imm}");
            }
            MInst::LeaFrame { dst, offset } => {
                let _ = write!(self.out, "lea {}, [rbp{:+}]", dst.name64(), offset.disp());
            }
            MInst::Lea { dst, addr } => {
                let _ = write!(self.out, "lea {}, {addr}", dst.name64());
            }
            MInst::Lea32 { dst, addr } => {
                let _ = write!(self.out, "lea {}, {addr}", dst.name32());
            }
            MInst::LoadGot { dst, sym } => {
                let _ = write!(
                    self.out,
                    "mov {}, qword ptr [rip + {sym}@GOTPCREL]",
                    dst.name64()
                );
            }
            MInst::LeaSymbol { dst, sym } => {
                let _ = write!(self.out, "lea {}, [rip + {sym}]", dst.name64());
            }
            MInst::LeaLabel { dst, target: LabelId(n) } => {
                let _ = write!(self.out, "lea {}, [rip + .L{idx}_{n}]", dst.name64());
            }
            MInst::LeaJumpTable { dst, label: LabelId(id), targets } => {
                let table = format!(".LJTI{idx}_{id}");
                let _ = writeln!(self.out, "lea {}, [rip + {table}]", dst.name64());
                let _ = writeln!(self.out, ".pushsection .rodata\n.p2align 2\n{table}:");
                for LabelId(n) in targets {
                    let _ = writeln!(self.out, "    .long .LBB{idx}_{n} - {table}");
                }
                self.out.push_str(".popsection");
            }
            MInst::LoadThreadPtr { dst } => {
                let _ = write!(self.out, "mov {}, qword ptr fs:[0]", dst.name64());
            }
            MInst::AddTlsOffset { dst, sym } => {
                let _ = write!(self.out, "add {}, {sym}@TPOFF", dst.name64());
            }
            MInst::LoadGotTls { dst, sym } => {
                let _ = write!(
                    self.out,
                    "mov {}, qword ptr [rip + {sym}@GOTTPOFF]",
                    dst.name64()
                );
            }
            MInst::CallTlsDesc { sym } => {
                let _ = write!(
                    self.out,
                    "lea rax, [rip + {sym}@TLSDESC]\n    call [QWORD PTR [rax+{sym}@TLSCALL]]"
                );
            }
            MInst::LeaRsp { dst, offset } => {
                let _ = write!(self.out, "lea {}, [rsp+{}]", dst.name64(), offset.disp());
            }
            MInst::Alu { op, dst, src } => {
                let _ = write!(
                    self.out,
                    "{} {}, {}",
                    op.encoding().1,
                    dst.name64(),
                    src.name64()
                );
            }
            MInst::Alu32 { op, dst, src } => {
                let _ = write!(
                    self.out,
                    "{} {}, {}",
                    op.encoding().1,
                    dst.name32(),
                    src.name32()
                );
            }
            MInst::AluImm { op, dst, imm } => {
                let _ = write!(self.out, "{} {}, {imm}", op.encoding().1, dst.name64());
            }
            MInst::AluImm32 { op, dst, imm } => {
                let _ = write!(self.out, "{} {}, {imm}", op.encoding().1, dst.name32());
            }
            MInst::IMul { dst, src } => {
                let _ = write!(self.out, "imul {}, {}", dst.name64(), src.name64());
            }
            MInst::IMul32 { dst, src } => {
                let _ = write!(self.out, "imul {}, {}", dst.name32(), src.name32());
            }
            MInst::IMulImm { dst, src, imm } => {
                let _ = write!(self.out, "imul {}, {}, {imm}", dst.name64(), src.name64());
            }
            MInst::IMulImm32 { dst, src, imm } => {
                let _ = write!(self.out, "imul {}, {}, {imm}", dst.name32(), src.name32());
            }
            MInst::Mul { src } => {
                let _ = write!(self.out, "mul {}", src.name64());
            }
            MInst::Neg { dst } => {
                let _ = write!(self.out, "neg {}", dst.name64());
            }
            MInst::Neg32 { dst } => {
                let _ = write!(self.out, "neg {}", dst.name32());
            }
            MInst::Cqo => self.out.push_str("cqo"),
            MInst::Cdq => self.out.push_str("cdq"),
            MInst::Idiv { src } => {
                let _ = write!(self.out, "idiv {}", src.name64());
            }
            MInst::Idiv32 { src } => {
                let _ = write!(self.out, "idiv {}", src.name32());
            }
            MInst::Div { src } => {
                let _ = write!(self.out, "div {}", src.name64());
            }
            MInst::Div32 { src } => {
                let _ = write!(self.out, "div {}", src.name32());
            }
            MInst::Shift { op, dst } => {
                let _ = write!(self.out, "{} {}, cl", op.encoding().1, dst.name64());
            }
            MInst::Shift32 { op, dst } => {
                let _ = write!(self.out, "{} {}, cl", op.encoding().1, dst.name32());
            }
            MInst::ShiftImm { op, dst, amount } => {
                let _ = write!(self.out, "{} {}, {amount}", op.encoding().1, dst.name64());
            }
            MInst::ShiftImm32 { op, dst, amount } => {
                let _ = write!(self.out, "{} {}, {amount}", op.encoding().1, dst.name32());
            }
            MInst::ShldCl { dst, src } => {
                let _ = write!(self.out, "shld {}, {}, cl", dst.name64(), src.name64());
            }
            MInst::ShrdCl { dst, src } => {
                let _ = write!(self.out, "shrd {}, {}, cl", dst.name64(), src.name64());
            }
            MInst::ShldImm { dst, src, amount } => {
                let _ = write!(
                    self.out,
                    "shld {}, {}, {amount}",
                    dst.name64(),
                    src.name64()
                );
            }
            MInst::ShrdImm { dst, src, amount } => {
                let _ = write!(
                    self.out,
                    "shrd {}, {}, {amount}",
                    dst.name64(),
                    src.name64()
                );
            }
            MInst::CmovCc { cc, dst, src } => {
                let _ = write!(
                    self.out,
                    "cmov{} {}, {}",
                    cc.encoding().1,
                    dst.name64(),
                    src.name64()
                );
            }
            MInst::SetCc { cc, dst } => {
                let _ = write!(self.out, "set{} {}", cc.encoding().1, dst.name8());
            }
            MInst::Extend { dst, src, width, ext } => match (width, ext) {
                (NarrowWidth::B1, Extend::Zero) => {
                    let _ = write!(self.out, "movzx {}, {}", dst.name64(), src.name8());
                }
                (NarrowWidth::B1, Extend::Sign) => {
                    let _ = write!(self.out, "movsx {}, {}", dst.name64(), src.name8());
                }
                (NarrowWidth::B2, Extend::Zero) => {
                    let _ = write!(self.out, "movzx {}, {}", dst.name64(), src.name16());
                }
                (NarrowWidth::B2, Extend::Sign) => {
                    let _ = write!(self.out, "movsx {}, {}", dst.name64(), src.name16());
                }
                (NarrowWidth::B4, Extend::Sign) => {
                    let _ = write!(self.out, "movsxd {}, {}", dst.name64(), src.name32());
                }
                (NarrowWidth::B4, Extend::Zero) => {
                    let _ = write!(self.out, "mov {}, {}", dst.name32(), src.name32());
                }
            },
            MInst::Label(_) => unreachable!("handled above"),
            MInst::Jmp(LabelId(n)) => {
                let _ = write!(self.out, "jmp .LBB{idx}_{n}");
            }
            MInst::JmpIndirect { target } => {
                let _ = write!(self.out, "jmp {}", target.name64());
            }
            MInst::JmpMem { addr } => {
                let _ = write!(self.out, "jmp qword ptr {addr}");
            }
            MInst::JmpCc { cc, target: LabelId(n) } => {
                let _ = write!(self.out, "j{} .LBB{idx}_{n}", cc.encoding().1);
            }
            MInst::Test { a, b } => {
                let _ = write!(self.out, "test {}, {}", a.name64(), b.name64());
            }
            MInst::TestImm { reg, imm } => {
                let _ = write!(self.out, "test {}, {imm}", reg.name64());
            }
            MInst::Call { callee } => {
                let _ = write!(self.out, "call {callee}");
            }
            MInst::FLoad { dst, addr, width } => {
                let (sfx, size) = float_operand(*width);
                let _ = write!(self.out, "mov{sfx} {dst}, {size} ptr {addr}");
            }
            MInst::FStore { addr, src, width } => {
                let (sfx, size) = float_operand(*width);
                let _ = write!(self.out, "mov{sfx} {size} ptr {addr}, {src}");
            }
            MInst::MovqToXmm { dst, src } => {
                let _ = write!(self.out, "movq {dst}, {}", src.name64());
            }
            MInst::MovqFromXmm { dst, src } => {
                let _ = write!(self.out, "movq {}, {src}", dst.name64());
            }
            MInst::FAlu { op, width, dst, src } => {
                let (op, sfx) = (op.encoding().1, sse_prefix(*width).1);
                let _ = write!(self.out, "{op}{sfx} {dst}, {src}");
            }
            MInst::Comi { width, a, b, signaling } => {
                let op = if *signaling { "comi" } else { "ucomi" };
                let _ = write!(self.out, "{op}{} {a}, {b}", sse_prefix(*width).1);
            }
            MInst::CvtIntToF { width, dst, src } => {
                let sfx = sse_prefix(*width).1;
                let _ = write!(self.out, "cvtsi2{sfx} {dst}, {}", src.name64());
            }
            MInst::CvtFToInt { width, dst, src } => {
                let sfx = sse_prefix(*width).1;
                let _ = write!(self.out, "cvtt{sfx}2si {}, {src}", dst.name64());
            }
            MInst::CvtFToF { to, dst, src } => {
                let op = match to {
                    FloatWidth::F64 => "cvtss2sd",
                    FloatWidth::F32 => "cvtsd2ss",
                    FloatWidth::F128 | FloatWidth::F16 => "movups",
                };
                let _ = write!(self.out, "{op} {dst}, {src}");
            }
            MInst::CallIndirect { target } => {
                let _ = write!(self.out, "call {}", target.name64());
            }
            MInst::Fld { addr, fmt } => {
                let (_, _, op, size) = fmt.load();
                let _ = write!(self.out, "{op} {size} ptr {addr}");
            }
            MInst::Fstp { addr, fmt } => {
                let (_, _, op, size) = fmt.store_pop();
                let _ = write!(self.out, "{op} {size} ptr {addr}");
            }
            MInst::Fnstcw { addr } => {
                let _ = write!(self.out, "fnstcw word ptr {addr}");
            }
            MInst::Fldcw { addr } => {
                let _ = write!(self.out, "fldcw word ptr {addr}");
            }
            MInst::Fnstenv { addr } => {
                let _ = write!(self.out, "fnstenv {addr}");
            }
            MInst::Fldenv { addr } => {
                let _ = write!(self.out, "fldenv {addr}");
            }
            MInst::FnstswAx => self.out.push_str("fnstsw ax"),
            MInst::Fnclex => self.out.push_str("fnclex"),
            MInst::Stmxcsr { addr } => {
                let _ = write!(self.out, "stmxcsr dword ptr {addr}");
            }
            MInst::Ldmxcsr { addr } => {
                let _ = write!(self.out, "ldmxcsr dword ptr {addr}");
            }
            MInst::FArithP { op } => {
                let _ = write!(self.out, "{} st(1), st", op.x87_popping().1);
            }
            MInst::Fchs => self.out.push_str("fchs"),
            MInst::Fcomip => self.out.push_str("fcomip st, st(1)"),
            MInst::Fucomip => self.out.push_str("fucomip st, st(1)"),
            MInst::FPop => self.out.push_str("fstp st(0)"),
        }
        self.out.push('\n');
    }

    fn finish(self) -> String {
        self.out
    }
}

// `movss`/`movsd` suffix and memory operand size.
fn float_operand(width: FloatWidth) -> (&'static str, &'static str) {
    match width {
        FloatWidth::F32 => ("ss", "dword"),
        FloatWidth::F64 => ("sd", "qword"),
        FloatWidth::F128 | FloatWidth::F16 => ("ups", "xmmword"),
    }
}

pub fn render_asm(program: &MProgram) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for (idx, func) in program.funcs.iter().enumerate() {
        if let Some(dir) = func.visibility.asm_directive() {
            let _ = writeln!(out, "{dir} {}", func.name);
        }
        out.push_str(&func.consume(AsmRenderer::new(&func.name, idx)));
    }
    for item in &program.data {
        render_data_asm(&mut out, item);
    }
    for alias in &program.aliases {
        let name = &alias.name;
        if alias.weakref {
            let _ = writeln!(out, ".weakref {name}, {}", alias.target);
            continue;
        }
        if alias.symver {
            let _ = writeln!(out, ".symver {}, {name}", alias.target);
            continue;
        }
        if alias.weak {
            let _ = writeln!(out, ".weak {name}");
        } else if alias.linkage == Linkage::External {
            let _ = writeln!(out, ".globl {name}");
        }
        if let Some(dir) = alias.visibility.asm_directive() {
            let _ = writeln!(out, "{dir} {name}");
        }
        let _ = writeln!(out, ".set {name}, {}", alias.target);
        if alias.ifunc {
            let _ = writeln!(out, ".type {name}, @gnu_indirect_function");
        }
    }
    for (name, vis) in &program.undef_visibility {
        if let Some(dir) = vis.asm_directive() {
            let _ = writeln!(out, "{dir} {name}");
        }
    }
    if program
        .funcs
        .iter()
        .any(|func| func.emission.needs_exec_stack)
    {
        out.push_str(".section .note.GNU-stack,\"x\",@progbits\n");
    }
    out
}

fn render_data_asm(out: &mut String, item: &EncodedData) {
    use std::fmt::Write;
    let sec = match item.section {
        DataSection::Data => ".data",
        DataSection::Rodata => ".section .rodata",
        DataSection::Bss => ".bss",
        DataSection::Tdata => ".section .tdata,\"awT\",@progbits",
        DataSection::Tbss => ".section .tbss,\"awT\",@nobits",
        DataSection::Common { tls } => {
            if let Some(dir) = item.visibility.asm_directive() {
                let _ = writeln!(out, "{dir} {}", item.name);
            }
            let dir = if tls { ".tls_common" } else { ".comm" };
            let _ = writeln!(out, "{dir} {}, {}, {}", item.name, item.size, item.align);
            return;
        }
    };
    let _ = writeln!(out, "{sec}");
    if item.weak {
        let _ = writeln!(out, ".weak {}", item.name);
    } else if item.linkage == Linkage::External {
        let _ = writeln!(out, ".globl {}", item.name);
    }
    if let Some(dir) = item.visibility.asm_directive() {
        let _ = writeln!(out, "{dir} {}", item.name);
    }
    if item.align > 1 {
        let _ = writeln!(out, ".balign {}", item.align);
    }
    let _ = writeln!(out, ".type {}, @object", item.name);
    let _ = writeln!(out, ".size {}, {}", item.name, item.size);
    let _ = writeln!(out, "{}:", item.name);
    if matches!(item.section, DataSection::Bss | DataSection::Tbss) {
        let _ = writeln!(out, "    .zero {}", item.size);
        return;
    }
    let mut relocs: Vec<&DataRelocRecord> = item.relocs.iter().collect();
    relocs.sort_by_key(|r| r.offset);
    let mut ri = 0usize;
    let mut off = 0usize;
    let mut pos = 0usize;
    let emit_reloc = |out: &mut String, r: &DataRelocRecord| -> usize {
        match &r.target {
            DataRelocTarget::Symbol(sym) => {
                if r.addend == 0 {
                    let _ = writeln!(out, "    .quad {sym}");
                } else {
                    let _ = writeln!(out, "    .quad {sym}{:+}", r.addend);
                }
                8
            }
            DataRelocTarget::Label { func_name, label } => {
                if r.addend == 0 {
                    let _ = writeln!(out, "    .quad .L{func_name}_{label}");
                } else {
                    let _ = writeln!(out, "    .quad .L{func_name}_{label}{:+}", r.addend);
                }
                8
            }
            DataRelocTarget::LabelDiff { func_name, lhs, rhs, width } => {
                let dir = match width {
                    1 => ".byte",
                    2 => ".value",
                    4 => ".long",
                    _ => ".quad",
                };
                if r.addend == 0 {
                    let _ = writeln!(out, "    {dir} .L{func_name}_{lhs}-.L{func_name}_{rhs}");
                } else {
                    let _ = writeln!(
                        out,
                        "    {dir} .L{func_name}_{lhs}-.L{func_name}_{rhs}{:+}",
                        r.addend
                    );
                }
                usize::from(*width)
            }
        }
    };
    let emit_bytes = |out: &mut String, slice: &[u8]| {
        for line in slice.chunks(16) {
            out.push_str("    .byte ");
            for (i, b) in line.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{b}");
            }
            out.push('\n');
        }
    };
    for chunk in &item.chunks {
        let end = off + chunk.len();
        while pos < end {
            let next_reloc = relocs.get(ri).filter(|r| r.offset < end);
            let stop = next_reloc.map_or(end, |r| r.offset);
            if stop > pos {
                match chunk {
                    DataChunk::Zero(_) => {
                        let _ = writeln!(out, "    .zero {}", stop - pos);
                    }
                    DataChunk::Bytes(bytes) => emit_bytes(out, &bytes[pos - off..stop - off]),
                }
                pos = stop;
            }
            if let Some(r) = next_reloc
                && r.offset == pos
            {
                let width = emit_reloc(out, r);
                ri += 1;
                pos += width;
            }
        }
        off = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::object::emit_object;

    fn check_encoding(inst: MInst, bytes: &[u8], asm: &str) {
        let mut encoder = Encoder::new(
            "golden",
            Linkage::External,
            false,
            crate::types::Visibility::Default,
        );
        encoder.emit(&inst);
        assert_eq!(encoder.finish().bytes, bytes, "{asm}");
        let mut renderer = AsmRenderer::new("golden", 0);
        renderer.emit(&inst);
        assert_eq!(renderer.finish().lines().last().unwrap().trim(), asm);
    }

    fn assert_golden(inst: MInst, hex: &str, asm: &str) {
        let bytes: Vec<_> = hex
            .split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect();
        check_encoding(inst, &bytes, asm);
    }

    #[test]
    fn indexed_and_immediate_encodings_match_gnu_as() {
        use Reg::*;
        let sign32 = LoadMode::from_width(ScalarWidth::B4, Extend::Sign);
        // GNU as --64 byte fixtures. Each row uses the same GPR as index and destination.
        for (base, rows) in [
            (
                AddrBase::Rsp,
                [
                    "48 63 04 84",
                    "48 63 0c 8c",
                    "48 63 14 94",
                    "48 63 1c 9c",
                    "48 63 34 b4",
                    "48 63 3c bc",
                    "4e 63 04 84",
                    "4e 63 0c 8c",
                    "4e 63 14 94",
                    "4e 63 1c 9c",
                    "4e 63 24 a4",
                    "4e 63 2c ac",
                    "4e 63 34 b4",
                    "4e 63 3c bc",
                ],
            ),
            (
                AddrBase::Rbp,
                [
                    "48 63 44 85 00",
                    "48 63 4c 8d 00",
                    "48 63 54 95 00",
                    "48 63 5c 9d 00",
                    "48 63 74 b5 00",
                    "48 63 7c bd 00",
                    "4e 63 44 85 00",
                    "4e 63 4c 8d 00",
                    "4e 63 54 95 00",
                    "4e 63 5c 9d 00",
                    "4e 63 64 a5 00",
                    "4e 63 6c ad 00",
                    "4e 63 74 b5 00",
                    "4e 63 7c bd 00",
                ],
            ),
            (
                AddrBase::Reg(R12),
                [
                    "49 63 04 84",
                    "49 63 0c 8c",
                    "49 63 14 94",
                    "49 63 1c 9c",
                    "49 63 34 b4",
                    "49 63 3c bc",
                    "4f 63 04 84",
                    "4f 63 0c 8c",
                    "4f 63 14 94",
                    "4f 63 1c 9c",
                    "4f 63 24 a4",
                    "4f 63 2c ac",
                    "4f 63 34 b4",
                    "4f 63 3c bc",
                ],
            ),
            (
                AddrBase::Reg(R13),
                [
                    "49 63 44 85 00",
                    "49 63 4c 8d 00",
                    "49 63 54 95 00",
                    "49 63 5c 9d 00",
                    "49 63 74 b5 00",
                    "49 63 7c bd 00",
                    "4f 63 44 85 00",
                    "4f 63 4c 8d 00",
                    "4f 63 54 95 00",
                    "4f 63 5c 9d 00",
                    "4f 63 64 a5 00",
                    "4f 63 6c ad 00",
                    "4f 63 74 b5 00",
                    "4f 63 7c bd 00",
                ],
            ),
        ] {
            for (reg, hex) in Reg::ALL.into_iter().zip(rows) {
                let addr = Mem::Indexed { base, index: reg, scale: Scale::Four, disp: 0 };
                assert_golden(
                    MInst::Load { dst: reg, addr, mode: sign32 },
                    hex,
                    &format!("movsxd {}, dword ptr {addr}", reg.name64()),
                );
            }
        }
        let jumps = [
            "ff e0", "ff e1", "ff e2", "ff e3", "ff e6", "ff e7", "41 ff e0", "41 ff e1",
            "41 ff e2", "41 ff e3", "41 ff e4", "41 ff e5", "41 ff e6", "41 ff e7",
        ];
        let memory_jumps = [
            "42 ff 24 a0",
            "42 ff 24 a1",
            "42 ff 24 a2",
            "42 ff 24 a3",
            "42 ff 24 a6",
            "42 ff 24 a7",
            "43 ff 24 a0",
            "43 ff 24 a1",
            "43 ff 24 a2",
            "43 ff 24 a3",
            "43 ff 24 a4",
            "43 ff 64 a5 00",
            "43 ff 24 a6",
            "43 ff 24 a7",
        ];
        for ((reg, jump), memory_jump) in Reg::ALL.into_iter().zip(jumps).zip(memory_jumps) {
            assert_golden(
                MInst::JmpIndirect { target: reg },
                jump,
                &format!("jmp {}", reg.name64()),
            );
            let addr = Mem::Indexed {
                base: AddrBase::Reg(reg),
                index: R12,
                scale: Scale::Four,
                disp: 0,
            };
            assert_golden(
                MInst::JmpMem { addr },
                memory_jump,
                &format!("jmp qword ptr {addr}"),
            );
        }
        for (scale, disp, hex, asm) in [
            (Scale::One, 0, "4f 8d 14 3e", "lea r10, [r14+r15*1+0]"),
            (
                Scale::Two,
                -128,
                "4f 8d 54 7e 80",
                "lea r10, [r14+r15*2-128]",
            ),
            (
                Scale::Four,
                127,
                "4f 8d 54 be 7f",
                "lea r10, [r14+r15*4+127]",
            ),
            (
                Scale::Eight,
                128,
                "4f 8d 94 fe 80 00 00 00",
                "lea r10, [r14+r15*8+128]",
            ),
            (
                Scale::Eight,
                -129,
                "4f 8d 94 fe 7f ff ff ff",
                "lea r10, [r14+r15*8-129]",
            ),
        ] {
            let addr = Mem::Indexed { base: AddrBase::Reg(R14), index: R15, scale, disp };
            assert_golden(MInst::Lea { dst: R10, addr }, hex, asm);
        }
        for (op, mnemonic, accumulator, short, long) in [
            (
                AluOp::Add,
                "add",
                "48 05 80 00 00 00",
                "49 83 c7 80",
                "49 81 c7 7f ff ff ff",
            ),
            (
                AluOp::Sub,
                "sub",
                "48 2d 80 00 00 00",
                "49 83 ef 80",
                "49 81 ef 7f ff ff ff",
            ),
            (
                AluOp::And,
                "and",
                "48 25 80 00 00 00",
                "49 83 e7 80",
                "49 81 e7 7f ff ff ff",
            ),
            (
                AluOp::Or,
                "or",
                "48 0d 80 00 00 00",
                "49 83 cf 80",
                "49 81 cf 7f ff ff ff",
            ),
            (
                AluOp::Xor,
                "xor",
                "48 35 80 00 00 00",
                "49 83 f7 80",
                "49 81 f7 7f ff ff ff",
            ),
            (
                AluOp::Cmp,
                "cmp",
                "48 3d 80 00 00 00",
                "49 83 ff 80",
                "49 81 ff 7f ff ff ff",
            ),
        ] {
            for (dst, imm, hex) in [
                (Rax, 128, accumulator),
                (R15, -128, short),
                (R15, -129, long),
            ] {
                assert_golden(
                    MInst::AluImm { op, dst, imm },
                    hex,
                    &format!("{mnemonic} {}, {imm}", dst.name64()),
                );
            }
        }
        assert_golden(
            MInst::TestImm { reg: Rax, imm: -1 },
            "48 a9 ff ff ff ff",
            "test rax, -1",
        );
        assert_golden(
            MInst::TestImm { reg: R15, imm: 127 },
            "49 f7 c7 7f 00 00 00",
            "test r15, 127",
        );
        assert_golden(
            MInst::TestImm { reg: R15, imm: -2147483648 },
            "49 f7 c7 00 00 00 80",
            "test r15, -2147483648",
        );
        assert_golden(
            MInst::ShiftImm { op: ShiftOp::Shl, dst: R12, amount: 1 },
            "49 d1 e4",
            "shl r12, 1",
        );
        assert_golden(
            MInst::ShiftImm { op: ShiftOp::Sar, dst: Rax, amount: 63 },
            "48 c1 f8 3f",
            "sar rax, 63",
        );
        assert_golden(
            MInst::IMulImm { dst: R8, src: Rbx, imm: -2 },
            "4c 6b c3 fe",
            "imul r8, rbx, -2",
        );
        assert_golden(
            MInst::IMulImm { dst: Rax, src: R13, imm: 100000 },
            "49 69 c5 a0 86 01 00",
            "imul rax, r13, 100000",
        );
        assert_golden(
            MInst::StoreImm { addr: Mem::Indirect(R12), imm: -5, width: ScalarWidth::B8 },
            "49 c7 04 24 fb ff ff ff",
            "mov qword ptr [r12], -5",
        );
        assert_golden(
            MInst::StoreImm {
                addr: Mem::Frame(FrameOffset::new(-2)),
                imm: -2,
                width: ScalarWidth::B2,
            },
            "66 c7 45 fe fe ff",
            "mov word ptr [rbp-2], -2",
        );
        assert_golden(
            MInst::Store {
                addr: Mem::Indexed {
                    base: AddrBase::Reg(Rax),
                    index: R12,
                    scale: Scale::Two,
                    disp: 0,
                },
                src: Rdi,
                width: ScalarWidth::B1,
            },
            "42 88 3c 60",
            "mov byte ptr [rax+r12*2+0], dil",
        );
        assert_golden(
            MInst::FLoad {
                dst: Xmm::X0,
                addr: Mem::Indexed {
                    base: AddrBase::Reg(Rax),
                    index: R12,
                    scale: Scale::Two,
                    disp: 0,
                },
                width: FloatWidth::F64,
            },
            "f2 42 0f 10 04 60",
            "movsd xmm0, qword ptr [rax+r12*2+0]",
        );
        assert_golden(
            MInst::FStore {
                addr: Mem::Indexed {
                    base: AddrBase::Reg(Rax),
                    index: R12,
                    scale: Scale::Two,
                    disp: 0,
                },
                src: Xmm::X7,
                width: FloatWidth::F32,
            },
            "f3 42 0f 11 3c 60",
            "movss dword ptr [rax+r12*2+0], xmm7",
        );
        assert_golden(
            MInst::Fld {
                addr: Mem::Indexed {
                    base: AddrBase::Reg(Rax),
                    index: R12,
                    scale: Scale::Two,
                    disp: 0,
                },
                fmt: X87Mem::F80,
            },
            "42 db 2c 60",
            "fld tbyte ptr [rax+r12*2+0]",
        );
    }

    #[test]
    fn physical_moves_match_assembler_bytes() {
        use Reg::*;

        // Captured with GNU as --64, .intel_syntax noprefix.
        for (dst, src, bytes, asm) in [
            (Rbx, Rax, [0x48, 0x89, 0xc3], "mov rbx, rax"),
            (Rax, Rbx, [0x48, 0x89, 0xd8], "mov rax, rbx"),
            (R10, Rax, [0x49, 0x89, 0xc2], "mov r10, rax"),
            (Rax, R10, [0x4c, 0x89, 0xd0], "mov rax, r10"),
            (R12, Rax, [0x49, 0x89, 0xc4], "mov r12, rax"),
            (Rax, R12, [0x4c, 0x89, 0xe0], "mov rax, r12"),
            (R13, Rax, [0x49, 0x89, 0xc5], "mov r13, rax"),
            (Rax, R13, [0x4c, 0x89, 0xe8], "mov rax, r13"),
            (R14, Rax, [0x49, 0x89, 0xc6], "mov r14, rax"),
            (Rax, R14, [0x4c, 0x89, 0xf0], "mov rax, r14"),
            (R15, Rax, [0x49, 0x89, 0xc7], "mov r15, rax"),
            (Rax, R15, [0x4c, 0x89, 0xf8], "mov rax, r15"),
            (R13, R12, [0x4d, 0x89, 0xe5], "mov r13, r12"),
        ] {
            check_encoding(MInst::MovRR { dst, src }, &bytes, asm);
        }
        check_encoding(
            MInst::FMov { dst: Xmm::X7, src: Xmm::X1, width: FloatWidth::F32 },
            &[0xf3, 0x0f, 0x10, 0xf9],
            "movss xmm7, xmm1",
        );
        check_encoding(
            MInst::FMov { dst: Xmm::X1, src: Xmm::X7, width: FloatWidth::F64 },
            &[0xf2, 0x0f, 0x10, 0xcf],
            "movsd xmm1, xmm7",
        );
    }

    #[test]
    fn widened_registers_match_assembler_bytes_in_memory_and_byte_forms() {
        use Reg::*;
        let sib = Mem::Indirect(R12);
        let disp0 = Mem::Indirect(R13);

        for (reg, bytes, asm) in [
            (Rbx, &[0x0f, 0x95, 0xc3][..], "setne bl"),
            (R10, &[0x41, 0x0f, 0x95, 0xc2][..], "setne r10b"),
            (R12, &[0x41, 0x0f, 0x95, 0xc4][..], "setne r12b"),
            (R13, &[0x41, 0x0f, 0x95, 0xc5][..], "setne r13b"),
            (R14, &[0x41, 0x0f, 0x95, 0xc6][..], "setne r14b"),
            (R15, &[0x41, 0x0f, 0x95, 0xc7][..], "setne r15b"),
        ] {
            check_encoding(MInst::SetCc { dst: reg, cc: Cc::Ne }, bytes, asm);
        }
        check_encoding(
            MInst::Load { dst: R15, addr: sib, mode: LoadMode::Qword },
            &[0x4d, 0x8b, 0x3c, 0x24],
            "mov r15, qword ptr [r12]",
        );
        check_encoding(
            MInst::Store { addr: disp0, src: R14, width: ScalarWidth::B8 },
            &[0x4d, 0x89, 0x75, 0],
            "mov qword ptr [r13], r14",
        );
        check_encoding(
            MInst::Store { addr: sib, src: R13, width: ScalarWidth::B1 },
            &[0x45, 0x88, 0x2c, 0x24],
            "mov byte ptr [r12], r13b",
        );
        check_encoding(
            MInst::Store { addr: disp0, src: R10, width: ScalarWidth::B2 },
            &[0x66, 0x45, 0x89, 0x55, 0],
            "mov word ptr [r13], r10w",
        );
        check_encoding(
            MInst::Load {
                dst: Rbx,
                addr: disp0,
                mode: LoadMode::from_width(ScalarWidth::B4, Extend::Zero),
            },
            &[0x41, 0x8b, 0x5d, 0],
            "mov ebx, dword ptr [r13]",
        );
        check_encoding(
            MInst::FLoad { dst: Xmm::X7, addr: sib, width: FloatWidth::F64 },
            &[0xf2, 0x41, 0x0f, 0x10, 0x3c, 0x24],
            "movsd xmm7, qword ptr [r12]",
        );
        check_encoding(
            MInst::FStore { addr: disp0, src: Xmm::X1, width: FloatWidth::F32 },
            &[0xf3, 0x41, 0x0f, 0x11, 0x4d, 0],
            "movss dword ptr [r13], xmm1",
        );
        check_encoding(
            MInst::Fld { addr: sib, fmt: X87Mem::F80 },
            &[0x41, 0xdb, 0x2c, 0x24],
            "fld tbyte ptr [r12]",
        );
        check_encoding(
            MInst::Fstp { addr: disp0, fmt: X87Mem::F80 },
            &[0x41, 0xdb, 0x7d, 0],
            "fstp tbyte ptr [r13]",
        );
    }

    #[test]
    fn both_consumers_handle_every_instruction_form() {
        let off = FrameOffset::new(-8);
        let inc = IncomingOffset::new(16);
        let out = OutgoingOffset::new(8);
        let size = FrameSize::new(NonZeroI32::new(16).unwrap());
        let insts = vec![
            MInst::PushRbp,
            MInst::MovRbpRsp,
            MInst::SubRsp(size),
            MInst::Label(LabelId(0)),
            MInst::MovImm { dst: Reg::Rax, imm: 42 },
            MInst::MovImm { dst: Reg::R8, imm: i64::MAX },
            MInst::Load {
                dst: Reg::Rax,
                addr: Mem::Frame(off),
                mode: LoadMode::Narrow { width: NarrowWidth::B1, ext: Extend::Sign },
            },
            MInst::Load { dst: Reg::Rax, addr: Mem::Incoming(inc), mode: LoadMode::Qword },
            MInst::Load {
                dst: Reg::R9,
                addr: Mem::Indirect(Reg::Rcx),
                mode: LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Zero },
            },
            MInst::Store { addr: Mem::Frame(off), src: Reg::Rsi, width: ScalarWidth::B1 },
            MInst::Store {
                addr: Mem::Outgoing(out),
                src: Reg::Rax,
                width: ScalarWidth::B8,
            },
            MInst::Store {
                addr: Mem::Indirect(Reg::Rdi),
                src: Reg::R8,
                width: ScalarWidth::B2,
            },
            MInst::LeaFrame { dst: Reg::Rdx, offset: off },
            MInst::LeaSymbol { dst: Reg::Rax, sym: "glob".into() },
            MInst::LoadGot { dst: Reg::R8, sym: "ext_glob".into() },
            MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rcx },
            MInst::IMul { dst: Reg::Rax, src: Reg::Rcx },
            MInst::Cqo,
            MInst::Idiv { src: Reg::Rcx },
            MInst::Div { src: Reg::Rcx },
            MInst::Shift { op: ShiftOp::Shl, dst: Reg::Rax },
            MInst::ShiftImm { op: ShiftOp::Sar, dst: Reg::R12, amount: 3 },
            MInst::IMulImm { dst: Reg::R8, src: Reg::Rbx, imm: 1000 },
            MInst::StoreImm { addr: Mem::Indirect(Reg::R13), imm: -1, width: ScalarWidth::B1 },
            MInst::SetCc { cc: Cc::E, dst: Reg::Rax },
            MInst::SetCc { cc: Cc::Ne, dst: Reg::R8 },
            MInst::Extend {
                dst: Reg::Rax,
                src: Reg::Rax,
                width: NarrowWidth::B1,
                ext: Extend::Zero,
            },
            MInst::Extend {
                dst: Reg::R8,
                src: Reg::R9,
                width: NarrowWidth::B4,
                ext: Extend::Zero,
            },
            MInst::Test { a: Reg::Rax, b: Reg::Rax },
            MInst::JmpCc { cc: Cc::Ne, target: LabelId(1) },
            MInst::Jmp(LabelId(1)),
            MInst::Label(LabelId(1)),
            MInst::Call { callee: "helper".into() },
            MInst::LoadGot { dst: Reg::Rdx, sym: "helper".into() },
            MInst::CallIndirect { target: Reg::R9 },
            MInst::Leave,
            MInst::Ret,
        ];
        let prog = MProgram {
            funcs: vec![MFunc {
                name: "all_ops".into(),
                linkage: Linkage::External,
                weak: false,
                visibility: crate::types::Visibility::Default,
                emission: Default::default(),
                exported_labels: Vec::new(),
                insts,
            }],
            data: vec![],
            weak_undefined: vec![],
            aliases: vec![],
            asm_fragments: vec![],
            undef_visibility: vec![],
        };

        let asm = render_asm(&prog);
        assert!(asm.starts_with("all_ops:\n"));
        assert!(asm.contains("mov rax, qword ptr [rbp+16]\n"));
        assert!(asm.contains("mov qword ptr [rsp+8], rax\n"));
        assert!(asm.contains("lea rax, [rip + glob]\n"));
        assert!(asm.contains("mov r8, qword ptr [rip + ext_glob@GOTPCREL]\n"));
        assert!(asm.contains("call helper\n"));
        assert!(asm.contains("mov rdx, qword ptr [rip + helper@GOTPCREL]\n"));
        assert!(asm.contains("call r9\n"));
        assert!(asm.contains("jne .LBB0_1\n"));
        assert!(asm.contains("sar r12, 3\n"));
        assert!(asm.contains("imul r8, rbx, 1000\n"));
        assert!(asm.contains("mov byte ptr [r13], -1\n"));

        let encoded = encode_program(prog);
        assert_eq!(encoded.funcs.len(), 1);
        assert!(!encoded.funcs[0].bytes.is_empty());
        let relocs = &encoded.funcs[0].relocs;
        assert_eq!(relocs.len(), 4);
        assert_eq!(relocs[0].symbol, "glob");
        assert_eq!(relocs[0].kind, RelocKind::PcRel32);
        assert_eq!(relocs[1].symbol, "ext_glob");
        assert_eq!(relocs[1].kind, RelocKind::GotPcRelX);
        assert_eq!(relocs[2].symbol, "helper");
        assert_eq!(relocs[2].kind, RelocKind::PltRel32);
        assert_eq!(relocs[2].addend, -4);
        assert_eq!(relocs[3].kind, RelocKind::GotPcRelX);
        assert_eq!(relocs[3].addend, -4);

        let elf = emit_object(&encoded).unwrap();
        assert_eq!(&elf[..4], b"\x7fELF");
    }

    #[test]
    fn encodes_incoming_rbp_and_outgoing_rsp_operands() {
        let insts = vec![
            MInst::Load {
                dst: Reg::Rax,
                addr: Mem::Incoming(IncomingOffset::new(16)),
                mode: LoadMode::Qword,
            },
            MInst::Store {
                addr: Mem::Outgoing(OutgoingOffset::new(0)),
                src: Reg::Rax,
                width: ScalarWidth::B8,
            },
            MInst::Store {
                addr: Mem::Outgoing(OutgoingOffset::new(8)),
                src: Reg::R8,
                width: ScalarWidth::B8,
            },
        ];
        let prog = MProgram {
            funcs: vec![MFunc {
                name: "stack_ops".into(),
                linkage: Linkage::External,
                weak: false,
                visibility: crate::types::Visibility::Default,
                emission: Default::default(),
                exported_labels: Vec::new(),
                insts,
            }],
            data: vec![],
            weak_undefined: vec![],
            aliases: vec![],
            asm_fragments: vec![],
            undef_visibility: vec![],
        };
        let bytes = encode_program(prog).funcs.pop().unwrap().bytes;
        assert_eq!(
            bytes,
            vec![
                // mov rax, qword ptr [rbp+16]
                0x48, 0x8B, 0x45, 0x10, // mov qword ptr [rsp+0], rax
                0x48, 0x89, 0x04, 0x24, // mov qword ptr [rsp+8], r8
                0x4C, 0x89, 0x44, 0x24, 0x08,
            ]
        );
    }

    #[test]
    fn frame_displacements_match_gnu_as_at_signed_byte_boundaries() {
        for (disp, hex) in [(-129, "48 8d 85 7f ff ff ff"), (-128, "48 8d 45 80")] {
            assert_golden(
                MInst::LeaFrame { dst: Reg::Rax, offset: FrameOffset::new(disp) },
                hex,
                &format!("lea rax, [rbp{disp:+}]"),
            );
        }
        for (disp, hex) in [(127, "4c 8d 64 24 7f"), (128, "4c 8d a4 24 80 00 00 00")] {
            assert_golden(
                MInst::LeaRsp { dst: Reg::R12, offset: OutgoingOffset::new(disp) },
                hex,
                &format!("lea r12, [rsp+{disp}]"),
            );
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn encoder_matches_gnu_as_disassembly_across_all_regs_modes_and_imms() {
        use std::process::Command;
        use std::time::{SystemTime, UNIX_EPOCH};

        let all_regs = Reg::ALL;
        let all_widths = [
            ScalarWidth::B1,
            ScalarWidth::B2,
            ScalarWidth::B4,
            ScalarWidth::B8,
        ];
        let all_load_modes = [
            LoadMode::Narrow { width: NarrowWidth::B1, ext: Extend::Zero },
            LoadMode::Narrow { width: NarrowWidth::B1, ext: Extend::Sign },
            LoadMode::Narrow { width: NarrowWidth::B2, ext: Extend::Zero },
            LoadMode::Narrow { width: NarrowWidth::B2, ext: Extend::Sign },
            LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Zero },
            LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Sign },
            LoadMode::Qword,
        ];
        let all_extends = [
            (NarrowWidth::B1, Extend::Zero),
            (NarrowWidth::B1, Extend::Sign),
            (NarrowWidth::B2, Extend::Zero),
            (NarrowWidth::B2, Extend::Sign),
            (NarrowWidth::B4, Extend::Zero),
            (NarrowWidth::B4, Extend::Sign),
        ];
        let all_alu = [
            AluOp::Add,
            AluOp::Adc,
            AluOp::Sub,
            AluOp::Sbb,
            AluOp::And,
            AluOp::Or,
            AluOp::Xor,
            AluOp::Cmp,
        ];
        let all_shifts = [ShiftOp::Shl, ShiftOp::Sar, ShiftOp::Shr];
        let all_ccs = [
            Cc::E,
            Cc::Ne,
            Cc::L,
            Cc::Ge,
            Cc::Le,
            Cc::G,
            Cc::B,
            Cc::Ae,
            Cc::Be,
            Cc::A,
            Cc::P,
            Cc::Np,
        ];
        let edge_imms = [
            0i64,
            -1,
            127,
            -128,
            128,
            -129,
            i32::MIN as i64,
            i32::MAX as i64,
            i32::MAX as i64 + 1,
            i32::MIN as i64 - 1,
            i64::MIN,
            i64::MAX,
        ];

        let mut insts = vec![
            MInst::PushRbp,
            MInst::MovRbpRsp,
            MInst::SubRsp(FrameSize::new(NonZeroI32::new(16).unwrap())),
            MInst::SubRsp(FrameSize::new(NonZeroI32::new(128).unwrap())),
            MInst::SubRsp(FrameSize::new(NonZeroI32::new(4096).unwrap())),
            MInst::SubRsp(FrameSize::new(NonZeroI32::new(0x7fff_fff0).unwrap())),
            MInst::Label(LabelId(0)),
        ];

        for &r in &all_regs {
            for &imm in &edge_imms {
                insts.push(MInst::MovImm { dst: r, imm });
            }
            for &disp in &[-1, -8, -128, -129, -4096, -1_000_000] {
                insts.push(MInst::LeaFrame { dst: r, offset: FrameOffset::new(disp) });
            }
            insts.push(MInst::LeaSymbol { dst: r, sym: "local_sym".into() });
            insts.push(MInst::Idiv { src: r });
            insts.push(MInst::Idiv32 { src: r });
            insts.push(MInst::Div { src: r });
            insts.push(MInst::Div32 { src: r });
            insts.push(MInst::Neg { dst: r });
            insts.push(MInst::Neg32 { dst: r });
            for &op in &all_shifts {
                insts.push(MInst::Shift { op, dst: r });
                insts.push(MInst::Shift32 { op, dst: r });
                for amount in [0, 1, 2, 31, 63] {
                    insts.push(MInst::ShiftImm { op, dst: r, amount });
                }
                for amount in [0, 1, 2, 31] {
                    insts.push(MInst::ShiftImm32 { op, dst: r, amount });
                }
            }
            for &op in &all_alu {
                for imm in [-128, 127, 128, -16777216, i32::MIN] {
                    insts.push(MInst::AluImm32 { op, dst: r, imm });
                }
            }
            for &cc in &all_ccs {
                insts.push(MInst::SetCc { cc, dst: r });
            }
        }

        let sample_mems = [
            Mem::Frame(FrameOffset::new(-1)),
            Mem::Frame(FrameOffset::new(-128)),
            Mem::Frame(FrameOffset::new(-129)),
            Mem::Frame(FrameOffset::new(-70000)),
            Mem::Incoming(IncomingOffset::new(16)),
            Mem::Incoming(IncomingOffset::new(128)),
            Mem::Incoming(IncomingOffset::new(256)),
            Mem::Outgoing(OutgoingOffset::new(0)),
            Mem::Outgoing(OutgoingOffset::new(128)),
            Mem::Outgoing(OutgoingOffset::new(256)),
            Mem::Indirect(Reg::Rax),
            Mem::Indirect(Reg::Rcx),
            Mem::Indirect(Reg::Rdx),
            Mem::Indirect(Reg::Rsi),
            Mem::Indirect(Reg::Rdi),
            Mem::Indirect(Reg::R8),
            Mem::Indirect(Reg::R9),
            Mem::Indirect(Reg::Rbx),
            Mem::Indirect(Reg::R12),
            Mem::Indirect(Reg::R13),
            Mem::Indirect(Reg::R15),
        ];
        for &r in &all_regs {
            for &addr in &sample_mems {
                for &mode in &all_load_modes {
                    insts.push(MInst::Load { dst: r, addr, mode });
                }
                for &width in &all_widths {
                    insts.push(MInst::Store { addr, src: r, width });
                }
            }
        }
        for &addr in &sample_mems {
            for &width in &all_widths {
                for imm in [0, -1, 127, 128, -129, 0x1234_5678, i32::MIN] {
                    insts.push(MInst::StoreImm { addr, imm, width });
                }
            }
        }
        for &dst in &all_regs {
            for &src in &all_regs {
                for &op in &all_alu {
                    insts.push(MInst::Alu { op, dst, src });
                    insts.push(MInst::Alu32 { op, dst, src });
                }
                insts.push(MInst::IMul { dst, src });
                insts.push(MInst::IMul32 { dst, src });
                insts.push(MInst::ShldCl { dst, src });
                insts.push(MInst::ShrdCl { dst, src });
                insts.push(MInst::ShldImm { dst, src, amount: 7 });
                insts.push(MInst::ShrdImm { dst, src, amount: 63 });
                for &cc in &[Cc::E, Cc::Ne, Cc::L, Cc::Ge, Cc::B, Cc::Ae] {
                    insts.push(MInst::CmovCc { cc, dst, src });
                }
                for imm in [-128, 127, 128, i32::MIN] {
                    insts.push(MInst::IMulImm { dst, src, imm });
                    insts.push(MInst::IMulImm32 { dst, src, imm });
                }
                insts.push(MInst::Test { a: dst, b: src });
                for &(width, ext) in &all_extends {
                    insts.push(MInst::Extend { dst, src, width, ext });
                }
            }
        }
        for &r in &all_regs {
            insts.push(MInst::Mul { src: r });
        }
        insts.push(MInst::Cqo);
        insts.push(MInst::Cdq);
        for &width in &[FloatWidth::F32, FloatWidth::F64] {
            for &x in &Xmm::ALL {
                for &addr in &sample_mems {
                    insts.push(MInst::FLoad { dst: x, addr, width });
                    insts.push(MInst::FStore { addr, src: x, width });
                }
                for &r in &all_regs {
                    insts.push(MInst::CvtIntToF { width, dst: x, src: r });
                    insts.push(MInst::CvtFToInt { width, dst: r, src: x });
                    if width == FloatWidth::F64 {
                        insts.push(MInst::MovqToXmm { dst: x, src: r });
                        insts.push(MInst::MovqFromXmm { dst: r, src: x });
                    }
                }
                for &y in &[Xmm::X0, Xmm::X1, Xmm::X7] {
                    for op in [FAluOp::Add, FAluOp::Sub, FAluOp::Mul, FAluOp::Div] {
                        insts.push(MInst::FAlu { op, width, dst: x, src: y });
                    }
                    for signaling in [false, true] {
                        insts.push(MInst::Comi { width, a: x, b: y, signaling });
                    }
                    insts.push(MInst::CvtFToF { to: width, dst: x, src: y });
                }
            }
        }
        for &addr in &sample_mems {
            for fmt in [X87Mem::F32, X87Mem::F64, X87Mem::F80, X87Mem::I64] {
                insts.push(MInst::Fld { addr, fmt });
                insts.push(MInst::Fstp { addr, fmt });
            }
            insts.push(MInst::Fnstcw { addr });
            insts.push(MInst::Fldcw { addr });
            insts.push(MInst::Fnstenv { addr });
            insts.push(MInst::Fldenv { addr });
            insts.push(MInst::Stmxcsr { addr });
            insts.push(MInst::Ldmxcsr { addr });
        }
        insts.extend([MInst::FnstswAx, MInst::Fnclex]);
        for op in [FAluOp::Add, FAluOp::Sub, FAluOp::Mul, FAluOp::Div] {
            insts.push(MInst::FArithP { op });
        }
        insts.extend([MInst::Fchs, MInst::Fcomip, MInst::Fucomip, MInst::FPop]);
        for &cc in &all_ccs {
            insts.push(MInst::JmpCc { cc, target: LabelId(1) });
        }
        insts.push(MInst::Jmp(LabelId(1)));
        insts.push(MInst::Label(LabelId(1)));
        insts.push(MInst::AndRsp(-32));
        insts.push(MInst::AndRsp(-4096));
        insts.push(MInst::LeaRsp { dst: Reg::Rax, offset: OutgoingOffset::new(32) });
        insts.push(MInst::LeaRsp { dst: Reg::R9, offset: OutgoingOffset::new(256) });
        insts.push(MInst::Call { callee: "ext_fn".into() });
        insts.push(MInst::RepMovsb);
        insts.push(MInst::Mfence);
        for &r in &[Reg::Rax, Reg::Rcx, Reg::Rsi, Reg::R8, Reg::R15] {
            for &addr in &[
                Mem::Indirect(Reg::Rcx),
                Mem::Indirect(Reg::R12),
                Mem::Frame(FrameOffset::new(-16)),
            ] {
                for &width in &all_widths {
                    insts.push(MInst::XchgMem { addr, reg: r, width });
                    insts.push(MInst::LockXadd { addr, reg: r, width });
                    insts.push(MInst::LockCmpXchg { addr, src: r, width });
                    for op in [
                        AtomicRmwOp::Add,
                        AtomicRmwOp::Sub,
                        AtomicRmwOp::And,
                        AtomicRmwOp::Or,
                        AtomicRmwOp::Xor,
                    ] {
                        insts.push(MInst::LockAlu { op, addr, src: r, width });
                    }
                }
            }
        }
        insts.push(MInst::Lea { dst: Reg::Rsi, addr: Mem::Incoming(IncomingOffset::new(24)) });
        insts.push(MInst::Lea { dst: Reg::Rdi, addr: Mem::Outgoing(OutgoingOffset::new(8)) });
        for &addr in &sample_mems {
            insts.push(MInst::Lea32 { dst: Reg::Rax, addr });
            insts.push(MInst::Lea32 { dst: Reg::R12, addr });
        }
        for &dst in &all_regs {
            insts.push(MInst::LoadGot { dst, sym: "ext_fn".into() });
            insts.push(MInst::CallIndirect { target: dst });
        }
        insts.push(MInst::Leave);
        insts.push(MInst::Ret);

        let prog = MProgram {
            funcs: vec![MFunc {
                name: "exhaust".into(),
                linkage: Linkage::External,
                weak: false,
                visibility: crate::types::Visibility::Default,
                emission: Default::default(),
                exported_labels: Vec::new(),
                insts,
            }],
            data: vec![],
            weak_undefined: vec![],
            aliases: vec![],
            asm_fragments: vec![],
            undef_visibility: vec![],
        };
        let asm = format!(
            ".intel_syntax noprefix\n.text\n.globl exhaust\n{}",
            render_asm(&prog)
        );
        let encoded = encode_program(prog);
        let elf = emit_object(&encoded).unwrap();

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("chellsey-enc-check-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let our_obj = dir.join("ours.o");
        let asm_path = dir.join("ref.s");
        let ref_obj = dir.join("ref.o");
        std::fs::write(&our_obj, &elf).unwrap();
        std::fs::write(&asm_path, &asm).unwrap();

        let as_out = Command::new("as")
            .args(["--64", "-o"])
            .arg(&ref_obj)
            .arg(&asm_path)
            .output()
            .expect("run GNU as");
        assert!(
            as_out.status.success(),
            "as failed: {}",
            String::from_utf8_lossy(&as_out.stderr)
        );

        let disasm = |path: &std::path::Path| -> Vec<String> {
            let out = Command::new("objdump")
                .args(["-d", "-M", "intel", "--no-show-raw-insn", "--no-addresses"])
                .arg(path)
                .output()
                .expect("run objdump");
            assert!(out.status.success());
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.starts_with('\t'))
                .map(|l| {
                    // Strip branch/call target address comments and label addresses; compare
                    // mnemonic + operands cleanly.
                    let s = l.trim();
                    let s = s.split('#').next().unwrap().trim();
                    s.to_string()
                })
                .collect()
        };

        let ours = disasm(&our_obj);
        let reference = disasm(&ref_obj);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(ours.len(), reference.len(), "instruction count mismatch");
        for (i, (a, b)) in ours.iter().zip(&reference).enumerate() {
            // Normalize jump/call relocation target offsets and `[rsp+0x0]` vs `[rsp]`
            // (GNU `as` can pick short jumps while our encoder uses rel32).
            let norm = |s: &str| {
                if s.starts_with('j') || s.starts_with("call") {
                    s.split_whitespace().next().unwrap().to_string()
                } else {
                    s.replace("[rsp+0x0]", "[rsp]")
                }
            };
            assert_eq!(
                norm(a),
                norm(b),
                "instruction #{i} encoding mismatch:\n  ours: {a}\n  ref:  {b}"
            );
        }
    }

    #[test]
    fn encodes_and_renders_tls_sequences() {
        let insts = vec![
            MInst::LoadThreadPtr { dst: Reg::Rax },
            MInst::AddTlsOffset { dst: Reg::Rax, sym: "tls_def".into() },
            MInst::LoadThreadPtr { dst: Reg::Rcx },
            MInst::LoadGotTls { dst: Reg::Rax, sym: "tls_ext".into() },
            MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rcx },
        ];
        let prog = MProgram {
            funcs: vec![MFunc {
                name: "tls_ops".into(),
                linkage: Linkage::External,
                weak: false,
                visibility: crate::types::Visibility::Default,
                emission: Default::default(),
                exported_labels: Vec::new(),
                insts,
            }],
            data: vec![],
            weak_undefined: vec![],
            aliases: vec![],
            asm_fragments: vec![],
            undef_visibility: vec![],
        };
        let asm = render_asm(&prog);
        assert!(asm.contains("mov rax, qword ptr fs:[0]\n"));
        assert!(asm.contains("add rax, tls_def@TPOFF\n"));
        assert!(asm.contains("mov rcx, qword ptr fs:[0]\n"));
        assert!(asm.contains("mov rax, qword ptr [rip + tls_ext@GOTTPOFF]\n"));

        let encoded = encode_program(prog).funcs.pop().unwrap();
        assert_eq!(
            encoded.bytes,
            vec![
                // mov rax, qword ptr fs:[0]
                0x64, 0x48, 0x8B, 0x04, 0x25, 0x00, 0x00, 0x00, 0x00,
                // add rax, tls_def@TPOFF
                0x48, 0x81, 0xC0, 0x00, 0x00, 0x00, 0x00, // mov rcx, qword ptr fs:[0]
                0x64, 0x48, 0x8B, 0x0C, 0x25, 0x00, 0x00, 0x00, 0x00,
                // mov rax, qword ptr [rip + tls_ext@GOTTPOFF]
                0x48, 0x8B, 0x05, 0x00, 0x00, 0x00, 0x00, // add rax, rcx
                0x48, 0x01, 0xC8,
            ]
        );
        assert_eq!(encoded.relocs.len(), 2);
        assert_eq!(encoded.relocs[0].kind, RelocKind::Tpoff32);
        assert_eq!(encoded.relocs[0].offset, 12);
        assert_eq!(encoded.relocs[0].addend, 0);
        assert_eq!(encoded.relocs[1].kind, RelocKind::GotTpoff);
        assert_eq!(encoded.relocs[1].offset, 28);
        assert_eq!(encoded.relocs[1].addend, -4);
    }
}
