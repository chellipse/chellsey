//! Relocatable ELF object writer: consumes encoded machine functions and
//! relocation records without consulting IR or selecting instructions.

use std::collections::{HashMap, HashSet};
use std::io;

use object::write::elf::{FileHeader, Rel, SectionHeader, SectionIndex, Sym, SymbolIndex, Writer};
use object::write::{StringId, WritableBuffer};
use object::{Endianness, elf};

use super::machine::{
    DataRelocTarget, DataSection, EncodedFunc, EncodedProgram, FrameEvent, Reg, RelocKind,
    SymbolAlias,
};
use crate::types::{DataChunk, Linkage, Visibility};

/// Streaming `WritableBuffer` backed by an `io::Write` that writes zero runs
/// from a fixed stack/static buffer without allocating the object image.
struct StreamBuf<W> {
    writer: W,
    len: usize,
    err: Option<io::Error>,
}

impl<W: io::Write> StreamBuf<W> {
    fn new(writer: W) -> Self {
        Self { writer, len: 0, err: None }
    }

    fn finish(mut self) -> io::Result<()> {
        if let Some(err) = self.err {
            return Err(err);
        }
        self.writer.flush()
    }
}

impl<W: io::Write> WritableBuffer for StreamBuf<W> {
    fn len(&self) -> usize {
        self.len
    }

    fn reserve(&mut self, _size: usize) -> Result<(), ()> {
        Ok(())
    }

    fn resize(&mut self, new_len: usize) {
        const ZERO_BUF: [u8; 65536] = [0; 65536];
        debug_assert!(self.len <= new_len);
        let mut remaining = new_len - self.len;
        while remaining > 0 {
            let chunk = remaining.min(ZERO_BUF.len());
            self.write_bytes(&ZERO_BUF[..chunk]);
            remaining -= chunk;
        }
    }

    fn write_bytes(&mut self, val: &[u8]) {
        if self.err.is_none()
            && let Err(e) = self.writer.write_all(val)
        {
            self.err = Some(e);
        }
        self.len += val.len();
    }
}

fn align_up(val: u64, align: u64) -> u64 {
    let align = align.max(1);
    debug_assert!(align.is_power_of_two());
    (val + align - 1) & !(align - 1)
}

fn def_bind(linkage: Linkage, weak: bool) -> u8 {
    if weak {
        elf::STB_WEAK
    } else if linkage == Linkage::Internal {
        elf::STB_LOCAL
    } else {
        elf::STB_GLOBAL
    }
}

fn vis_other(vis: Visibility) -> u8 {
    match vis {
        Visibility::Default => elf::STV_DEFAULT,
        Visibility::Hidden => elf::STV_HIDDEN,
        Visibility::Protected => elf::STV_PROTECTED,
        Visibility::Internal => elf::STV_INTERNAL,
    }
}

struct PendingReloc {
    offset: u64,
    sym_slot: usize,
    r_type: u32,
    addend: i64,
}

struct PendingSym<'a> {
    name: Option<&'a str>,
    section: Option<usize>,
    common: bool,
    st_bind: u8,
    st_type: u8,
    st_other: u8,
    st_value: u64,
    st_size: u64,
}

enum SectionBody {
    Content(Vec<(u64, SectionItem)>),
    EhFrame(Vec<u8>),
    Nobits,
}

enum SectionItem {
    Func(usize),
    Data(usize),
    Asm(usize),
    Zero(u64),
}

struct PendingSection {
    name: String,
    sh_type: u32,
    sh_flags: u64,
    align: u64,
    size: u64,
    body: SectionBody,
    relocs: Vec<PendingReloc>,
    index: SectionIndex,
    offset: usize,
    name_id: Option<StringId>,
    rela_name_id: Option<StringId>,
    rela_offset: usize,
}

impl PendingSection {
    fn new(name: &str, sh_type: u32, sh_flags: u64, align: u64, body: SectionBody) -> Self {
        Self {
            name: name.into(),
            sh_type,
            sh_flags,
            align,
            size: 0,
            body,
            relocs: Vec::new(),
            index: SectionIndex(0),
            offset: 0,
            name_id: None,
            rela_name_id: None,
            rela_offset: 0,
        }
    }

    fn is_nobits(&self) -> bool {
        matches!(self.body, SectionBody::Nobits)
    }
}

type SectionSlots = [HashMap<String, usize>; 2];

