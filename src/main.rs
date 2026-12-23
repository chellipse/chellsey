use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub mod ast;
pub mod backend;
pub mod checked;
pub mod diagnostic;
pub mod hir;
pub mod ir;
pub mod lexer;
pub mod sema;
pub mod types;

use diagnostic::{DiagOptions, SourceManager};
use lexer::{MacroOption, OptimizationLevel, PPOptions};
use types::LangMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum DumpStage {
    Tokens,
    Ast,
    Hir,
    Ir,
    // the IR after the `--passes`
    Opt,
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
    // Stack-only virtual-CFG codegen (bisect mode; the default is the
    // allocator via --regalloc).
    #[arg(long = "virtual-cfg", hide = true)]
    virtual_cfg: bool,
    // Linear-scan register allocation over the virtual CFG; this is the
    // default codegen, the flag is kept for symmetry with the bisect modes.
    #[arg(long = "regalloc", hide = true)]
    regalloc: bool,
    // Register-allocation stress mode (implies --regalloc): `restricted`
    // (2 GPRs, 1 XMM), `restricted3` (3 GPRs, 2 XMMs), `spill-all`, or
    // `shuffle:<seed>` for a permuted allocation order.
    #[arg(long = "regalloc-stress", hide = true)]
    regalloc_stress: Option<String>,
    // Comma-separated IR optimization passes, run in order (none by
    // default); a private flag until `-O` levels select them.
    #[arg(long = "passes", value_delimiter = ',', hide = true)]
    passes: Vec<ir::Pass>,
    // Language mode, spelled as gcc's `-std=` (gcc 15's default).
    #[arg(long = "std", value_name = "MODE", default_value = "gnu23")]
    // (repeated `-std` spellings are collapsed to the last by the scan,
    // as gcc's driver lets the last one win)
    std: LangMode,
    // Preprocess only: print the translation unit after phase 4 to stdout
    // (or `-o`), as gcc's `-E`.
    #[arg(short = 'E')]
    preprocess: bool,
    // `-include file`: process `file` before the main source, as gcc does.
    #[arg(long = "forced-include", value_name = "FILE")]
    include_file: Vec<PathBuf>,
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

// One item of the eventual `cc` link command, in command-line order: a
// positional input (by index into `Cli::input`) or link flags such as
// `-lm`. Keeping the order is what makes `-l` placement meaningful, as
// it is to every Unix linker.
enum LinkItem {
    Input(usize),
    Flag(Vec<std::ffi::OsString>),
}

struct DriverScan {
    // Arguments for clap, after gcc spellings it cannot declare have been
    // rewritten (`-std=c11`, `-isystemDIR`, `-include file`, ...) and the
    // accepted-and-ignored driver flags removed.
    args: Vec<std::ffi::OsString>,
    link_items: Vec<LinkItem>,
    // Per positional input, whether `-x c` was in force for it.
    forced_c: Vec<bool>,
    // Per positional input, whether `-x assembler` was in force.
    forced_asm: Vec<bool>,
    pthread: bool,
    gnu_inline: Option<bool>,
    optimization: OptimizationLevel,
    // `-fPIC`/`-fPIE` (gcc): `(is_pie, level)`, last spelling wins.
    pic: Option<(bool, u8)>,
    freestanding: bool,
    syntax_only: bool,
    verbose: bool,
    no_builtin: Option<bool>,
    common: bool,
    default_visibility: types::Visibility,
    diag: DiagOptions,
}

// gcc lets the last `-std` win; drop earlier spellings from the clap
// arguments (separate or `=`-joined) before pushing a new one.
fn remove_std_args(args: &mut Vec<std::ffi::OsString>) {
    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_str().unwrap_or("");
        if s == "--std" {
            args.remove(i);
            if i < args.len() {
                args.remove(i);
            }
        } else if s.starts_with("--std=") {
            args.remove(i);
        } else {
            i += 1;
        }
    }
}

fn has_object_magic(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 8];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    buf[..n.min(4)] == *b"\x7fELF" || buf[..n.min(8)] == *b"!<arch>\n"
}

// The gcc release the preprocessor claims (`__VERSION__` in
// `lexer::preprocess`); the driver flags below answer with it, as
// gcc's do, so configure-style probes (`$CC -v` grepped for "gcc",
// `$CC --version`, `-dumpversion`) recognise this driver.
const GCC_VERSION: &str = "16.2.0";
const TARGET_TRIPLE: &str = "x86_64-unknown-linux-gnu";

fn print_driver_version() {
    println!(
        "gcc (GCC) {GCC_VERSION}\n\
         Copyright (C) 2026 Free Software Foundation, Inc.\n\
         This is free software; see the source for copying conditions.  There is NO\n\
         warranty; not even for MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE."
    );
}

fn print_verbose_banner(argv0: &str) {
    eprint!(
        "Using built-in specs.\n\
         COLLECT_GCC={argv0}\n\
         Target: {TARGET_TRIPLE}\n\
         Thread model: posix\n\
         gcc version {GCC_VERSION} (GCC) \n"
    );
}

fn scan_error(message: String) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1);
}

