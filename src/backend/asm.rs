//! In-house x86-64 AT&T-syntax assembler for GNU inline and file-scope asm.
//!
//! Assembles a bounded x86-64 instruction and directive subset directly into
//! bytes, relocations, and intra-function label fixups, returning clean
//! span-carrying diagnostics for unsupported mnemonics or directives.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::anyhow;
use object::elf;

use super::machine::{AsmDefinedSym, AsmFragment, CodeBuf, LabelId, Reloc, RelocKind};
use crate::diagnostic::{Error, Span};
use crate::types::{FileAsm, Linkage, Type, Visibility};

pub enum BoundOperand {
    Gpr { code: u8, ty: Type },
    Xmm { code: u8, ty: Type },
    Mem { text: String, ty: Type },
    Imm { sym: Option<String>, addend: i64, ty: Type },
}

static ASM_UID: AtomicU64 = AtomicU64::new(0);

fn format_gpr(code: u8, width: Width, high8: bool, span: &Span) -> Result<String, Error> {
    if high8 {
        return Ok(match code {
            0 => "%ah",
            1 => "%ch",
            2 => "%dh",
            3 => "%bh",
            _ => {
                return Err(err(
                    span,
                    "modifier `%h` requires register `a`, `b`, `c`, or `d`",
                ));
            }
        }
        .to_owned());
    }
    const R64: [&str; 16] = [
        "%rax", "%rcx", "%rdx", "%rbx", "%rsp", "%rbp", "%rsi", "%rdi", "%r8", "%r9", "%r10",
        "%r11", "%r12", "%r13", "%r14", "%r15",
    ];
    const R32: [&str; 16] = [
        "%eax", "%ecx", "%edx", "%ebx", "%esp", "%ebp", "%esi", "%edi", "%r8d", "%r9d", "%r10d",
        "%r11d", "%r12d", "%r13d", "%r14d", "%r15d",
    ];
    const R16: [&str; 16] = [
        "%ax", "%cx", "%dx", "%bx", "%sp", "%bp", "%si", "%di", "%r8w", "%r9w", "%r10w", "%r11w",
        "%r12w", "%r13w", "%r14w", "%r15w",
    ];
    const R8: [&str; 16] = [
        "%al", "%cl", "%dl", "%bl", "%spl", "%bpl", "%sil", "%dil", "%r8b", "%r9b", "%r10b",
        "%r11b", "%r12b", "%r13b", "%r14b", "%r15b",
    ];
    let i = usize::from(code);
    if i >= 16 {
        return Err(err(span, "internal: invalid GPR code in `asm`"));
    }
    Ok(match width {
        Width::B1 => R8[i],
        Width::B2 => R16[i],
        Width::B4 => R32[i],
        Width::B8 => R64[i],
    }
    .to_owned())
}

fn default_width_of(ty: Type) -> Width {
    match ty {
        Type::I8 => Width::B1,
        Type::I16 => Width::B2,
        Type::I32 | Type::F32 => Width::B4,
        _ => Width::B8,
    }
}

fn format_bare_imm(sym: Option<&str>, addend: i64) -> String {
    match sym {
        Some(s) if addend == 0 => s.to_owned(),
        Some(s) if addend > 0 => format!("{s}+{addend}"),
        Some(s) => format!("{s}{addend}"),
        None => addend.to_string(),
    }
}

fn format_bound(op: &BoundOperand, modifier: Option<char>, span: &Span) -> Result<String, Error> {
    match modifier {
        None => match op {
            BoundOperand::Gpr { code, ty } => format_gpr(*code, default_width_of(*ty), false, span),
            BoundOperand::Xmm { code, .. } => Ok(format!("%xmm{code}")),
            BoundOperand::Mem { text, .. } => Ok(text.clone()),
            BoundOperand::Imm { sym, addend, .. } => {
                Ok(format!("${}", format_bare_imm(sym.as_deref(), *addend)))
            }
        },
        Some(m @ ('q' | 'k' | 'w' | 'b' | 'h')) => {
            let BoundOperand::Gpr { code, .. } = *op else {
                return Err(err(
                    span,
                    format!("operand modifier `%{m}` requires a general-purpose register"),
                ));
            };
            match m {
                'q' => format_gpr(code, Width::B8, false, span),
                'k' => format_gpr(code, Width::B4, false, span),
                'w' => format_gpr(code, Width::B2, false, span),
                'b' => format_gpr(code, Width::B1, false, span),
                'h' => format_gpr(code, Width::B1, true, span),
                _ => unreachable!(),
            }
        }
        Some('c') => match op {
            BoundOperand::Imm { sym, addend, .. } => Ok(format_bare_imm(sym.as_deref(), *addend)),
            BoundOperand::Mem { text, .. } => {
                Ok(text.strip_suffix("(%rip)").unwrap_or(text).to_owned())
            }
            _ => Err(err(
                span,
                "operand modifier `%c` requires a constant or symbol operand",
            )),
        },
        Some('n') => match op {
            BoundOperand::Imm { sym: None, addend, .. } => Ok(addend.wrapping_neg().to_string()),
            _ => Err(err(
                span,
                "operand modifier `%n` requires an integer constant operand",
            )),
        },
        Some('P' | 'p') => match op {
            BoundOperand::Imm { sym, addend, .. } => Ok(format_bare_imm(sym.as_deref(), *addend)),
            BoundOperand::Mem { text, .. } => {
                Ok(text.strip_suffix("(%rip)").unwrap_or(text).to_owned())
            }
            BoundOperand::Gpr { code, .. } => format_gpr(*code, Width::B8, false, span),
            BoundOperand::Xmm { code, .. } => Ok(format!("%xmm{code}")),
        },
        Some('a') => match op {
            BoundOperand::Gpr { code, .. } => {
                Ok(format!("({})", format_gpr(*code, Width::B8, false, span)?))
            }
            BoundOperand::Mem { text, .. } => Ok(text.clone()),
            BoundOperand::Imm { sym, addend, .. } => Ok(format_bare_imm(sym.as_deref(), *addend)),
            BoundOperand::Xmm { .. } => Err(err(
                span,
                "operand modifier `%a` is invalid for XMM register",
            )),
        },
        Some('z') => {
            let ty = match op {
                BoundOperand::Gpr { ty, .. }
                | BoundOperand::Xmm { ty, .. }
                | BoundOperand::Mem { ty, .. }
                | BoundOperand::Imm { ty, .. } => *ty,
            };
            Ok(match ty {
                Type::I8 => "b",
                Type::I16 => "w",
                Type::I32 | Type::F32 => "l",
                Type::I64 | Type::Ptr | Type::F64 => "q",
                _ => {
                    return Err(err(
                        span,
                        "operand modifier `%z` requires a scalar operand of known width",
                    ));
                }
            }
            .to_owned())
        }
        Some(other) => Err(err(
            span,
            format!("unsupported operand modifier `%{other}` in `asm`"),
        )),
    }
}

pub fn expand_template(
    template: &str,
    operands: &[BoundOperand],
    names: &[Option<String>],
    goto_labels: &[(Option<String>, String)],
    extra_inout_count: usize,
    span: &Span,
) -> Result<String, Error> {
    let uid = ASM_UID.fetch_add(1, Ordering::Relaxed);
    expand_template_with_uid(
        template,
        operands,
        names,
        goto_labels,
        extra_inout_count,
        uid,
        span,
    )
}

fn expand_template_with_uid(
    template: &str,
    operands: &[BoundOperand],
    names: &[Option<String>],
    goto_labels: &[(Option<String>, String)],
    extra_inout_count: usize,
    uid: u64,
    span: &Span,
) -> Result<String, Error> {
    let mut out = String::with_capacity(template.len());
    let b = template.as_bytes();
    let mut i = 0;
    // 0 = normal, 1 = inside `{` keeping AT&T branch, 2 = skipping Intel branch until `}`
    let mut dialect = 0u8;
    while i < b.len() {
        if dialect == 2 {
            if b[i] == b'}' {
                dialect = 0;
            }
            i += 1;
            continue;
        }
        if dialect == 0 && b[i] == b'{' {
            dialect = 1;
            i += 1;
            continue;
        }
        if dialect == 1 && b[i] == b'|' {
            dialect = 2;
            i += 1;
            continue;
        }
        if dialect == 1 && b[i] == b'}' {
            dialect = 0;
            i += 1;
            continue;
        }
        if b[i] != b'%' {
            out.push(b[i] as char);
            i += 1;
            continue;
        }
        i += 1;
        if i >= b.len() {
            return Err(err(span, "trailing `%` in extended `asm` template"));
        }
        match b[i] {
            b'%' => {
                out.push('%');
                i += 1;
            }
            b'=' => {
                out.push_str(&uid.to_string());
                i += 1;
            }
            b'{' | b'}' | b'|' => {
                out.push(b[i] as char);
                i += 1;
            }
            _ => {
                let modifier = if b[i].is_ascii_alphabetic() {
                    let m = b[i] as char;
                    i += 1;
                    Some(m)
                } else {
                    None
                };
                if i >= b.len() {
                    return Err(err(span, "incomplete operand reference in `asm` template"));
                }
                if modifier == Some('l') {
                    let target = if b[i] == b'[' {
                        let start = i + 1;
                        let Some(rel_end) = template[start..].find(']') else {
                            return Err(err(span, "unterminated `%l[...]` in `asm` template"));
                        };
                        let name = &template[start..start + rel_end];
                        i = start + rel_end + 1;
                        goto_labels
                            .iter()
                            .find(|(n, _)| n.as_deref() == Some(name))
                            .map(|(_, lbl)| lbl.as_str())
                            .ok_or_else(|| {
                                err(span, format!("unknown `asm goto` label `[{name}]`"))
                            })?
                    } else if b[i].is_ascii_digit() {
                        let start = i;
                        while i < b.len() && b[i].is_ascii_digit() {
                            i += 1;
                        }
                        let num: usize = template[start..i]
                            .parse()
                            .map_err(|_| err(span, "invalid operand number in `asm` template"))?;
                        let base = operands.len() + extra_inout_count;
                        let idx = num.checked_sub(base).ok_or_else(|| {
                            err(span, format!("`%l{num}` does not refer to a goto label"))
                        })?;
                        goto_labels
                            .get(idx)
                            .map(|(_, lbl)| lbl.as_str())
                            .ok_or_else(|| {
                                err(span, format!("`%l{num}` is out of range for goto labels"))
                            })?
                    } else {
                        return Err(err(span, "expected label index or `[name]` after `%l`"));
                    };
                    out.push_str(target);
                    continue;
                }
                let idx = if b[i] == b'[' {
                    let start = i + 1;
                    let Some(rel_end) = template[start..].find(']') else {
                        return Err(err(span, "unterminated `%[...]` in `asm` template"));
                    };
                    let name = &template[start..start + rel_end];
                    i = start + rel_end + 1;
                    names
                        .iter()
                        .position(|n| n.as_deref() == Some(name))
                        .ok_or_else(|| {
                            err(span, format!("undefined named `asm` operand `[{name}]`"))
                        })?
                } else if b[i].is_ascii_digit() {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    let num: usize = template[start..i]
                        .parse()
                        .map_err(|_| err(span, "invalid operand number in `asm` template"))?;
                    if num >= operands.len() {
                        return Err(err(
                            span,
                            format!("`asm` operand number `{num}` out of range"),
                        ));
                    }
                    num
                } else {
                    return Err(err(
                        span,
                        format!(
                            "invalid `%` escape in extended `asm` template (use `%%` for literal `%`)"
                        ),
                    ));
                };
                out.push_str(&format_bound(&operands[idx], modifier, span)?);
            }
        }
    }
    Ok(out)
}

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
        "movsb" => &[0xA4],
        "movsw" => &[0x66, 0xA5],
        "movsl" => &[0xA5],
        "movsq" => &[0x48, 0xA5],
        "stosb" => &[0xAA],
        "stosw" => &[0x66, 0xAB],
        "stosl" => &[0xAB],
        "stosq" => &[0x48, 0xAB],
        "scasb" => &[0xAE],
        "scasw" => &[0x66, 0xAF],
        "scasl" => &[0xAF],
        "scasq" => &[0x48, 0xAF],
        "cmpsb" => &[0xA6],
        "cmpsw" => &[0x66, 0xA7],
        "cmpsl" => &[0xA7],
        "cmpsq" => &[0x48, 0xA7],
        "nopw" => &[0x66, 0x90],
        "nopl" => &[0x0F, 0x1F, 0x00],
        _ => return None,
    })
}

