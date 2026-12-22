//! Relocatable ELF object writer: consumes encoded machine functions and
//! relocation records without consulting IR or selecting instructions.

use std::collections::HashMap;

use object::write::{
    Object, Relocation, SectionId, StandardSection, Symbol, SymbolId, SymbolSection,
};
use object::{
    Architecture, BinaryFormat, Endianness, RelocationEncoding, RelocationFlags, RelocationKind,
    SectionFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope, elf,
};

use super::machine::{DataSection, EncodedFunc, EncodedProgram, FrameEvent, Reg, RelocKind};
use crate::types::{DataChunk, Linkage};

fn append_chunks(obj: &mut Object<'_>, sec: SectionId, chunks: &[DataChunk], align: u64) -> u64 {
    const ZEROS: [u8; 65536] = [0; 65536];
    let mut base = None;
    let mut next_align = align;
    for chunk in chunks {
        match chunk {
            DataChunk::Bytes(bytes) => {
                let off = obj.append_section_data(sec, bytes, next_align);
                base.get_or_insert(off);
                next_align = 1;
            }
            &DataChunk::Zero(mut n) => {
                while n > 0 {
                    let k = n.min(ZEROS.len());
                    let off = obj.append_section_data(sec, &ZEROS[..k], next_align);
                    base.get_or_insert(off);
                    next_align = 1;
                    n -= k;
                }
            }
        }
    }
    base.unwrap_or_else(|| obj.append_section_data(sec, &[], align))
}

fn symbol_scope(linkage: Linkage) -> SymbolScope {
    match linkage {
        // External-linkage symbols must be GLOBAL DEFAULT (`Dynamic`), not
        // `Linkage` which `object` writes as STV_HIDDEN.
        Linkage::External => SymbolScope::Dynamic,
        Linkage::Internal => SymbolScope::Compilation,
    }
}

