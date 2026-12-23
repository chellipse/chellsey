//! In-house x86-64 AT&T-syntax assembler for GNU inline and file-scope asm.
//!
//! Assembles a bounded x86-64 instruction and directive subset directly into
//! bytes, relocations, and intra-function label fixups, returning clean
//! span-carrying diagnostics for unsupported mnemonics or directives.

use std::collections::HashMap;

use anyhow::anyhow;
use object::elf;

use super::machine::{AsmDefinedSym, AsmFragment, CodeBuf, LabelId, Reloc, RelocKind};
use crate::diagnostic::{Error, Span};
use crate::types::{FileAsm, Linkage, Visibility};

pub struct AssembledAsm {
    pub text: String,
    pub bytes: Vec<u8>,
    pub relocs: Vec<Reloc>,
    pub fixups: Vec<(usize, LabelId)>,
}

fn err(span: &Span, msg: impl Into<String>) -> Error {
    span.clone().into_error(anyhow!(msg.into()))
}

// Split an assembly template into trimmed logical statements, stripping `#`,
// `//`, and `/* ... */` comments while respecting double-quoted strings.
pub(super) fn split_stmts(src: &str, span: &Span) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                cur.push('"');
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    let c = bytes[i];
                    cur.push(c as char);
                    i += 1;
                    if c == b'\\' && i < bytes.len() {
                        cur.push(bytes[i] as char);
                        i += 1;
                    } else if c == b'"' {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return Err(err(span, "unterminated string literal in `asm`"));
                }
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                let mut closed = false;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(err(span, "unterminated block comment in `asm`"));
                }
                cur.push(' ');
            }
            b'\n' | b';' => {
                let s = cur.trim();
                if !s.is_empty() {
                    out.push(s.to_owned());
                }
                cur.clear();
                i += 1;
            }
            c => {
                cur.push(c as char);
                i += 1;
            }
        }
    }
    let s = cur.trim();
    if !s.is_empty() {
        out.push(s.to_owned());
    }
    Ok(out)
}

fn split_label_prefix(stmt: &str) -> (Option<&str>, &str) {
    let bytes = stmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b' ' | b'\t' | b',' | b'(' => return (None, stmt),
            b':' => {
                let label = &stmt[..i];
                if !label.is_empty() {
                    return (Some(label), stmt[i + 1..].trim());
                }
                return (None, stmt);
            }
            _ => i += 1,
        }
    }
    (None, stmt)
}

fn zero_op_bytes(mnemonic: &str) -> Option<&'static [u8]> {
    Some(match mnemonic {
        "nop" => &[0x90],
        "pause" => &[0xF3, 0x90],
        "ud2" => &[0x0F, 0x0B],
        "mfence" => &[0x0F, 0xAE, 0xF0],
        "lfence" => &[0x0F, 0xAE, 0xE8],
        "sfence" => &[0x0F, 0xAE, 0xF8],
        "ret" | "retq" => &[0xC3],
        "leave" | "leaveq" => &[0xC9],
        "hlt" => &[0xF4],
        "int3" => &[0xCC],
        "clc" => &[0xF8],
        "stc" => &[0xF9],
        "cmc" => &[0xF5],
        "cld" => &[0xFC],
        "std" => &[0xFD],
        "sahf" => &[0x9E],
        "lahf" => &[0x9F],
        "cpuid" => &[0x0F, 0xA2],
        "rdtsc" => &[0x0F, 0x31],
        "rdtscp" => &[0x0F, 0x01, 0xF9],
        "syscall" => &[0x0F, 0x05],
        "endbr64" => &[0xF3, 0x0F, 0x1E, 0xFA],
        "cbtw" | "cbw" => &[0x66, 0x98],
        "cwtl" | "cwde" => &[0x98],
        "cltq" | "cdqe" => &[0x48, 0x98],
        "cwtd" | "cwd" => &[0x66, 0x99],
        "cltd" | "cdq" => &[0x99],
        "cqto" | "cqo" => &[0x48, 0x99],
        _ => return None,
    })
}