fn content_section(
    sections: &mut Vec<PendingSection>,
    slots: &mut SectionSlots,
    name: &str,
    ty: u32,
    flags: u32,
) -> anyhow::Result<usize> {
    let slots = &mut slots[usize::from(flags & elf::SHF_GNU_RETAIN != 0)];
    let flags = u64::from(flags);
    if let Some(&slot) = slots.get(name) {
        let section = &sections[slot];
        if section.sh_type != ty || section.sh_flags != flags {
            anyhow::bail!("section type conflict in section `{name}`");
        }
        return Ok(slot);
    }
    let slot = sections.len();
    let body = if ty == elf::SHT_NOBITS {
        SectionBody::Nobits
    } else {
        SectionBody::Content(Vec::new())
    };
    sections.push(PendingSection::new(name, ty, flags, 1, body));
    slots.insert(name.to_owned(), slot);
    Ok(slot)
}

fn section_family(name: &str, base: &str) -> bool {
    name.strip_prefix(base)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('.'))
}

fn data_section(
    item: &super::machine::EncodedData,
    sections: &mut Vec<PendingSection>,
    slots: &mut SectionSlots,
) -> anyhow::Result<usize> {
    let alloc = elf::SHF_ALLOC;
    let rw = alloc | elf::SHF_WRITE;
    let tls = rw | elf::SHF_TLS;
    let (default_name, ty, flags) = match item.section {
        DataSection::Data => (".data", elf::SHT_PROGBITS, rw),
        DataSection::Rodata => (".rodata", elf::SHT_PROGBITS, alloc),
        DataSection::Bss => (".bss", elf::SHT_NOBITS, rw),
        DataSection::Tdata => (".tdata", elf::SHT_PROGBITS, tls),
        DataSection::Tbss => (".tbss", elf::SHT_NOBITS, tls),
        DataSection::Common { .. } => unreachable!("common symbols have no section"),
    };
    let retain = if item.emission.retain {
        elf::SHF_GNU_RETAIN
    } else {
        0
    };
    let Some(name) = item.emission.section.as_deref() else {
        let name = retained_section_name(default_name, &item.name, item.emission.retain);
        return content_section(sections, slots, &name, ty, flags | retain);
    };
    let (ty, flags) = if section_family(name, ".bss") {
        (elf::SHT_NOBITS, flags | elf::SHF_WRITE)
    } else if section_family(name, ".tbss") {
        (elf::SHT_NOBITS, flags | elf::SHF_WRITE | elf::SHF_TLS)
    } else {
        (array_section_type(name).unwrap_or(elf::SHT_PROGBITS), flags)
    };
    if ty == elf::SHT_NOBITS
        && (!item.relocs.is_empty()
            || item.chunks.iter().any(
                |chunk| matches!(chunk, DataChunk::Bytes(bytes) if bytes.iter().any(|&b| b != 0)),
            ))
    {
        anyhow::bail!("only zero initializers are allowed in section `{name}`");
    }
    content_section(sections, slots, name, ty, flags | retain)
}

fn retained_section_name<'a>(
    base: &'a str,
    symbol: &str,
    retain: bool,
) -> std::borrow::Cow<'a, str> {
    if retain {
        format!("{base}.{symbol}").into()
    } else {
        base.into()
    }
}

fn emit_aliases<'a>(
    aliases: &'a [SymbolAlias],
    symbols: &mut Vec<PendingSym<'a>>,
    sym_of: &mut HashMap<&'a str, usize>,
) -> anyhow::Result<()> {
    let by_name: HashMap<_, _> = aliases
        .iter()
        .filter(|alias| !alias.weakref)
        .map(|alias| (alias.name.as_str(), alias))
        .collect();
    for alias in aliases {
        if sym_of.contains_key(alias.name.as_str()) {
            anyhow::bail!("`{}` defined both normally and as an alias", alias.name);
        }
    }
    for alias in aliases.iter().filter(|alias| !alias.weakref) {
        let mut unresolved = Vec::new();
        let mut seen = HashSet::new();
        let mut name = alias.name.as_str();
        while !sym_of.contains_key(name) {
            if !seen.insert(name) {
                anyhow::bail!("`{name}` is part of an alias cycle");
            }
            let Some(next) = by_name.get(name) else {
                anyhow::bail!("`{}` aliased to undefined symbol `{name}`", alias.name);
            };
            unresolved.push(*next);
            name = next.target.as_str();
        }
        let mut slot = sym_of[name];
        for pending in unresolved.into_iter().rev() {
            let target = &symbols[slot];
            let function = matches!(target.st_type, elf::STT_FUNC | elf::STT_GNU_IFUNC);
            if pending.function != function {
                anyhow::bail!(
                    "`{}` alias between function and variable is not supported",
                    pending.name
                );
            }
            let symbol = PendingSym {
                name: Some(&pending.name),
                section: target.section,
                common: target.common,
                st_bind: def_bind(pending.linkage, pending.weak),
                st_type: if pending.ifunc {
                    elf::STT_GNU_IFUNC
                } else {
                    target.st_type
                },
                st_other: vis_other(pending.visibility),
                st_value: target.st_value,
                st_size: target.st_size,
            };
            slot = symbols.len();
            symbols.push(symbol);
            sym_of.insert(&pending.name, slot);
        }
    }
    Ok(())
}

