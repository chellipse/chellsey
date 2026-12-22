//! Inspect emitted ELF64 relocatable object bytes directly (symbol
//! binding/visibility and non-executable `.note.GNU-stack` section) without
//! external tools or extra crate features.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use object::elf;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap())
}

fn u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn u64_le(bytes: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap())
}

fn cstr(table: &[u8], off: usize) -> &str {
    let end = table[off..].iter().position(|&b| b == 0).unwrap();
    std::str::from_utf8(&table[off..off + end]).unwrap()
}

struct ElfSection<'a> {
    index: u16,
    name: &'a str,
    sh_type: u32,
    sh_flags: u64,
    sh_size: u64,
    sh_link: u32,
    data: &'a [u8],
}

struct ElfSymbol<'a> {
    name: &'a str,
    st_info: u8,
    st_other: u8,
    st_shndx: u16,
    st_value: u64,
    st_size: u64,
}

fn parse_elf64<'a>(bytes: &'a [u8]) -> (Vec<ElfSection<'a>>, Vec<ElfSymbol<'a>>) {
    assert_eq!(&bytes[0..4], b"\x7fELF", "not an ELF file");
    assert_eq!(bytes[4], elf::ELFCLASS64);
    assert_eq!(bytes[5], elf::ELFDATA2LSB);
    assert_eq!(u16_le(bytes, 16), elf::ET_REL);
    assert_eq!(u16_le(bytes, 18), elf::EM_X86_64);

    let e_shoff = u64_le(bytes, 40) as usize;
    let e_shentsize = u16_le(bytes, 58) as usize;
    let e_shnum = u16_le(bytes, 60) as usize;
    let e_shstrndx = u16_le(bytes, 62) as usize;
    assert_eq!(e_shentsize, 64);

    let sh_slice = |idx: usize| -> &'a [u8] {
        let base = e_shoff + idx * e_shentsize;
        let off = u64_le(bytes, base + 24) as usize;
        let size = u64_le(bytes, base + 32) as usize;
        let sh_type = u32_le(bytes, base + 4);
        if sh_type == elf::SHT_NOBITS || size == 0 {
            &[]
        } else {
            &bytes[off..off + size]
        }
    };
    let shstrtab = sh_slice(e_shstrndx);

    let mut sections = Vec::with_capacity(e_shnum);
    for idx in 0..e_shnum {
        let base = e_shoff + idx * e_shentsize;
        let sh_name = u32_le(bytes, base) as usize;
        sections.push(ElfSection {
            index: idx as u16,
            name: cstr(shstrtab, sh_name),
            sh_type: u32_le(bytes, base + 4),
            sh_flags: u64_le(bytes, base + 8),
            sh_size: u64_le(bytes, base + 32),
            sh_link: u32_le(bytes, base + 40),
            data: sh_slice(idx),
        });
    }

    let symtab = sections
        .iter()
        .find(|s| s.sh_type == elf::SHT_SYMTAB)
        .expect("missing SHT_SYMTAB section");
    let strtab = sections[symtab.sh_link as usize].data;
    assert_eq!(symtab.data.len() % 24, 0);

    let mut symbols = Vec::with_capacity(symtab.data.len() / 24);
    for entry in symtab.data.chunks_exact(24) {
        let st_name = u32_le(entry, 0) as usize;
        symbols.push(ElfSymbol {
            name: cstr(strtab, st_name),
            st_info: entry[4],
            st_other: entry[5],
            st_shndx: u16_le(entry, 6),
            st_value: u64_le(entry, 8),
            st_size: u64_le(entry, 16),
        });
    }

    (sections, symbols)
}

