//! Relocatable ELF object writer: consumes encoded machine functions and
//! relocation records without consulting IR or selecting instructions.

use std::collections::HashMap;

use object::write::{Object, Relocation, StandardSection, Symbol, SymbolId, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, RelocationEncoding, RelocationFlags, RelocationKind,
    SectionKind, SymbolFlags, SymbolKind, SymbolScope,
};

use super::machine::{EncodedProgram, RelocKind};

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

    // Place every function in `.text` first so intra-TU call relocations find
    // their target symbol in the second pass.
    let mut sym_of: HashMap<&str, SymbolId> = HashMap::new();
    let mut bases: Vec<u64> = Vec::with_capacity(encoded.funcs.len());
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
            // External-linkage C functions must be GLOBAL DEFAULT (`Dynamic`),
            // not `Linkage` which `object` writes as STV_HIDDEN. An inline
            // definition with no external declaration (6.7.4p7) is `Compilation`
            // (STB_LOCAL) instead, so TU-local calls still resolve.
            scope: if func.local_binding {
                SymbolScope::Compilation
            } else {
                SymbolScope::Dynamic
            },
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        sym_of.insert(&func.name, sym);
        bases.push(base);
    }

    for (func, base) in encoded.funcs.iter().zip(bases) {
        for reloc in &func.relocs {
            let target = *sym_of.entry(&reloc.symbol).or_insert_with(|| {
                obj.add_symbol(Symbol {
                    name: reloc.symbol.as_bytes().to_vec(),
                    value: 0,
                    size: 0,
                    kind: SymbolKind::Text,
                    scope: SymbolScope::Dynamic,
                    weak: false,
                    section: SymbolSection::Undefined,
                    flags: SymbolFlags::None,
                })
            });
            let flags = match reloc.kind {
                RelocKind::PltRel32 => RelocationFlags::Generic {
                    kind: RelocationKind::PltRelative,
                    encoding: RelocationEncoding::Generic,
                    size: 32,
                },
                RelocKind::GotPcRelX => {
                    RelocationFlags::Elf { r_type: object::elf::R_X86_64_REX_GOTPCRELX }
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

    obj.write()
        .map_err(|e| anyhow::anyhow!("object write failed: {e}"))
}
