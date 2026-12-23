//! Deterministic `insta` snapshots of ELF64 relocatable objects emitted by
//! `src/backend/object.rs`, parsed directly via the `object` crate's read API.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use object::read::elf::{ElfFile64, FileHeader as _, Rela as _, SectionHeader as _, Sym as _};
use object::{LittleEndian, SectionIndex, SymbolIndex, elf};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile_to_object(rel_c_path: &str, flags: &[&str]) -> Vec<u8> {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-elf-snap-{}-{n}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel_c_path);
    let obj = scratch.0.join("out.o");
    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .args(["-c"])
        .args(flags)
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .expect("run chellsey");
    assert!(
        out.status.success(),
        "chellsey failed on {rel_c_path}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    fs::read(obj).unwrap()
}

fn sh_type(ty: u32) -> String {
    match ty {
        elf::SHT_PROGBITS => "PROGBITS".into(),
        elf::SHT_SYMTAB => "SYMTAB".into(),
        elf::SHT_STRTAB => "STRTAB".into(),
        elf::SHT_RELA => "RELA".into(),
        elf::SHT_NOBITS => "NOBITS".into(),
        elf::SHT_INIT_ARRAY => "INIT_ARRAY".into(),
        elf::SHT_FINI_ARRAY => "FINI_ARRAY".into(),
        elf::SHT_X86_64_UNWIND => "X86_64_UNWIND".into(),
        elf::SHT_SYMTAB_SHNDX => "SYMTAB_SHNDX".into(),
        other => format!("0x{other:x}"),
    }
}

fn sh_flags(flags: u64) -> String {
    let bits = [
        (u64::from(elf::SHF_WRITE), "WRITE"),
        (u64::from(elf::SHF_ALLOC), "ALLOC"),
        (u64::from(elf::SHF_EXECINSTR), "EXECINSTR"),
        (u64::from(elf::SHF_MERGE), "MERGE"),
        (u64::from(elf::SHF_STRINGS), "STRINGS"),
        (u64::from(elf::SHF_INFO_LINK), "INFO_LINK"),
        (u64::from(elf::SHF_TLS), "TLS"),
        (u64::from(elf::SHF_GNU_RETAIN), "GNU_RETAIN"),
    ];
    let mut parts: Vec<String> = bits
        .iter()
        .filter_map(|&(b, name)| (flags & b != 0).then(|| name.to_owned()))
        .collect();
    let rem = flags & !bits.iter().fold(0, |acc, &(b, _)| acc | b);
    if rem != 0 {
        parts.push(format!("0x{rem:x}"));
    }
    if parts.is_empty() {
        "NONE".into()
    } else {
        parts.join("|")
    }
}

fn reloc_type(ty: u32) -> String {
    match ty {
        elf::R_X86_64_64 => "R_X86_64_64".into(),
        elf::R_X86_64_PC32 => "R_X86_64_PC32".into(),
        elf::R_X86_64_PLT32 => "R_X86_64_PLT32".into(),
        elf::R_X86_64_GOTTPOFF => "R_X86_64_GOTTPOFF".into(),
        elf::R_X86_64_GOTPC32_TLSDESC => "R_X86_64_GOTPC32_TLSDESC".into(),
        elf::R_X86_64_TLSDESC_CALL => "R_X86_64_TLSDESC_CALL".into(),
        elf::R_X86_64_TPOFF32 => "R_X86_64_TPOFF32".into(),
        elf::R_X86_64_REX_GOTPCRELX => "R_X86_64_REX_GOTPCRELX".into(),
        other => format!("R_X86_64_{other}"),
    }
}

