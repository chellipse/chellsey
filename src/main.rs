use std::path::{Path, PathBuf};

use clap::{Parser, ValueEnum};

pub mod ast;
pub mod backend;
pub mod checked;
pub mod diagnostic;
pub mod hir;
pub mod ir;
pub mod lexer;
pub mod sema;
pub mod types;

use diagnostic::SourceManager;
use types::LangMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum DumpStage {
    Tokens,
    Ast,
    Hir,
    Ir,
    Asm,
}

#[derive(Debug, Parser)]
struct Cli {
    input: Vec<PathBuf>,
    // Object output path; defaults to `<input>.o`. Only valid with one input.
    #[arg(short = 'o')]
    output: Option<PathBuf>,
    // Comma-separated compiler stages to print to stdout.
    #[arg(long = "dump", value_delimiter = ',')]
    dump: Vec<DumpStage>,
    // Language mode, spelled as gcc's `-std=` (gcc 15's default).
    #[arg(long = "std", value_name = "MODE", default_value = "gnu23")]
    std: LangMode,
    // Preprocess only: print the translation unit after phase 4 to stdout
    // (or `-o`), as gcc's `-E`.
    #[arg(short = 'E')]
    preprocess: bool,
    // With `-E`, omit line markers.
    #[arg(short = 'P')]
    no_line_markers: bool,
}

// The compiler's stages recurse over the syntax tree, whose nesting the
// parser bounds (ast::MAX_NESTING_DEPTH); this stack holds that many levels in
// every stage of a debug build. It is reserved, not committed: only the depth
// a program actually reaches costs memory.
const COMPILER_STACK_SIZE: usize = 1 << 30;

fn main() {
    let compiler = std::thread::Builder::new()
        .name("main".into())
        .stack_size(COMPILER_STACK_SIZE)
        .spawn(run)
        .expect("failed to spawn the compiler thread");
    // A panic has already reported itself; exit as an unwound main would.
    if compiler.join().is_err() {
        std::process::exit(101);
    }
}

fn run() {
    // gcc spells it `-std=c11`, a single-dash long option clap cannot declare.
    let args = std::env::args_os().map(|arg| match arg.to_str() {
        Some(s) if s.starts_with("-std=") => format!("-{s}").into(),
        _ => arg,
    });
    let cli = Cli::parse_from(args);
    if cli.output.is_some() && cli.input.len() > 1 {
        eprintln!("error: -o cannot be given with multiple input files");
        std::process::exit(1);
    }
    let sources = SourceManager::new();
    let mut failed = false;
    for path in cli.input.iter() {
        let result = if cli.preprocess {
            let markers = !cli.no_line_markers;
            preprocess(&sources, path, cli.output.as_deref(), cli.std, markers)
        } else {
            let out = cli
                .output
                .clone()
                .unwrap_or_else(|| path.with_extension("o"));
            compile(&sources, path, &out, cli.std, &cli.dump)
        };
        if let Err(e) = result {
            // A span-carrying error resolves against the source store;
            // anything else (e.g. a failed file open) has no source location.
            match e.downcast_ref::<diagnostic::Error>() {
                Some(diag) => sources.report(diag),
                None => eprintln!("error: {e:?}"),
            }
            failed = true;
        }
    }
    if failed {
        std::process::exit(1);
    }
}

fn preprocess(
    sources: &SourceManager,
    path: &Path,
    out: Option<&Path>,
    mode: LangMode,
    line_markers: bool,
) -> anyhow::Result<()> {
    let text = lexer::Lexer::new(sources, mode).preprocess(path, line_markers)?;
    match out {
        Some(out) => std::fs::write(out, text)?,
        None => std::io::Write::write_all(&mut std::io::stdout(), text.as_bytes())?,
    }
    Ok(())
}

fn compile(
    sources: &SourceManager,
    path: &Path,
    out: &Path,
    mode: LangMode,
    dumps: &[DumpStage],
) -> anyhow::Result<()> {
    let dump = |stage: DumpStage| dumps.contains(&stage);

    // The mode feeds the lexer and sema only (XC-5): the parser sees its
    // keyword set through the tokens, and the checked program carries none.
    let tokens = lexer::Lexer::new(sources, mode).lex(path)?;
    if dump(DumpStage::Tokens) {
        println!("Tokens:\n{tokens:?}\n");
    }

    let ast = ast::Parser::new(tokens).parse()?;
    if dump(DumpStage::Ast) {
        println!("AST:\n{ast:?}\n");
    }

    // Sema consumes the syntactic AST and returns a checked program; HIR
    // generation accepts nothing else.
    let checked = sema::Sema::new(mode).analyze(ast)?;

    // The frontend's terminal form: fully desugared and explicit (hir_design.org).
    let hir = hir::build(&checked);
    if dump(DumpStage::Hir) {
        println!("HIR:\n{hir}\n");
    }

    // Malformed HIR/IR is a compiler bug, not a user error — surface it loudly.
    hir::verify(&hir).map_err(|e| anyhow::anyhow!("internal compiler error: invalid HIR: {e}"))?;

    let ir = ir::lower(&hir);
    if dump(DumpStage::Ir) {
        println!("IR:\n{ir}\n");
    }

    ir::verify(&ir).map_err(|e| anyhow::anyhow!("internal compiler error: invalid IR: {e}"))?;

    let machine = backend::select(&ir)?;
    if dump(DumpStage::Asm) {
        println!("ASM:\n{}\n", backend::render_asm(&machine));
    }

    let encoded = backend::encode(&machine);
    let obj = backend::emit_object(&encoded)?;
    std::fs::write(out, obj)?;

    Ok(())
}
