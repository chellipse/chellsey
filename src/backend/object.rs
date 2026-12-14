//! Relocatable ELF object writer: consumes encoded machine functions and
//! relocation records without consulting IR or selecting instructions.

use std::collections::HashMap;

use object::write::{
    Object, Relocation, SectionId, StandardSection, Symbol, SymbolId, SymbolSection,
};
use object::{
    Architecture, BinaryFormat, Endianness, RelocationEncoding, RelocationFlags, RelocationKind,
    SectionKind, SymbolFlags, SymbolKind, SymbolScope,
};

use super::machine::{DataSection, EncodedProgram, RelocKind};
use crate::types::Linkage;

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
                    obj.append_section_data(sec, &item.bytes, align),
                    SymbolKind::Data,
                )
            }
            DataSection::Rodata => {
                let sec = *rodata_sec
                    .get_or_insert_with(|| obj.section_id(StandardSection::ReadOnlyData));
                (
                    sec,
                    obj.append_section_data(sec, &item.bytes, align),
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
                    obj.append_section_data(sec, &item.bytes, align),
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