// The `-f` spellings accepted and ignored: ones that only affect
// optimisation or diagnostics. (`-fPIC`/`-fPIE` are intercepted in the
// scan proper: they change the backend's code model.) Anything else (`-ffast-math`,
// `-fsanitize=...`, `-fopenmp`, ...) falls through to clap's
// "unexpected argument" error rather than being silently swallowed,
// because ignoring it could miscompile the program.
fn f_flag_ignored(rest: &str) -> bool {
    const EXACT: &[&str] = &[
        "strict-aliasing",
        "no-strict-aliasing",
        "wrapv",
        "no-wrapv",
        "ident",
        "no-ident",
        "visibility-inlines-hidden",
        "signed-char",
        "data-sections",
        "function-sections",
        "merge-all-constants",
        "omit-frame-pointer",
        "no-omit-frame-pointer",
        "optimize-sibling-calls",
        "no-optimize-sibling-calls",
        "semantic-interposition",
        "no-semantic-interposition",
        "cf-protection",
        "no-cf-protection",
        "stack-clash-protection",
        "no-stack-clash-protection",
        "record-gcc-switches",
        "lto",
        "no-lto",
        "rounding-math",
        "no-rounding-math",
        "canonical-system-headers",
        "no-canonical-system-headers",
        "test-coverage",
        "profile-arcs",
        "dollars-in-identifiers",
        "no-dollars-in-identifiers",
    ];
    const PREFIX: &[&str] = &[
        "stack-protector",
        "no-stack-protector",
        "debug-prefix-map=",
        "ffile-prefix-map=",
        "macro-prefix-map=",
        "profile-prefix-map=",
        "fdebug-prefix-map=",
        "builtin-",
        "no-builtin-",
        "lto-",
        "excess-precision=",
        "ipa-",
        "coverage",
        "profile-",
    ];
    EXACT.contains(&rest) || PREFIX.iter().any(|p| rest.starts_with(p))
}

// Driver flags accepted and ignored for now: debug info, warnings,
// and dependency-file generation (no `.d` files are written).
// `-Wl,...` never reaches here; it is a link flag. Optimisation levels
// are handled in the scan (see there), not here.
fn driver_flag_ignored(arg: &str) -> bool {
    if matches!(arg, "-pipe" | "-m64") {
        return true;
    }
    if matches!(arg, "-MD" | "-MMD" | "-MP" | "-MM") {
        return true;
    }
    if arg == "-g" {
        return true;
    }
    if let Some(rest) = arg.strip_prefix("-g") {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    }
    if arg.starts_with("-W") && arg.len() > 2 {
        return true;
    }
    if let Some(rest) = arg.strip_prefix("-f") {
        return !rest.is_empty() && f_flag_ignored(rest);
    }
    arg.starts_with("-march=") || arg.starts_with("-mtune=") || arg.starts_with("-mcpu=")
}

