use std::{
    fmt::{self, Display},
    path::{Path, PathBuf},
};

use annotate_snippets::{AnnotationKind, Group, Renderer, Snippet};

pub use annotate_snippets::Level;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceId(usize);

impl SourceId {
    pub fn span(self, start: usize, end: usize) -> Span {
        Span { start, end, src: self.0 }
    }
}

struct SourceFile {
    path: PathBuf,
    chars: Box<[char]>,
    newlines: Box<[usize]>,
}

/// Base codepoint of the per-byte markers `decode_source_bytes` uses for
/// bytes that are not part of a valid UTF-8 sequence (see
/// `SourceManager::add_source_bytes`).
pub const INVALID_BYTE_BASE: u32 = 0x100000;

/// The original byte a marker char stands for, if `c` is one.
pub fn invalid_byte_value(c: char) -> Option<u8> {
    let v = c as u32;
    (INVALID_BYTE_BASE..INVALID_BYTE_BASE + 0x100)
        .contains(&v)
        .then(|| (v - INVALID_BYTE_BASE) as u8)
}

fn decode_source_bytes(content: &[u8]) -> Vec<char> {
    let mut out = Vec::with_capacity(content.len());
    let mut rest = content;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                out.extend(valid.chars());
                return out;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.extend(
                    std::str::from_utf8(&rest[..valid])
                        .expect("valid prefix")
                        .chars(),
                );
                let skip = e.error_len().unwrap_or(rest.len() - valid);
                for &b in &rest[valid..valid + skip] {
                    out.push(char::from_u32(INVALID_BYTE_BASE + u32::from(b)).expect("PUA-B"));
                }
                rest = &rest[valid + skip..];
                if rest.is_empty() {
                    return out;
                }
            }
        }
    }
}

#[derive(Default)]
pub struct SourceManager {
    files: elsa::FrozenVec<Box<SourceFile>>,
}

impl SourceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_source(&self, content: &str, path: PathBuf) -> SourceId {
        self.add_source_bytes(content.as_bytes(), path)
    }

    /// Add a source file from raw bytes. Valid UTF-8 decodes as itself;
    /// each byte that is not part of a valid UTF-8 sequence becomes the
    /// marker char `INVALID_BYTE_BASE + byte`, so non-UTF-8 source text
    /// (legacy encodings in comments and string literals, as in
    /// oniguruma's tests) survives the `Vec<char>` source model and can
    /// be mapped back to the original byte in narrow literals — gcc
    /// reads source as bytes. The marker range is Supplementary
    /// Private Use Area-B, which does not occur in genuine source text
    /// in practice.
    pub fn add_source_bytes(&self, content: &[u8], path: PathBuf) -> SourceId {
        let chars: Box<[char]> = decode_source_bytes(content).into_boxed_slice();
        let newlines: Box<[usize]> = chars
            .iter()
            .enumerate()
            .filter_map(|(i, &c)| (c == '\n').then_some(i))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let id = SourceId(self.files.len());
        self.files
            .push(Box::new(SourceFile { path, chars, newlines }));
        id
    }

    pub fn chars(&self, id: SourceId) -> &[char] {
        &self.files[id.0].chars
    }

    pub fn path(&self, id: SourceId) -> &Path {
        &self.files[id.0].path
    }

    pub fn eof_span(&self, id: SourceId) -> Span {
        let len = self.files[id.0].chars.len();
        id.span(len, len)
    }

    pub fn line_of_offset(&self, id: SourceId, offset: usize) -> usize {
        let newlines = &self.files[id.0].newlines;
        1 + newlines.partition_point(|&pos| pos < offset)
    }

    pub fn line_of_start(&self, span: &Span) -> usize {
        self.line_of_offset(SourceId(span.src), span.start)
    }

    pub fn report(&self, err: &Error) {
        self.display(&err.span, Some(format!("{:?}", err.inner)), Level::ERROR);
    }

    pub fn display(&self, span: &Span, msg: Option<String>, level: Level) {
        let file = &self.files[span.src];
        show(&file.path, &file.chars, span, msg, level);
    }

    /// Render collected warnings in deterministic source order, honoring `-w`,
    /// `-Werror`, and `-pedantic-errors`. Returns `true` if any diagnostic was
    /// promoted to an error.
    pub fn flush_warnings(&self, warnings: &mut [Warning], opts: DiagOptions) -> bool {
        if opts.inhibit_warnings {
            return false;
        }
        warnings.sort_by_key(|w| (w.span.src, w.span.start, w.span.end));
        let mut any_error = false;
        for w in warnings.iter() {
            let is_error =
                opts.warnings_as_errors || (opts.pedantic_errors && (w.pedantic || w.always));
            let level = if is_error {
                any_error = true;
                Level::ERROR
            } else {
                Level::WARNING
            };
            self.display(&w.span, Some(w.message.clone()), level);
        }
        any_error
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiagOptions {
    pub pedantic: bool,
    pub pedantic_errors: bool,
    pub inhibit_warnings: bool,
    pub warnings_as_errors: bool,
}

impl DiagOptions {
    pub fn pedantic_enabled(self, gnu: bool) -> bool {
        !gnu || self.pedantic || self.pedantic_errors
    }
}

#[derive(Debug, Clone)]
pub struct Warning {
    pub span: Span,
    pub message: String,
    pub pedantic: bool,
    pub always: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub src: usize,
}

impl Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl Span {
    pub fn into_error(self, e: impl Into<anyhow::Error>) -> Error {
        Error { span: self, inner: e.into() }
    }

    /// The smallest span covering both `self` and `other`: min `start`, max
    /// `end`. Assumes a shared `src` (a preprocessing-stage invariant), so
    /// `self.src` is kept as-is.
    pub fn union(&self, other: &Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
            src: self.src,
        }
    }
}