fn render_elf(bytes: &[u8]) -> String {
    let e = LittleEndian;
    let file = ElfFile64::<LittleEndian>::parse(bytes).expect("parse ELF64 object");
    assert_eq!(file.elf_header().e_type(e), elf::ET_REL);
    assert_eq!(file.elf_header().e_machine(e), elf::EM_X86_64);

    let sections = file.elf_section_table();
    let sec_name = |idx: usize| -> String {
        let sh = sections.section(SectionIndex(idx)).unwrap();
        String::from_utf8(sections.section_name(e, sh).unwrap().to_vec()).unwrap()
    };

    let mut out = String::from("sections:\n");
    for (idx, sh) in sections.iter().enumerate() {
        if idx == 0 {
            assert_eq!(sh.sh_type(e), elf::SHT_NULL);
            continue;
        }
        let name = String::from_utf8(sections.section_name(e, sh).unwrap().to_vec()).unwrap();
        if sh.sh_flags(e) & u64::from(elf::SHF_GNU_RETAIN) != 0 {
            assert_eq!(file.elf_header().e_ident().os_abi, elf::ELFOSABI_GNU);
        }
        writeln!(
            out,
            "  {name} type={} flags={} size={} align={}",
            sh_type(sh.sh_type(e)),
            sh_flags(sh.sh_flags(e)),
            sh.sh_size(e),
            sh.sh_addralign(e),
        )
        .unwrap();
    }

    let symtab = file.elf_symbol_table();
    let strtab = symtab.strings();
    let sym_label = |idx: usize| -> String {
        let sym = symtab.symbol(SymbolIndex(idx)).unwrap();
        let name = String::from_utf8(sym.name(e, strtab).unwrap().to_vec()).unwrap();
        if !name.is_empty() {
            name
        } else if sym.st_type() == elf::STT_SECTION {
            symtab
                .symbol_section(e, sym, SymbolIndex(idx))
                .unwrap()
                .map_or_else(|| "<sec?>".into(), |s| sec_name(s.0))
        } else {
            "<unnamed>".into()
        }
    };

    out.push_str("\nsymbols:\n");
    for (idx, sym) in symtab.symbols().iter().enumerate() {
        if idx == 0 {
            assert_eq!(sym.st_shndx(e), elf::SHN_UNDEF);
            continue;
        }
        let bind = match sym.st_bind() {
            elf::STB_LOCAL => "LOCAL",
            elf::STB_GLOBAL => "GLOBAL",
            elf::STB_WEAK => "WEAK",
            _ => "OTHER",
        };
        let ty = match sym.st_type() {
            elf::STT_NOTYPE => "NOTYPE",
            elf::STT_OBJECT => "OBJECT",
            elf::STT_FUNC => "FUNC",
            elf::STT_GNU_IFUNC => "IFUNC",
            elf::STT_SECTION => "SECTION",
            elf::STT_FILE => "FILE",
            elf::STT_TLS => "TLS",
            _ => "OTHER",
        };
        let vis = match sym.st_visibility() {
            elf::STV_DEFAULT => "DEFAULT",
            elf::STV_INTERNAL => "INTERNAL",
            elf::STV_HIDDEN => "HIDDEN",
            elf::STV_PROTECTED => "PROTECTED",
            _ => "OTHER",
        };
        let shndx = sym.st_shndx(e);
        let section = match shndx {
            elf::SHN_UNDEF => "UNDEF".into(),
            elf::SHN_ABS => "ABS".into(),
            elf::SHN_COMMON => "COMMON".into(),
            _ => symtab
                .symbol_section(e, sym, SymbolIndex(idx))
                .unwrap()
                .map_or_else(|| format!("SHN({shndx})"), |s| sec_name(s.0)),
        };
        writeln!(
            out,
            "  {} {bind} {ty} {vis} {section} value={:#x} size={}",
            sym_label(idx),
            sym.st_value(e),
            sym.st_size(e),
        )
        .unwrap();
    }

    out.push_str("\nrelocations:\n");
    for sh in sections.iter().filter(|s| s.sh_type(e) == elf::SHT_RELA) {
        let target = sec_name(sh.sh_info(e) as usize);
        let (relas, _) = sh.rela(e, bytes).unwrap().unwrap();
        for r in relas {
            let sym = sym_label(r.r_sym(e, false) as usize);
            writeln!(
                out,
                "  {target}+{:#x} {} {sym} {:+}",
                r.r_offset(e),
                reloc_type(r.r_type(e, false)),
                r.r_addend(e),
            )
            .unwrap();
        }
    }
    out
}

