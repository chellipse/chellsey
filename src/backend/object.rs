//! Relocatable ELF object writer: consumes encoded machine functions and
//! relocation records without consulting IR or selecting instructions.

use std::collections::HashMap;

use object::write::{Object, Relocation, StandardSection, Symbol, SymbolId, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, RelocationEncoding, RelocationFlags, RelocationKind,
    SymbolFlags, SymbolKind, SymbolScope,
};

use super::machine::{EncodedProgram, RelocKind};

pub fn emit_object(encoded: &EncodedProgram) -> anyhow::Result<Vec<u8>> {
    let mut obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let text = obj.section_id(StandardSection::Text);

    // Place every function in `.text` first so intra-TU call relocations find
    // their target symbol in the second pass.
    let mut sym_of: HashMap<&str, SymbolId> = HashMap::new();
    let mut bases: Vec<u64> = Vec::with_capacity(encoded.funcs.len());
    for func in &encoded.funcs {
        let base = obj.append_section_data(text, &func.bytes, 16);
        let sym = obj.add_symbol(Symbol {
            name: func.name.as_bytes().to_vec(),
            value: base,
            size: func.bytes.len() as u64,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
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