fn parse_int_expr(s: &str, span: &Span) -> Result<i64, Error> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('-') {
        return parse_int_expr(rest, span).map(|v| v.wrapping_neg());
    }
    if let Some(rest) = s.strip_prefix('+') {
        return parse_int_expr(rest, span);
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16)
            .map(|v| v as i64)
            .map_err(|_| err(span, format!("invalid integer `{s}` in `asm`")))
    } else if let Some(bin) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        u64::from_str_radix(bin, 2)
            .map(|v| v as i64)
            .map_err(|_| err(span, format!("invalid integer `{s}` in `asm`")))
    } else if s.len() > 1 && s.starts_with('0') && s.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        u64::from_str_radix(&s[1..], 8)
            .map(|v| v as i64)
            .map_err(|_| err(span, format!("invalid integer `{s}` in `asm`")))
    } else {
        s.parse::<i64>()
            .or_else(|_| s.parse::<u64>().map(|v| v as i64))
            .map_err(|_| err(span, format!("invalid integer `{s}` in `asm`")))
    }
}

fn unquote_asm_str(s: &str, span: &Span) -> Result<Vec<u8>, Error> {
    let s = s.trim();
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Err(err(
            span,
            format!("expected quoted string in `asm`, got `{s}`"),
        ));
    };
    let mut out = Vec::new();
    let bytes = inner.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'0'..=b'7' => {
                    let mut val = 0u8;
                    let mut count = 0;
                    while i < bytes.len() && count < 3 && (b'0'..=b'7').contains(&bytes[i]) {
                        val = val.wrapping_mul(8).wrapping_add(bytes[i] - b'0');
                        i += 1;
                        count += 1;
                    }
                    out.push(val);
                    continue;
                }
                other => out.push(other),
            }
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn split_csv(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_str = false;
    let mut esc = false;
    let mut start = 0;
    for (i, b) in s.bytes().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b',' {
            out.push(s[start..i].trim());
            start = i + 1;
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() || !out.is_empty() {
        out.push(tail);
    }
    out
}

fn emit_data_directive(
    dir: &str,
    rest: &str,
    out: &mut Vec<u8>,
    align: &mut u64,
    exec: bool,
    span: &Span,
) -> Result<bool, Error> {
    match dir {
        ".byte" => {
            for item in split_csv(rest) {
                out.push(parse_int_expr(item, span)? as u8);
            }
        }
        ".word" | ".short" | ".2byte" => {
            for item in split_csv(rest) {
                out.extend_from_slice(&(parse_int_expr(item, span)? as u16).to_le_bytes());
            }
        }
        ".long" | ".int" | ".4byte" => {
            for item in split_csv(rest) {
                out.extend_from_slice(&(parse_int_expr(item, span)? as u32).to_le_bytes());
            }
        }
        ".quad" | ".8byte" => {
            for item in split_csv(rest) {
                out.extend_from_slice(&parse_int_expr(item, span)?.to_le_bytes());
            }
        }
        ".zero" | ".space" | ".skip" => {
            let parts = split_csv(rest);
            if parts.is_empty() || parts.len() > 2 {
                return Err(err(span, format!("invalid `{dir}` directive in `asm`")));
            }
            let count = parse_int_expr(parts[0], span)?;
            if count < 0 {
                return Err(err(span, format!("negative size in `{dir}` directive")));
            }
            let fill = if parts.len() == 2 {
                parse_int_expr(parts[1], span)? as u8
            } else {
                0
            };
            out.resize(out.len() + count as usize, fill);
        }
        ".ascii" | ".asciz" | ".string" => {
            for item in split_csv(rest) {
                out.extend_from_slice(&unquote_asm_str(item, span)?);
                if dir != ".ascii" {
                    out.push(0);
                }
            }
        }
        ".p2align" | ".balign" | ".align" => {
            let parts = split_csv(rest);
            if parts.is_empty() {
                return Err(err(span, format!("missing alignment in `{dir}` directive")));
            }
            let raw = parse_int_expr(parts[0], span)?;
            if raw < 0 || (dir == ".p2align" && raw > 28) {
                return Err(err(span, format!("invalid alignment `{raw}` in `{dir}`")));
            }
            let a = if dir == ".p2align" {
                1u64 << raw
            } else {
                raw as u64
            };
            if a == 0 || !a.is_power_of_two() {
                return Err(err(
                    span,
                    format!("non-power-of-two alignment `{a}` in `{dir}`"),
                ));
            }
            *align = (*align).max(a);
            let fill = if parts.len() >= 2 && !parts[1].is_empty() {
                parse_int_expr(parts[1], span)? as u8
            } else if exec {
                0x90
            } else {
                0
            };
            let rem = (out.len() as u64) & (a - 1);
            if rem != 0 {
                out.resize(out.len() + (a - rem) as usize, fill);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn parse_cc(s: &str) -> Option<u8> {
    Some(match s {
        "o" => 0x0,
        "no" => 0x1,
        "b" | "c" | "nae" => 0x2,
        "ae" | "nb" | "nc" => 0x3,
        "e" | "z" => 0x4,
        "ne" | "nz" => 0x5,
        "be" | "na" => 0x6,
        "a" | "nbe" => 0x7,
        "s" => 0x8,
        "ns" => 0x9,
        "p" | "pe" => 0xA,
        "np" | "po" => 0xB,
        "l" | "nge" => 0xC,
        "ge" | "nl" => 0xD,
        "le" | "ng" => 0xE,
        "g" | "nle" => 0xF,
        _ => return None,
    })
}

enum PendingBranch {
    Named { pos: usize, sym: String },
    Numeric { pos: usize, digit: usize, forward: bool },
}

#[derive(Default)]
struct AsmStream {
    buf: CodeBuf,
    relocs: Vec<Reloc>,
    fixups: Vec<(usize, LabelId)>,
    named_labels: HashMap<String, usize>,
    num_labels: [Vec<usize>; 10],
    branches: Vec<PendingBranch>,
}

impl AsmStream {
    fn define_label(&mut self, label: &str) {
        let pos = self.buf.len();
        if label.len() == 1 && label.as_bytes()[0].is_ascii_digit() {
            self.num_labels[(label.as_bytes()[0] - b'0') as usize].push(pos);
        } else {
            self.named_labels.insert(label.to_owned(), pos);
        }
    }

    fn resolve_branches(
        &mut self,
        goto_targets: &[(String, LabelId)],
        span: &Span,
    ) -> Result<(), Error> {
        for br in std::mem::take(&mut self.branches) {
            match br {
                PendingBranch::Numeric { pos, digit, forward } => {
                    let defs = &self.num_labels[digit];
                    let target = if forward {
                        defs.iter().copied().find(|&d| d > pos)
                    } else {
                        defs.iter().copied().rfind(|&d| d <= pos)
                    };
                    let Some(t) = target else {
                        let dir = if forward { 'f' } else { 'b' };
                        return Err(err(
                            span,
                            format!("undefined local label `{digit}{dir}` in `asm`"),
                        ));
                    };
                    let disp = (t as isize - (pos as isize + 4)) as i32;
                    self.buf.0[pos..pos + 4].copy_from_slice(&disp.to_le_bytes());
                }
                PendingBranch::Named { pos, sym } => {
                    if let Some(&(_, id)) = goto_targets.iter().find(|(n, _)| n == &sym) {
                        self.fixups.push((pos, id));
                    } else if let Some(&t) = self.named_labels.get(&sym) {
                        let disp = (t as isize - (pos as isize + 4)) as i32;
                        self.buf.0[pos..pos + 4].copy_from_slice(&disp.to_le_bytes());
                    } else {
                        self.relocs.push(Reloc {
                            offset: pos,
                            symbol: sym,
                            kind: RelocKind::PltRel32,
                            addend: -4,
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn record_branch(&mut self, target: &str, span: &Span) -> Result<(), Error> {
        let sym = target
            .trim()
            .strip_suffix("@PLT")
            .or_else(|| target.trim().strip_suffix("@plt"))
            .unwrap_or(target.trim());
        if sym.is_empty()
            || !sym
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$'))
        {
            return Err(err(
                span,
                format!("invalid branch target `{target}` in `asm`"),
            ));
        }
        let pos = self.buf.len();
        self.buf.le32(0);
        let bytes = sym.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_digit() && matches!(bytes[1], b'f' | b'b') {
            self.branches.push(PendingBranch::Numeric {
                pos,
                digit: (bytes[0] - b'0') as usize,
                forward: bytes[1] == b'f',
            });
        } else {
            self.branches
                .push(PendingBranch::Named { pos, sym: sym.to_owned() });
        }
        Ok(())
    }
}

fn emit_instruction(stream: &mut AsmStream, stmt: &str, span: &Span) -> Result<(), Error> {
    let (raw_mnem, rest) = match stmt.find(|c: char| c.is_ascii_whitespace()) {
        Some(pos) => (&stmt[..pos], stmt[pos..].trim()),
        None => (stmt, ""),
    };
    let mnem = raw_mnem.to_ascii_lowercase();
    if rest.is_empty()
        && let Some(op) = zero_op_bytes(&mnem)
    {
        stream.buf.bytes(op);
        return Ok(());
    }
    if mnem == "jmp" || mnem == "jmpq" {
        stream.buf.b(0xE9);
        return stream.record_branch(rest, span);
    }
    if mnem == "call" || mnem == "callq" {
        stream.buf.b(0xE8);
        return stream.record_branch(rest, span);
    }
    if let Some(cc) = mnem.strip_prefix('j').and_then(parse_cc) {
        stream.buf.bytes(&[0x0F, 0x80 + cc]);
        return stream.record_branch(rest, span);
    }
    Err(err(
        span,
        format!("unsupported assembly instruction `{stmt}` in `asm`"),
    ))
}

fn assemble_stmt(
    stmt: &str,
    stream: &mut AsmStream,
    align: &mut u64,
    exec: bool,
    span: &Span,
) -> Result<(), Error> {
    let (mnem, rest) = match stmt.find(|c: char| c.is_ascii_whitespace()) {
        Some(pos) => (&stmt[..pos], stmt[pos..].trim()),
        None => (stmt, ""),
    };
    if mnem.starts_with('.') {
        if emit_data_directive(mnem, rest, &mut stream.buf.0, align, exec, span)? {
            return Ok(());
        }
        return Err(err(
            span,
            format!("unsupported assembly directive `{mnem}` in `asm`"),
        ));
    }
    emit_instruction(stream, stmt, span)
}

pub fn assemble_inline(template: &str, span: &Span) -> Result<AssembledAsm, Error> {
    assemble_inline_with_gotos(template, &[], span)
}

pub fn assemble_inline_with_gotos(
    template: &str,
    goto_targets: &[(String, LabelId)],
    span: &Span,
) -> Result<AssembledAsm, Error> {
    let stmts = split_stmts(template, span)?;
    let mut stream = AsmStream::default();
    let mut align = 1u64;
    for stmt in &stmts {
        let mut cur = stmt.as_str();
        while let (Some(label), rest) = split_label_prefix(cur) {
            stream.define_label(label);
            cur = rest;
        }
        if !cur.is_empty() {
            assemble_stmt(cur, &mut stream, &mut align, true, span)?;
        }
    }
    stream.resolve_branches(goto_targets, span)?;
    Ok(AssembledAsm {
        text: template.to_owned(),
        bytes: stream.buf.0,
        relocs: stream.relocs,
        fixups: stream.fixups,
    })
}

#[derive(Clone)]
struct SectionSpec {
    name: String,
    sh_type: u32,
    sh_flags: u64,
}

impl SectionSpec {
    fn preset(name: &str, sh_type: u32, sh_flags: u32) -> Self {
        Self { name: name.into(), sh_type, sh_flags: u64::from(sh_flags) }
    }
}

fn parse_section_directive(rest: &str, span: &Span) -> Result<SectionSpec, Error> {
    let parts = split_csv(rest);
    if parts.is_empty() || parts[0].is_empty() {
        return Err(err(span, "missing section name in `.section` directive"));
    }
    let name = parts[0].trim_matches('"').to_owned();
    let mut sh_flags = u64::from(elf::SHF_ALLOC);
    let mut sh_type = elf::SHT_PROGBITS;
    if parts.len() >= 2 && !parts[1].is_empty() {
        sh_flags = 0;
        for &b in &unquote_asm_str(parts[1], span)? {
            sh_flags |= u64::from(match b {
                b'a' => elf::SHF_ALLOC,
                b'w' => elf::SHF_WRITE,
                b'x' => elf::SHF_EXECINSTR,
                b'M' => elf::SHF_MERGE,
                b'S' => elf::SHF_STRINGS,
                b'T' => elf::SHF_TLS,
                b'R' => elf::SHF_GNU_RETAIN,
                _ => {
                    return Err(err(
                        span,
                        format!("unsupported `.section` flag `{}`", b as char),
                    ));
                }
            });
        }
    } else if name == ".text" || name.starts_with(".text.") {
        sh_flags |= u64::from(elf::SHF_EXECINSTR);
    } else if name == ".data" || name.starts_with(".data.") || name == ".bss" {
        sh_flags |= u64::from(elf::SHF_WRITE);
        if name == ".bss" {
            sh_type = elf::SHT_NOBITS;
        }
    }
    if parts.len() >= 3 && !parts[2].is_empty() {
        sh_type = match parts[2].trim_start_matches(['@', '%']) {
            "progbits" => elf::SHT_PROGBITS,
            "nobits" => elf::SHT_NOBITS,
            "note" => elf::SHT_NOTE,
            "init_array" => elf::SHT_INIT_ARRAY,
            "fini_array" => elf::SHT_FINI_ARRAY,
            _ => {
                return Err(err(
                    span,
                    format!("unsupported `.section` type `{}`", parts[2]),
                ));
            }
        };
    }
    Ok(SectionSpec { name, sh_type, sh_flags })
}

#[derive(Default)]
struct SymAttrs {
    linkage: Option<Linkage>,
    weak: bool,
    visibility: Visibility,
    function: bool,
    size: Option<u64>,
}

pub fn assemble_file(file_asm: &[FileAsm]) -> Result<Vec<AsmFragment>, Error> {
    if file_asm.is_empty() {
        return Ok(Vec::new());
    }
    let text = || {
        SectionSpec::preset(
            ".text",
            elf::SHT_PROGBITS,
            elf::SHF_ALLOC | elf::SHF_EXECINSTR,
        )
    };
    let mut cur_sec = text();
    let mut prev_sec = text();
    let mut sec_stack: Vec<SectionSpec> = Vec::new();
    let mut frags: Vec<(AsmFragment, AsmStream)> = Vec::new();
    let mut frag_idx: HashMap<String, usize> = HashMap::new();
    let mut sym_attrs: HashMap<String, SymAttrs> = HashMap::new();
    let mut sym_defs: Vec<(usize, String, usize)> = Vec::new();

    let ensure_frag = |sec: &SectionSpec,
                       frags: &mut Vec<(AsmFragment, AsmStream)>,
                       frag_idx: &mut HashMap<String, usize>|
     -> usize {
        *frag_idx.entry(sec.name.clone()).or_insert_with(|| {
            let idx = frags.len();
            frags.push((
                AsmFragment {
                    section: sec.name.clone(),
                    sh_type: sec.sh_type,
                    sh_flags: sec.sh_flags,
                    align: 1,
                    bytes: Vec::new(),
                    relocs: Vec::new(),
                    symbols: Vec::new(),
                },
                AsmStream::default(),
            ));
            idx
        })
    };

    for item in file_asm {
        let span = &item.span;
        for stmt in split_stmts(&item.template, span)? {
            let mut cur = stmt.as_str();
            while let (Some(label), rest) = split_label_prefix(cur) {
                let idx = ensure_frag(&cur_sec, &mut frags, &mut frag_idx);
                let off = frags[idx].1.buf.len();
                frags[idx].1.define_label(label);
                if !(label.len() == 1 && label.as_bytes()[0].is_ascii_digit()) {
                    sym_defs.push((idx, label.to_owned(), off));
                }
                cur = rest;
            }
            if cur.is_empty() {
                continue;
            }
            let (head, rest) = match cur.find(|c: char| c.is_ascii_whitespace()) {
                Some(pos) => (&cur[..pos], cur[pos..].trim()),
                None => (cur, ""),
            };
            match head {
                ".text" => {
                    prev_sec = cur_sec;
                    cur_sec = text();
                }
                ".data" => {
                    prev_sec = cur_sec;
                    cur_sec = SectionSpec::preset(
                        ".data",
                        elf::SHT_PROGBITS,
                        elf::SHF_ALLOC | elf::SHF_WRITE,
                    );
                }
                ".bss" => {
                    prev_sec = cur_sec;
                    cur_sec = SectionSpec::preset(
                        ".bss",
                        elf::SHT_NOBITS,
                        elf::SHF_ALLOC | elf::SHF_WRITE,
                    );
                }
                ".section" => {
                    let next = parse_section_directive(rest, span)?;
                    prev_sec = cur_sec;
                    cur_sec = next;
                }
                ".pushsection" => {
                    let next = parse_section_directive(rest, span)?;
                    sec_stack.push(cur_sec.clone());
                    prev_sec = cur_sec;
                    cur_sec = next;
                }
                ".popsection" => {
                    let next = sec_stack.pop().ok_or_else(|| {
                        err(span, "`.popsection` without matching `.pushsection`")
                    })?;
                    prev_sec = cur_sec;
                    cur_sec = next;
                }
                ".previous" => std::mem::swap(&mut cur_sec, &mut prev_sec),
                ".globl" | ".global" | ".local" | ".weak" => {
                    for sym in split_csv(rest).into_iter().filter(|s| !s.is_empty()) {
                        let e = sym_attrs.entry(sym.to_owned()).or_default();
                        match head {
                            ".local" => e.linkage = Some(Linkage::Internal),
                            ".weak" => {
                                e.weak = true;
                                e.linkage.get_or_insert(Linkage::External);
                            }
                            _ => e.linkage = Some(Linkage::External),
                        }
                    }
                }
                ".hidden" | ".protected" | ".internal" => {
                    let vis = match head {
                        ".hidden" => Visibility::Hidden,
                        ".protected" => Visibility::Protected,
                        _ => Visibility::Internal,
                    };
                    for sym in split_csv(rest).into_iter().filter(|s| !s.is_empty()) {
                        sym_attrs.entry(sym.to_owned()).or_default().visibility = vis;
                    }
                }
                ".type" => {
                    let parts = split_csv(rest);
                    if parts.len() == 2 {
                        let ty = parts[1].trim_start_matches(['@', '%']);
                        sym_attrs.entry(parts[0].to_owned()).or_default().function =
                            ty == "function";
                    }
                }
                ".size" => {
                    let parts = split_csv(rest);
                    if parts.len() == 2
                        && let Ok(sz) = parse_int_expr(parts[1], span)
                        && sz >= 0
                    {
                        sym_attrs.entry(parts[0].to_owned()).or_default().size = Some(sz as u64);
                    }
                }
                ".ident" | ".file" => {}
                _ => {
                    let idx = ensure_frag(&cur_sec, &mut frags, &mut frag_idx);
                    let exec = cur_sec.sh_flags & u64::from(elf::SHF_EXECINSTR) != 0;
                    let (frag, stream) = &mut frags[idx];
                    assemble_stmt(cur, stream, &mut frag.align, exec, span)?;
                }
            }
        }
    }

    let last_span = &file_asm[file_asm.len() - 1].span;
    let mut out = Vec::with_capacity(frags.len());
    for (mut frag, mut stream) in frags {
        stream.resolve_branches(&[], last_span)?;
        frag.bytes = stream.buf.0;
        frag.relocs = stream.relocs;
        out.push(frag);
    }
    for (frag_i, name, offset) in sym_defs {
        let a = sym_attrs.get(&name);
        out[frag_i].symbols.push(AsmDefinedSym {
            name,
            offset,
            size: a.and_then(|x| x.size).unwrap_or(0),
            linkage: a.and_then(|x| x.linkage).unwrap_or(Linkage::Internal),
            weak: a.is_some_and(|x| x.weak),
            visibility: a.map_or(Visibility::Default, |x| x.visibility),
            function: a.is_some_and(|x| x.function),
        });
    }
    out.retain(|f| !f.bytes.is_empty() || !f.symbols.is_empty());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    fn hex(s: &str) -> String {
        let a = assemble_inline(s, &sp()).unwrap_or_else(|e| panic!("failed `{s}`: {e}"));
        a.bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn resolves_local_labels_and_branches() {
        assert_eq!(hex("jz 1f; nop; 1:"), "0f 84 01 00 00 00 90");
        assert_eq!(hex("1: nop; jnz 1b"), "90 0f 85 f9 ff ff ff");
        assert_eq!(hex("jmp done; nop; done:"), "e9 01 00 00 00 90");
        let a = assemble_inline("call foo", &sp()).unwrap();
        assert_eq!(a.relocs.len(), 1);
        assert_eq!(a.relocs[0].symbol, "foo");
        assert_eq!(a.relocs[0].kind, RelocKind::PltRel32);
        assert_eq!(a.relocs[0].addend, -4);
    }
}