fn weakref_targets(aliases: &[SymbolAlias]) -> anyhow::Result<HashMap<&str, &str>> {
    let mut targets: HashMap<_, _> = aliases
        .iter()
        .filter(|alias| alias.weakref)
        .map(|alias| (alias.name.as_str(), alias.target.as_str()))
        .collect();
    for alias in aliases.iter().filter(|alias| alias.weakref) {
        let mut name = alias.target.as_str();
        let mut seen = HashSet::from([alias.name.as_str()]);
        while let Some(&next) = targets.get(name) {
            if !seen.insert(name) {
                anyhow::bail!("`{name}` is part of a weakref cycle");
            }
            name = next;
        }
        targets.insert(&alias.name, name);
    }
    Ok(targets)
}

fn array_section_type(name: &str) -> Option<u32> {
    if section_family(name, ".init_array") {
        Some(elf::SHT_INIT_ARRAY)
    } else if section_family(name, ".fini_array") {
        Some(elf::SHT_FINI_ARRAY)
    } else if section_family(name, ".preinit_array") {
        Some(elf::SHT_PREINIT_ARRAY)
    } else {
        None
    }
}

fn reloc_elf_type(kind: RelocKind) -> (u8, u32) {
    match kind {
        // GCC leaves undefined call targets untyped, including
        // calls to an extern inline body that was not inlined.
        RelocKind::PltRel32 => (elf::STT_NOTYPE, elf::R_X86_64_PLT32),
        RelocKind::PcRel32 => (elf::STT_OBJECT, elf::R_X86_64_PC32),
        RelocKind::GotPcRelX => (elf::STT_NOTYPE, elf::R_X86_64_REX_GOTPCRELX),
        RelocKind::Tpoff32 => (elf::STT_TLS, elf::R_X86_64_TPOFF32),
        RelocKind::GotTpoff => (elf::STT_TLS, elf::R_X86_64_GOTTPOFF),
        RelocKind::TlsDesc => (elf::STT_TLS, elf::R_X86_64_GOTPC32_TLSDESC),
        RelocKind::TlsDescCall => (elf::STT_TLS, elf::R_X86_64_TLSDESC_CALL),
        RelocKind::Abs32 => (elf::STT_NOTYPE, elf::R_X86_64_32),
        RelocKind::Abs32S => (elf::STT_NOTYPE, elf::R_X86_64_32S),
        RelocKind::Abs64 => (elf::STT_NOTYPE, elf::R_X86_64_64),
    }
}

pub fn emit_object(encoded: &EncodedProgram) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    write_object_buf(encoded, &mut out)?;
    Ok(out)
}

pub fn write_object<W: io::Write>(encoded: &EncodedProgram, out: W) -> anyhow::Result<()> {
    let mut buf = StreamBuf::new(io::BufWriter::with_capacity(64 * 1024, out));
    write_object_buf(encoded, &mut buf)?;
    buf.finish()?;
    Ok(())
}