#[test]
fn jump_table_relocations_reference_the_text_section() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!("chellsey-jt-{nonce}")));
    fs::create_dir(&scratch.0).unwrap();
    let obj = scratch.0.join("switch.o");
    let status = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .args([
            "-c",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/c_test_files/switch/table_clusters.c"
            ),
            "-o",
        ])
        .arg(&obj)
        .status()
        .unwrap();
    assert!(status.success());
    let bytes = fs::read(obj).unwrap();
    let (sections, symbols) = parse_elf64(&bytes);
    let section = |name| sections.iter().find(|s| s.name == name).unwrap();
    let text = section(".text");
    let rodata = section(".rodata");
    // Seven slots in the negative cluster, five in the positive one,
    // six in the loop. Interior holes consume slots too.
    assert!(rodata.data.len() >= 18 * 4);
    let rela = section(".rela.rodata");
    assert_eq!(rela.sh_type, elf::SHT_RELA);
    assert_eq!(rela.data.len(), 18 * 24);
    let table_start = u64_le(rela.data, 0);
    for (i, record) in rela.data.chunks_exact(24).enumerate() {
        assert_eq!(u64_le(record, 0), table_start + 4 * i as u64);
        assert_eq!(u32_le(record, 8), elf::R_X86_64_PC32);
        let symbol = &symbols[u32_le(record, 12) as usize];
        assert_eq!(symbol.st_info & 0xf, elf::STT_SECTION);
        assert_eq!(symbol.st_shndx, text.index);
    }
}

#[test]
fn emitted_elf_exports_global_default_symbols_and_nonexec_gnu_stack() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-elf-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();

    let src = scratch.0.join("lib.c");
    let obj_path = scratch.0.join("lib.o");
    fs::write(
        &src,
        r#"
int external_callee(int x);
int exported_add(int a, int b) {
    return external_callee(a) + b;
}
int exported_zero(void) {
    return 0;
}
"#,
    )
    .unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&src)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .expect("run chellsey");
    assert!(status.success(), "chellsey failed: {status}");

    let bytes = fs::read(&obj_path).unwrap();
    let (sections, symbols) = parse_elf64(&bytes);

    let text = sections
        .iter()
        .find(|s| s.name == ".text")
        .expect("missing `.text` section");

    // BUG 1 regression: every defined external-linkage function must be
    // STB_GLOBAL + STV_DEFAULT (not STV_HIDDEN) so shared libraries export it.
    for name in ["exported_add", "exported_zero"] {
        let sym = symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("missing defined symbol `{name}`"));
        assert_eq!(sym.st_shndx, text.index, "`{name}` must be in `.text`");
        assert!(sym.st_size > 0, "`{name}` must have non-zero size");
        assert_eq!(
            sym.st_info >> 4,
            elf::STB_GLOBAL,
            "`{name}` must be STB_GLOBAL"
        );
        assert_eq!(
            sym.st_info & 0xf,
            elf::STT_FUNC,
            "`{name}` must be STT_FUNC"
        );
        assert_eq!(
            sym.st_other & 0x3,
            elf::STV_DEFAULT,
            "`{name}` must have STV_DEFAULT visibility"
        );
    }

    // Undefined external call target must also be STB_GLOBAL + STV_DEFAULT.
    let ext = symbols
        .iter()
        .find(|s| s.name == "external_callee")
        .expect("missing undefined symbol `external_callee`");
    assert_eq!(ext.st_shndx, elf::SHN_UNDEF);
    assert_eq!(ext.st_info >> 4, elf::STB_GLOBAL);
    assert_eq!(ext.st_other & 0x3, elf::STV_DEFAULT);

    // BUG 2 regression: empty, non-executable `.note.GNU-stack` SHT_PROGBITS section.
    let gnu_stack = sections
        .iter()
        .find(|s| s.name == ".note.GNU-stack")
        .expect("missing `.note.GNU-stack` section");
    assert_eq!(gnu_stack.sh_type, elf::SHT_PROGBITS);
    assert_eq!(
        gnu_stack.sh_flags, 0,
        "`.note.GNU-stack` must be non-executable"
    );
    assert!(gnu_stack.data.is_empty(), "`.note.GNU-stack` must be empty");
}