pub fn emit_object(encoded: &EncodedProgram) -> anyhow::Result<Vec<u8>> {
    let mut obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let text = obj.section_id(StandardSection::Text);
    // Mark the object as not requiring an executable stack (empty SHT_PROGBITS
    // section with zero flags, matching `.section .note.GNU-stack,"",@progbits`).
    obj.add_section(
        Vec::new(),
        b".note.GNU-stack".to_vec(),
        SectionKind::Metadata,
    );

    // Pass 1: place every function and defined data object so intra-TU
    // relocations find their target symbol in pass 2.
    let mut sym_of: HashMap<&str, SymbolId> = HashMap::new();
    let mut func_bases: Vec<u64> = Vec::with_capacity(encoded.funcs.len());
    for func in &encoded.funcs {
        if sym_of.contains_key(func.name.as_str()) {
            anyhow::bail!("duplicate defined symbol `{}`", func.name);
        }
        let base = obj.append_section_data(text, &func.bytes, 16);
        let sym = obj.add_symbol(Symbol {
            name: func.name.as_bytes().to_vec(),
            value: base,
            size: func.bytes.len() as u64,
            kind: SymbolKind::Text,
            scope: symbol_scope(func.linkage),
            weak: func.weak,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        sym_of.insert(&func.name, sym);
        func_bases.push(base);
    }
    emit_eh_frame(&mut obj, text, &encoded.funcs, &func_bases)?;

    let mut data_sec: Option<SectionId> = None;
    let mut rodata_sec: Option<SectionId> = None;
    let mut bss_sec: Option<SectionId> = None;
    let mut tdata_sec: Option<SectionId> = None;
    let mut tbss_sec: Option<SectionId> = None;
    let mut data_places: Vec<(SectionId, u64)> = Vec::with_capacity(encoded.data.len());
    for item in &encoded.data {
        if sym_of.contains_key(item.name.as_str()) {
            anyhow::bail!("duplicate defined symbol `{}`", item.name);
        }
        let align = item.align as u64;
        let (sec, base, kind) = match item.section {
            DataSection::Data => {
                let sec = *data_sec.get_or_insert_with(|| obj.section_id(StandardSection::Data));
                (
                    sec,
                    append_chunks(&mut obj, sec, &item.chunks, align),
                    SymbolKind::Data,
                )
            }
            DataSection::Rodata => {
                let sec = *rodata_sec
                    .get_or_insert_with(|| obj.section_id(StandardSection::ReadOnlyData));
                (
                    sec,
                    append_chunks(&mut obj, sec, &item.chunks, align),
                    SymbolKind::Data,
                )
            }
            DataSection::Bss => {
                let sec = *bss_sec
                    .get_or_insert_with(|| obj.section_id(StandardSection::UninitializedData));
                (
                    sec,
                    obj.append_section_bss(sec, item.size as u64, align),
                    SymbolKind::Data,
                )
            }
            DataSection::Tdata => {
                let sec = *tdata_sec.get_or_insert_with(|| obj.section_id(StandardSection::Tls));
                (
                    sec,
                    append_chunks(&mut obj, sec, &item.chunks, align),
                    SymbolKind::Tls,
                )
            }
            DataSection::Tbss => {
                let sec = *tbss_sec
                    .get_or_insert_with(|| obj.section_id(StandardSection::UninitializedTls));
                (
                    sec,
                    obj.append_section_bss(sec, item.size as u64, align),
                    SymbolKind::Tls,
                )
            }
        };
        let sym = obj.add_symbol(Symbol {
            name: item.name.as_bytes().to_vec(),
            value: base,
            size: item.size as u64,
            kind,
            scope: symbol_scope(item.linkage),
            weak: item.weak,
            section: SymbolSection::Section(sec),
            flags: SymbolFlags::None,
        });
        sym_of.insert(&item.name, sym);
        data_places.push((sec, base));
    }

    // Pass 2: emit relocations for functions and initialized data.
    for (func, base) in encoded.funcs.iter().zip(func_bases) {
        if !func.jump_tables.is_empty() {
            let rodata =
                *rodata_sec.get_or_insert_with(|| obj.section_id(StandardSection::ReadOnlyData));
            emit_jump_tables(&mut obj, text, rodata, func, base)?;
        }
        for reloc in &func.relocs {
            // a GOT load names a function or a data object alike, so its
            // undefined symbol is untyped (STT_NOTYPE), as gcc emits them
            let undef_kind = match reloc.kind {
                RelocKind::PltRel32 => SymbolKind::Text,
                RelocKind::PcRel32 => SymbolKind::Data,
                RelocKind::GotPcRelX => SymbolKind::Unknown,
                RelocKind::Tpoff32 | RelocKind::GotTpoff => SymbolKind::Tls,
            };
            let target = *sym_of.entry(reloc.symbol.as_str()).or_insert_with(|| {
                obj.add_symbol(Symbol {
                    name: reloc.symbol.as_bytes().to_vec(),
                    value: 0,
                    size: 0,
                    kind: undef_kind,
                    scope: SymbolScope::Dynamic,
                    weak: encoded
                        .weak_undefined
                        .iter()
                        .any(|n| n == reloc.symbol.as_str()),
                    section: SymbolSection::Undefined,
                    flags: SymbolFlags::None,
                })
            });
            let generic = |kind| RelocationFlags::Generic {
                kind,
                encoding: RelocationEncoding::Generic,
                size: 32,
            };
            let flags = match reloc.kind {
                RelocKind::PltRel32 => generic(RelocationKind::PltRelative),
                RelocKind::PcRel32 => generic(RelocationKind::Relative),
                RelocKind::GotPcRelX => {
                    RelocationFlags::Elf { r_type: object::elf::R_X86_64_REX_GOTPCRELX }
                }
                RelocKind::Tpoff32 => {
                    RelocationFlags::Elf { r_type: object::elf::R_X86_64_TPOFF32 }
                }
                RelocKind::GotTpoff => {
                    RelocationFlags::Elf { r_type: object::elf::R_X86_64_GOTTPOFF }
                }
            };
            obj.add_relocation(
                text,
                Relocation {
                    offset: base + reloc.offset as u64,
                    symbol: target,
                    addend: reloc.addend,
                    flags,
                },
            )?;
        }
    }

    for (item, (sec, base)) in encoded.data.iter().zip(data_places) {
        for reloc in &item.relocs {
            // an undefined object or function alike: untyped, as gcc emits it
            let target = *sym_of.entry(reloc.symbol.as_str()).or_insert_with(|| {
                obj.add_symbol(Symbol {
                    name: reloc.symbol.as_bytes().to_vec(),
                    value: 0,
                    size: 0,
                    kind: SymbolKind::Unknown,
                    scope: SymbolScope::Dynamic,
                    weak: encoded
                        .weak_undefined
                        .iter()
                        .any(|n| n == reloc.symbol.as_str()),
                    section: SymbolSection::Undefined,
                    flags: SymbolFlags::None,
                })
            });
            obj.add_relocation(
                sec,
                Relocation {
                    offset: base + reloc.offset as u64,
                    symbol: target,
                    addend: reloc.addend,
                    flags: RelocationFlags::Generic {
                        kind: RelocationKind::Absolute,
                        encoding: RelocationEncoding::Generic,
                        size: 64,
                    },
                },
            )?;
        }
    }

    obj.write()
        .map_err(|e| anyhow::anyhow!("object write failed: {e}"))
}

fn emit_jump_tables(
    obj: &mut Object<'_>,
    text: SectionId,
    rodata: SectionId,
    func: &EncodedFunc,
    func_base: u64,
) -> anyhow::Result<()> {
    let code = obj.section_symbol(text);
    let data = obj.section_symbol(rodata);
    let flags = RelocationFlags::Elf { r_type: elf::R_X86_64_PC32 };
    for table in &func.jump_tables {
        let base = obj.append_section_data(rodata, &vec![0; 4 * table.targets.len()], 4);
        obj.add_relocation(
            text,
            Relocation {
                offset: func_base + table.displacement as u64,
                symbol: data,
                addend: base as i64 - 4,
                flags,
            },
        )?;
        for (i, &target) in table.targets.iter().enumerate() {
            let entry = i as u64 * 4;
            // PC32 subtracts the entry address. Add its offset in the table
            // so every entry measures from the same table base.
            obj.add_relocation(
                rodata,
                Relocation {
                    offset: base + entry,
                    symbol: code,
                    addend: (func_base + target as u64 + entry) as i64,
                    flags,
                },
            )?;
        }
    }
    Ok(())
}

// DWARF register numbers differ from x86 encoding numbers for the legacy GPRs.
fn dwarf_reg(reg: Reg) -> u8 {
    match reg {
        Reg::Rdx => 1,
        Reg::Rcx => 2,
        Reg::Rsi => 4,
        Reg::Rdi => 5,
        _ => reg.code(),
    }
}

fn uleb(bytes: &mut Vec<u8>, mut value: u32) {
    while value >= 128 {
        bytes.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

fn advance_cfi(bytes: &mut Vec<u8>, delta: u32) {
    match delta {
        0 => {}
        1..=63 => bytes.push(0x40 | delta as u8),
        64..=255 => bytes.extend([0x02, delta as u8]),
        256..=65535 => {
            bytes.push(0x03);
            bytes.extend((delta as u16).to_le_bytes());
        }
        _ => {
            bytes.push(0x04);
            bytes.extend(delta.to_le_bytes());
        }
    }
}

fn frame_cfi(bytes: &mut Vec<u8>, func: &EncodedFunc) -> anyhow::Result<()> {
    let mut pc = 0;
    for &(offset, event) in &func.frame_events {
        advance_cfi(bytes, u32::try_from(offset - pc)?);
        pc = offset;
        match event {
            // After push rbp the CFA is rsp+16 and old rbp is at CFA-16.
            FrameEvent::PushRbp => bytes.extend([0x0e, 16, 0x86, 2]),
            FrameEvent::EstablishRbp => bytes.extend([0x0d, 6]),
            FrameEvent::Save(reg, slot) => {
                let distance = 16i64 - i64::from(slot.disp());
                debug_assert_eq!(distance % 8, 0);
                bytes.push(0x80 | dwarf_reg(reg));
                uleb(bytes, (distance / 8) as u32);
            }
            FrameEvent::BeginEpilogue => bytes.push(0x0a),
            FrameEvent::Restore(reg) => bytes.push(0xc0 | dwarf_reg(reg)),
            // leave restores rbp and switches back to the entry CFA.
            FrameEvent::Leave => bytes.extend([0x0c, 7, 8, 0xc6]),
            FrameEvent::EndEpilogue => bytes.push(0x0b),
        }
    }
    Ok(())
}

fn finish_cfi_record(bytes: &mut Vec<u8>, start: usize) -> anyhow::Result<()> {
    // Zero is DW_CFA_nop. Pad each CIE/FDE to the section alignment.
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let length = u32::try_from(bytes.len() - start - 4)?;
    bytes[start..start + 4].copy_from_slice(&length.to_le_bytes());
    Ok(())
}

fn emit_eh_frame(
    obj: &mut Object<'_>,
    text: SectionId,
    funcs: &[EncodedFunc],
    func_bases: &[u64],
) -> anyhow::Result<()> {
    if funcs.is_empty() {
        return Ok(());
    }
    let mut bytes = vec![
        0, 0, 0, 0, // length
        0, 0, 0, 0, // CIE ID for .eh_frame
        1, b'z', b'R', 0, // version and augmentation string
        1, 0x78, 16, // code alignment 1, data alignment -8, return column rip
        1, 0x1b, // augmentation length and DW_EH_PE_pcrel | DW_EH_PE_sdata4
        0x0c, 7, 8, // entry CFA is rsp+8
        0x90, 1, // return address at CFA-8
    ];
    finish_cfi_record(&mut bytes, 0)?;
    let mut locations = Vec::with_capacity(funcs.len());
    for (func, &base) in funcs.iter().zip(func_bases) {
        let start = bytes.len();
        bytes.extend([0; 4]);
        // The CIE pointer measures backwards from its own field to the CIE start.
        let cie_pointer = u32::try_from(bytes.len())?;
        bytes.extend(cie_pointer.to_le_bytes());
        locations.push((bytes.len() as u64, i64::try_from(base)?));
        bytes.extend([0; 4]); // initial PC, filled by the relocation
        bytes.extend(i32::try_from(func.bytes.len())?.to_le_bytes()); // PC range
        bytes.push(0); // FDE augmentation length
        frame_cfi(&mut bytes, func)?;
        finish_cfi_record(&mut bytes, start)?;
    }
    let section = obj.add_section(
        Vec::new(),
        b".eh_frame".to_vec(),
        SectionKind::Elf(elf::SHT_X86_64_UNWIND),
    );
    obj.section_mut(section).flags = SectionFlags::Elf { sh_flags: elf::SHF_ALLOC as u64 };
    obj.set_section_data(section, bytes, 8);
    let text_symbol = obj.section_symbol(text);
    for (offset, addend) in locations {
        // S + A - P points from the field itself to the function's first byte.
        obj.add_relocation(
            section,
            Relocation {
                offset,
                symbol: text_symbol,
                addend,
                flags: RelocationFlags::Elf { r_type: elf::R_X86_64_PC32 },
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::machine::{
        FrameOffset, FrameSize, LoadMode, MFunc, MInst, MProgram, Mem, ScalarWidth, encode_program,
    };
    use std::num::NonZeroI32;

    #[test]
    fn cfi_uses_real_instruction_offsets_and_keeps_rbp_cfa_after_realigning() {
        let save = FrameOffset::new(-1024);
        let encoded = encode_program(MProgram {
            funcs: vec![MFunc {
                name: "realigned".into(),
                linkage: Linkage::External,
                weak: false,
                insts: vec![
                    MInst::PushRbp,
                    MInst::FrameEvent(FrameEvent::PushRbp),
                    MInst::MovRbpRsp,
                    MInst::FrameEvent(FrameEvent::EstablishRbp),
                    MInst::SubRsp(FrameSize::new(NonZeroI32::new(1024).unwrap())),
                    MInst::AndRsp(-32),
                    MInst::Store { addr: Mem::Frame(save), src: Reg::R12, width: ScalarWidth::B8 },
                    MInst::FrameEvent(FrameEvent::Save(Reg::R12, save)),
                    MInst::FrameEvent(FrameEvent::BeginEpilogue),
                    MInst::Load { dst: Reg::R12, addr: Mem::Frame(save), mode: LoadMode::Qword },
                    MInst::FrameEvent(FrameEvent::Restore(Reg::R12)),
                    MInst::Leave,
                    MInst::FrameEvent(FrameEvent::Leave),
                    MInst::Ret,
                    MInst::FrameEvent(FrameEvent::EndEpilogue),
                ],
            }],
            data: vec![],
            weak_undefined: vec![],
        });
        let func = &encoded.funcs[0];
        let mut bytes = vec![];
        frame_cfi(&mut bytes, func).unwrap();
        assert_eq!(
            bytes,
            [
                0x41, 0x0e, 16, 0x86, 2, // push rbp
                0x43, 0x0d, 6, // mov rbp,rsp
                // sub rsp and and rsp leave the rbp-based CFA in effect.
                0x55, 0x8c, 0x82, 1, // save r12 at CFA-1040
                0x0a, 0x47, 0xcc, // remember state and restore r12 after the load
                0x41, 0x0c, 7, 8, 0xc6, // leave
                0x41, 0x0b, // ret and restore the body state for subsequent code
            ]
        );
    }

    #[test]
    fn cfi_advance_uses_the_smallest_opcode() {
        let mut bytes = vec![];
        for delta in [0, 63, 64, 255, 256, 65535, 65536] {
            advance_cfi(&mut bytes, delta);
        }
        assert_eq!(
            bytes,
            [0x7f, 2, 64, 2, 255, 3, 0, 1, 3, 255, 255, 4, 0, 0, 1, 0,]
        );
    }
}