macro_rules! elf_snapshot {
    ($name:ident, $path:literal $(, $flag:literal)*) => {
        #[test]
        fn $name() {
            let bytes = compile_to_object($path, &[$($flag),*]);
            insta::assert_snapshot!(render_elf(&bytes));
        }
    };
}

elf_snapshot!(switch_jump_tables, "c_test_files/switch/table_clusters.c");
elf_snapshot!(weak_symbols, "c_test_files/attributes/weak.c");
elf_snapshot!(weakref, "c_test_files/attributes/weakref.c", "-O2");
elf_snapshot!(used_symbols, "c_test_files/attributes/used.c", "-O2");
elf_snapshot!(thread_local, "c_test_files/thread_local/gnu_thread.c");
elf_snapshot!(tls_model, "c_test_files/attributes/tls_model.c", "-O2");
elf_snapshot!(
    static_aggregates_relocs,
    "c_test_files/storage/static_function_pointers.c"
);
elf_snapshot!(string_literals, "c_test_files/strings/interned_literals.c");
elf_snapshot!(
    large_zero_static,
    "c_test_files/storage/large_zero_static.c"
);
elf_snapshot!(floats, "c_test_files/float/unary_and_signed_zero.c");
elf_snapshot!(ifunc, "c_test_files/attributes/ifunc.c", "-O2");
elf_snapshot!(symver, "c_test_files/attributes/symver.c", "-O2");
elf_snapshot!(noreturn, "c_test_files/attributes/noreturn.c", "-O2");
elf_snapshot!(
    call_contracts,
    "c_test_files/attributes/call_contracts.c",
    "-O2"
);
elf_snapshot!(
    common_symbols,
    "c_test_files/attributes/common.c",
    "-fcommon"
);
elf_snapshot!(
    inline_controls,
    "c_test_files/attributes/inline_controls.c",
    "-O2"
);
elf_snapshot!(named_sections, "c_test_files/attributes/section.c");
elf_snapshot!(
    section_alignment,
    "c_test_files/storage/section_alignment.c"
);
elf_snapshot!(
    startup_shutdown,
    "c_test_files/attributes/startup_shutdown.c",
    "-O2"
);
elf_snapshot!(
    aliases_and_retain,
    "c_test_files/attributes/alias_retain.c",
    "-O2"
);
elf_snapshot!(
    attribute_alignment,
    "c_test_files/attributes/emission_alignment.c",
    "-O2"
);