// Scan the raw command line the way gcc's driver does, so build systems
// can call chellsey as they call gcc: spellings clap cannot declare are
// rewritten, accepted-and-ignored flags dropped, and link flags pulled
// out in order (with the inputs they sit between) for the link step.
// Anything unrecognised is passed through for clap to reject.
fn scan_driver_args(argv: Vec<std::ffi::OsString>) -> DriverScan {
    let mut scan = DriverScan {
        args: Vec::new(),
        link_items: Vec::new(),
        forced_c: Vec::new(),
        forced_asm: Vec::new(),
        pthread: false,
        gnu_inline: None,
        optimization: OptimizationLevel::default(),
        pic: None,
        freestanding: false,
        syntax_only: false,
        verbose: false,
        no_builtin: None,
        common: false,
        default_visibility: types::Visibility::Default,
        diag: DiagOptions::default(),
    };
    let mut iter = argv.into_iter();
    if let Some(argv0) = iter.next() {
        scan.args.push(argv0);
    }
    let mut after_dashdash = false;
    let mut x_c = false;
    let mut x_asm = false;
    let mut positionals = 0usize;
    // `-O<level>`: the last one wins; any nonzero level (or bare `-O`,
    // gcc's `-O1`) selects the default pass pipeline at the end of the
    // scan unless `--passes` was given explicitly.
    while let Some(arg) = iter.next() {
        let text = arg.to_str().map(|s| s.to_owned());
        let s = text.as_deref().unwrap_or("");
        if after_dashdash || s == "-" || !s.starts_with('-') || s.len() <= 1 {
            scan.link_items.push(LinkItem::Input(positionals));
            scan.forced_c.push(x_c);
            scan.forced_asm.push(x_asm);
            positionals += 1;
            scan.args.push(arg);
            continue;
        }
        if s == "--" {
            after_dashdash = true;
            scan.args.push(arg);
            continue;
        }
        // Version queries answer and exit, as gcc's do, whatever else
        // follows them on the command line.
        if matches!(s, "--version" | "-version") {
            print_driver_version();
            std::process::exit(0);
        }
        if matches!(s, "-dumpversion" | "-dumpfullversion") {
            println!("{GCC_VERSION}");
            std::process::exit(0);
        }
        if s == "-dumpmachine" {
            println!("{TARGET_TRIPLE}");
            std::process::exit(0);
        }
        if s == "-v" {
            scan.verbose = true;
            continue;
        }
        // Link flags, kept in order for `cc`.
        if s == "-pthread" {
            scan.pthread = true;
            scan.link_items.push(LinkItem::Flag(vec![arg]));
            continue;
        }
        if matches!(
            s,
            "-shared"
                | "-static"
                | "-rdynamic"
                | "-pie"
                | "-no-pie"
                | "-s"
                | "-static-libgcc"
                | "-static-libstdc++"
        ) || s.starts_with("-Wl,")
        {
            scan.link_items.push(LinkItem::Flag(vec![arg]));
            continue;
        }
        if let Some(rest) = s.strip_prefix("-l").filter(|_| s.starts_with("-l")) {
            if rest.is_empty() {
                match iter.next() {
                    Some(lib) => scan.link_items.push(LinkItem::Flag(vec![arg, lib])),
                    None => scan_error("missing argument to `-l`".to_owned()),
                }
            } else {
                scan.link_items.push(LinkItem::Flag(vec![arg]));
            }
            continue;
        }
        if s.starts_with("-L") {
            if s.len() == 2 {
                match iter.next() {
                    Some(dir) => scan.link_items.push(LinkItem::Flag(vec![arg, dir])),
                    None => scan_error("missing argument to `-L`".to_owned()),
                }
            } else {
                scan.link_items.push(LinkItem::Flag(vec![arg]));
            }
            continue;
        }
        if let Some(rest) = s.strip_prefix("-Xlinker") {
            if rest.is_empty() {
                match iter.next() {
                    Some(next) => scan.link_items.push(LinkItem::Flag(vec![arg, next])),
                    None => scan_error("missing argument to `-Xlinker`".to_owned()),
                }
            } else {
                scan.link_items.push(LinkItem::Flag(vec![arg]));
            }
            continue;
        }
        // `-x language`: only C and assembler are supported, for the
        // inputs that follow (assembler inputs delegate to `cc`, as
        // linking does).
        if s == "-x" {
            match iter.next().and_then(|v| v.to_str().map(|v| v.to_owned())) {
                Some(lang) if matches!(lang.as_str(), "c" | "c-header") => {
                    x_c = true;
                    x_asm = false;
                }
                Some(lang) if lang == "assembler" => {
                    x_asm = true;
                    x_c = false;
                }
                Some(lang) if lang == "none" => {
                    x_c = false;
                    x_asm = false;
                }
                Some(lang) => scan_error(format!(
                    "unsupported language `{lang}` for `-x` (only `c` and `assembler` are supported)"
                )),
                None => scan_error("missing argument to `-x`".to_owned()),
            }
            continue;
        }
        if s.starts_with("-x") && s.len() > 2 {
            match &s[2..] {
                "c" | "c-header" => {
                    x_c = true;
                    x_asm = false;
                }
                "assembler" => {
                    x_asm = true;
                    x_c = false;
                }
                "none" => {
                    x_c = false;
                    x_asm = false;
                }
                lang => scan_error(format!(
                    "unsupported language `{lang}` for `-x` (only `c` and `assembler` are supported)"
                )),
            }
            continue;
        }
        // `-include file`, attached or detached.
        if s == "-include" {
            scan.args.push("--forced-include".into());
            if let Some(file) = iter.next() {
                scan.args.push(file);
            }
            continue;
        }
        if let Some(file) = s.strip_prefix("-include") {
            if !file.is_empty() {
                scan.args.push(format!("--forced-include={file}").into());
                continue;
            }
        }
        // Dependency-file flags: accepted, but no `.d` files are written.
        if matches!(s, "-MF" | "-MT" | "-MQ") {
            match iter.next() {
                Some(_) => {}
                None => scan_error(format!("missing argument to `{s}`")),
            }
            continue;
        }
        if (s.starts_with("-MF") || s.starts_with("-MT") || s.starts_with("-MQ")) && s.len() > 3 {
            continue;
        }
        if matches!(s, "-O" | "-Ofast")
            || (s.len() > 2
                && s.starts_with("-O")
                && s[2..]
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, 's' | 'g' | 'z')))
        {
            scan.optimization = match s {
                "-Os" | "-Oz" => OptimizationLevel::Size,
                "-O" => OptimizationLevel::Enabled,
                "-Ofast" => OptimizationLevel::Speed,
                _ if s[2..].chars().all(|c| c == '0') => OptimizationLevel::Disabled,
                _ if s[2..].parse::<u32>().is_ok_and(|level| level >= 2) => {
                    OptimizationLevel::Speed
                }
                _ => OptimizationLevel::Enabled,
            };
            continue;
        }
        match s {
            "-fgnu89-inline" | "-fno-gnu89-inline" => {
                scan.gnu_inline = Some(s == "-fgnu89-inline");
                continue;
            }
            "-w" => {
                scan.diag.inhibit_warnings = true;
                continue;
            }
            "-pedantic" | "-Wpedantic" => {
                scan.diag.pedantic = true;
                continue;
            }
            "-Wno-pedantic" => {
                scan.diag.pedantic = false;
                continue;
            }
            "-pedantic-errors" => {
                scan.diag.pedantic = true;
                scan.diag.pedantic_errors = true;
                continue;
            }
            "-Werror" => {
                scan.diag.warnings_as_errors = true;
                continue;
            }
            "-Wno-error" => {
                scan.diag.warnings_as_errors = false;
                continue;
            }
            "-fsyntax-only" => {
                scan.syntax_only = true;
                continue;
            }
            "-ffreestanding" | "-fno-hosted" => {
                scan.freestanding = true;
                continue;
            }
            "-fhosted" | "-fno-freestanding" => {
                scan.freestanding = false;
                continue;
            }
            "-fno-builtin" => {
                scan.no_builtin = Some(true);
                continue;
            }
            "-fbuiltin" => {
                scan.no_builtin = Some(false);
                continue;
            }
            "-fcommon" | "-fno-common" => {
                scan.common = s == "-fcommon";
                continue;
            }
            _ => {}
        }
        if let Some(val) = s.strip_prefix("-fvisibility=") {
            match types::Visibility::parse(val) {
                Some(v) => scan.default_visibility = v,
                None => scan_error(format!(
                    "unrecognized visibility value `{val}` \
                     (expected `default`, `hidden`, `internal`, or `protected`)"
                )),
            }
            continue;
        }
        match s {
            "-fPIC" => scan.pic = Some((false, 2)),
            "-fpic" => scan.pic = Some((false, 1)),
            "-fPIE" => scan.pic = Some((true, 2)),
            "-fpie" => scan.pic = Some((true, 1)),
            "-fno-pic" | "-fno-PIC" | "-fno-pie" | "-fno-PIE" => scan.pic = None,
            _ => {}
        }
        if matches!(
            s,
            "-fPIC"
                | "-fpic"
                | "-fPIE"
                | "-fpie"
                | "-fno-pic"
                | "-fno-PIC"
                | "-fno-pie"
                | "-fno-PIE"
        ) {
            continue;
        }
        if driver_flag_ignored(s) {
            continue;
        }
        // `--name value` spellings: pass the value through untouched.
        if matches!(
            s,
            "--std"
                | "--iquote"
                | "--isystem"
                | "--idirafter"
                | "--forced-include"
                | "--dump"
                | "--passes"
        ) {
            if s == "--std" {
                remove_std_args(&mut scan.args);
            }
            scan.args.push(arg);
            if let Some(value) = iter.next() {
                scan.args.push(value);
            }
            continue;
        }
        if s.starts_with("--std=") {
            remove_std_args(&mut scan.args);
            scan.args.push(arg);
            continue;
        }
        // gcc's single-dash long options, rewritten for clap.
        if s == "-dM" {
            scan.args.push("--dM".into());
            continue;
        }
        let mut handled = false;
        for name in ["std", "iquote", "isystem", "idirafter"] {
            let dashed = format!("-{name}");
            if s == dashed {
                if name == "std" {
                    remove_std_args(&mut scan.args);
                }
                scan.args.push(format!("--{name}").into());
                if let Some(value) = iter.next() {
                    scan.args.push(value);
                }
                handled = true;
                break;
            }
            if let Some(joined) = s.strip_prefix(&dashed) {
                if let Some(dir) = joined.strip_prefix('=') {
                    if name == "std" {
                        remove_std_args(&mut scan.args);
                    }
                    scan.args.push(format!("--{name}={dir}").into());
                    handled = true;
                    break;
                }
                if !joined.is_empty() {
                    if name == "std" {
                        remove_std_args(&mut scan.args);
                    }
                    scan.args.push(format!("--{name}={joined}").into());
                    handled = true;
                    break;
                }
            }
        }
        if handled {
            continue;
        }
        // Options clap declares, with a separate value: pass the value
        // through untouched so it is never mistaken for an input. Short
        // options are joined (`-I` + `dir` -> `-Idir`): gcc takes the
        // next argv literally even when it starts with `-`, but clap
        // would read a separate dash-led value as a new flag.
        if matches!(s, "-o" | "-I" | "-D" | "-U") {
            match iter.next() {
                Some(value) => {
                    let mut joined = arg;
                    joined.push(value);
                    scan.args.push(joined);
                }
                None => scan.args.push(arg),
            }
            continue;
        }
        if s == "--dump" {
            scan.args.push(arg);
            if let Some(value) = iter.next() {
                scan.args.push(value);
            }
            continue;
        }
        scan.args.push(arg);
    }
    let explicit_passes = scan.args.iter().any(|a| {
        let t = a.to_string_lossy();
        t == "--passes" || t.starts_with("--passes=")
    });
    if scan.optimization != OptimizationLevel::Disabled && !explicit_passes {
        scan.args.push("--passes=default".into());
    }
    scan
}

