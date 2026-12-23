//! Backend pipeline: BB IR → ABI classification & instruction selection →
//! assembly rendering / byte encoding → relocatable ELF object.

pub mod abi;
pub mod asm;
pub mod machine;
pub mod object;
pub mod regalloc;
pub mod select;

pub use abi::{
    AbiError, AbiParam, ArgLoc, CallConv, PlanError, RetLoc, ScalarPass, Signature, StackSlot,
    SysV64, TransportPlan,
};
pub use machine::{
    DataRelocRecord, DataSection, EncodedData, EncodedFunc, EncodedProgram, InstSink, MFunc, MInst,
    MProgram, Reloc, RelocKind, encode_program as encode, render_asm,
};
pub use object::{emit_object, write_object};
pub use select::{FrameLayout, select_program as select};
