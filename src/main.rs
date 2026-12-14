use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};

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
use lexer::{MacroOption, PPOptions};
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
    // C sources to compile, and linker inputs (`.o`, `.a`, `.so`).
    input: Vec<PathBuf>,
    // Output path: the executable (default `a.out`), or with `-c` the object
    // (default `<input stem>.o`; only valid with one input).
    #[arg(short = 'o')]
    output: Option<PathBuf>,
    // Compile only: one object per source, as gcc's `-c`.
    #[arg(short = 'c')]
    compile_only: bool,
    #[arg(short = 'I', value_name = "DIR")]
    include: Vec<PathBuf>,
    #[arg(long = "iquote", value_name = "DIR")]
    iquote: Vec<PathBuf>,
    #[arg(long = "isystem", value_name = "DIR")]
    isystem: Vec<PathBuf>,
    #[arg(long = "idirafter", value_name = "DIR")]
    idirafter: Vec<PathBuf>,
    // `-D NAME[=VALUE]` and `-U NAME`, applied in command-line order.
    #[arg(short = 'D', value_name = "NAME[=VALUE]")]
    define: Vec<String>,
    #[arg(short = 'U', value_name = "NAME")]
    undef: Vec<String>,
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
    // Dump macro definitions (`-dM`), as gcc's.
    #[arg(long = "dM")]
    dump_macros: bool,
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

// gcc spells some options as single-dash long options (`-std=c11`,
// `-isystem DIR` or `-isystemDIR`), which clap cannot declare.
fn gcc_long_option(arg: &str) -> Option<String> {
    let option = arg.strip_prefix('-')?;
    if option == "dM" {
        return Some("--dM".to_owned());
    }
    if option.starts_with("std=") {
        return Some(format!("-{arg}"));
    }
    ["iquote", "isystem", "idirafter"]
        .into_iter()
        .find_map(|name| {
            let joined = option.strip_prefix(name)?;
            Some(match joined {
                "" => format!("--{name}"),
                dir => format!("--{name}={dir}"),
            })
        })
}

fn run() {
    let args = std::env::args_os().map(|arg| match arg.to_str().and_then(gcc_long_option) {
        Some(long) => long.into(),
        None => arg,
    });
    let matches = Cli::command().get_matches_from(args);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let options = pp_options(&cli, &matches);
    // Backwards compatibility with the test harnesses, which predate linking:
    // a single input with an `-o` object path compiles only.
    let object_output = cli.input.len() == 1
        && cli
            .output
            .as_ref()
            .is_some_and(|out| out.extension().is_some_and(|e| e == "o"));
    let link = !cli.preprocess && !cli.dump_macros && !cli.compile_only && !object_output;
    if !link && cli.output.is_some() && cli.input.len() > 1 {
        eprintln!("error: -o cannot be given with -c or -E and multiple input files");
        std::process::exit(1);
    }
    let sources = SourceManager::new();
    let objects = link.then(ObjectDir::new);
    let mut linker_inputs = Vec::new();
    let mut failed = false;
    for (i, path) in cli.input.iter().enumerate() {
        if path
            .extension()
            .is_some_and(|e| ["o", "a", "so"].map(OsStr::new).contains(&e))
        {
            if !link {
                eprintln!(
                    "warning: {}: linker input file unused because linking not done",
                    path.display()
                );
            }
            linker_inputs.push(path.clone());
            continue;
        }
        let result = if cli.preprocess || cli.dump_macros {
            let markers = !cli.no_line_markers;
            preprocess(
                &sources,
                path,
                cli.output.as_deref(),
                cli.std,
                &options,
                markers,
                cli.dump_macros,
            )
        } else {
            let out = match (&objects, &cli.output) {
                (Some(dir), _) => dir.object(i, path),
                (None, Some(out)) => out.clone(),
                (None, None) => {
                    PathBuf::from(path.file_name().unwrap_or_default()).with_extension("o")
                }
            };
            linker_inputs.push(out.clone());
            compile(&sources, path, &out, cli.std, &options, &cli.dump)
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
    if link && !failed {
        let out = cli.output.unwrap_or_else(|| PathBuf::from("a.out"));
        failed = !link_executable(&linker_inputs, &out);
    }
    drop(objects);
    if failed {
        std::process::exit(1);
    }
}

fn pp_options(cli: &Cli, matches: &clap::ArgMatches) -> PPOptions {
    // `-D` and `-U` interleave: order them by command-line position.
    let mut macros: Vec<(usize, MacroOption)> = Vec::new();
    for (id, make) in [
        ("define", MacroOption::Define as fn(String) -> MacroOption),
        ("undef", MacroOption::Undef),
    ] {
        if let (Some(indices), Some(values)) =
            (matches.indices_of(id), matches.get_many::<String>(id))
        {
            macros.extend(indices.zip(values.map(|v| make(v.clone()))));
        }
    }
    macros.sort_by_key(|(index, _)| *index);
    PPOptions {
        iquote: cli.iquote.clone(),
        include: cli.include.clone(),
        isystem: cli.isystem.clone(),
        idirafter: cli.idirafter.clone(),
        macros: macros.into_iter().map(|(_, m)| m).collect(),
    }
}

// The temporary directory holding the objects of a compile-and-link run,
// removed when dropped.
struct ObjectDir(PathBuf);

impl ObjectDir {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let name = format!("chellsey-{}-{nanos}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        if let Err(e) = std::fs::create_dir(&dir) {
            eprintln!("error: cannot create {}: {e}", dir.display());
            std::process::exit(1);
        }
        Self(dir)
    }

    fn object(&self, index: usize, source: &Path) -> PathBuf {
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        self.0.join(format!("{index}-{stem}.o"))
    }
}

impl Drop for ObjectDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// Link with the system C compiler driver, as gcc links through its own.
// The driver reports its own errors; returns whether it succeeded.
fn link_executable(inputs: &[PathBuf], out: &Path) -> bool {
    let status = std::process::Command::new("cc")
        .args(inputs)
        .arg("-o")
        .arg(out)
        .status();
    match status {
        Ok(status) => status.success(),
        Err(e) => {
            eprintln!("error: cannot run the linker `cc`: {e}");
            false
        }
    }
}

fn preprocess(
    sources: &SourceManager,
    path: &Path,
    out: Option<&Path>,
    mode: LangMode,
    options: &PPOptions,
    line_markers: bool,
    dump_macros: bool,
) -> anyhow::Result<()> {
    let lexer = lexer::Lexer::new(sources, mode).with_options(options);
    let text = if dump_macros {
        lexer.dump_macros(path)?
    } else {
        lexer.preprocess(path, line_markers)?
    };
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
    options: &PPOptions,
    dumps: &[DumpStage],
) -> anyhow::Result<()> {
    let dump = |stage: DumpStage| dumps.contains(&stage);

    // The mode feeds the lexer and sema only (XC-5): the parser sees its
    // keyword set through the tokens, and the checked program carries none.
    let tokens = lexer::Lexer::new(sources, mode)
        .with_options(options)
        .lex(path)?;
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
