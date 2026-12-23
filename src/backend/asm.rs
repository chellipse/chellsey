//! In-house x86-64 AT&T-syntax assembler for GNU inline and file-scope asm.
//!
//! Assembles a bounded x86-64 instruction and directive subset directly into
//! bytes, relocations, and intra-function label fixups, returning clean
//! span-carrying diagnostics for unsupported mnemonics or directives.

use anyhow::anyhow;

use super::machine::{LabelId, Reloc};
use crate::diagnostic::{Error, Span};
use crate::types::FileAsm;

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

pub fn assemble_inline(template: &str, span: &Span) -> Result<AssembledAsm, Error> {
    let stmts = split_stmts(template, span)?;
    let mut bytes = Vec::new();
    for stmt in &stmts {
        let mut cur = stmt.as_str();
        while let (Some(_label), rest) = split_label_prefix(cur) {
            cur = rest;
        }
        if cur.is_empty() {
            continue;
        }
        let (mnem, rest) = match cur.find(|c: char| c.is_ascii_whitespace()) {
            Some(pos) => (&cur[..pos], cur[pos..].trim()),
            None => (cur, ""),
        };
        if mnem.starts_with('.') {
            return Err(err(
                span,
                format!("unsupported assembly directive `{mnem}` in `asm`"),
            ));
        }
        if rest.is_empty()
            && let Some(op) = zero_op_bytes(&mnem.to_ascii_lowercase())
        {
            bytes.extend_from_slice(op);
            continue;
        }
        return Err(err(
            span,
            format!("unsupported assembly instruction `{cur}` in `asm`"),
        ));
    }
    Ok(AssembledAsm {
        text: template.to_owned(),
        bytes,
        relocs: Vec::new(),
        fixups: Vec::new(),
    })
}

pub fn check_file_basic(file_asm: &[FileAsm]) -> Result<(), Error> {
    for item in file_asm {
        for stmt in split_stmts(&item.template, &item.span)? {
            match stmt.as_str() {
                ".text" | ".data" | ".bss" => {}
                other if other.starts_with('.') => {
                    return Err(err(
                        &item.span,
                        format!("unsupported assembly directive `{other}` in `asm`"),
                    ));
                }
                other => {
                    return Err(err(
                        &item.span,
                        format!("unsupported assembly instruction `{other}` in `asm`"),
                    ));
                }
            }
        }
    }
    Ok(())
}
