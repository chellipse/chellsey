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

#[derive(Default)]
pub struct SourceManager {
    files: elsa::FrozenVec<Box<SourceFile>>,
}

impl SourceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_source(&self, content: &str, path: PathBuf) -> SourceId {
        let chars: Box<[char]> = content.chars().collect::<Vec<_>>().into_boxed_slice();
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
}

#[derive(Debug, Clone)]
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