fn run() {
    let scan = scan_driver_args(std::env::args_os().collect());
    let DriverScan {
        args,
        link_items,
        forced_c,
        forced_asm,
        pthread,
        gnu_inline,
        optimization,
        pic,
        freestanding,
        syntax_only,
        verbose,
        no_builtin,
        common,
        default_visibility,
        diag,
    } = scan;
    let effective_no_builtin = no_builtin.unwrap_or(freestanding);
    let argv0 = args
        .first()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_default();
    if verbose {
        print_verbose_banner(&argv0);
    }
    let matches = Cli::command().get_matches_from(args);
    let mut cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    if verbose && cli.input.is_empty() {
        // `gcc -v` with no inputs prints the banner above and exits 0.
        return;
    }
    if let Some(enabled) = gnu_inline {
        if !enabled && cli.std.std == types::Std::C89 {
            scan_error("`-fno-gnu89-inline` requires C99 or later".into());
        }
        cli.std.gnu_inline = enabled;
    }
    let mut options = pp_options(&cli, &matches, optimization, pic, freestanding, diag);
    if pthread
        && !options.macros.iter().any(|m| match m {
            MacroOption::Define(d) => d == "_REENTRANT" || d.starts_with("_REENTRANT="),
            MacroOption::Undef(u) => u == "_REENTRANT",
        })
    {
        // gcc's `-pthread` defines `_REENTRANT` as well as linking pthread.
        options
            .macros
            .push(MacroOption::Define("_REENTRANT".to_owned()));
    }
    // `-x c` marks inputs the scan saw; if clap's positional list ever
    // disagrees with the scan's, fall back to extension-based detection.
    let scan_agrees = forced_c.len() == cli.input.len();
    let forced_c: Vec<bool> = if scan_agrees {
        forced_c
    } else {
        vec![false; cli.input.len()]
    };
    let forced_asm: Vec<bool> = if scan_agrees && forced_asm.len() == cli.input.len() {
        forced_asm
    } else {
        vec![false; cli.input.len()]
    };
    let link_items: Vec<LinkItem> = if scan_agrees {
        link_items
    } else {
        (0..cli.input.len()).map(LinkItem::Input).collect()
    };
    // Backwards compatibility with the test harnesses, which predate linking:
    // a single input with an `-o` object path compiles only.
    let object_output = cli.input.len() == 1
        && cli
            .output
            .as_ref()
            .is_some_and(|out| out.extension().is_some_and(|e| e == "o"));
    let link =
        !syntax_only && !cli.preprocess && !cli.dump_macros && !cli.compile_only && !object_output;
    // gcc silently ignores `-o` under `-fsyntax-only`, even with
    // several inputs; the -c/-E multiple-input error is skipped then
    if !link && !syntax_only && cli.output.is_some() && cli.input.len() > 1 {
        eprintln!("error: -o cannot be given with -c or -E and multiple input files");
        std::process::exit(1);
    }
    let sources = SourceManager::new();
    let objects = link.then(ObjectDir::new);
    // Each input's object-file path, by input index, for the link step.
    let mut object_paths: Vec<Option<PathBuf>> = vec![None; cli.input.len()];
    let mut stdin_files: Vec<PathBuf> = Vec::new();
    let mut failed = false;
    // Whether an object compiled here calls a libatomic runtime helper.
    let mut libatomic = false;
    if !link && !diag.inhibit_warnings {
        for item in &link_items {
            if let LinkItem::Flag(tokens) = item
                && tokens.first().is_some_and(|t| {
                    let t = t.to_string_lossy();
                    t.starts_with("-l") || t.starts_with("-L") || t.starts_with("-Wl,")
                })
            {
                eprintln!(
                    "warning: {}: linker input unused because linking not done",
                    tokens
                        .iter()
                        .map(|t| t.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
        }
    }
    for (i, path) in cli.input.iter().enumerate() {
        // Assembler inputs (`.s`/`.S`, or `-x assembler`) delegate to
        // the system assembler via `cc`, exactly as linking does:
        // chellsey has no assembler of its own, and gcc accepts these
        // inputs (zstd probes for asm support, then builds its .S).
        let is_asm_input = !cli.preprocess
            && !cli.dump_macros
            && (forced_asm[i]
                || (!forced_c[i] && path.extension().is_some_and(|e| e == "s" || e == "S")));
        if is_asm_input {
            let out = match (&objects, &cli.output) {
                (Some(dir), _) => dir.object(i, path),
                (None, Some(out)) => out.clone(),
                (None, None) => {
                    PathBuf::from(path.file_name().unwrap_or_default()).with_extension("o")
                }
            };
            object_paths[i] = Some(out.clone());
            // `.S` sources are preprocessed assembly, as gcc treats
            // them; `-x assembler` inputs are not.
            let preprocess = !forced_asm[i] && path.extension().is_some_and(|e| e == "S");
            if !assemble_object(path, &out, preprocess) {
                failed = true;
            }
            continue;
        }
        // Linker inputs by extension, and by content for versioned
        // library names (`libz.so.1.4`) whose final extension says
        // nothing: gcc passes unrecognized suffixes to the linker.
        let is_linker_input = !forced_c[i]
            && (path
                .extension()
                .is_some_and(|e| ["o", "a", "so"].map(OsStr::new).contains(&e))
                || has_object_magic(path));
        if is_linker_input {
            if !link && !diag.inhibit_warnings {
                eprintln!(
                    "warning: {}: linker input file unused because linking not done",
                    path.display()
                );
            }
            object_paths[i] = Some(path.clone());
            continue;
        }
        // `-` reads the source from stdin, materialised as a temporary
        // file the lexer can open (removed after the loop).
        let effective_path: PathBuf = if path == Path::new("-") {
            let mut text = Vec::new();
            {
                use std::io::Read as _;
                let mut stdin = std::io::stdin().lock();
                if let Err(e) = stdin.read_to_end(&mut text) {
                    eprintln!("error: cannot read standard input: {e}");
                    failed = true;
                    continue;
                }
            }
            let tmp =
                std::env::temp_dir().join(format!("chellsey-stdin-{}-{i}.c", std::process::id()));
            match std::fs::write(&tmp, &text) {
                Ok(()) => {
                    stdin_files.push(tmp.clone());
                    tmp
                }
                Err(e) => {
                    eprintln!("error: cannot create {}: {e}", tmp.display());
                    failed = true;
                    continue;
                }
            }
        } else {
            path.clone()
        };
        let path = &effective_path;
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
            .map(|()| Some(false))
        } else {
            let out = match (&objects, &cli.output) {
                (Some(dir), _) => dir.object(i, path),
                (None, Some(out)) => out.clone(),
                (None, None) => {
                    PathBuf::from(path.file_name().unwrap_or_default()).with_extension("o")
                }
            };
            object_paths[i] = Some(out.clone());
            compile(
                &sources,
                path,
                &out,
                cli.std,
                diag,
                default_visibility,
                effective_no_builtin,
                common,
                &options,
                &cli.dump,
                cli.virtual_cfg,
                cli.regalloc,
                cli.regalloc_stress.as_deref(),
                &cli.passes,
                syntax_only,
            )
        };
        match result {
            Ok(Some(uses)) => libatomic |= uses,
            Ok(None) => failed = true,
            Err(e) => {
                // A span-carrying error resolves against the source store;
                // anything else (e.g. a failed file open) has no source location.
                match e.downcast_ref::<diagnostic::Error>() {
                    Some(diag) => sources.report(diag),
                    None => eprintln!("error: {e:?}"),
                }
                failed = true;
            }
        }
    }
    for file in &stdin_files {
        let _ = std::fs::remove_file(file);
    }
    if link && !failed {
        let out = cli.output.unwrap_or_else(|| PathBuf::from("a.out"));
        let mut link_args: Vec<std::ffi::OsString> = Vec::new();
        for item in &link_items {
            match item {
                LinkItem::Input(index) => {
                    if let Some(object) = &object_paths[*index] {
                        link_args.push(object.clone().into());
                    }
                }
                LinkItem::Flag(tokens) => link_args.extend(tokens.iter().cloned()),
            }
        }
        // after every input, as a library goes; a missing libatomic is
        // the linker's ordinary error
        if libatomic {
            link_args.push("-latomic".into());
        }
        failed = !link_executable(&link_args, &out);
    }
    drop(objects);
    if failed {
        std::process::exit(1);
    }
}

fn pp_options(
    cli: &Cli,
    matches: &clap::ArgMatches,
    optimization: OptimizationLevel,
    pic: Option<(bool, u8)>,
    freestanding: bool,
    diag: DiagOptions,
) -> PPOptions {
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
        forced_includes: cli.include_file.clone(),
        optimization,
        pic,
        freestanding,
        diag,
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

// Assemble one `.s`/`.S` input with the system assembler (via `cc`),
// as gcc runs its own `as` subprocess; returns whether it succeeded.
fn assemble_object(input: &Path, out: &Path, preprocess: bool) -> bool {
    // `-x assembler[-with-cpp]` is required: without it `cc` reads an
    // extensionless input as a linker object and `-c` does nothing.
    let lang = if preprocess {
        "assembler-with-cpp"
    } else {
        "assembler"
    };
    let status = std::process::Command::new("cc")
        .arg("-x")
        .arg(lang)
        .arg("-c")
        .arg(input)
        .arg("-o")
        .arg(out)
        .status();
    match status {
        Ok(status) => status.success(),
        Err(e) => {
            eprintln!("error: cannot run the assembler `cc`: {e}");
            false
        }
    }
}

// Link with the system C compiler driver, as gcc links through its own.
// The driver reports its own errors; returns whether it succeeded.
fn link_executable(inputs: &[std::ffi::OsString], out: &Path) -> bool {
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

// Compile one translation unit to the object `out`: `None` when warnings
// promoted to errors stopped it, else whether the object calls libatomic.
#[allow(clippy::too_many_arguments)]
fn compile(
    sources: &SourceManager,
    path: &Path,
    out: &Path,
    mode: LangMode,
    diag: DiagOptions,
    default_visibility: types::Visibility,
    no_builtin: bool,
    common: bool,
    options: &PPOptions,
    dumps: &[DumpStage],
    virtual_cfg: bool,
    regalloc: bool,
    regalloc_stress: Option<&str>,
    passes: &[ir::Pass],
    syntax_only: bool,
) -> anyhow::Result<Option<bool>> {
    let dump = |stage: DumpStage| dumps.contains(&stage);

    // The mode feeds the lexer and sema only (XC-5): the parser sees its
    // keyword set through the tokens, and the checked program carries none.
    let tokens = lexer::Lexer::new(sources, mode)
        .with_options(options)
        .lex(path)?;
    if dump(DumpStage::Tokens) {
        println!("Tokens:\n{tokens:?}\n");
    }

    // the parser knows no mode: its pedantic warnings pass the gate
    // `Sema::warn_pedantic` applies here
    let mut warnings = Vec::new();
    let mut parser = ast::Parser::new(tokens);
    let parser_warnings = |parser: &mut ast::Parser| {
        let gate = diag.pedantic_enabled(mode.gnu);
        parser
            .take_warnings()
            .into_iter()
            .filter(move |w| !w.pedantic || gate)
    };
    let ast = match parser.parse() {
        Ok(ast) => {
            warnings.extend(parser_warnings(&mut parser));
            ast
        }
        Err(e) => {
            warnings.extend(parser_warnings(&mut parser));
            sources.flush_warnings(&mut warnings, diag);
            return Err(e.into());
        }
    };
    if dump(DumpStage::Ast) {
        println!("AST:\n{ast:?}\n");
    }

    // Sema consumes the syntactic AST and returns a checked program; HIR
    // generation accepts nothing else.
    let mut sema = sema::Sema::new(mode)
        .with_diag(diag)
        .with_optimization(options.optimization != OptimizationLevel::Disabled)
        .with_default_visibility(default_visibility)
        .with_no_builtin(no_builtin)
        .with_common(common);
    let checked = match sema.analyze(ast) {
        Ok(checked) => {
            warnings.extend(sema.take_warnings());
            checked
        }
        Err(e) => {
            warnings.extend(sema.take_warnings());
            sources.flush_warnings(&mut warnings, diag);
            return Err(e.into());
        }
    };
    // Keys of the warnings about to be emitted, so the IR-level
    // stringop-overflow warnings below do not duplicate a sema one
    // for the same call.
    let emitted_warnings: Vec<(usize, usize, usize, String)> = warnings
        .iter()
        .map(|w| (w.span.src, w.span.start, w.span.end, w.message.clone()))
        .collect();
    if sources.flush_warnings(&mut warnings, diag) {
        return Ok(None);
    }
    let deferred_call_diagnostics = sema.take_deferred_call_diagnostics();

    // The frontend's terminal form: fully desugared and explicit (hir_design.org).
    let hir = hir::build(checked);
    let libatomic = hir.needs_libatomic();
    if dump(DumpStage::Hir) {
        println!("HIR:\n{hir}\n");
    }

    // Malformed HIR/IR is a compiler bug, not a user error — surface it loudly.
    hir::verify(&hir).map_err(|e| anyhow::anyhow!("internal compiler error: invalid HIR: {e}"))?;

    let mut ir = ir::lower(hir);
    if dump(DumpStage::Ir) {
        println!("IR:\n{ir}\n");
    }

    ir::verify(&ir).map_err(|e| anyhow::anyhow!("internal compiler error: invalid IR: {e}"))?;

    // `always_inline` is honoured at every level, -O0 included: when the
    // requested pipeline has no inliner (`--passes=default`/`-O1+` bring
    // one, and it honours the attribute itself), run the always-only
    // inliner first. It also removes unused static inline functions.
    let has_inliner = passes
        .iter()
        .any(|p| matches!(p, ir::Pass::Inline | ir::Pass::Default));
    if !has_inliner && ir::inline_always(&mut ir) {
        ir::verify(&ir).map_err(|e| {
            anyhow::anyhow!("internal compiler error: invalid IR after always_inline: {e}")
        })?;
    }
    // No pass runs unless asked for; each one's output verifies (after
    // every pass in debug builds, here once more in all builds).
    if !passes.is_empty() {
        ir::optimize(&mut ir, passes)
            .map_err(|e| anyhow::anyhow!("internal compiler error: {e}"))?;
        ir::verify(&ir).map_err(|e| {
            anyhow::anyhow!("internal compiler error: invalid IR after the passes: {e}")
        })?;
    }
    // An inline-only definition provides no external definition
    // (6.7.4p7): any body the inliner did not consume (or drop) goes
    // here, unemitted, and remaining uses refer to the external symbol.
    // The scan is over declarations only, and copies nothing.
    if ir
        .decls
        .iter()
        .any(|(_, d)| d.inline == types::InlineKind::InlineOnly)
    {
        ir.funcs
            .retain(|f| ir.decls[f.id].inline != types::InlineKind::InlineOnly);
    }
    for inst in ir
        .funcs
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| &b.insts)
    {
        if matches!(
            inst.kind,
            ir::InstKind::Call { forward_varargs: true, .. }
                | ir::InstKind::Inline { op: types::InlineOp::VaArgPackLen(_), .. }
        ) {
            return Err(inst
                .span
                .clone()
                .into_error(anyhow::anyhow!("variadic argument pack requires inlining"))
                .into());
        }
    }
    ir::resolve_object_sizes(&mut ir);
    // Fold checked string calls whose length and destination size
    // resolved to constants (and warn on known overflows), as gcc
    // does after inlining fortified wrappers at -O2.
    let mut chk_warnings =
        ir::fold_checked_calls(&mut ir, options.optimization != OptimizationLevel::Disabled);
    chk_warnings.retain(|w| {
        !emitted_warnings.iter().any(|(src, start, end, message)| {
            *src == w.span.src
                && *start == w.span.start
                && *end == w.span.end
                && *message == w.message
        })
    });
    if sources.flush_warnings(&mut chk_warnings, diag) {
        return Ok(None);
    }
    if !deferred_call_diagnostics.is_empty() {
        let mut inline_warnings = Vec::new();
        let call_diagnostic = |inst: &ir::Inst| match &inst.kind {
            ir::InstKind::Call {
                callee: ir::Callee::Direct(id, _) | ir::Callee::Symbol(id, _),
                ..
            } => deferred_call_diagnostics
                .get(&inst.span)?
                .get(&ir.decls[*id].name),
            _ => None,
        };
        for func in &mut ir.funcs {
            if func
                .blocks
                .iter()
                .flat_map(|b| &b.insts)
                .any(|inst| call_diagnostic(inst).is_some())
            {
                ir::sccp(func);
                for inst in func.blocks.iter().flat_map(|b| &b.insts) {
                    match call_diagnostic(inst) {
                        Some(sema::CallDiagnostic::Error(message)) => {
                            return Err(inst
                                .span
                                .clone()
                                .into_error(anyhow::anyhow!("{message}"))
                                .into());
                        }
                        Some(sema::CallDiagnostic::Warning(message)) => {
                            inline_warnings.push(diagnostic::Warning {
                                span: inst.span.clone(),
                                message: message.clone(),
                                pedantic: false,
                                always: false,
                            })
                        }
                        None => {}
                    }
                }
            }
        }
        if sources.flush_warnings(&mut inline_warnings, diag) {
            return Ok(None);
        }
    }
    if cfg!(debug_assertions) {
        ir::verify(&ir).map_err(|e| {
            anyhow::anyhow!("internal compiler error resolving inline builtins: {e}")
        })?;
    }
    if dump(DumpStage::Opt) {
        println!("OPT:\n{ir}\n");
    }
    // `-fsyntax-only`: the front end (through IR optimization and the
    // deferred call diagnostics) is the whole job; no code generation
    // and no object file, as gcc behaves.
    if syntax_only {
        return Ok(Some(false));
    }

    let scan_opts = match regalloc_stress {
        None => backend::regalloc::ScanOpts::default_pools(),
        Some("restricted") => backend::regalloc::ScanOpts::restricted(),
        Some("restricted3") => backend::regalloc::ScanOpts::restricted3(),
        Some("spill-all") => backend::regalloc::ScanOpts::spill_all(),
        Some(s) if s.starts_with("shuffle:") => backend::regalloc::ScanOpts {
            shuffle_seed: Some(
                s["shuffle:".len()..]
                    .parse()
                    .map_err(|_| anyhow::anyhow!("invalid regalloc stress seed `{s}`"))?,
            ),
            ..backend::regalloc::ScanOpts::default_pools()
        },
        Some(other) => {
            return Err(anyhow::anyhow!("unknown regalloc stress mode `{other}`"));
        }
    };
    // Default codegen is the allocator (the approved -O0 meaning:
    // allocator on, passes off, source locals still in memory).
    // --virtual-cfg keeps the stack-only virtual path as a bisect mode.
    let mut mode = if regalloc || regalloc_stress.is_some() {
        backend::select::CodegenMode::regalloc(scan_opts)
    } else if virtual_cfg {
        backend::select::CodegenMode::virtual_cfg()
    } else {
        backend::select::CodegenMode::regalloc(scan_opts)
    };
    mode.pic = options.pic.is_some();
    let mut machine = backend::select::select_program_owned(ir, &backend::SysV64, &mode)?;
    let speed = options.optimization == OptimizationLevel::Speed;
    for func in &mut machine.funcs {
        use types::FunctionTemperature::{Cold, Hot};
        let emission = &mut func.emission;
        if (speed || options.optimization == OptimizationLevel::Size)
            && let Some(temperature) = emission.temperature
        {
            let section = match temperature {
                Cold => ".text.unlikely",
                Hot => ".text.hot",
            };
            emission.section.get_or_insert_with(|| {
                if emission.retain {
                    format!("{section}.{}", func.name)
                } else {
                    section.into()
                }
            });
            if temperature == Cold {
                emission.function_align.get_or_insert(1);
            }
        }
        if !speed && (emission.section.is_some() || emission.retain) {
            emission.function_align.get_or_insert(1);
        }
    }
    if dump(DumpStage::Asm) {
        println!("ASM:\n{}\n", backend::render_asm(&machine));
    }

    let encoded = backend::encode(machine);
    let file = std::fs::File::create(out)?;
    backend::write_object(&encoded, file)?;

    Ok(Some(libatomic))
}