#[test]
fn object_attribute_errors() {
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "chellsey-object-attribute-errors-{}",
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();
    let src = scratch.0.join("test.c");
    for (source, diagnostic) in [
        (
            "int x __attribute__((section(\".same\"))) = 1;\n\
             const int y __attribute__((section(\".same\"))) = 2;",
            "section type conflict",
        ),
        (
            "int x __attribute__((section(\".same\")));\n\
             __attribute__((section(\".same\"))) void f(void) {}",
            "section type conflict",
        ),
        (
            "int x __attribute__((section(\".bss.probe\"))) = 1;",
            "only zero initializers are allowed",
        ),
        (
            "extern int x __attribute__((alias(\"missing\")));",
            "aliased to undefined symbol",
        ),
        (
            "extern int x __attribute__((alias(\"y\")));\n\
             extern int y __attribute__((alias(\"x\")));",
            "part of an alias cycle",
        ),
        (
            "int x; int f(void) __attribute__((alias(\"x\")));",
            "alias between function and variable",
        ),
        (
            "int f(void) __attribute__((ifunc(\"missing\")));",
            "aliased to undefined resolver",
        ),
        (
            "static int r(void) { return 0; }
             int f(void) __attribute__((ifunc(\"r\")));",
            "must return a function pointer",
        ),
    ] {
        fs::write(&src, source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .args(["-std=gnu17", "-c"])
            .arg(&src)
            .arg("-o")
            .arg(scratch.0.join("out.o"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(diagnostic),
            "{out:?}"
        );
    }
}

#[test]
fn fortified_glibc_wrappers() {
    for flag in ["-O2", "-D__OPTIMIZE__=1"] {
        let bytes = compile_to_object(
            "tests/fixtures/fortify.c",
            &["-std=gnu17", flag, "-D_GNU_SOURCE", "-D_FORTIFY_SOURCE=2"],
        );
        let elf = render_elf(&bytes);
        for name in ["__memcpy_chk", "__strcpy_chk", "__snprintf_chk"] {
            assert!(
                elf.contains(&format!("  {name} GLOBAL NOTYPE DEFAULT UNDEF ")),
                "{flag}: {elf}"
            );
        }
        for line in elf.lines().filter(|line| line.contains(" GLOBAL FUNC ")) {
            assert!(
                matches!(
                    line.split_whitespace().next(),
                    Some("format" | "copy_str" | "copy")
                ),
                "{flag}: {line}"
            );
        }
    }
}

#[test]
fn gnu_inline_symbols() {
    let symbols = |flags: &[&str]| {
        let bytes = compile_to_object("tests/fixtures/gnu_inline.c", flags);
        let elf = render_elf(&bytes);
        let mut symbols: Vec<_> = elf
            .lines()
            .filter_map(|line| line.trim().split_once(" value=").map(|(s, _)| s))
            .filter(|s| !s.contains(" SECTION "))
            .collect();
        symbols.sort_unstable();
        symbols.join("\n")
    };
    let iso = symbols(&["-std=gnu17"]);
    let gnu = symbols(&["-std=gnu89", "-DEXPECT_GNU=1"]);
    insta::assert_snapshot!(symbols(&["-std=gnu17", "-O2"]), @r"
    call GLOBAL FUNC DEFAULT .text
    exported GLOBAL FUNC DEFAULT .text
    promoted GLOBAL FUNC DEFAULT .text
    replaced GLOBAL FUNC DEFAULT .text
    with_extern GLOBAL FUNC DEFAULT .text
    ");
    assert_eq!(
        gnu,
        symbols(&["-std=gnu17", "-fgnu89-inline", "-DEXPECT_GNU=1"])
    );
    assert_eq!(
        iso,
        symbols(&["-std=gnu17", "-fgnu89-inline", "-fno-gnu89-inline"])
    );
    insta::assert_snapshot!(iso, @r"
    call GLOBAL FUNC DEFAULT .text
    exported GLOBAL FUNC DEFAULT .text
    local LOCAL FUNC DEFAULT .text
    promoted GLOBAL FUNC DEFAULT .text
    replaced GLOBAL FUNC DEFAULT .text
    with_extern GLOBAL FUNC DEFAULT .text
    with_extern.localalias LOCAL FUNC DEFAULT .text
    without_extern GLOBAL NOTYPE DEFAULT UNDEF
    wrapper GLOBAL NOTYPE DEFAULT UNDEF
    ");
    insta::assert_snapshot!(gnu, @r"
    call GLOBAL FUNC DEFAULT .text
    exported GLOBAL FUNC DEFAULT .text
    local LOCAL FUNC DEFAULT .text
    promoted GLOBAL FUNC DEFAULT .text
    replaced GLOBAL FUNC DEFAULT .text
    with_extern GLOBAL NOTYPE DEFAULT UNDEF
    without_extern GLOBAL FUNC DEFAULT .text
    without_extern.localalias LOCAL FUNC DEFAULT .text
    wrapper GLOBAL NOTYPE DEFAULT UNDEF
    ");
}
