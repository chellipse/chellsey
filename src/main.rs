use std::path::{Path, PathBuf};

use clap::{Parser, ValueEnum};

pub mod ast;
pub mod backend;
pub mod diagnostic;
pub mod hir;
pub mod ir;
pub mod lexer;
pub mod sema;
pub mod types;

use diagnostic::SourceManager;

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
}

fn main() {
    let cli = Cli::parse();
    if cli.output.is_some() && cli.input.len() > 1 {
        eprintln!("error: -o cannot be given with multiple input files");
        std::process::exit(1);
    }
    let sources = SourceManager::new();
    let mut failed = false;
    for path in cli.input.iter() {
        let out = cli
            .output
            .clone()
            .unwrap_or_else(|| path.with_extension("o"));
        if let Err(e) = compile(&sources, path, &out, &cli.dump) {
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

fn compile(
    sources: &SourceManager,
    path: &Path,
    out: &Path,
    dumps: &[DumpStage],
) -> anyhow::Result<()> {
    let dump = |stage: DumpStage| dumps.contains(&stage);

    let tokens = lexer::Lexer::new(sources).lex(path)?;
    if dump(DumpStage::Tokens) {
        println!("Tokens:\n{tokens:?}\n");
    }

    let mut ast = ast::Parser::new(tokens).parse()?;
    if dump(DumpStage::Ast) {
        println!("AST:\n{ast:?}\n");
    }

    // Sema annotates the AST (pass 2 fills each expression's type) and hands
    // hir-gen a `ProgramInfo`; the AST is frozen afterwards.
    let info = sema::Sema::new().analyze(&mut ast)?;

    // The frontend's terminal form: fully desugared and explicit (hir_design.org).
    let hir = hir::build(&ast, &info)?;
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