fn write_object_buf<'a>(
    encoded: &'a EncodedProgram,
    buffer: &mut dyn WritableBuffer,
) -> anyhow::Result<()> {
    let exec_stack = encoded
        .funcs
        .iter()
        .any(|func| func.emission.needs_exec_stack);
    let mut sections: Vec<PendingSection> = vec![
        PendingSection::new(
            ".text",
            elf::SHT_PROGBITS,
            u64::from(elf::SHF_ALLOC | elf::SHF_EXECINSTR),
            1,
            SectionBody::Content(Vec::new()),
        ),
        // The linker uses SHF_EXECINSTR here to set PT_GNU_STACK permissions.
        PendingSection::new(
            ".note.GNU-stack",
            elf::SHT_PROGBITS,
            if exec_stack {
                u64::from(elf::SHF_EXECINSTR)
            } else {
                0
            },
            1,
            SectionBody::Content(Vec::new()),
        ),
    ];
    let mut slots = [
        HashMap::from([(".text".into(), 0), (".note.GNU-stack".into(), 1)]),
        HashMap::new(),
    ];

    // Pass 1: lay out functions and defined data objects and collect symbols
    // so intra-TU relocations resolve in pass 2.
    let mut symbols: Vec<PendingSym<'_>> = Vec::new();
    let mut sym_of: HashMap<&str, usize> = HashMap::new();
    let mut func_bases: Vec<u64> = Vec::with_capacity(encoded.funcs.len());
    let mut func_sections = Vec::with_capacity(encoded.funcs.len());
    for (idx, func) in encoded.funcs.iter().enumerate() {
        if sym_of.contains_key(func.name.as_str()) {
            anyhow::bail!("duplicate defined symbol `{}`", func.name);
        }
        let retain = func.emission.retain;
        let name = match func.emission.section.as_deref() {
            Some(name) => name.into(),
            None => retained_section_name(".text", &func.name, retain),
        };
        let flags =
            elf::SHF_ALLOC | elf::SHF_EXECINSTR | if retain { elf::SHF_GNU_RETAIN } else { 0 };
        let text_sec = content_section(&mut sections, &mut slots, &name, elf::SHT_PROGBITS, flags)?;
        let text = &mut sections[text_sec];
        let align = func.emission.function_align.unwrap_or(16);
        let base = align_up(text.size, align);
        text.align = text.align.max(align);
        text.size = base + func.bytes.len() as u64;
        if let SectionBody::Content(items) = &mut text.body {
            items.push((base, SectionItem::Func(idx)));
        }
        let slot = symbols.len();
        symbols.push(PendingSym {
            name: Some(&func.name),
            section: Some(text_sec),
            common: false,
            st_bind: def_bind(func.linkage, func.weak),
            st_type: elf::STT_FUNC,
            st_other: vis_other(func.visibility),
            st_value: base,
            st_size: func.bytes.len() as u64,
        });
        sym_of.insert(&func.name, slot);
        func_bases.push(base);
        func_sections.push(text_sec);
    }

    let eh_info = build_eh_frame(&encoded.funcs, &func_bases)?;
    let (eh_sec, eh_locs) = match eh_info {
        Some((eh_bytes, locs)) => {
            let idx = sections.len();
            let mut sec = PendingSection::new(
                ".eh_frame",
                elf::SHT_X86_64_UNWIND,
                u64::from(elf::SHF_ALLOC),
                8,
                SectionBody::EhFrame(eh_bytes),
            );
            sec.size = match &sec.body {
                SectionBody::EhFrame(b) => b.len() as u64,
                _ => 0,
            };
            sections.push(sec);
            (Some(idx), locs)
        }
        None => (None, Vec::new()),
    };

    let mut data_places = Vec::with_capacity(encoded.data.len());
    for (item_idx, item) in encoded.data.iter().enumerate() {
        if sym_of.contains_key(item.name.as_str()) {
            anyhow::bail!("duplicate defined symbol `{}`", item.name);
        }
        let align = item.align as u64;
        let st_type = match item.section {
            DataSection::Tdata | DataSection::Tbss | DataSection::Common { tls: true } => {
                elf::STT_TLS
            }
            _ => elf::STT_OBJECT,
        };
        let common = matches!(item.section, DataSection::Common { .. });
        let (section, base) = if common {
            (None, align)
        } else {
            let sec_slot = data_section(item, &mut sections, &mut slots)?;
            let sec = &mut sections[sec_slot];
            let base = align_up(sec.size, align);
            sec.align = sec.align.max(align);
            sec.size = base + item.size as u64;
            if let SectionBody::Content(items) = &mut sec.body {
                items.push((base, SectionItem::Data(item_idx)));
            }
            (Some(sec_slot), base)
        };
        let slot = symbols.len();
        symbols.push(PendingSym {
            name: Some(&item.name),
            section,
            common,
            st_bind: def_bind(item.linkage, item.weak),
            st_type,
            st_other: vis_other(item.visibility),
            st_value: base,
            st_size: item.size as u64,
        });
        sym_of.insert(&item.name, slot);
        data_places.push((section, base));
    }

    let mut asm_places: Vec<(usize, u64)> = Vec::with_capacity(encoded.asm_fragments.len());
    for (frag_idx, frag) in encoded.asm_fragments.iter().enumerate() {
        let sec_slot = content_section(
            &mut sections,
            &mut slots,
            &frag.section,
            frag.sh_type,
            frag.sh_flags as u32,
        )?;
        let sec = &mut sections[sec_slot];
        let base = align_up(sec.size, frag.align);
        sec.align = sec.align.max(frag.align);
        sec.size = base + frag.bytes.len() as u64;
        if let SectionBody::Content(items) = &mut sec.body {
            items.push((base, SectionItem::Asm(frag_idx)));
        }
        for sym in &frag.symbols {
            if sym_of.contains_key(sym.name.as_str()) {
                anyhow::bail!("duplicate defined symbol `{}`", sym.name);
            }
            let slot = symbols.len();
            symbols.push(PendingSym {
                name: Some(&sym.name),
                section: Some(sec_slot),
                common: false,
                st_bind: def_bind(sym.linkage, sym.weak),
                st_type: if sym.function {
                    elf::STT_FUNC
                } else {
                    elf::STT_NOTYPE
                },
                st_other: vis_other(sym.visibility),
                st_value: base + sym.offset as u64,
                st_size: sym.size,
            });
            sym_of.insert(&sym.name, slot);
        }
        asm_places.push((sec_slot, base));
    }

    emit_aliases(&encoded.aliases, &mut symbols, &mut sym_of)?;

    // Lazily create STT_SECTION symbols only for sections referenced by relocs.
    let mut section_syms = HashMap::new();
    let mut get_sec_sym = |sec_idx: usize, syms: &mut Vec<PendingSym<'_>>| {
        *section_syms.entry(sec_idx).or_insert_with(|| {
            let s = syms.len();
            syms.push(PendingSym {
                name: None,
                section: Some(sec_idx),
                common: false,
                st_bind: elf::STB_LOCAL,
                st_type: elf::STT_SECTION,
                st_other: elf::STV_DEFAULT,
                st_value: 0,
                st_size: 0,
            });
            s
        })
    };

    if let Some(eh_idx) = eh_sec {
        for ((offset, addend), &text_sec) in eh_locs.into_iter().zip(&func_sections) {
            let code_sym = get_sec_sym(text_sec, &mut symbols);
            // S + A - P points from the field itself to the function's first byte.
            sections[eh_idx].relocs.push(PendingReloc {
                offset,
                sym_slot: code_sym,
                r_type: elf::R_X86_64_PC32,
                addend,
            });
        }
    }

    let weakrefs = weakref_targets(&encoded.aliases)?;
    // A direct strong reference takes precedence over weak references to the
    // same eventual undefined symbol, regardless of relocation order.
    let strong_refs: HashSet<_> = if weakrefs.is_empty() {
        HashSet::new()
    } else {
        encoded
            .funcs
            .iter()
            .flat_map(|f| f.relocs.iter().map(|r| r.symbol.as_str()))
            .chain(encoded.data.iter().flat_map(|d| {
                d.relocs.iter().filter_map(|r| match &r.target {
                    DataRelocTarget::Symbol(name) => Some(name.as_str()),
                    _ => None,
                })
            }))
            .filter(|name| {
                !weakrefs.contains_key(name) && !encoded.weak_undefined.iter().any(|w| w == name)
            })
            .collect()
    };
    let undef_sym = |name: &'a str,
                     st_type: u8,
                     sym_of: &mut HashMap<&'a str, usize>,
                     symbols: &mut Vec<PendingSym<'a>>|
     -> usize {
        let target = weakrefs.get(name).copied();
        let name = target.unwrap_or(name);
        *sym_of.entry(name).or_insert_with(|| {
            let weak = (target.is_some() && !strong_refs.contains(name))
                || encoded.weak_undefined.iter().any(|n| n == name);
            let vis = encoded
                .undef_visibility
                .iter()
                .find(|(n, _)| n == name)
                .map_or(Visibility::Default, |(_, v)| *v);
            let slot = symbols.len();
            symbols.push(PendingSym {
                name: Some(name),
                section: None,
                common: false,
                st_bind: if weak { elf::STB_WEAK } else { elf::STB_GLOBAL },
                st_type,
                st_other: vis_other(vis),
                st_value: 0,
                st_size: 0,
            });
            slot
        })
    };

    // Pass 2: emit relocations for functions, jump tables, and initialized data.
    for ((func, &func_base), &text_sec) in encoded.funcs.iter().zip(&func_bases).zip(&func_sections)
    {
        for (priority, name, ty) in [
            (
                func.emission.constructor,
                ".init_array",
                elf::SHT_INIT_ARRAY,
            ),
            (func.emission.destructor, ".fini_array", elf::SHT_FINI_ARRAY),
        ] {
            let Some(priority) = priority else { continue };
            let name = if priority == u16::MAX {
                name.to_owned()
            } else {
                format!("{name}.{priority:05}")
            };
            let slot = content_section(
                &mut sections,
                &mut slots,
                &name,
                ty,
                elf::SHF_ALLOC | elf::SHF_WRITE,
            )?;
            let section = &mut sections[slot];
            section.align = section.align.max(8);
            let offset = align_up(section.size, 8);
            section.size = offset + 8;
            if let SectionBody::Content(items) = &mut section.body {
                items.push((offset, SectionItem::Zero(8)));
            }
            section.relocs.push(PendingReloc {
                offset,
                sym_slot: sym_of[func.name.as_str()],
                r_type: elf::R_X86_64_64,
                addend: 0,
            });
        }
        if !func.jump_tables.is_empty() {
            let rodata = content_section(
                &mut sections,
                &mut slots,
                ".rodata",
                elf::SHT_PROGBITS,
                elf::SHF_ALLOC,
            )?;
            let code_sym = get_sec_sym(text_sec, &mut symbols);
            let data_sym = get_sec_sym(rodata, &mut symbols);
            for table in &func.jump_tables {
                let len = 4 * table.targets.len() as u64;
                let base = {
                    let sec = &mut sections[rodata];
                    let base = align_up(sec.size, 4);
                    sec.align = sec.align.max(4);
                    sec.size = base + len;
                    if let SectionBody::Content(items) = &mut sec.body {
                        items.push((base, SectionItem::Zero(len)));
                    }
                    base
                };
                sections[text_sec].relocs.push(PendingReloc {
                    offset: func_base + table.displacement as u64,
                    sym_slot: data_sym,
                    r_type: elf::R_X86_64_PC32,
                    addend: base as i64 - 4,
                });
                for (i, &target) in table.targets.iter().enumerate() {
                    let entry = i as u64 * 4;
                    // PC32 subtracts the entry address. Add its offset in the table
                    // so every entry measures from the same table base.
                    sections[rodata].relocs.push(PendingReloc {
                        offset: base + entry,
                        sym_slot: code_sym,
                        r_type: elf::R_X86_64_PC32,
                        addend: (func_base + target as u64 + entry) as i64,
                    });
                }
            }
        }
        for reloc in &func.relocs {
            let (undef_type, r_type) = reloc_elf_type(reloc.kind);
            let target = undef_sym(&reloc.symbol, undef_type, &mut sym_of, &mut symbols);
            sections[text_sec].relocs.push(PendingReloc {
                offset: func_base + reloc.offset as u64,
                sym_slot: target,
                r_type,
                addend: reloc.addend,
            });
        }
    }

    let func_info: HashMap<&str, (usize, u64, &[(crate::types::LabelId, usize)])> = encoded
        .funcs
        .iter()
        .zip(&func_bases)
        .zip(&func_sections)
        .map(|((f, &base), &sec)| (f.name.as_str(), (sec, base, f.label_offsets.as_slice())))
        .collect();

    for (frag, (sec_slot, base)) in encoded.asm_fragments.iter().zip(asm_places) {
        for reloc in &frag.relocs {
            let (undef_type, r_type) = reloc_elf_type(reloc.kind);
            let target = undef_sym(&reloc.symbol, undef_type, &mut sym_of, &mut symbols);
            sections[sec_slot].relocs.push(PendingReloc {
                offset: base + reloc.offset as u64,
                sym_slot: target,
                r_type,
                addend: reloc.addend,
            });
        }
    }
    for (item, (sec_slot, base)) in encoded.data.iter().zip(data_places) {
        let Some(sec_slot) = sec_slot else { continue };
        for reloc in &item.relocs {
            match &reloc.target {
                DataRelocTarget::Symbol(symbol) => {
                    // an undefined object or function alike: untyped, as gcc emits it
                    let target = undef_sym(symbol, elf::STT_NOTYPE, &mut sym_of, &mut symbols);
                    sections[sec_slot].relocs.push(PendingReloc {
                        offset: base + reloc.offset as u64,
                        sym_slot: target,
                        r_type: elf::R_X86_64_64,
                        addend: reloc.addend,
                    });
                }
                DataRelocTarget::Label { func_name, label } => {
                    let &(text_sec, func_base, offsets) = func_info
                        .get(func_name.as_str())
                        .expect("label relocation references defined function");
                    let &(_, label_off) = offsets
                        .iter()
                        .find(|&&(l, _)| l == *label)
                        .expect("label relocation references exported label");
                    let code_sym = get_sec_sym(text_sec, &mut symbols);
                    sections[sec_slot].relocs.push(PendingReloc {
                        offset: base + reloc.offset as u64,
                        sym_slot: code_sym,
                        r_type: elf::R_X86_64_64,
                        addend: func_base as i64 + label_off as i64 + reloc.addend,
                    });
                }
                DataRelocTarget::LabelDiff { .. } => {
                    unreachable!("label differences are resolved during encoding")
                }
            }
        }
    }

    // Phase 1 of ELF writer: reserve indices, string table entries, and file offsets.
    let names: Vec<_> = sections
        .iter()
        .map(|sec| (sec.name.as_str(), format!(".rela{}", sec.name)))
        .map(|(name, rela)| (name.to_owned(), rela))
        .collect();
    let mut writer = Writer::new(Endianness::Little, true, buffer);
    writer.reserve_file_header();
    for (sec, (name, rela)) in sections.iter_mut().zip(&names) {
        sec.index = writer.reserve_section_index();
        sec.offset = if sec.is_nobits() {
            writer.reserve(0, 1)
        } else {
            writer.reserve(sec.size as usize, sec.align as usize)
        };
        sec.name_id = Some(writer.add_section_name(name.as_bytes()));
        if !sec.relocs.is_empty() {
            writer.reserve_section_index();
            sec.rela_name_id = Some(writer.add_section_name(rela.as_bytes()));
        }
    }

    let mut sym_indices: Vec<SymbolIndex> = vec![SymbolIndex(0); symbols.len()];
    let mut sym_name_ids: Vec<Option<StringId>> = vec![None; symbols.len()];
    writer.reserve_null_symbol_index();
    for (i, sym) in symbols.iter().enumerate() {
        if sym.st_bind == elf::STB_LOCAL {
            sym_indices[i] = writer.reserve_symbol_index(sym.section.map(|s| sections[s].index));
        }
    }
    let symtab_num_local = writer.symbol_count();
    for (i, sym) in symbols.iter().enumerate() {
        if sym.st_bind != elf::STB_LOCAL {
            sym_indices[i] = writer.reserve_symbol_index(sym.section.map(|s| sections[s].index));
        }
    }
    for (i, sym) in symbols.iter().enumerate() {
        if let Some(name) = sym.name
            && !name.is_empty()
        {
            sym_name_ids[i] = Some(writer.add_string(name.as_bytes()));
        }
    }

    writer.reserve_symtab_section_index();
    writer.reserve_symtab();
    if writer.symtab_shndx_needed() {
        writer.reserve_symtab_shndx_section_index();
    }
    writer.reserve_symtab_shndx();
    writer.reserve_strtab_section_index();
    writer.reserve_strtab();

    for sec in &mut sections {
        if !sec.relocs.is_empty() {
            sec.rela_offset = writer.reserve_relocations(sec.relocs.len(), true);
        }
    }

    writer.reserve_shstrtab_section_index();
    writer.reserve_shstrtab();
    writer.reserve_section_headers();

    // Phase 2 of ELF writer: stream headers, section payloads, symbols, and relocations.
    writer
        .write_file_header(&FileHeader {
            os_abi: if slots[1].is_empty()
                && !symbols.iter().any(|s| s.st_type == elf::STT_GNU_IFUNC)
            {
                elf::ELFOSABI_NONE
            } else {
                elf::ELFOSABI_GNU
            },
            abi_version: 0,
            e_type: elf::ET_REL,
            e_machine: elf::EM_X86_64,
            e_entry: 0,
            e_flags: 0,
        })
        .map_err(|e| anyhow::anyhow!("ELF header write failed: {e}"))?;

    for sec in &sections {
        if !sec.is_nobits() {
            writer.write_align(sec.align as usize);
        }
        debug_assert_eq!(sec.offset, writer.len());
        match &sec.body {
            SectionBody::Nobits => {}
            SectionBody::EhFrame(bytes) => writer.write(bytes),
            SectionBody::Content(items) => {
                for (base, item) in items {
                    let start = sec.offset + *base as usize;
                    writer.pad_until(start);
                    match *item {
                        SectionItem::Func(idx) => writer.write(&encoded.funcs[idx].bytes),
                        SectionItem::Asm(idx) => writer.write(&encoded.asm_fragments[idx].bytes),
                        SectionItem::Zero(len) => writer.pad_until(start + len as usize),
                        SectionItem::Data(idx) => {
                            let data = &encoded.data[idx];
                            for chunk in &data.chunks {
                                match chunk {
                                    DataChunk::Bytes(bytes) => writer.write(bytes),
                                    DataChunk::Zero(n) => writer.pad_until(writer.len() + *n),
                                }
                            }
                            writer.pad_until(start + data.size);
                        }
                    }
                }
            }
        }
        let written = if sec.is_nobits() {
            0
        } else {
            sec.size as usize
        };
        debug_assert_eq!(writer.len(), sec.offset + written);
    }

    writer.write_null_symbol();
    let emit_sym = |writer: &mut Writer<'_>, i: usize, sym: &PendingSym<'_>| {
        let (st_shndx, section) = match sym.section {
            Some(s) => (0, Some(sections[s].index)),
            None if sym.common => (elf::SHN_COMMON, None),
            None => (elf::SHN_UNDEF, None),
        };
        writer.write_symbol(&Sym {
            name: sym_name_ids[i],
            section,
            st_info: (sym.st_bind << 4) | sym.st_type,
            st_other: sym.st_other,
            st_shndx,
            st_value: sym.st_value,
            st_size: sym.st_size,
        });
    };
    for (i, sym) in symbols.iter().enumerate() {
        if sym.st_bind == elf::STB_LOCAL {
            emit_sym(&mut writer, i, sym);
        }
    }
    for (i, sym) in symbols.iter().enumerate() {
        if sym.st_bind != elf::STB_LOCAL {
            emit_sym(&mut writer, i, sym);
        }
    }
    writer.write_symtab_shndx();
    writer.write_strtab();

    for sec in &sections {
        if !sec.relocs.is_empty() {
            writer.write_align_relocation();
            debug_assert_eq!(sec.rela_offset, writer.len());
            for reloc in &sec.relocs {
                writer.write_relocation(
                    true,
                    &Rel {
                        r_offset: reloc.offset,
                        r_sym: sym_indices[reloc.sym_slot].0,
                        r_type: reloc.r_type,
                        r_addend: reloc.addend,
                    },
                );
            }
        }
    }

    writer.write_shstrtab();
    writer.write_null_section_header();
    let symtab_index = writer.symtab_index();
    for sec in &sections {
        writer.write_section_header(&SectionHeader {
            name: sec.name_id,
            sh_type: sec.sh_type,
            sh_flags: sec.sh_flags,
            sh_addr: 0,
            sh_offset: sec.offset as u64,
            sh_size: sec.size,
            sh_link: 0,
            sh_info: 0,
            sh_addralign: sec.align,
            sh_entsize: match sec.sh_type {
                elf::SHT_INIT_ARRAY | elf::SHT_FINI_ARRAY | elf::SHT_PREINIT_ARRAY => 8,
                _ => 0,
            },
        });
        if !sec.relocs.is_empty() {
            writer.write_relocation_section_header(
                sec.rela_name_id.unwrap(),
                sec.index,
                symtab_index,
                sec.rela_offset,
                sec.relocs.len(),
                true,
            );
        }
    }
    writer.write_symtab_section_header(symtab_num_local);
    writer.write_symtab_shndx_section_header();
    writer.write_strtab_section_header();
    writer.write_shstrtab_section_header();
    debug_assert_eq!(writer.reserved_len(), writer.len());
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

fn build_eh_frame(
    funcs: &[EncodedFunc],
    func_bases: &[u64],
) -> anyhow::Result<Option<(Vec<u8>, Vec<(u64, i64)>)>> {
    if funcs.is_empty() {
        return Ok(None);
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
    Ok(Some((bytes, locations)))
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
                visibility: Visibility::Default,
                emission: Default::default(),
                exported_labels: Vec::new(),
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
            aliases: vec![],
            asm_fragments: vec![],
            undef_visibility: vec![],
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