#[test]
fn inline_definition_binding_follows_file_scope_declarations() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-inline-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();

    let src = scratch.0.join("inline.c");
    let obj_path = scratch.0.join("inline.o");
    fs::write(
        &src,
        r#"
inline int local_add(int a, int b) { return a + b; }
[[nodiscard]] inline int local_attr(int x) { return x; }
typedef int Score;
inline Score local_score(int x) { return x; }
int ext_attr(int x);
__attribute__((noinline)) inline int ext_attr(int x) { return x; }
inline int unused_inline(int x) { return x; }
int plain_add(int a, int b) { return a + b; }
int ext_decl(int x);
inline int ext_decl(int x) { return x; }
extern inline int ext_inline(int x) { return x; }
inline int only_declared(int x);
int main(void) {
    inline int local_add(int, int);
    return local_add(1, 2) + local_attr(1) + local_score(1) + ext_attr(1) + plain_add(1, 2) +
           ext_decl(1) + ext_inline(1) + only_declared(1);
}
"#,
    )
    .unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&src)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .expect("run chellsey");
    assert!(status.success(), "chellsey failed: {status}");

    let bytes = fs::read(&obj_path).unwrap();
    let (_sections, symbols) = parse_elf64(&bytes);
    let binding = |name: &str| {
        symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("missing symbol `{name}`"))
            .st_info
            >> 4
    };

    // 6.7.4p7: every file-scope declaration is `inline` and none is
    // `extern` (a block-scope declaration does not count), so these are
    // inline definitions: they provide no definition here, and uses refer
    // to the external definition of another translation unit.
    for name in ["local_add", "local_attr", "local_score"] {
        let sym = symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("missing symbol `{name}`"));
        assert_eq!(sym.st_shndx, elf::SHN_UNDEF, "`{name}` must stay undefined");
        assert_eq!(
            binding(name),
            elf::STB_GLOBAL,
            "`{name}` must be STB_GLOBAL"
        );
    }
    let unused = symbols.iter().find(|s| s.name == "unused_inline");
    assert!(
        unused.is_none_or(|s| s.st_shndx == elf::SHN_UNDEF),
        "an unused inline definition must not be emitted"
    );
    // A plain definition, a prior non-inline declaration, and `extern
    // inline` each make an external definition: STB_GLOBAL.
    for name in ["plain_add", "ext_decl", "ext_inline", "ext_attr"] {
        assert_eq!(
            binding(name),
            elf::STB_GLOBAL,
            "`{name}` must be STB_GLOBAL"
        );
    }
    // Declared `inline` but never defined here: an ordinary undefined
    // external reference.
    let only = symbols
        .iter()
        .find(|s| s.name == "only_declared")
        .expect("missing `only_declared`");
    assert_eq!(only.st_shndx, elf::SHN_UNDEF);
    assert_eq!(only.st_info >> 4, elf::STB_GLOBAL);
}