fn parse_int_atom(s: &str, span: &Span) -> Result<i64, Error> {
    let s = s.trim();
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

struct IntExprParser<'a> {
    b: &'a [u8],
    i: usize,
    span: &'a Span,
}

impl<'a> IntExprParser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.b.get(self.i).copied()
    }

    fn parse_bitor(&mut self) -> Result<i64, Error> {
        let mut v = self.parse_bitxor()?;
        while self.peek() == Some(b'|') {
            self.i += 1;
            v |= self.parse_bitxor()?;
        }
        Ok(v)
    }

    fn parse_bitxor(&mut self) -> Result<i64, Error> {
        let mut v = self.parse_bitand()?;
        while self.peek() == Some(b'^') {
            self.i += 1;
            v ^= self.parse_bitand()?;
        }
        Ok(v)
    }

    fn parse_bitand(&mut self) -> Result<i64, Error> {
        let mut v = self.parse_shift()?;
        while self.peek() == Some(b'&') {
            self.i += 1;
            v &= self.parse_shift()?;
        }
        Ok(v)
    }

    fn parse_shift(&mut self) -> Result<i64, Error> {
        let mut v = self.parse_add()?;
        loop {
            self.skip_ws();
            if self.b[self.i..].starts_with(b"<<") {
                self.i += 2;
                v = v.wrapping_shl(self.parse_add()? as u32);
            } else if self.b[self.i..].starts_with(b">>") {
                self.i += 2;
                v = v.wrapping_shr(self.parse_add()? as u32);
            } else {
                break;
            }
        }
        Ok(v)
    }

    fn parse_add(&mut self) -> Result<i64, Error> {
        let mut v = self.parse_mul()?;
        loop {
            match self.peek() {
                Some(b'+') => {
                    self.i += 1;
                    v = v.wrapping_add(self.parse_mul()?);
                }
                Some(b'-') => {
                    self.i += 1;
                    v = v.wrapping_sub(self.parse_mul()?);
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn parse_mul(&mut self) -> Result<i64, Error> {
        let mut v = self.parse_unary()?;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.i += 1;
                    v = v.wrapping_mul(self.parse_unary()?);
                }
                Some(b'/') => {
                    self.i += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0 {
                        return Err(err(self.span, "division by zero in `asm` expression"));
                    }
                    v = v.wrapping_div(rhs);
                }
                Some(b'%') => {
                    self.i += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0 {
                        return Err(err(self.span, "modulo by zero in `asm` expression"));
                    }
                    v = v.wrapping_rem(rhs);
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn parse_unary(&mut self) -> Result<i64, Error> {
        match self.peek() {
            Some(b'-') => {
                self.i += 1;
                Ok(self.parse_unary()?.wrapping_neg())
            }
            Some(b'+') => {
                self.i += 1;
                self.parse_unary()
            }
            Some(b'~') => {
                self.i += 1;
                Ok(!self.parse_unary()?)
            }
            Some(b'(') => {
                self.i += 1;
                let v = self.parse_bitor()?;
                if self.peek() != Some(b')') {
                    return Err(err(self.span, "unclosed `(` in `asm` expression"));
                }
                self.i += 1;
                Ok(v)
            }
            _ => {
                let start = self.i;
                while self.i < self.b.len()
                    && (self.b[self.i].is_ascii_alphanumeric() || self.b[self.i] == b'_')
                {
                    self.i += 1;
                }
                let tok = std::str::from_utf8(&self.b[start..self.i]).unwrap_or("");
                if tok.is_empty() {
                    return Err(err(self.span, "expected integer in `asm` expression"));
                }
                parse_int_atom(tok, self.span)
            }
        }
    }
}

fn parse_int_expr(s: &str, span: &Span) -> Result<i64, Error> {
    let mut p = IntExprParser { b: s.as_bytes(), i: 0, span };
    let v = p.parse_bitor()?;
    p.skip_ws();
    if p.i != p.b.len() {
        return Err(err(
            span,
            format!("invalid integer expression `{s}` in `asm`"),
        ));
    }
    Ok(v)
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
    stream: &mut AsmStream,
    align: &mut u64,
    exec: bool,
    span: &Span,
) -> Result<bool, Error> {
    let out = &mut stream.buf.0;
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
                let expr = parse_sym_expr(item, span)?;
                if let Some(sym) = expr.sym {
                    stream.relocs.push(Reloc {
                        offset: stream.buf.len(),
                        symbol: sym,
                        kind: RelocKind::Abs32,
                        addend: expr.addend,
                    });
                    stream.buf.le32(0);
                } else {
                    stream.buf.le32(expr.addend as i32);
                }
            }
        }
        ".quad" | ".8byte" => {
            for item in split_csv(rest) {
                let expr = parse_sym_expr(item, span)?;
                if let Some(sym) = expr.sym {
                    stream.relocs.push(Reloc {
                        offset: stream.buf.len(),
                        symbol: sym,
                        kind: RelocKind::Abs64,
                        addend: expr.addend,
                    });
                    stream.buf.le64(0);
                } else {
                    stream.buf.le64(expr.addend);
                }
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

fn split_operands(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_str = false;
    let mut esc = false;
    let mut depth = 0usize;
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
        } else {
            match b {
                b'"' => in_str = true,
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    out.push(s[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() || !out.is_empty() {
        out.push(tail);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Width {
    B1,
    B2,
    B4,
    B8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsmReg {
    Gpr { code: u8, width: Width, high8: bool },
    Xmm(u8),
    Rip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seg {
    Fs,
    Gs,
}

#[derive(Debug, Clone)]
struct SymExpr {
    sym: Option<String>,
    addend: i64,
    gotpcrel: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BaseReg {
    Gpr(u8),
    Rip,
}

#[derive(Debug, Clone)]
struct AsmMem {
    seg: Option<Seg>,
    disp: SymExpr,
    base: Option<BaseReg>,
    index: Option<u8>,
    scale: u8,
    addr32: bool,
}

#[derive(Debug, Clone)]
enum Operand {
    Reg(AsmReg),
    Imm(SymExpr),
    Mem(AsmMem),
    Direct(SymExpr),
    Indirect(Box<Operand>),
}

fn parse_reg(s: &str) -> Option<AsmReg> {
    let r = s.strip_prefix('%')?.to_ascii_lowercase();
    if r == "rip" {
        return Some(AsmReg::Rip);
    }
    if let Some(n) = r.strip_prefix("xmm") {
        let idx: u8 = n.parse().ok()?;
        return (idx < 16).then_some(AsmReg::Xmm(idx));
    }
    let gpr = |code, width| Some(AsmReg::Gpr { code, width, high8: false });
    let high = |code| Some(AsmReg::Gpr { code, width: Width::B1, high8: true });
    match r.as_str() {
        "rax" => gpr(0, Width::B8),
        "rcx" => gpr(1, Width::B8),
        "rdx" => gpr(2, Width::B8),
        "rbx" => gpr(3, Width::B8),
        "rsp" => gpr(4, Width::B8),
        "rbp" => gpr(5, Width::B8),
        "rsi" => gpr(6, Width::B8),
        "rdi" => gpr(7, Width::B8),
        "eax" => gpr(0, Width::B4),
        "ecx" => gpr(1, Width::B4),
        "edx" => gpr(2, Width::B4),
        "ebx" => gpr(3, Width::B4),
        "esp" => gpr(4, Width::B4),
        "ebp" => gpr(5, Width::B4),
        "esi" => gpr(6, Width::B4),
        "edi" => gpr(7, Width::B4),
        "ax" => gpr(0, Width::B2),
        "cx" => gpr(1, Width::B2),
        "dx" => gpr(2, Width::B2),
        "bx" => gpr(3, Width::B2),
        "sp" => gpr(4, Width::B2),
        "bp" => gpr(5, Width::B2),
        "si" => gpr(6, Width::B2),
        "di" => gpr(7, Width::B2),
        "al" => gpr(0, Width::B1),
        "cl" => gpr(1, Width::B1),
        "dl" => gpr(2, Width::B1),
        "bl" => gpr(3, Width::B1),
        "spl" => gpr(4, Width::B1),
        "bpl" => gpr(5, Width::B1),
        "sil" => gpr(6, Width::B1),
        "dil" => gpr(7, Width::B1),
        "ah" => high(4),
        "ch" => high(5),
        "dh" => high(6),
        "bh" => high(7),
        _ => {
            let rest = r.strip_prefix('r')?;
            let (digits, width) = if let Some(d) = rest.strip_suffix('d') {
                (d, Width::B4)
            } else if let Some(d) = rest.strip_suffix('w') {
                (d, Width::B2)
            } else if let Some(d) = rest.strip_suffix('b') {
                (d, Width::B1)
            } else {
                (rest, Width::B8)
            };
            let code: u8 = digits.parse().ok()?;
            (8..=15)
                .contains(&code)
                .then(|| AsmReg::Gpr { code, width, high8: false })
        }
    }
}

fn parse_sym_expr(s: &str, span: &Span) -> Result<SymExpr, Error> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(SymExpr { sym: None, addend: 0, gotpcrel: false });
    }
    if let Ok(v) = parse_int_expr(s, span) {
        return Ok(SymExpr { sym: None, addend: v, gotpcrel: false });
    }
    let bytes = s.as_bytes();
    let mut sym: Option<String> = None;
    let mut gotpcrel = false;
    let mut addend: i64 = 0;
    let mut i = 0;
    let mut sign: i64 = 1;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'+' {
            i += 1;
            continue;
        }
        if bytes[i] == b'-' {
            sign = -sign;
            i += 1;
            continue;
        }
        let start = i;
        let mut depth = 0usize;
        while i < bytes.len() && (depth > 0 || (bytes[i] != b'+' && bytes[i] != b'-')) {
            if bytes[i] == b'(' {
                depth += 1;
            } else if bytes[i] == b')' {
                depth = depth.saturating_sub(1);
            }
            i += 1;
        }
        let term = s[start..i].trim();
        if let Ok(v) = parse_int_expr(term, span) {
            addend = addend.wrapping_add(v.wrapping_mul(sign));
        } else {
            if sign < 0 || sym.is_some() {
                return Err(err(span, format!("unsupported expression `{s}` in `asm`")));
            }
            let (name, is_got) = match term
                .strip_suffix("@GOTPCREL")
                .or_else(|| term.strip_suffix("@gotpcrel"))
            {
                Some(n) => (n, true),
                None => (term, false),
            };
            let name = name
                .strip_suffix("@PLT")
                .or_else(|| name.strip_suffix("@plt"))
                .unwrap_or(name);
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$'))
            {
                return Err(err(span, format!("invalid symbol `{term}` in `asm`")));
            }
            sym = Some(name.to_owned());
            gotpcrel = is_got;
        }
        sign = 1;
    }
    Ok(SymExpr { sym, addend, gotpcrel })
}

fn parse_operand(s: &str, branch: bool, span: &Span) -> Result<Operand, Error> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('*') {
        let inner = parse_operand(rest.trim(), false, span)?;
        return Ok(Operand::Indirect(Box::new(inner)));
    }
    if let Some(rest) = s.strip_prefix('$') {
        return Ok(Operand::Imm(parse_sym_expr(rest.trim(), span)?));
    }
    if let Some(r) = parse_reg(s) {
        return Ok(Operand::Reg(r));
    }
    let (seg, rest) = if let Some(r) = s.strip_prefix("%fs:").or_else(|| s.strip_prefix("%FS:")) {
        (Some(Seg::Fs), r.trim())
    } else if let Some(r) = s.strip_prefix("%gs:").or_else(|| s.strip_prefix("%GS:")) {
        (Some(Seg::Gs), r.trim())
    } else {
        (None, s)
    };
    if let Some(lp) = rest.find('(') {
        let Some(inner) = rest[lp + 1..].strip_suffix(')') else {
            return Err(err(
                span,
                format!("malformed memory operand `{s}` in `asm`"),
            ));
        };
        let disp = parse_sym_expr(rest[..lp].trim(), span)?;
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.is_empty() || parts.len() > 3 {
            return Err(err(
                span,
                format!("malformed memory operand `{s}` in `asm`"),
            ));
        }
        // A 32-bit base or index register selects 32-bit addressing (an
        // 0x67 prefix), as GNU as does for `leal (%ecx,%edx), %eax`.
        let mut widths = Vec::new();
        let base = if parts[0].is_empty() {
            None
        } else {
            match parse_reg(parts[0]) {
                Some(AsmReg::Gpr { code, width: w @ (Width::B8 | Width::B4), .. }) => {
                    widths.push(w);
                    Some(BaseReg::Gpr(code))
                }
                Some(AsmReg::Rip) => Some(BaseReg::Rip),
                _ => {
                    return Err(err(
                        span,
                        format!("invalid base register `{}` in `asm`", parts[0]),
                    ));
                }
            }
        };
        let index = if parts.len() >= 2 && !parts[1].is_empty() {
            match parse_reg(parts[1]) {
                Some(AsmReg::Gpr { code, width: w @ (Width::B8 | Width::B4), .. }) if code != 4 => {
                    widths.push(w);
                    Some(code)
                }
                _ => {
                    return Err(err(
                        span,
                        format!("invalid index register `{}` in `asm`", parts[1]),
                    ));
                }
            }
        } else {
            None
        };
        let scale = if parts.len() == 3 && !parts[2].is_empty() {
            match parse_int_expr(parts[2], span)? {
                1 => 0,
                2 => 1,
                4 => 2,
                8 => 3,
                other => return Err(err(span, format!("invalid scale `{other}` in `asm`"))),
            }
        } else {
            0
        };
        if base == Some(BaseReg::Rip) && index.is_some() {
            return Err(err(
                span,
                "RIP-relative memory operand cannot have an index register",
            ));
        }
        if widths.len() == 2 && widths[0] != widths[1] {
            return Err(err(
                span,
                format!("mixed 32-bit and 64-bit address registers in `{s}` in `asm`"),
            ));
        }
        let addr32 = widths.first() == Some(&Width::B4);
        return Ok(Operand::Mem(AsmMem {
            seg,
            disp,
            base,
            index,
            scale,
            addr32,
        }));
    }
    let expr = parse_sym_expr(rest, span)?;
    if branch && seg.is_none() {
        return Ok(Operand::Direct(expr));
    }
    Ok(Operand::Mem(AsmMem {
        seg,
        disp: expr,
        base: None,
        index: None,
        scale: 0,
        addr32: false,
    }))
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
    pending_rip: Option<(usize, String, i64, bool)>,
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

    fn finish_inst(&mut self) {
        if let Some((disp_pos, sym, addend, gotpcrel)) = self.pending_rip.take() {
            let inst_end = self.buf.len();
            let adj = addend - (inst_end - disp_pos) as i64;
            let kind = if gotpcrel {
                RelocKind::GotPcRelX
            } else {
                RelocKind::PcRel32
            };
            self.relocs
                .push(Reloc { offset: disp_pos, symbol: sym, kind, addend: adj });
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

    fn emit_seg(&mut self, seg: Option<Seg>) {
        match seg {
            Some(Seg::Fs) => self.buf.b(0x64),
            Some(Seg::Gs) => self.buf.b(0x65),
            None => {}
        }
    }

    fn emit_prefixes(
        &mut self,
        lock: bool,
        width: Width,
        reg_code: u8,
        reg_high8: bool,
        rm: &Operand,
        span: &Span,
    ) -> Result<(), Error> {
        self.emit_prefixes_ext(lock, None, width, reg_code, reg_high8, rm, span)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_prefixes_ext(
        &mut self,
        lock: bool,
        mandatory: Option<u8>,
        width: Width,
        reg_code: u8,
        reg_high8: bool,
        rm: &Operand,
        span: &Span,
    ) -> Result<(), Error> {
        let (seg, rm_code, idx_code, rm_high8, rm_force) = match rm {
            Operand::Reg(AsmReg::Gpr { code, width: rw, high8 }) => (
                None,
                *code,
                0,
                *high8,
                *rw == Width::B1 && !high8 && *code >= 4,
            ),
            Operand::Reg(AsmReg::Xmm(code)) => (None, *code, 0, false, false),
            Operand::Mem(m) => {
                let b = match m.base {
                    Some(BaseReg::Gpr(c)) => c,
                    _ => 0,
                };
                (m.seg, b, m.index.unwrap_or(0), false, false)
            }
            _ => return Err(err(span, "invalid register/memory operand in `asm`")),
        };
        self.emit_seg(seg);
        if matches!(rm, Operand::Mem(AsmMem { addr32: true, .. })) {
            self.buf.b(0x67);
        }
        if lock {
            self.buf.b(0xF0);
        }
        if width == Width::B2 {
            self.buf.b(0x66);
        }
        if let Some(p) = mandatory {
            self.buf.b(p);
        }
        let reg_force = width == Width::B1 && !reg_high8 && reg_code >= 4;
        let wide = width == Width::B8;
        let force = reg_force || rm_force;
        let needs_rex = wide || (reg_code >= 8) || (idx_code >= 8) || (rm_code >= 8) || force;
        if needs_rex && (reg_high8 || rm_high8) {
            return Err(err(
                span,
                "cannot encode high 8-bit register with REX prefix in `asm`",
            ));
        }
        self.buf.rex_bits(wide, reg_code, idx_code, rm_code, force);
        Ok(())
    }

    fn emit_rm(&mut self, reg_field: u8, rm: &Operand, span: &Span) -> Result<(), Error> {
        match rm {
            Operand::Reg(AsmReg::Gpr { code, .. } | AsmReg::Xmm(code)) => {
                self.buf.modrm(0b11, reg_field, *code);
            }
            Operand::Mem(m) => {
                let disp32 = i32::try_from(m.disp.addend)
                    .map_err(|_| err(span, "memory displacement exceeds 32 bits in `asm`"))?;
                match (m.base, m.index) {
                    (Some(BaseReg::Rip), None) => {
                        self.buf.modrm(0b00, reg_field, 5);
                        let pos = self.buf.len();
                        if let Some(sym) = &m.disp.sym {
                            self.pending_rip =
                                Some((pos, sym.clone(), m.disp.addend, m.disp.gotpcrel));
                            self.buf.le32(0);
                        } else {
                            self.buf.le32(disp32);
                        }
                    }
                    (None, None) => {
                        self.buf.modrm(0b00, reg_field, 4);
                        self.buf.b(0x25);
                        if let Some(sym) = &m.disp.sym {
                            self.relocs.push(Reloc {
                                offset: self.buf.len(),
                                symbol: sym.clone(),
                                kind: RelocKind::Abs32S,
                                addend: m.disp.addend,
                            });
                            self.buf.le32(0);
                        } else {
                            self.buf.le32(disp32);
                        }
                    }
                    (None, Some(idx)) => {
                        self.buf.modrm(0b00, reg_field, 4);
                        self.buf.b((m.scale << 6) | ((idx & 7) << 3) | 5);
                        if let Some(sym) = &m.disp.sym {
                            self.relocs.push(Reloc {
                                offset: self.buf.len(),
                                symbol: sym.clone(),
                                kind: RelocKind::Abs32S,
                                addend: m.disp.addend,
                            });
                            self.buf.le32(0);
                        } else {
                            self.buf.le32(disp32);
                        }
                    }
                    (Some(BaseReg::Gpr(base)), None) => {
                        if let Some(sym) = &m.disp.sym {
                            self.buf.modrm(0b10, reg_field, base);
                            if base & 7 == 4 {
                                self.buf.b(0x24);
                            }
                            self.relocs.push(Reloc {
                                offset: self.buf.len(),
                                symbol: sym.clone(),
                                kind: RelocKind::Abs32S,
                                addend: m.disp.addend,
                            });
                            self.buf.le32(0);
                        } else {
                            self.buf.mem_base(reg_field, base, disp32);
                        }
                    }
                    (Some(BaseReg::Gpr(base)), Some(idx)) => {
                        if let Some(sym) = &m.disp.sym {
                            self.buf.modrm(0b10, reg_field, 4);
                            self.buf.b((m.scale << 6) | ((idx & 7) << 3) | (base & 7));
                            self.relocs.push(Reloc {
                                offset: self.buf.len(),
                                symbol: sym.clone(),
                                kind: RelocKind::Abs32S,
                                addend: m.disp.addend,
                            });
                            self.buf.le32(0);
                        } else {
                            self.buf
                                .mem_indexed_raw(reg_field, base, idx, m.scale, disp32);
                        }
                    }
                    (Some(BaseReg::Rip), Some(_)) => {
                        return Err(err(
                            span,
                            "RIP-relative memory operand cannot have an index",
                        ));
                    }
                }
            }
            _ => return Err(err(span, "expected register or memory operand in `asm`")),
        }
        Ok(())
    }

    fn emit_imm_sized(&mut self, imm: &SymExpr, width: Width, span: &Span) -> Result<(), Error> {
        if let Some(sym) = &imm.sym {
            match width {
                Width::B4 => {
                    self.relocs.push(Reloc {
                        offset: self.buf.len(),
                        symbol: sym.clone(),
                        kind: RelocKind::Abs32,
                        addend: imm.addend,
                    });
                    self.buf.le32(0);
                }
                Width::B8 => {
                    self.relocs.push(Reloc {
                        offset: self.buf.len(),
                        symbol: sym.clone(),
                        kind: RelocKind::Abs32S,
                        addend: imm.addend,
                    });
                    self.buf.le32(0);
                }
                _ => return Err(err(span, "symbol immediate requires 32- or 64-bit operand")),
            }
            return Ok(());
        }
        match width {
            Width::B1 => self.buf.b(imm.addend as u8),
            Width::B2 => self.buf.le16(imm.addend as i16),
            Width::B4 => self.buf.le32(imm.addend as i32),
            Width::B8 => {
                let v = i32::try_from(imm.addend)
                    .map_err(|_| err(span, "64-bit immediate out of 32-bit signed range"))?;
                self.buf.le32(v);
            }
        }
        Ok(())
    }

    fn record_branch(&mut self, expr: &SymExpr, span: &Span) -> Result<(), Error> {
        let Some(sym) = &expr.sym else {
            return Err(err(
                span,
                "branch target must be a label or symbol in `asm`",
            ));
        };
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
                .push(PendingBranch::Named { pos, sym: sym.clone() });
        }
        Ok(())
    }
}

fn split_width_suffix(mnem: &str, bases: &[&'static str]) -> Option<(&'static str, Option<Width>)> {
    for &base in bases {
        if let Some(suf) = mnem.strip_prefix(base) {
            let w = match suf {
                "" => None,
                "b" => Some(Width::B1),
                "w" => Some(Width::B2),
                "l" => Some(Width::B4),
                "q" => Some(Width::B8),
                _ => continue,
            };
            return Some((base, w));
        }
    }
    None
}

fn infer_width(explicit: Option<Width>, ops: &[Operand], span: &Span) -> Result<Width, Error> {
    let mut w = explicit;
    for op in ops {
        if let Operand::Reg(AsmReg::Gpr { width, .. }) = op {
            if let Some(prev) = w
                && prev != *width
            {
                return Err(err(span, "mismatched operand widths in `asm`"));
            }
            w = Some(*width);
        }
    }
    w.ok_or_else(|| err(span, "ambiguous operand size in `asm` (add b/w/l/q suffix)"))
}

fn emit_instruction(stream: &mut AsmStream, stmt: &str, span: &Span) -> Result<(), Error> {
    let mut cur = stmt.trim();
    let mut lock = false;
    loop {
        let first = cur.split_ascii_whitespace().next().unwrap_or("");
        match first.to_ascii_lowercase().as_str() {
            "lock" => {
                lock = true;
                cur = cur[first.len()..].trim_start();
            }
            "data16" => {
                stream.buf.b(0x66);
                cur = cur[first.len()..].trim_start();
            }
            "rep" | "repe" | "repz" => {
                stream.buf.b(0xF3);
                cur = cur[first.len()..].trim_start();
            }
            "repne" | "repnz" => {
                stream.buf.b(0xF2);
                cur = cur[first.len()..].trim_start();
            }
            _ => break,
        }
    }
    let (raw_mnem, rest) = match cur.find(|c: char| c.is_ascii_whitespace()) {
        Some(pos) => (&cur[..pos], cur[pos..].trim()),
        None => (cur, ""),
    };
    let mnem = raw_mnem.to_ascii_lowercase();
    if rest.is_empty()
        && !lock
        && let Some(op) = zero_op_bytes(&mnem)
    {
        stream.buf.bytes(op);
        return Ok(());
    }
    let is_branch = mnem == "jmp"
        || mnem == "jmpq"
        || mnem == "call"
        || mnem == "callq"
        || (mnem.starts_with('j') && parse_cc(&mnem[1..]).is_some());
    let op_strs = if rest.is_empty() {
        vec![]
    } else {
        split_operands(rest)
    };
    let ops: Vec<Operand> = op_strs
        .iter()
        .map(|s| parse_operand(s, is_branch, span))
        .collect::<Result<_, _>>()?;

    let res = emit_encoded(stream, lock, &mnem, &ops, stmt, span);
    if res.is_ok() {
        stream.finish_inst();
    }
    res
}

fn emit_encoded(
    s: &mut AsmStream,
    lock: bool,
    mnem: &str,
    ops: &[Operand],
    stmt: &str,
    span: &Span,
) -> Result<(), Error> {
    if try_emit_sse(s, lock, mnem, ops, span)? {
        return Ok(());
    }
    if mnem == "jmp" || mnem == "jmpq" {
        if lock || ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        match &ops[0] {
            Operand::Direct(expr) => {
                s.buf.b(0xE9);
                return s.record_branch(expr, span);
            }
            Operand::Indirect(inner) => {
                s.emit_prefixes(false, Width::B4, 0, false, inner, span)?;
                s.buf.b(0xFF);
                return s.emit_rm(4, inner, span);
            }
            _ => return Err(err(span, format!("invalid `{mnem}` target in `asm`"))),
        }
    }
    if mnem == "call" || mnem == "callq" {
        if lock || ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        match &ops[0] {
            Operand::Direct(expr) => {
                s.buf.b(0xE8);
                return s.record_branch(expr, span);
            }
            Operand::Indirect(inner) => {
                s.emit_prefixes(false, Width::B4, 0, false, inner, span)?;
                s.buf.b(0xFF);
                return s.emit_rm(2, inner, span);
            }
            _ => return Err(err(span, format!("invalid `{mnem}` target in `asm`"))),
        }
    }
    if let Some(cc) = mnem.strip_prefix('j').and_then(parse_cc) {
        if lock || ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let Operand::Direct(expr) = &ops[0] else {
            return Err(err(span, format!("invalid `{mnem}` target in `asm`")));
        };
        s.buf.bytes(&[0x0F, 0x80 + cc]);
        return s.record_branch(expr, span);
    }
    if let Some(cc) = mnem
        .strip_prefix("set")
        .and_then(|r| parse_cc(r).or_else(|| r.strip_suffix('b').and_then(parse_cc)))
    {
        if lock || ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        s.emit_prefixes(false, Width::B1, 0, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, 0x90 + cc]);
        return s.emit_rm(0, &ops[0], span);
    }
    if mnem == "push" || mnem == "pushq" {
        if lock || ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        return match &ops[0] {
            Operand::Reg(AsmReg::Gpr { code, width: Width::B8, .. }) => {
                s.buf.rex_bits(false, 0, 0, *code, false);
                s.buf.b(0x50 + (*code & 7));
                Ok(())
            }
            Operand::Imm(imm) if imm.sym.is_none() && i8::try_from(imm.addend).is_ok() => {
                s.buf.b(0x6A);
                s.buf.b(imm.addend as u8);
                Ok(())
            }
            Operand::Imm(imm) => {
                s.buf.b(0x68);
                s.emit_imm_sized(imm, Width::B8, span)
            }
            Operand::Mem(_) => {
                s.emit_prefixes(false, Width::B4, 0, false, &ops[0], span)?;
                s.buf.b(0xFF);
                s.emit_rm(6, &ops[0], span)
            }
            _ => Err(err(span, format!("invalid `{mnem}` operand in `asm`"))),
        };
    }
    if mnem == "pop" || mnem == "popq" {
        if lock || ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        return match &ops[0] {
            Operand::Reg(AsmReg::Gpr { code, width: Width::B8, .. }) => {
                s.buf.rex_bits(false, 0, 0, *code, false);
                s.buf.b(0x58 + (*code & 7));
                Ok(())
            }
            Operand::Mem(_) => {
                s.emit_prefixes(false, Width::B4, 0, false, &ops[0], span)?;
                s.buf.b(0x8F);
                s.emit_rm(0, &ops[0], span)
            }
            _ => Err(err(span, format!("invalid `{mnem}` operand in `asm`"))),
        };
    }
    if mnem == "movabs" || mnem == "movabsq" {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let (Operand::Imm(imm), Operand::Reg(AsmReg::Gpr { code, width: Width::B8, high8: false })) =
            (&ops[0], &ops[1])
        else {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        };
        s.buf.rex_bits(true, 0, 0, *code, false);
        s.buf.b(0xB8 + (*code & 7));
        if let Some(sym) = &imm.sym {
            s.relocs.push(Reloc {
                offset: s.buf.len(),
                symbol: sym.clone(),
                kind: RelocKind::Abs64,
                addend: imm.addend,
            });
            s.buf.le64(0);
        } else {
            s.buf.le64(imm.addend);
        }
        return Ok(());
    }
    if let Some(("lea", explicit)) = split_width_suffix(mnem, &["lea"]) {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let (Operand::Mem(_), Operand::Reg(AsmReg::Gpr { code, width, .. })) = (&ops[0], &ops[1])
        else {
            return Err(err(
                span,
                "`lea` requires memory source and register destination",
            ));
        };
        let w = explicit.unwrap_or(*width);
        if matches!(w, Width::B1) {
            return Err(err(span, "invalid 8-bit `lea` in `asm`"));
        }
        s.emit_prefixes(false, w, *code, false, &ops[0], span)?;
        s.buf.b(0x8D);
        return s.emit_rm(*code, &ops[0], span);
    }
    if let Some((op2, dst_w)) = match mnem {
        "movzb" | "movzbl" => Some(([0x0F, 0xB6], Width::B4)),
        "movzbw" => Some(([0x0F, 0xB6], Width::B2)),
        "movzbq" => Some(([0x0F, 0xB6], Width::B8)),
        "movzw" | "movzwl" => Some(([0x0F, 0xB7], Width::B4)),
        "movzwq" => Some(([0x0F, 0xB7], Width::B8)),
        "movsbw" => Some(([0x0F, 0xBE], Width::B2)),
        "movsbl" => Some(([0x0F, 0xBE], Width::B4)),
        "movsbq" => Some(([0x0F, 0xBE], Width::B8)),
        "movswl" => Some(([0x0F, 0xBF], Width::B4)),
        "movswq" => Some(([0x0F, 0xBF], Width::B8)),
        _ => None,
    } {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let Operand::Reg(AsmReg::Gpr { code, .. }) = ops[1] else {
            return Err(err(
                span,
                format!("`{mnem}` destination must be a register"),
            ));
        };
        s.emit_prefixes(false, dst_w, code, false, &ops[0], span)?;
        s.buf.bytes(&op2);
        return s.emit_rm(code, &ops[0], span);
    }
    if mnem == "movslq" || mnem == "movsxd" {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let Operand::Reg(AsmReg::Gpr { code, width: Width::B8, .. }) = ops[1] else {
            return Err(err(
                span,
                format!("`{mnem}` destination must be a 64-bit register"),
            ));
        };
        s.emit_prefixes(false, Width::B8, code, false, &ops[0], span)?;
        s.buf.b(0x63);
        return s.emit_rm(code, &ops[0], span);
    }
    if let Some(("mov", explicit)) = split_width_suffix(mnem, &["mov"]) {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let w = infer_width(explicit, ops, span)?;
        return match (&ops[0], &ops[1]) {
            (
                Operand::Reg(AsmReg::Gpr { code, high8, .. }),
                dst @ (Operand::Reg(_) | Operand::Mem(_)),
            ) => {
                s.emit_prefixes(false, w, *code, *high8, dst, span)?;
                s.buf.b(if w == Width::B1 { 0x88 } else { 0x89 });
                s.emit_rm(*code, dst, span)
            }
            (src @ Operand::Mem(_), Operand::Reg(AsmReg::Gpr { code, high8, .. })) => {
                s.emit_prefixes(false, w, *code, *high8, src, span)?;
                s.buf.b(if w == Width::B1 { 0x8A } else { 0x8B });
                s.emit_rm(*code, src, span)
            }
            (Operand::Imm(imm), Operand::Reg(AsmReg::Gpr { code, high8, .. })) => {
                if w == Width::B8 && imm.sym.is_none() && i32::try_from(imm.addend).is_err() {
                    s.buf.rex_bits(true, 0, 0, *code, false);
                    s.buf.b(0xB8 + (*code & 7));
                    s.buf.le64(imm.addend);
                    return Ok(());
                }
                if w == Width::B8 {
                    s.emit_prefixes(false, w, 0, false, &ops[1], span)?;
                    s.buf.b(0xC7);
                    s.buf.modrm(0b11, 0, *code);
                    return s.emit_imm_sized(imm, Width::B8, span);
                }
                if w == Width::B2 {
                    s.buf.b(0x66);
                }
                let force = w == Width::B1 && !high8 && *code >= 4;
                if (*code >= 8 || force) && *high8 {
                    return Err(err(
                        span,
                        "cannot encode high 8-bit register with REX prefix",
                    ));
                }
                s.buf.rex_bits(false, 0, 0, *code, force);
                s.buf
                    .b(if w == Width::B1 { 0xB0 } else { 0xB8 } + (*code & 7));
                s.emit_imm_sized(imm, w, span)
            }
            (Operand::Imm(imm), dst @ Operand::Mem(_)) => {
                s.emit_prefixes(false, w, 0, false, dst, span)?;
                s.buf.b(if w == Width::B1 { 0xC6 } else { 0xC7 });
                s.emit_rm(0, dst, span)?;
                s.emit_imm_sized(imm, w, span)
            }
            _ => Err(err(span, format!("invalid `mov` operands in `{stmt}`"))),
        };
    }
    if let Some(("xchg", explicit)) = split_width_suffix(mnem, &["xchg"]) {
        if ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let w = infer_width(explicit, ops, span)?;
        let (reg_op, rm_op) = match (&ops[0], &ops[1]) {
            (Operand::Reg(r), other @ (Operand::Reg(_) | Operand::Mem(_))) => (*r, other),
            (other @ Operand::Mem(_), Operand::Reg(r)) => (*r, other),
            _ => return Err(err(span, format!("invalid `xchg` operands in `{stmt}`"))),
        };
        let AsmReg::Gpr { code, high8, .. } = reg_op else {
            return Err(err(span, format!("invalid `xchg` register in `{stmt}`")));
        };
        s.emit_prefixes(lock, w, code, high8, rm_op, span)?;
        s.buf.b(if w == Width::B1 { 0x86 } else { 0x87 });
        return s.emit_rm(code, rm_op, span);
    }
    if let Some((base, explicit)) = split_width_suffix(
        mnem,
        &["add", "or", "adc", "sbb", "and", "sub", "xor", "cmp"],
    ) {
        if ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let ext: u8 = match base {
            "add" => 0,
            "or" => 1,
            "adc" => 2,
            "sbb" => 3,
            "and" => 4,
            "sub" => 5,
            "xor" => 6,
            "cmp" => 7,
            _ => unreachable!(),
        };
        if lock && (base == "cmp" || !matches!(ops[1], Operand::Mem(_))) {
            return Err(err(span, format!("invalid `lock` prefix on `{stmt}`")));
        }
        let w = infer_width(explicit, ops, span)?;
        return match (&ops[0], &ops[1]) {
            (
                Operand::Reg(AsmReg::Gpr { code, high8, .. }),
                dst @ (Operand::Reg(_) | Operand::Mem(_)),
            ) => {
                s.emit_prefixes(lock, w, *code, *high8, dst, span)?;
                s.buf.b((ext << 3) + u8::from(w != Width::B1));
                s.emit_rm(*code, dst, span)
            }
            (src @ Operand::Mem(_), Operand::Reg(AsmReg::Gpr { code, high8, .. })) => {
                s.emit_prefixes(false, w, *code, *high8, src, span)?;
                s.buf.b((ext << 3) + 2 + u8::from(w != Width::B1));
                s.emit_rm(*code, src, span)
            }
            (Operand::Imm(imm), dst @ (Operand::Reg(_) | Operand::Mem(_))) => {
                s.emit_prefixes(lock, w, 0, false, dst, span)?;
                if w == Width::B1 {
                    s.buf.b(0x80);
                    s.emit_rm(ext, dst, span)?;
                    s.emit_imm_sized(imm, Width::B1, span)
                } else if imm.sym.is_none() && i8::try_from(imm.addend).is_ok() {
                    s.buf.b(0x83);
                    s.emit_rm(ext, dst, span)?;
                    s.buf.b(imm.addend as u8);
                    Ok(())
                } else {
                    s.buf.b(0x81);
                    s.emit_rm(ext, dst, span)?;
                    s.emit_imm_sized(imm, w, span)
                }
            }
            _ => Err(err(span, format!("invalid `{mnem}` operands in `{stmt}`"))),
        };
    }
    if let Some(("test", explicit)) = split_width_suffix(mnem, &["test"]) {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let w = infer_width(explicit, ops, span)?;
        return match (&ops[0], &ops[1]) {
            (
                Operand::Reg(AsmReg::Gpr { code, high8, .. }),
                dst @ (Operand::Reg(_) | Operand::Mem(_)),
            )
            | (dst @ Operand::Mem(_), Operand::Reg(AsmReg::Gpr { code, high8, .. })) => {
                s.emit_prefixes(false, w, *code, *high8, dst, span)?;
                s.buf.b(if w == Width::B1 { 0x84 } else { 0x85 });
                s.emit_rm(*code, dst, span)
            }
            (Operand::Imm(imm), dst @ (Operand::Reg(_) | Operand::Mem(_))) => {
                s.emit_prefixes(false, w, 0, false, dst, span)?;
                s.buf.b(if w == Width::B1 { 0xF6 } else { 0xF7 });
                s.emit_rm(0, dst, span)?;
                s.emit_imm_sized(imm, w, span)
            }
            _ => Err(err(span, format!("invalid `test` operands in `{stmt}`"))),
        };
    }
    if let Some((base, explicit)) = split_width_suffix(mnem, &["not", "neg", "inc", "dec"]) {
        if ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        if lock && !matches!(ops[0], Operand::Mem(_)) {
            return Err(err(span, format!("invalid `lock` prefix on `{stmt}`")));
        }
        let w = infer_width(explicit, ops, span)?;
        let (op_b1, op_wide, ext) = match base {
            "not" => (0xF6, 0xF7, 2),
            "neg" => (0xF6, 0xF7, 3),
            "inc" => (0xFE, 0xFF, 0),
            "dec" => (0xFE, 0xFF, 1),
            _ => unreachable!(),
        };
        s.emit_prefixes(lock, w, 0, false, &ops[0], span)?;
        s.buf.b(if w == Width::B1 { op_b1 } else { op_wide });
        return s.emit_rm(ext, &ops[0], span);
    }
    emit_extended_gpr(s, lock, mnem, ops, stmt, span)
}

fn emit_extended_gpr(
    s: &mut AsmStream,
    lock: bool,
    mnem: &str,
    ops: &[Operand],
    stmt: &str,
    span: &Span,
) -> Result<(), Error> {
    // cmov<cc>[w|l|q]
    if let Some(rest) = mnem.strip_prefix("cmov") {
        let parsed = parse_cc(rest).map(|cc| (cc, None)).or_else(|| {
            let (base, w) = match rest.as_bytes().last().copied() {
                Some(b'w') => (&rest[..rest.len() - 1], Width::B2),
                Some(b'l') => (&rest[..rest.len() - 1], Width::B4),
                Some(b'q') => (&rest[..rest.len() - 1], Width::B8),
                _ => return None,
            };
            parse_cc(base).map(|cc| (cc, Some(w)))
        });
        if let Some((cc, explicit)) = parsed {
            if lock || ops.len() != 2 {
                return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
            }
            let Operand::Reg(AsmReg::Gpr { code, .. }) = ops[1] else {
                return Err(err(
                    span,
                    format!("`{mnem}` destination must be a register"),
                ));
            };
            let w = infer_width(explicit, ops, span)?;
            if w == Width::B1 {
                return Err(err(span, format!("invalid 8-bit `{mnem}` in `asm`")));
            }
            s.emit_prefixes(false, w, code, false, &ops[0], span)?;
            s.buf.bytes(&[0x0F, 0x40 + cc]);
            return s.emit_rm(code, &ops[0], span);
        }
    }

    // mul, imul, div, idiv
    if let Some((base, explicit)) = split_width_suffix(mnem, &["imul", "mul", "idiv", "div"]) {
        if lock {
            return Err(err(span, format!("invalid `lock` prefix on `{stmt}`")));
        }
        if ops.len() == 1 {
            let w = infer_width(explicit, ops, span)?;
            let ext = match base {
                "mul" => 4,
                "imul" => 5,
                "div" => 6,
                "idiv" => 7,
                _ => unreachable!(),
            };
            s.emit_prefixes(false, w, 0, false, &ops[0], span)?;
            s.buf.b(if w == Width::B1 { 0xF6 } else { 0xF7 });
            return s.emit_rm(ext, &ops[0], span);
        }
        if base == "imul" && (ops.len() == 2 || ops.len() == 3) {
            let w = infer_width(explicit, ops, span)?;
            if w == Width::B1 {
                return Err(err(span, "invalid 8-bit multi-operand `imul` in `asm`"));
            }
            let (imm_opt, rm_op, dst_op) = if ops.len() == 2 {
                match &ops[0] {
                    Operand::Imm(imm) => (Some(imm), &ops[1], &ops[1]),
                    _ => (None, &ops[0], &ops[1]),
                }
            } else {
                let Operand::Imm(imm) = &ops[0] else {
                    return Err(err(
                        span,
                        "3-operand `imul` first operand must be immediate",
                    ));
                };
                (Some(imm), &ops[1], &ops[2])
            };
            let Operand::Reg(AsmReg::Gpr { code, .. }) = *dst_op else {
                return Err(err(span, "`imul` destination must be a register"));
            };
            s.emit_prefixes(false, w, code, false, rm_op, span)?;
            if let Some(imm) = imm_opt {
                if imm.sym.is_none() && i8::try_from(imm.addend).is_ok() {
                    s.buf.b(0x6B);
                    s.emit_rm(code, rm_op, span)?;
                    s.buf.b(imm.addend as u8);
                    return Ok(());
                }
                s.buf.b(0x69);
                s.emit_rm(code, rm_op, span)?;
                return s.emit_imm_sized(imm, w, span);
            }
            s.buf.bytes(&[0x0F, 0xAF]);
            return s.emit_rm(code, rm_op, span);
        }
        return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
    }

    // shifts & rotates: rol, ror, shl/sal, shr, sar
    if let Some((base, explicit)) =
        split_width_suffix(mnem, &["rol", "ror", "shl", "sal", "shr", "sar"])
    {
        if lock || !(1..=2).contains(&ops.len()) {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let ext = match base {
            "rol" => 0,
            "ror" => 1,
            "shl" | "sal" => 4,
            "shr" => 5,
            "sar" => 7,
            _ => unreachable!(),
        };
        let dst = ops.last().unwrap();
        let w = infer_width(explicit, std::slice::from_ref(dst), span)?;
        s.emit_prefixes(false, w, 0, false, dst, span)?;
        if ops.len() == 1 {
            s.buf.b(if w == Width::B1 { 0xD0 } else { 0xD1 });
            return s.emit_rm(ext, dst, span);
        }
        return match &ops[0] {
            Operand::Reg(AsmReg::Gpr { code: 1, width: Width::B1, high8: false }) => {
                s.buf.b(if w == Width::B1 { 0xD2 } else { 0xD3 });
                s.emit_rm(ext, dst, span)
            }
            Operand::Imm(imm) if imm.sym.is_none() && imm.addend == 1 => {
                s.buf.b(if w == Width::B1 { 0xD0 } else { 0xD1 });
                s.emit_rm(ext, dst, span)
            }
            Operand::Imm(imm) if imm.sym.is_none() => {
                s.buf.b(if w == Width::B1 { 0xC0 } else { 0xC1 });
                s.emit_rm(ext, dst, span)?;
                s.buf.b(imm.addend as u8);
                Ok(())
            }
            _ => Err(err(span, format!("invalid shift count in `{stmt}`"))),
        };
    }

    // double shifts: shld, shrd
    if let Some((base, explicit)) = split_width_suffix(mnem, &["shld", "shrd"]) {
        if lock || !(2..=3).contains(&ops.len()) {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let (imm_cnt, src_op, dst_op) = if ops.len() == 2 {
            (None, &ops[0], &ops[1])
        } else {
            let cnt = match &ops[0] {
                Operand::Reg(AsmReg::Gpr { code: 1, width: Width::B1, high8: false }) => None,
                Operand::Imm(imm) if imm.sym.is_none() => Some(imm.addend as u8),
                _ => return Err(err(span, format!("invalid `{mnem}` shift count"))),
            };
            (cnt, &ops[1], &ops[2])
        };
        let Operand::Reg(AsmReg::Gpr { code, .. }) = *src_op else {
            return Err(err(span, format!("`{mnem}` source must be a register")));
        };
        let w = infer_width(explicit, &[src_op.clone(), dst_op.clone()], span)?;
        if w == Width::B1 {
            return Err(err(span, format!("invalid 8-bit `{mnem}` in `asm`")));
        }
        let op2 = match (base, imm_cnt.is_some()) {
            ("shld", true) => 0xA4,
            ("shld", false) => 0xA5,
            ("shrd", true) => 0xAC,
            ("shrd", false) => 0xAD,
            _ => unreachable!(),
        };
        s.emit_prefixes(false, w, code, false, dst_op, span)?;
        s.buf.bytes(&[0x0F, op2]);
        s.emit_rm(code, dst_op, span)?;
        if let Some(c) = imm_cnt {
            s.buf.b(c);
        }
        return Ok(());
    }

    // bit test: bt, bts, btr, btc
    if let Some((base, explicit)) = split_width_suffix(mnem, &["bts", "btr", "btc", "bt"]) {
        if ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        if lock && (base == "bt" || !matches!(ops[1], Operand::Mem(_))) {
            return Err(err(span, format!("invalid `lock` prefix on `{stmt}`")));
        }
        let w = infer_width(explicit, ops, span)?;
        if w == Width::B1 {
            return Err(err(span, format!("invalid 8-bit `{mnem}` in `asm`")));
        }
        return match &ops[0] {
            Operand::Reg(AsmReg::Gpr { code, .. }) => {
                let op2 = match base {
                    "bt" => 0xA3,
                    "bts" => 0xAB,
                    "btr" => 0xB3,
                    "btc" => 0xBB,
                    _ => unreachable!(),
                };
                s.emit_prefixes(lock, w, *code, false, &ops[1], span)?;
                s.buf.bytes(&[0x0F, op2]);
                s.emit_rm(*code, &ops[1], span)
            }
            Operand::Imm(imm) if imm.sym.is_none() => {
                let ext = match base {
                    "bt" => 4,
                    "bts" => 5,
                    "btr" => 6,
                    "btc" => 7,
                    _ => unreachable!(),
                };
                s.emit_prefixes(lock, w, 0, false, &ops[1], span)?;
                s.buf.bytes(&[0x0F, 0xBA]);
                s.emit_rm(ext, &ops[1], span)?;
                s.buf.b(imm.addend as u8);
                Ok(())
            }
            _ => Err(err(span, format!("invalid `{mnem}` bit index"))),
        };
    }

    // bit scan / count: bsf, bsr, tzcnt, lzcnt, popcnt
    if let Some((base, explicit)) =
        split_width_suffix(mnem, &["bsf", "bsr", "tzcnt", "lzcnt", "popcnt"])
    {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let Operand::Reg(AsmReg::Gpr { code, .. }) = ops[1] else {
            return Err(err(
                span,
                format!("`{mnem}` destination must be a register"),
            ));
        };
        let w = infer_width(explicit, ops, span)?;
        if w == Width::B1 {
            return Err(err(span, format!("invalid 8-bit `{mnem}` in `asm`")));
        }
        let (mand, op2) = match base {
            "bsf" => (None, 0xBC),
            "bsr" => (None, 0xBD),
            "tzcnt" => (Some(0xF3), 0xBC),
            "lzcnt" => (Some(0xF3), 0xBD),
            "popcnt" => (Some(0xF3), 0xB8),
            _ => unreachable!(),
        };
        s.emit_prefixes_ext(false, mand, w, code, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, op2]);
        return s.emit_rm(code, &ops[0], span);
    }

    // bswap
    if let Some(("bswap", explicit)) = split_width_suffix(mnem, &["bswap"]) {
        if lock || ops.len() != 1 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let Operand::Reg(AsmReg::Gpr { code, width, .. }) = ops[0] else {
            return Err(err(
                span,
                "`bswap` operand must be a 32- or 64-bit register",
            ));
        };
        let w = explicit.unwrap_or(width);
        if !matches!(w, Width::B4 | Width::B8) || w != width {
            return Err(err(span, "`bswap` requires a 32- or 64-bit register"));
        }
        s.buf.rex_bits(w == Width::B8, 0, 0, code, false);
        s.buf.bytes(&[0x0F, 0xC8 + (code & 7)]);
        return Ok(());
    }

    // atomics: xadd, cmpxchg, cmpxchg8b, cmpxchg16b
    if let Some((base, explicit)) = split_width_suffix(mnem, &["xadd", "cmpxchg"]) {
        if ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        if lock && !matches!(ops[1], Operand::Mem(_)) {
            return Err(err(span, format!("invalid `lock` prefix on `{stmt}`")));
        }
        let Operand::Reg(AsmReg::Gpr { code, high8, .. }) = ops[0] else {
            return Err(err(span, format!("`{mnem}` source must be a register")));
        };
        let w = infer_width(explicit, ops, span)?;
        let op2 = match (base, w == Width::B1) {
            ("xadd", true) => 0xC0,
            ("xadd", false) => 0xC1,
            ("cmpxchg", true) => 0xB0,
            ("cmpxchg", false) => 0xB1,
            _ => unreachable!(),
        };
        s.emit_prefixes(lock, w, code, high8, &ops[1], span)?;
        s.buf.bytes(&[0x0F, op2]);
        return s.emit_rm(code, &ops[1], span);
    }
    if mnem == "cmpxchg8b" || mnem == "cmpxchg16b" {
        if ops.len() != 1 || !matches!(ops[0], Operand::Mem(_)) {
            return Err(err(span, format!("`{mnem}` requires a memory operand")));
        }
        let w = if mnem == "cmpxchg16b" {
            Width::B8
        } else {
            Width::B4
        };
        s.emit_prefixes(lock, w, 0, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, 0xC7]);
        return s.emit_rm(1, &ops[0], span);
    }

    // int $imm8, clflush, prefetch*, multi-byte nop r/m
    if mnem == "int" {
        if lock || ops.len() != 1 {
            return Err(err(span, "invalid `int` operands in `asm`"));
        }
        let Operand::Imm(imm) = &ops[0] else {
            return Err(err(span, "`int` requires an immediate vector"));
        };
        if imm.sym.is_some() {
            return Err(err(span, "`int` vector must be a constant"));
        }
        s.buf.bytes(&[0xCD, imm.addend as u8]);
        return Ok(());
    }
    if mnem == "clflush" {
        if lock || ops.len() != 1 || !matches!(ops[0], Operand::Mem(_)) {
            return Err(err(span, "`clflush` requires a memory operand"));
        }
        s.emit_prefixes(false, Width::B4, 0, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, 0xAE]);
        return s.emit_rm(7, &ops[0], span);
    }
    if let Some((op2, ext)) = match mnem {
        "prefetchnta" => Some((0x18, 0)),
        "prefetcht0" => Some((0x18, 1)),
        "prefetcht1" => Some((0x18, 2)),
        "prefetcht2" => Some((0x18, 3)),
        "prefetchw" => Some((0x0D, 1)),
        _ => None,
    } {
        if lock || ops.len() != 1 || !matches!(ops[0], Operand::Mem(_)) {
            return Err(err(span, format!("`{mnem}` requires a memory operand")));
        }
        s.emit_prefixes(false, Width::B4, 0, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, op2]);
        return s.emit_rm(ext, &ops[0], span);
    }
    if let Some(("nop", explicit)) = split_width_suffix(mnem, &["nop"])
        && !lock
        && ops.len() == 1
    {
        let w = explicit.unwrap_or(Width::B4);
        if w == Width::B1 {
            return Err(err(span, "invalid 8-bit `nop` in `asm`"));
        }
        s.emit_prefixes(false, w, 0, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, 0x1F]);
        return s.emit_rm(0, &ops[0], span);
    }

    Err(err(
        span,
        format!("unsupported assembly instruction `{stmt}` in `asm`"),
    ))
}

fn try_emit_sse(
    s: &mut AsmStream,
    lock: bool,
    mnem: &str,
    ops: &[Operand],
    span: &Span,
) -> Result<bool, Error> {
    // Scalar/packed SSE moves: movss, movsd, movaps, movups
    if let Some((mand, load_op, store_op)) = match mnem {
        "movss" => Some((Some(0xF3), 0x10u8, 0x11u8)),
        "movsd" => Some((Some(0xF2), 0x10, 0x11)),
        "movaps" => Some((None, 0x28, 0x29)),
        "movups" => Some((None, 0x10, 0x11)),
        _ => None,
    } {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        match (&ops[0], &ops[1]) {
            (
                src @ (Operand::Reg(AsmReg::Xmm(_)) | Operand::Mem(_)),
                Operand::Reg(AsmReg::Xmm(dst)),
            ) => {
                s.emit_prefixes_ext(false, mand, Width::B4, *dst, false, src, span)?;
                s.buf.bytes(&[0x0F, load_op]);
                s.emit_rm(*dst, src, span)?;
            }
            (Operand::Reg(AsmReg::Xmm(src)), dst @ Operand::Mem(_)) => {
                s.emit_prefixes_ext(false, mand, Width::B4, *src, false, dst, span)?;
                s.buf.bytes(&[0x0F, store_op]);
                s.emit_rm(*src, dst, span)?;
            }
            _ => return Err(err(span, format!("invalid `{mnem}` operands in `asm`"))),
        }
        return Ok(true);
    }

    // movd and xmm-flavoured movq
    if mnem == "movd" {
        if lock || ops.len() != 2 {
            return Err(err(span, "invalid `movd` operands in `asm`"));
        }
        match (&ops[0], &ops[1]) {
            (
                src @ (Operand::Reg(AsmReg::Gpr { width: Width::B4, .. }) | Operand::Mem(_)),
                Operand::Reg(AsmReg::Xmm(dst)),
            ) => {
                s.emit_prefixes_ext(false, Some(0x66), Width::B4, *dst, false, src, span)?;
                s.buf.bytes(&[0x0F, 0x6E]);
                s.emit_rm(*dst, src, span)?;
            }
            (
                Operand::Reg(AsmReg::Xmm(src)),
                dst @ (Operand::Reg(AsmReg::Gpr { width: Width::B4, .. }) | Operand::Mem(_)),
            ) => {
                s.emit_prefixes_ext(false, Some(0x66), Width::B4, *src, false, dst, span)?;
                s.buf.bytes(&[0x0F, 0x7E]);
                s.emit_rm(*src, dst, span)?;
            }
            _ => return Err(err(span, "invalid `movd` operands in `asm`")),
        }
        return Ok(true);
    }
    if mnem == "movq"
        && ops.len() == 2
        && ops
            .iter()
            .any(|o| matches!(o, Operand::Reg(AsmReg::Xmm(_))))
    {
        if lock {
            return Err(err(span, "invalid `lock` prefix on `movq`"));
        }
        match (&ops[0], &ops[1]) {
            (
                src @ (Operand::Reg(AsmReg::Xmm(_)) | Operand::Mem(_)),
                Operand::Reg(AsmReg::Xmm(dst)),
            ) => {
                s.emit_prefixes_ext(false, Some(0xF3), Width::B4, *dst, false, src, span)?;
                s.buf.bytes(&[0x0F, 0x7E]);
                s.emit_rm(*dst, src, span)?;
            }
            (Operand::Reg(AsmReg::Xmm(src)), dst @ Operand::Mem(_)) => {
                s.emit_prefixes_ext(false, Some(0x66), Width::B4, *src, false, dst, span)?;
                s.buf.bytes(&[0x0F, 0xD6]);
                s.emit_rm(*src, dst, span)?;
            }
            (
                Operand::Reg(AsmReg::Gpr { width: Width::B8, .. }),
                Operand::Reg(AsmReg::Xmm(dst)),
            ) => {
                s.emit_prefixes_ext(false, Some(0x66), Width::B8, *dst, false, &ops[0], span)?;
                s.buf.bytes(&[0x0F, 0x6E]);
                s.emit_rm(*dst, &ops[0], span)?;
            }
            (
                Operand::Reg(AsmReg::Xmm(src)),
                Operand::Reg(AsmReg::Gpr { width: Width::B8, .. }),
            ) => {
                s.emit_prefixes_ext(false, Some(0x66), Width::B8, *src, false, &ops[1], span)?;
                s.buf.bytes(&[0x0F, 0x7E]);
                s.emit_rm(*src, &ops[1], span)?;
            }
            _ => return Err(err(span, "invalid SSE `movq` operands in `asm`")),
        }
        return Ok(true);
    }

    // Scalar SSE arithmetic, compare, and xor
    if let Some((mand, op2)) = match mnem {
        "addss" => Some((Some(0xF3), 0x58u8)),
        "addsd" => Some((Some(0xF2), 0x58)),
        "subss" => Some((Some(0xF3), 0x5C)),
        "subsd" => Some((Some(0xF2), 0x5C)),
        "mulss" => Some((Some(0xF3), 0x59)),
        "mulsd" => Some((Some(0xF2), 0x59)),
        "divss" => Some((Some(0xF3), 0x5E)),
        "divsd" => Some((Some(0xF2), 0x5E)),
        "sqrtss" => Some((Some(0xF3), 0x51)),
        "sqrtsd" => Some((Some(0xF2), 0x51)),
        "ucomiss" => Some((None, 0x2E)),
        "ucomisd" => Some((Some(0x66), 0x2E)),
        "comiss" => Some((None, 0x2F)),
        "comisd" => Some((Some(0x66), 0x2F)),
        "pxor" => Some((Some(0x66), 0xEF)),
        "xorps" => Some((None, 0x57)),
        "xorpd" => Some((Some(0x66), 0x57)),
        _ => None,
    } {
        if lock || ops.len() != 2 {
            return Err(err(span, format!("invalid `{mnem}` operands in `asm`")));
        }
        let Operand::Reg(AsmReg::Xmm(dst)) = ops[1] else {
            return Err(err(
                span,
                format!("`{mnem}` destination must be an XMM register"),
            ));
        };
        if !matches!(ops[0], Operand::Reg(AsmReg::Xmm(_)) | Operand::Mem(_)) {
            return Err(err(span, format!("invalid `{mnem}` source operand")));
        }
        s.emit_prefixes_ext(false, mand, Width::B4, dst, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, op2]);
        s.emit_rm(dst, &ops[0], span)?;
        return Ok(true);
    }

    // stmxcsr / ldmxcsr
    if mnem == "stmxcsr" || mnem == "ldmxcsr" {
        if lock || ops.len() != 1 || !matches!(ops[0], Operand::Mem(_)) {
            return Err(err(span, format!("`{mnem}` requires a memory operand")));
        }
        let ext = if mnem == "ldmxcsr" { 2 } else { 3 };
        s.emit_prefixes(false, Width::B4, 0, false, &ops[0], span)?;
        s.buf.bytes(&[0x0F, 0xAE]);
        s.emit_rm(ext, &ops[0], span)?;
        return Ok(true);
    }
    Ok(false)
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
        if emit_data_directive(mnem, rest, stream, align, exec, span)? {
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
                ".rodata" => {
                    prev_sec = cur_sec;
                    cur_sec = SectionSpec::preset(".rodata", elf::SHT_PROGBITS, elf::SHF_ALLOC);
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
                ".set" | ".equ" => {
                    let parts = split_csv(rest);
                    if parts.len() != 2 || parts[0].is_empty() {
                        return Err(err(span, format!("invalid `{head}` directive in `asm`")));
                    }
                    if let Some(&(frag_i, _, off)) = sym_defs.iter().find(|(_, n, _)| n == parts[1])
                    {
                        sym_defs.push((frag_i, parts[0].to_owned(), off));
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
        assert_eq!(
            hex("movabsq $0x1122334455667788, %rax"),
            "48 b8 88 77 66 55 44 33 22 11"
        );
        assert_eq!(hex("leal (%rdi, %rsi, 1), %eax"), "8d 04 37");
        assert_eq!(hex("sete %al"), "0f 94 c0");
        assert_eq!(hex("movl %ecx, %eax"), "89 c8");
        assert_eq!(hex("movq %r8, %r15"), "4d 89 c7");
        assert_eq!(hex("movb %sil, (%rdi)"), "40 88 37");
        assert_eq!(hex("movl $7, %eax"), "b8 07 00 00 00");
        assert_eq!(hex("movq $7, %rax"), "48 c7 c0 07 00 00 00");
        assert_eq!(hex("movzbl %al, %eax"), "0f b6 c0");
        assert_eq!(hex("movslq %eax, %rax"), "48 63 c0");
        assert_eq!(hex("addl $1, -4(%rbp)"), "83 45 fc 01");
        assert_eq!(hex("lock addl %eax, (%rdi)"), "f0 01 07");
        assert_eq!(hex("xchgl %eax, (%rdi)"), "87 07");
        assert_eq!(hex("testq %rax, %rax"), "48 85 c0");
        assert_eq!(hex("1: decl %ecx; jnz 1b"), "ff c9 0f 85 f8 ff ff ff");
    }

    #[test]
    fn rip_reloc_accounts_for_trailing_imm() {
        let a = assemble_inline("movl $1, g(%rip)", &sp()).unwrap();
        assert_eq!(a.relocs.len(), 1);
        assert_eq!(a.relocs[0].symbol, "g");
        assert_eq!(a.relocs[0].kind, RelocKind::PcRel32);
        assert_eq!(a.relocs[0].addend, -8);
    }

    #[test]
    fn encodes_extended_gpr_instructions() {
        assert_eq!(hex("cmovneq %rcx, %rax"), "48 0f 45 c1");
        assert_eq!(hex("cmovl %edx, %eax"), "0f 4c c2");
        assert_eq!(hex("imull %ecx, %eax"), "0f af c1");
        assert_eq!(hex("imulq $10, %rcx, %rax"), "48 6b c1 0a");
        assert_eq!(hex("divq %rcx"), "48 f7 f1");
        assert_eq!(hex("shlq $3, %rax"), "48 c1 e0 03");
        assert_eq!(hex("sarl %cl, %eax"), "d3 f8");
        assert_eq!(hex("shldl $4, %ecx, %eax"), "0f a4 c8 04");
        assert_eq!(hex("lock btsq $5, (%rdi)"), "f0 48 0f ba 2f 05");
        assert_eq!(hex("bsfq %rcx, %rax"), "48 0f bc c1");
        assert_eq!(hex("popcntq %rcx, %rax"), "f3 48 0f b8 c1");
        assert_eq!(hex("tzcntl %ecx, %eax"), "f3 0f bc c1");
        assert_eq!(hex("lzcntw %cx, %ax"), "66 f3 0f bd c1");
        assert_eq!(hex("bswapq %rax"), "48 0f c8");
        assert_eq!(hex("bswapl %r8d"), "41 0f c8");
        assert_eq!(hex("lock xaddl %eax, (%rdi)"), "f0 0f c1 07");
        assert_eq!(hex("lock cmpxchgq %rsi, (%rdi)"), "f0 48 0f b1 37");
        assert_eq!(hex("lock cmpxchg16b (%rdi)"), "f0 48 0f c7 0f");
        assert_eq!(hex("rep movsb"), "f3 a4");
        assert_eq!(hex("rep stosq"), "f3 48 ab");
        assert_eq!(hex("int $0x80"), "cd 80");
        assert_eq!(hex("prefetcht0 (%rdi)"), "0f 18 0f");
    }

    #[test]
    fn encodes_32_bit_addresses() {
        // Byte-for-byte as GNU as encodes them.
        assert_eq!(hex("leal (%edi,%esi), %eax"), "67 8d 04 37");
        assert_eq!(hex("movl (%r8d), %eax"), "67 41 8b 00");
        assert_eq!(hex("movq 8(%ecx,%edx,4), %rax"), "67 48 8b 44 91 08");
        assert_eq!(hex("movw %ax, (%esp)"), "67 66 89 04 24");
        assert_eq!(hex("movl %fs:(%eax), %ecx"), "64 67 8b 08");
        assert!(assemble_inline("movl (%eax,%rcx), %edx", &sp()).is_err());
    }

    #[test]
    fn encodes_sse_and_exprs() {
        assert_eq!(hex("movss %xmm1, %xmm0"), "f3 0f 10 c1");
        assert_eq!(hex("movsd (%rdi), %xmm8"), "f2 44 0f 10 07");
        assert_eq!(hex("movsd %xmm0, (%rdi)"), "f2 0f 11 07");
        assert_eq!(hex("movaps %xmm1, %xmm2"), "0f 28 d1");
        assert_eq!(hex("movd %eax, %xmm0"), "66 0f 6e c0");
        assert_eq!(hex("movd %xmm0, %eax"), "66 0f 7e c0");
        assert_eq!(hex("movq %rax, %xmm0"), "66 48 0f 6e c0");
        assert_eq!(hex("movq %xmm0, %rax"), "66 48 0f 7e c0");
        assert_eq!(hex("movq %xmm1, %xmm0"), "f3 0f 7e c1");
        assert_eq!(hex("movq %xmm0, (%rdi)"), "66 0f d6 07");
        assert_eq!(hex("addss %xmm1, %xmm0"), "f3 0f 58 c1");
        assert_eq!(hex("mulsd %xmm2, %xmm1"), "f2 0f 59 ca");
        assert_eq!(hex("sqrtsd %xmm0, %xmm0"), "f2 0f 51 c0");
        assert_eq!(hex("ucomisd %xmm1, %xmm0"), "66 0f 2e c1");
        assert_eq!(hex("pxor %xmm0, %xmm0"), "66 0f ef c0");
        assert_eq!(hex("xorps %xmm0, %xmm0"), "0f 57 c0");
        assert_eq!(hex("stmxcsr (%rdi)"), "0f ae 1f");
        assert_eq!(hex("ldmxcsr (%rdi)"), "0f ae 17");
        assert_eq!(hex("addl $(1 + 2 * 3), %eax"), "83 c0 07");
        assert_eq!(hex("movl $(1 << 4), %eax"), "b8 10 00 00 00");
        let a = assemble_inline(".quad foo + 8", &sp()).unwrap();
        assert_eq!(a.relocs.len(), 1);
        assert_eq!(a.relocs[0].symbol, "foo");
        assert_eq!(a.relocs[0].kind, RelocKind::Abs64);
        assert_eq!(a.relocs[0].addend, 8);
    }

    #[test]
    fn expands_template_modifiers_and_names() {
        let ops = vec![
            BoundOperand::Gpr { code: 0, ty: Type::I32 },
            BoundOperand::Gpr { code: 8, ty: Type::I64 },
            BoundOperand::Imm { sym: None, addend: 7, ty: Type::I32 },
            BoundOperand::Mem { text: "foo(%rip)".into(), ty: Type::I64 },
        ];
        let names = vec![Some("dst".into()), None, Some("imm".into()), None];
        let gotos = vec![(Some("hit".into()), ".L__asm_goto_0".into())];
        let got = expand_template_with_uid(
            "add%z0 %[imm], %k0; mov%z1 %q0, %1; movb %h0, %b0; jmp .L%=; {movl $1, %%eax|mov eax, 1}; addl $%c2, %k0; subl $%n2, %k0; call %P3; jz %l[hit]; jnz %l5",
            &ops,
            &names,
            &gotos,
            1,
            42,
            &sp(),
        )
        .unwrap();
        assert_eq!(
            got,
            "addl $7, %eax; movq %rax, %r8; movb %ah, %al; jmp .L42; movl $1, %eax; addl $7, %eax; subl $-7, %eax; call foo; jz .L__asm_goto_0; jnz .L__asm_goto_0"
        );
        assert!(expand_template_with_uid("movb %h1, %al", &ops, &names, &[], 0, 0, &sp()).is_err());
        assert!(expand_template_with_uid("movl %9, %eax", &ops, &names, &[], 0, 0, &sp()).is_err());
    }

    #[test]
    fn rejects_invalid_high8_with_rex() {
        assert!(assemble_inline("movb %ah, %r8b", &sp()).is_err());
        assert!(assemble_inline("movb %ah, %sil", &sp()).is_err());
    }
}
