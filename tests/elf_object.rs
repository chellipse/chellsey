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
    sh_link: u32,
    data: &'a [u8],
}

struct ElfSymbol<'a> {
    name: &'a str,
    st_info: u8,
    st_other: u8,
    st_shndx: u16,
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
            st_size: u64_le(entry, 16),
        });
    }

    (sections, symbols)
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