// An inline-only `always_inline` function leaves no symbol at all at
// -O0 (inlined, then dropped unemitted — not even an undefined
// reference), and a `noinline` static is still a defined local
// function at -O2.
#[test]
fn always_inline_leaves_no_symbol_and_noinline_stays() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-always-inline-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();

    let src = scratch.0.join("ai.c");
    fs::write(
        &src,
        r#"
inline __attribute__((always_inline)) int ai(int x) { return x + 1; }
__attribute__((noinline)) static int ni(int x) { return x + 1; }
int main(void) { return ai(1) + ni(2); }
"#,
    )
    .unwrap();

    for (tag, opt) in [("o0", None), ("o2", Some("-O2"))] {
        let obj_path = scratch.0.join(format!("ai_{tag}.o"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_chellsey"));
        if let Some(o) = opt {
            cmd.arg(o);
        }
        let status = cmd
            .arg(&src)
            .arg("-o")
            .arg(&obj_path)
            .status()
            .expect("run chellsey");
        assert!(status.success(), "chellsey failed: {status}");
        let bytes = fs::read(&obj_path).unwrap();
        let (_sections, symbols) = parse_elf64(&bytes);
        assert!(
            symbols.iter().all(|s| s.name != "ai"),
            "`ai` must leave no symbol at {tag}"
        );
        let ni = symbols
            .iter()
            .find(|s| s.name == "ni")
            .unwrap_or_else(|| panic!("missing symbol `ni` at {tag}"));
        assert_ne!(ni.st_shndx, elf::SHN_UNDEF, "`ni` must be defined at {tag}");
        assert_eq!(
            ni.st_info >> 4,
            elf::STB_LOCAL,
            "`ni` must be STB_LOCAL at {tag}"
        );
    }
}

#[test]
fn thread_local_emits_tls_sections_symbols_and_relocations() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-tls-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();

    let src = scratch.0.join("tls.c");
    let obj_path = scratch.0.join("tls.o");
    fs::write(
        &src,
        r#"
_Thread_local int def_init = 42;
_Thread_local int def_zero;
static _Thread_local long stat_init = 7;
static _Thread_local long stat_zero;
extern _Thread_local int ext_tls;

int read_all(void) {
    return def_init + def_zero + (int)stat_init + (int)stat_zero + ext_tls;
}
"#,
    )
    .unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&src)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .expect("run chellsey");
    assert!(status.success(), "chellsey failed: {status}");

    let bytes = fs::read(&obj_path).unwrap();
    let (sections, symbols) = parse_elf64(&bytes);

    let tls_flags = u64::from(elf::SHF_WRITE | elf::SHF_ALLOC | elf::SHF_TLS);
    let tdata = sections
        .iter()
        .find(|s| s.name == ".tdata")
        .expect("missing `.tdata` section");
    assert_eq!(tdata.sh_type, elf::SHT_PROGBITS);
    assert_eq!(tdata.sh_flags, tls_flags);

    let tbss = sections
        .iter()
        .find(|s| s.name == ".tbss")
        .expect("missing `.tbss` section");
    assert_eq!(tbss.sh_type, elf::SHT_NOBITS);
    assert_eq!(tbss.sh_flags, tls_flags);

    let find_sym = |name: &str| {
        symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("missing symbol `{name}`"))
    };
    for (name, shndx, bind, size) in [
        ("def_init", tdata.index, elf::STB_GLOBAL, 4),
        ("def_zero", tbss.index, elf::STB_GLOBAL, 4),
        ("stat_init", tdata.index, elf::STB_LOCAL, 8),
        ("stat_zero", tbss.index, elf::STB_LOCAL, 8),
        ("ext_tls", elf::SHN_UNDEF, elf::STB_GLOBAL, 0),
    ] {
        let sym = find_sym(name);
        assert_eq!(sym.st_shndx, shndx, "`{name}` section mismatch");
        assert_eq!(sym.st_info >> 4, bind, "`{name}` binding mismatch");
        assert_eq!(sym.st_info & 0xf, elf::STT_TLS, "`{name}` must be STT_TLS");
        assert_eq!(sym.st_size, size, "`{name}` size mismatch");
    }

    let rela = sections
        .iter()
        .find(|s| s.name == ".rela.text")
        .expect("missing `.rela.text` section");
    let mut relocs: Vec<(String, u32, i64)> = Vec::new();
    for entry in rela.data.chunks_exact(24) {
        let r_info = u64_le(entry, 8);
        let sym_idx = (r_info >> 32) as usize;
        let r_type = (r_info & 0xffff_ffff) as u32;
        let r_addend = u64_le(entry, 16) as i64;
        relocs.push((symbols[sym_idx].name.to_owned(), r_type, r_addend));
    }
    for name in ["def_init", "def_zero", "stat_init", "stat_zero"] {
        assert!(
            relocs
                .iter()
                .any(|(s, t, a)| s == name && *t == elf::R_X86_64_TPOFF32 && *a == 0),
            "missing R_X86_64_TPOFF32 + 0 for `{name}` in {relocs:?}"
        );
    }
    assert!(
        relocs
            .iter()
            .any(|(s, t, a)| s == "ext_tls" && *t == elf::R_X86_64_GOTTPOFF && *a == -4),
        "missing R_X86_64_GOTTPOFF - 4 for `ext_tls` in {relocs:?}"
    );
}