#[derive(Debug)]
pub struct Error {
    pub span: Span,
    pub inner: anyhow::Error,
}

impl Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl std::error::Error for Error {}

fn show(path: impl AsRef<Path>, slice: &[char], span: &Span, msg: Option<String>, level: Level) {
    // `annotate-snippets` renders from a `&str` + byte ranges, but our source is
    // `&[char]` and spans are char indices (with `end` inclusive). Rebuild the
    // string and translate the char span into a byte range. Multi-line spans and
    // the color highlighting of the covered tokens are handled by the renderer.
    let source: String = slice.iter().collect();
    let byte_start: usize = slice[..span.start].iter().map(|c| c.len_utf8()).sum();
    let byte_end: usize = byte_start
        + slice[span.start..span.end.saturating_add(1).min(slice.len())]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>();

    let path = path.as_ref().to_string_lossy();

    // The whole file is the source, so line 1 is line 1; `fold` elides the lines
    // that fall outside the span, keeping the old "just the relevant line(s)" look.
    let snippet = Snippet::source(source.as_str())
        .line_start(1)
        .path(path.as_ref())
        .fold(true)
        .annotation(
            AnnotationKind::Primary
                .span(byte_start..byte_end)
                .highlight_source(true),
        );

    let group = match &msg {
        Some(msg) => level.primary_title(msg.as_str()).element(snippet),
        None => Group::with_level(level).element(snippet),
    };

    eprintln!("{}", Renderer::styled().render(&[group]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pedantic_enabled_policy_matches_mode_and_flags() {
        let plain = DiagOptions::default();
        assert!(plain.pedantic_enabled(false));
        assert!(!plain.pedantic_enabled(true));

        let ped = DiagOptions { pedantic: true, ..plain };
        assert!(ped.pedantic_enabled(false));
        assert!(ped.pedantic_enabled(true));

        let ped_err = DiagOptions { pedantic_errors: true, ..plain };
        assert!(ped_err.pedantic_enabled(false));
        assert!(ped_err.pedantic_enabled(true));
    }

    #[test]
    fn flush_warnings_sorts_in_source_order_and_applies_flags() {
        let sm = SourceManager::new();
        let src = sm.add_source("int a;\nint b;\n", PathBuf::from("t.c"));
        let make = || {
            vec![
                Warning {
                    span: src.span(7, 12),
                    message: "second".into(),
                    pedantic: false,
                    always: true,
                },
                Warning {
                    span: src.span(0, 5),
                    message: "first".into(),
                    pedantic: true,
                    always: false,
                },
            ]
        };

        let mut ws = make();
        assert!(!sm.flush_warnings(&mut ws, DiagOptions::default()));
        assert_eq!(ws[0].message, "first");
        assert_eq!(ws[1].message, "second");

        let mut ws = make();
        assert!(sm.flush_warnings(
            &mut ws,
            DiagOptions { pedantic_errors: true, ..Default::default() },
        ));

        // An always-on warning is promoted by `-Werror` too, and by
        // `-pedantic-errors` even though it is not a pedantic warning.
        let mut ws = make();
        assert!(sm.flush_warnings(
            &mut ws,
            DiagOptions { warnings_as_errors: true, ..Default::default() },
        ));

        let mut ws = make();
        assert!(!sm.flush_warnings(
            &mut ws,
            DiagOptions {
                inhibit_warnings: true,
                warnings_as_errors: true,
                pedantic_errors: true,
                pedantic: true,
            },
        ));
    }
}