#[test]
fn sparse_and_zero_globals_match_section_placement_and_padding() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-sparse-data-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();

    let src = scratch.0.join("sparse.c");
    let obj_path = scratch.0.join("sparse.o");
    fs::write(
        &src,
        r#"
extern int ext_sym;
const int ro_zero[128];
int rw_zero[4096];
char sparse_str[2][64] = { "1234", };
int sparse_holes[64] = { [0] = 0x11223344, [32] = 0x55667788, [63] = 0x77665544 };
int *sparse_ptrs[32] = { [0] = &ext_sym, [16] = &ext_sym + 2 };
"#,
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .args(["--dump=asm", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj_path)
        .output()
        .expect("run chellsey");
    assert!(
        out.status.success(),
        "chellsey failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let asm = String::from_utf8(out.stdout).unwrap();
    assert!(asm.contains(".section .rodata\n"), "{asm}");
    assert!(asm.contains("ro_zero:\n    .zero 512\n"), "{asm}");
    assert!(asm.contains("rw_zero:\n    .zero 16384\n"), "{asm}");
    assert!(asm.contains("    .zero 124\n"), "{asm}");

    let bytes = fs::read(&obj_path).unwrap();
    // 16 KiB `.bss` must stay NOBITS and not inflate the object file.
    assert!(
        bytes.len() < 4096,
        "object file unexpectedly large ({} bytes)",
        bytes.len()
    );
    let (sections, symbols) = parse_elf64(&bytes);
    let sec = |name: &str| {
        sections
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("missing `{name}` section"))
    };
    let sym = |name: &str| {
        symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("missing `{name}` symbol"))
    };

    let rodata = sec(".rodata");
    assert_eq!(rodata.sh_type, elf::SHT_PROGBITS);
    assert_eq!(rodata.sh_flags, u64::from(elf::SHF_ALLOC));
    let ro = sym("ro_zero");
    assert_eq!(ro.st_shndx, rodata.index);
    assert_eq!(ro.st_size, 512);
    let ro_slice = &rodata.data[ro.st_value as usize..ro.st_value as usize + 512];
    assert!(ro_slice.iter().all(|&b| b == 0));

    let bss = sec(".bss");
    assert_eq!(bss.sh_type, elf::SHT_NOBITS);
    assert_eq!(bss.sh_flags, u64::from(elf::SHF_ALLOC | elf::SHF_WRITE));
    assert_eq!(bss.sh_size, 16384);
    let rw = sym("rw_zero");
    assert_eq!(rw.st_shndx, bss.index);
    assert_eq!(rw.st_size, 16384);

    let data = sec(".data");
    assert_eq!(data.sh_type, elf::SHT_PROGBITS);
    assert_eq!(data.sh_flags, u64::from(elf::SHF_ALLOC | elf::SHF_WRITE));

    let s = sym("sparse_str");
    assert_eq!(s.st_shndx, data.index);
    assert_eq!(s.st_size, 128);
    let s_bytes = &data.data[s.st_value as usize..s.st_value as usize + 128];
    assert_eq!(&s_bytes[..4], b"1234");
    assert!(s_bytes[4..].iter().all(|&b| b == 0));

    let h = sym("sparse_holes");
    assert_eq!(h.st_shndx, data.index);
    assert_eq!(h.st_size, 256);
    let h_bytes = &data.data[h.st_value as usize..h.st_value as usize + 256];
    assert_eq!(u32_le(h_bytes, 0), 0x1122_3344);
    assert!(h_bytes[4..128].iter().all(|&b| b == 0));
    assert_eq!(u32_le(h_bytes, 128), 0x5566_7788);
    assert!(h_bytes[132..252].iter().all(|&b| b == 0));
    assert_eq!(u32_le(h_bytes, 252), 0x7766_5544);

    let p = sym("sparse_ptrs");
    assert_eq!(p.st_shndx, data.index);
    assert_eq!(p.st_size, 256);
    let p_bytes = &data.data[p.st_value as usize..p.st_value as usize + 256];
    assert!(p_bytes.iter().all(|&b| b == 0));

    let rela = sec(".rela.data");
    let mut relocs: Vec<(u64, String, u32, i64)> = Vec::new();
    for entry in rela.data.chunks_exact(24) {
        let r_offset = u64_le(entry, 0);
        let r_info = u64_le(entry, 8);
        let sym_idx = (r_info >> 32) as usize;
        let r_type = (r_info & 0xffff_ffff) as u32;
        let r_addend = u64_le(entry, 16) as i64;
        relocs.push((r_offset, symbols[sym_idx].name.to_owned(), r_type, r_addend));
    }
    assert_eq!(
        relocs,
        vec![
            (p.st_value, "ext_sym".to_owned(), elf::R_X86_64_64, 0),
            (p.st_value + 128, "ext_sym".to_owned(), elf::R_X86_64_64, 8),
        ]
    );
}
