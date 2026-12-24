//! The gcc-style driver: compile-and-link, `-c`, the harnesses' `-o x.o`
//! object mode, `-D`/`-U` order, and the include search options.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Scratch {
    fn new(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "{}-driver-{name}-{}-{nonce}",
            env!("CARGO_PKG_NAME"),
            std::process::id()
        )));
        fs::create_dir(&scratch.0).unwrap();
        scratch
    }

    fn write(&self, name: &str, text: &str) -> &Self {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        self
    }
}

#[test]
fn dumps_volatile_automatic_objects() {
    let scratch = Scratch::new("volatile-slots");
    scratch.write(
        "slots.c",
        r#"
typedef volatile int V;
typedef int Grid[2][2];
struct S { int x; };

int f(volatile int p, volatile int *q, int *volatile r, int a[volatile 1]) {
    volatile int b = 1;
    int volatile c = 2;
    V d = 3;
    volatile Grid grid = {{4}};
    volatile struct S record = {5};
    static volatile int global = 6;
    return p + *q + *r + a[0] + b + c + d + grid[0][0] + record.x + global;
}
"#,
    );
    let out = chellsey(
        &scratch.0,
        &["-std=gnu23", "--dump=hir,ir", "-c", "slots.c"],
    );
    let dump = String::from_utf8(out.stdout).unwrap();
    let (hir, ir) = dump.split_once("\nIR:\n").unwrap();

    assert!(
        hir.contains("fn @f($0: volatile signed i32, $1: ptr, $2: volatile ptr, $3: volatile ptr)")
    );
    for stage in [hir, ir] {
        for slot in 4..=6 {
            assert!(stage.contains(&format!("${slot}: volatile i32")), "{stage}");
        }
        for slot in 7..=8 {
            assert!(stage.contains(&format!("${slot}: volatile agg")), "{stage}");
        }
        assert!(!stage.contains("$9:"), "{stage}");
    }
    for expected in [
        "$0: volatile i32",
        "$1: ptr",
        "$2: volatile ptr",
        "$3: volatile ptr",
    ] {
        assert!(ir.contains(expected), "{ir}");
    }
}

// mem2reg promotes plain locals and parameters but never a volatile object:
// every read and write of `p` and `v` survives in the optimized IR.
#[test]
fn mem2reg_keeps_every_volatile_access() {
    let scratch = Scratch::new("mem2reg-volatile");
    scratch.write(
        "vol.c",
        r#"
int f(volatile int p, int q) {
    volatile int v = 1;
    int x = q;
    x += p;
    x += p;
    v = x;
    return v + v + x;
}
"#,
    );
    let out = chellsey(
        &scratch.0,
        &["--passes=mem2reg", "--dump=opt", "-c", "vol.c"],
    );
    let dump = String::from_utf8(out.stdout).unwrap();
    let count = |needle: &str| dump.matches(needle).count();
    assert_eq!(count("= load sext i32 $0"), 2, "{dump}");
    assert_eq!(count(", $2\n"), 2, "{dump}");
    assert_eq!(count("= load sext i32 $2"), 2, "{dump}");
    // `q` is read once, through its entry load; `x` left the slot table
    assert_eq!(count("= load sext i32 $1"), 1, "{dump}");
    assert!(!dump.contains("$3"), "{dump}");
}

// `-O0` (and no `-O`) runs no passes; every other level runs the
// default pipeline; an explicit `--passes=` wins over `-O` in either
// order, and among `-O` flags the last wins. Promotion of `x` (slot $3)
// by mem2reg is the observable.
#[test]
fn optimization_levels_select_the_default_passes() {
    let scratch = Scratch::new("opt-levels");
    scratch.write(
        "opt.c",
        r#"
int f(volatile int p, int q) {
    volatile int v = 1;
    int x = q;
    x += p;
    x += p;
    v = x;
    return v + v + x;
}
"#,
    );
    let promoted = |args: &[&str]| {
        let out = chellsey(
            &scratch.0,
            &args
                .iter()
                .copied()
                .chain(["--dump=opt", "-c", "opt.c"])
                .collect::<Vec<_>>(),
        );
        let dump = String::from_utf8(out.stdout).unwrap();
        !dump.contains("$3")
    };
    assert!(!promoted(&[]), "no -O: no passes");
    assert!(!promoted(&["-O0"]), "-O0: no passes");
    for flag in ["-O", "-O1", "-O2", "-O3", "-Os", "-Og", "-Oz"] {
        assert!(promoted(&[flag]), "{flag}: default passes");
    }
    assert!(
        !promoted(&["-O2", "--passes=dce"]),
        "explicit --passes wins"
    );
    assert!(
        !promoted(&["--passes=dce", "-O2"]),
        "explicit --passes wins in any order"
    );
    assert!(!promoted(&["-O2", "-O0"]), "last -O wins");
    assert!(promoted(&["-O0", "-O2"]), "last -O wins");
}

#[test]
fn optimization_levels_select_predefined_macros() {
    let scratch = Scratch::new("opt-macros");
    scratch.write("empty.c", "");
    let disabled = ["#define __NO_INLINE__ 1"];
    let optimize = ["#define __OPTIMIZE__ 1"];
    let size = ["#define __OPTIMIZE_SIZE__ 1", "#define __OPTIMIZE__ 1"];
    for (flags, expected) in [
        (&[][..], &disabled[..]),
        (&["-O0"][..], &disabled[..]),
        (&["-O00"][..], &disabled[..]),
        (&["-O"][..], &optimize[..]),
        (&["-O1"][..], &optimize[..]),
        (&["-O2"][..], &optimize[..]),
        (&["-O3"][..], &optimize[..]),
        (&["-O4"][..], &optimize[..]),
        (&["-Og"][..], &optimize[..]),
        (&["-Os"][..], &size[..]),
        (&["-Oz"][..], &size[..]),
        (&["-Os", "-O2"][..], &optimize[..]),
        (&["-Oz", "-O0"][..], &disabled[..]),
        (&["-O0", "-Os"][..], &size[..]),
        (&["-U__NO_INLINE__"][..], &[][..]),
        (&["-U__OPTIMIZE_SIZE__", "-Os"][..], &optimize[..]),
        (&["-U__OPTIMIZE__", "-O2"][..], &[][..]),
    ] {
        let mut args = vec!["-dM", "-E", "empty.c"];
        args.extend_from_slice(flags);
        let dump = String::from_utf8(chellsey(&scratch.0, &args).stdout).unwrap();
        let mut macros: Vec<_> = dump
            .lines()
            .filter(|line| {
                matches!(
                    line.split_whitespace().nth(1),
                    Some("__NO_INLINE__" | "__OPTIMIZE__" | "__OPTIMIZE_SIZE__")
                )
            })
            .collect();
        macros.sort_unstable();
        assert_eq!(macros, expected, "{flags:?}");
    }
}

#[test]
fn dumps_returns_twice_for_attributes_and_resolved_symbols() {
    let scratch = Scratch::new("returns-twice");
    scratch.write(
        "effects.c",
        r#"
int explicit(void);
int explicit(void) __attribute__((__returns_twice__));
int alias(void) __asm__("___qsetjmp");
int setjmp(void) __asm__("ordinary");
int __sigsetjmp(void);
int savectx(void);
int vfork(void);
int getcontext(void);
static int __attribute__((returns_twice)) definition(void) { return 1; }
int f(void) { return explicit() + alias() + setjmp() + definition(); }
"#,
    );
    let out = chellsey(
        &scratch.0,
        &["-std=gnu23", "--dump=hir,ir", "-c", "effects.c"],
    );
    let dump = String::from_utf8(out.stdout).unwrap();
    let (hir, ir) = dump.split_once("\nIR:\n").unwrap();
    for stage in [hir, ir] {
        for name in [
            "explicit",
            "___qsetjmp",
            "__sigsetjmp",
            "savectx",
            "vfork",
            "getcontext",
        ] {
            assert!(
                stage.contains(&format!("returns_twice decl @{name}(")),
                "{stage}"
            );
        }
        assert!(stage.contains("returns_twice fn @definition("), "{stage}");
        assert!(stage.contains("decl @ordinary("), "{stage}");
        assert!(!stage.contains("returns_twice decl @ordinary("), "{stage}");
    }
}

#[test]
fn version_and_verbose_flags_like_gcc() {
    let s = Scratch::new("version");
    // Configure scripts probe the compiler this way (zlib's greps
    // `$CC -v` for "gcc" to decide on `-fPIC`); a driver that rejects
    // the flags gets misdetected as a non-gcc compiler.
    for flag in ["--version", "-version"] {
        let out = chellsey(&s.0, &[flag]);
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.starts_with("gcc (GCC) 16.2.0\n"), "{flag}: {stdout}");
    }
    for flag in ["-dumpversion", "-dumpfullversion"] {
        let out = chellsey(&s.0, &[flag]);
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "16.2.0\n", "{flag}");
    }
    let out = chellsey(&s.0, &["-dumpmachine"]);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "x86_64-unknown-linux-gnu\n"
    );
    // `-v` alone prints the banner to stderr and exits 0...
    let out = chellsey(&s.0, &["-v"]);
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("gcc version 16.2.0"), "{stderr}");
    // ...and with an input it still compiles, banner first.
    s.write("main.c", "int main(void) { return 42; }\n");
    let out = chellsey(&s.0, &["-v", "-c", "main.c"]);
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("gcc version 16.2.0"), "{stderr}");
    assert!(s.0.join("main.o").exists());
}

#[test]
fn dollars_in_identifiers_flag_accepted() {
    // gcc's `-fdollars-in-identifiers` (tcc's tests2/76): `$` is
    // already an identifier character here, but the flag itself must
    // not be an unknown-argument error.
    let s = Scratch::new("dollarsflag");
    s.write("main.c", "int main(void) { int a$b = 42; return a$b; }\n");
    chellsey(
        &s.0,
        &["-fdollars-in-identifiers", "-c", "main.c", "-o", "main.o"],
    );
    assert!(s.0.join("main.o").exists());
}

#[test]
fn short_option_values_may_start_with_dash() {
    // gcc takes the argv after `-I`/`-o`/`-D`/`-U` literally, even when
    // it starts with `-` (the zstd educational-decoder Makefile passes
    // `-I -I/common` when its directory variables are empty). Clap
    // would read a separate dash-led value as a new flag, so the scan
    // joins short-option values before handing them over.
    let s = Scratch::new("dashval");
    s.write("main.c", "int main(void) { return 0; }\n");
    chellsey(
        &s.0,
        &["-I", "-nonexistent", "-c", "main.c", "-o", "main.o"],
    );
    assert!(s.0.join("main.o").exists());
    chellsey(&s.0, &["-c", "main.c", "-o", "-dash.o"]);
    assert!(s.0.join("-dash.o").exists());
}

#[test]
fn assembler_inputs_delegate_like_gcc() {
    // `.s`/`.S` inputs and `-x assembler` go to the system assembler,
    // as gcc runs its own `as` (zstd probes for asm support, then
    // builds huf_decompress_amd64.S through the compiler driver).
    let s = Scratch::new("asm-input");
    s.write(
        "main.c",
        "int get42(void);\nint main(void) { return get42(); }\n",
    );
    let asm = ".text\n.globl get42\n.globl _get42\nget42:\n_get42:\n    mov $VAL, %eax\n    ret\n";
    for (file, value, extra) in [
        ("code.s", "42", &[][..]),
        ("code.S", "42", &[][..]),
        ("code", "42", &["-x", "assembler"][..]),
    ] {
        s.write(file, &asm.replace("VAL", value));
        let obj = format!("{file}.o");
        let mut args: Vec<&str> = extra.to_vec();
        args.extend(["-c", file, "-o", &obj]);
        chellsey(&s.0, &args);
        assert!(is_relocatable_object(&s.0.join(&obj)), "{file}");
        chellsey(&s.0, &["main.c", &obj, "-o", "prog"]);
        assert_eq!(exit_code(&s.0.join("prog")), 42, "{file}");
    }
    // `.S` is preprocessed (#define reaches the assembler via cc).
    s.write(
        "pp.S",
        "#define VAL 43\n.globl get42\nget42:\n    mov $VAL, %eax\n    ret\n",
    );
    chellsey(&s.0, &["-c", "pp.S", "-o", "pp.o"]);
    chellsey(&s.0, &["main.c", "pp.o", "-o", "prog"]);
    assert_eq!(exit_code(&s.0.join("prog")), 43);
}

// Run the compiler in `dir`, asserting success.
fn chellsey(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("execute compiler");
    assert!(
        output.status.success(),
        "chellsey {args:?}: {}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn exit_code(program: &Path) -> i32 {
    let status = Command::new(program)
        .status()
        .expect("run the linked program");
    status.code().expect("exited normally")
}

fn is_relocatable_object(path: &Path) -> bool {
    let bytes = fs::read(path).unwrap();
    // ELF magic, then e_type (offset 16) ET_REL
    bytes.starts_with(b"\x7fELF") && bytes[16] == 1
}

#[test]
fn compiles_and_links_like_gcc() {
    let s = Scratch::new("link");
    s.write(
        "main.c",
        "int helper(int);\nint main(void) { return helper(MAGIC); }\n",
    )
    .write("helper.c", "int helper(int x) { return x + 1; }\n");

    // no `-c`: link every input into `a.out`, or the `-o` path
    chellsey(&s.0, &["main.c", "helper.c", "-DMAGIC=41"]);
    assert_eq!(exit_code(&s.0.join("a.out")), 42);
    chellsey(&s.0, &["-DMAGIC=1", "main.c", "helper.c", "-o", "prog"]);
    assert_eq!(exit_code(&s.0.join("prog")), 2);

    // `-c` writes `<stem>.o` in the cwd; objects pass on to the linker
    fs::create_dir(s.0.join("out")).unwrap();
    chellsey(&s.0.join("out"), &["-c", "../helper.c"]);
    assert!(is_relocatable_object(&s.0.join("out/helper.o")));
    chellsey(
        &s.0,
        &["main.c", "out/helper.o", "-DMAGIC=5", "-o", "prog2"],
    );
    assert_eq!(exit_code(&s.0.join("prog2")), 6);

    // the test harnesses' form: one input and an `-o` object path compile only
    chellsey(&s.0, &["main.c", "-DMAGIC=0", "-o", "legacy.o"]);
    assert!(is_relocatable_object(&s.0.join("legacy.o")));
}

#[test]
fn define_and_undef_apply_in_order() {
    let s = Scratch::new("defines");
    s.write(
        "m.c",
        "#ifdef U\n#error U is undefined last\n#endif\nint main(void) { return A + B + F(C); }\n",
    );
    chellsey(
        &s.0,
        &[
            "-DA",
            "-D",
            "B=2",
            "-UB",
            "-DB=30",
            "-DF(x)=(x*2)",
            "-DC=5",
            "-DU",
            "-U",
            "U",
            "m.c",
        ],
    );
    assert_eq!(exit_code(&s.0.join("a.out")), 1 + 30 + 10);
}

#[test]
fn include_search_order_matches_gcc() {
    let s = Scratch::new("search");
    for (dir, value) in [("q", 1), ("i", 2), ("s", 3), ("a", 4)] {
        s.write(&format!("{dir}/w.h"), &format!("#define WHO {value}\n"));
    }
    s.write("i/n.h", "#include_next <n.h>\n#define N1 10\n")
        .write("s/n.h", "#define N2 20\n")
        .write(
            "m.c",
            "#include \"w.h\"\nint q = WHO;\n#undef WHO\n#include <w.h>\nint b = WHO;\n\
             #include <n.h>\nint n = N1 + N2;\n",
        );
    let preprocess = |args: &[&str]| {
        let mut all = vec!["-E", "-P", "m.c"];
        all.extend_from_slice(args);
        let out = chellsey(&s.0, &all);
        String::from_utf8(out.stdout)
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let all_dirs = ["-iquote", "q", "-Ii", "-isystem", "s", "-idirafter", "a"];
    assert_eq!(
        preprocess(&all_dirs),
        "int q = 1; int b = 2; int n = 10 + 20;"
    );
    let joined = ["-isystems", "-idirafter", "a", "-I", "i", "-iquoteq"];
    assert_eq!(
        preprocess(&joined),
        "int q = 1; int b = 2; int n = 10 + 20;"
    );
    // `-iquote` directories serve only quoted names
    let quote_only = ["-iquote", "a", "-I", "i", "-I", "s"];
    assert_eq!(
        preprocess(&quote_only),
        "int q = 4; int b = 2; int n = 10 + 20;"
    );
}

// An invented static-local symbol (`counter.0`, ...) must skip names a
// user asm label already claimed, in either declaration order; gcc's
// assembler rejects this program, so it cannot live among the
// differential C tests.
#[test]
fn invented_static_symbols_skip_asm_labels() {
    for (name, text) in [
        (
            "before",
            "int claimed __asm__(\"counter.0\") = 4;\n\
             int f(void) { static int counter = 10; return counter++; }\n\
             int main(void) { return claimed == 4 && f() == 10 && f() == 11 ? 0 : 1; }\n",
        ),
        (
            "after",
            "int f(void) { static int counter = 10; return counter++; }\n\
             int claimed __asm__(\"counter.0\") = 4;\n\
             int main(void) { return claimed == 4 && f() == 10 && f() == 11 ? 0 : 1; }\n",
        ),
    ] {
        let s = Scratch::new(name);
        s.write("m.c", text);
        chellsey(&s.0, &["m.c", "-o", "prog"]);
        assert_eq!(exit_code(&s.0.join("prog")), 0, "case {name}");
    }
}

// The same asm label on two different entities is a clean diagnostic,
// never an internal compiler error.
#[test]
fn duplicate_asm_label_is_a_clean_error() {
    for (name, text) in [
        (
            "local_after_global",
            "int plain __asm__(\"shared\") = 1;\n\
             int f(void) { static int local __asm__(\"shared\") = 2; return local; }\n\
             int main(void) { return f() + plain; }\n",
        ),
        (
            "global_after_local",
            "int f(void) { static int local __asm__(\"shared\") = 2; return local; }\n\
             int plain __asm__(\"shared\") = 1;\n\
             int main(void) { return f() + plain; }\n",
        ),
    ] {
        let s = Scratch::new(name);
        s.write("m.c", text);
        let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["m.c", "-o", "case.o"])
            .output()
            .expect("execute compiler");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "case {name} was accepted");
        assert!(
            stderr.contains("conflicts with an earlier declaration"),
            "case {name}: {stderr}"
        );
        assert!(!stderr.contains("internal"), "case {name}: {stderr}");
    }
}

// An empty GNU asm label is a clean span-carrying diagnostic for both
// variables and functions at file and block scope, never an IR verifier ICE.
#[test]
fn empty_asm_label_is_a_clean_error() {
    for (name, text) in [
        ("file_var", "int f __asm__(\"\");\n"),
        ("file_func", "extern int f(void) __asm__(\"\");\n"),
        (
            "block_static_var",
            "int main(void) { static int x __asm__(\"\"); return x; }\n",
        ),
        (
            "block_extern_var",
            "int main(void) { extern int x __asm__(\"\"); return x; }\n",
        ),
        (
            "block_func",
            "int main(void) { extern int f(void) __asm__(\"\"); return f(); }\n",
        ),
        ("concat_empty", "int f __asm__(\"\" \"\");\n"),
    ] {
        let s = Scratch::new(name);
        s.write("m.c", text);
        let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["m.c", "-o", "case.o"])
            .output()
            .expect("execute compiler");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(1),
            "case {name} status={:?}: {stderr}",
            output.status
        );
        assert!(
            stderr.contains("asm label cannot be empty"),
            "case {name}: {stderr}"
        );
        assert!(
            stderr.contains("m.c:1:"),
            "case {name} missing span: {stderr}"
        );
        assert!(!stderr.contains("internal"), "case {name}: {stderr}");
    }
}

// gcc rejects non-constant builtin depths and prefetch hints only when it
// expands them (`-c`), so `-fsyntax-only` cross-checks can't cover them.
#[test]
fn non_constant_builtin_arguments_are_clean_errors() {
    for (name, text) in [
        (
            "prefetch_rw",
            "void f(int *p, int n) { __builtin_prefetch(p, n); }\n",
        ),
        (
            "frame_address",
            "void *f(int n) { return __builtin_frame_address(n); }\n",
        ),
        (
            "return_address",
            "void *f(int n) { return __builtin_return_address(n); }\n",
        ),
    ] {
        let s = Scratch::new(name);
        s.write("m.c", text);
        let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["m.c", "-c", "-o", "case.o"])
            .output()
            .expect("execute compiler");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "case {name}: {stderr}");
        assert!(
            stderr.contains("must be an integer constant"),
            "case {name}: {stderr}"
        );
        assert!(!stderr.contains("internal"), "case {name}: {stderr}");
    }
}

#[test]
fn multi_tu_extern_thread_local_works_across_threads() {
    let s = Scratch::new("tls-multi-tu");
    s.write(
        "defs.c",
        r#"
_Thread_local int ext_init = 42;
_Thread_local long ext_zero;

int *addr_from_defs(void) {
    return &ext_init;
}
"#,
    )
    .write(
        "main.c",
        r#"
#include <threads.h>

extern _Thread_local int ext_init;
extern _Thread_local long ext_zero;
int *addr_from_defs(void);

struct Res {
    int ok;
    void *addr;
};

static int worker(void *arg) {
    struct Res *r = (struct Res *)arg;
    int ok = (ext_init == 42 && ext_zero == 0 && &ext_init == addr_from_defs());
    ext_init += 7;
    ext_zero = 123;
    r->ok = ok && ext_init == 49 && ext_zero == 123;
    r->addr = (void *)&ext_init;
    return 0;
}

int main(void) {
    ext_init = 99;
    ext_zero = 88;
    thrd_t t1, t2;
    struct Res r1 = {0, 0}, r2 = {0, 0};
    if (thrd_create(&t1, worker, &r1) != thrd_success) return 1;
    if (thrd_create(&t2, worker, &r2) != thrd_success) return 2;
    if (thrd_join(t1, 0) != thrd_success) return 3;
    if (thrd_join(t2, 0) != thrd_success) return 4;
    if (!r1.ok || !r2.ok) return 5;
    if (r1.addr == r2.addr || r1.addr == (void *)&ext_init || r2.addr == (void *)&ext_init)
        return 6;
    if (ext_init != 99 || ext_zero != 88 || &ext_init != addr_from_defs()) return 7;
    return 0;
}
"#,
    );

    chellsey(&s.0, &["--std", "c17", "defs.c", "main.c", "-o", "tls_mt"]);
    assert_eq!(exit_code(&s.0.join("tls_mt")), 0);
}

// The flags a real build system passes: `-std=` in gcc's spelling,
// optimisation/debug/warning flags (accepted and ignored), dependency
// flags (accepted; no `.d` files are written), and `-lm` at the link.
#[test]
fn gcc_style_build_flags() {
    let s = Scratch::new("gccflags");
    s.write(
        "main.c",
        "#include <math.h>\nint helper(int);\nint main(void) { return helper(41) == 42 && (int)sqrt(16.0) == 4 ? 0 : 1; }\n",
    )
    .write("helper.c", "int helper(int x) { return x + 1; }\n");
    chellsey(
        &s.0,
        &[
            "-std=c17",
            "-O2",
            "-g3",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-Wno-unused-parameter",
            "-w",
            "-pedantic",
            "-fno-strict-aliasing",
            "-fwrapv",
            "-fPIC",
            "-pipe",
            "-MD",
            "-MF",
            "main.d",
            "-MT",
            "main.o",
            "-m64",
            "-march=x86-64",
            "main.c",
            "helper.c",
            "-lm",
            "-o",
            "prog",
        ],
    );
    assert_eq!(exit_code(&s.0.join("prog")), 0);
    // `-std` detached, and the last of repeated spellings wins.
    chellsey(
        &s.0,
        &[
            "-std",
            "c11",
            "--std=c17",
            "main.c",
            "helper.c",
            "-lm",
            "-o",
            "prog2",
        ],
    );
    assert_eq!(exit_code(&s.0.join("prog2")), 0);
}

// Link order is preserved relative to objects and `-l` flags: `fa`
// needs `fb`, so `-lfa` must come (in the archive-resolution sense)
// ahead of `-lfb`, and the reversed order must fail to link.
#[test]
fn link_flag_order_is_preserved() {
    let s = Scratch::new("linkorder");
    s.write("fa.c", "int fb(void); int fa(void) { return fb() + 1; }\n")
        .write("fb.c", "int fb(void) { return 41; }\n")
        .write(
            "main.c",
            "int fa(void); int main(void) { return fa() == 42 ? 0 : 1; }\n",
        );
    for (src, lib) in [("fa.c", "libfa.a"), ("fb.c", "libfb.a")] {
        chellsey(&s.0, &["-std=c17", "-c", src, "-o", "tmp.o"]);
        let ar = Command::new("ar")
            .current_dir(&s.0)
            .args(["rcs", lib, "tmp.o"])
            .output()
            .expect("run ar");
        assert!(
            ar.status.success(),
            "ar: {}",
            String::from_utf8_lossy(&ar.stderr)
        );
    }
    chellsey(
        &s.0,
        &[
            "-std=c17", "main.c", "-L", ".", "-lfa", "-lfb", "-o", "prog",
        ],
    );
    assert_eq!(exit_code(&s.0.join("prog")), 0);
    let reversed = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args([
            "-std=c17",
            "main.c",
            "-L.",
            "-lfb",
            "-lfa",
            "-o",
            "prog_reversed",
        ])
        .output()
        .expect("execute compiler");
    assert!(!reversed.status.success(), "reversed link order linked");
}

#[test]
fn compile_only_with_several_inputs_and_forced_include() {
    let s = Scratch::new("multic");
    s.write("forced.h", "#define FORCED 7\n")
        .write(
            "main.c",
            "int helper(void); int main(void) { return helper() == FORCED ? 0 : 1; }\n",
        )
        .write("helper.c", "int helper(void) { return 7; }\n");
    chellsey(
        &s.0,
        &[
            "-std=c17", "-c", "main.c", "helper.c", "-include", "forced.h",
        ],
    );
    assert!(is_relocatable_object(&s.0.join("main.o")));
    assert!(is_relocatable_object(&s.0.join("helper.o")));
    chellsey(
        &s.0,
        &[
            "-std=c17",
            "main.c",
            "helper.o",
            "-includeforced.h",
            "-o",
            "prog",
        ],
    );
    assert_eq!(exit_code(&s.0.join("prog")), 0);
    // `-o` with `-c` and several inputs is an error, as in gcc.
    let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-std=c17", "-c", "main.c", "helper.c", "-o", "both.o"])
        .output()
        .expect("execute compiler");
    assert!(!output.status.success());
}

#[test]
fn x_c_and_stdin_inputs() {
    let s = Scratch::new("xcstdin");
    s.write("prog.txt", "int main(void) { return 5; }\n");
    chellsey(&s.0, &["-std=c17", "-x", "c", "prog.txt", "-o", "prog"]);
    assert_eq!(exit_code(&s.0.join("prog")), 5);
    chellsey(&s.0, &["-std=c17", "-xc", "prog.txt", "-o", "prog2"]);
    assert_eq!(exit_code(&s.0.join("prog2")), 5);
    // `-` reads the source from stdin.
    let mut child = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-std=c17", "-x", "c", "-", "-o", "progstdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("execute compiler");
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .expect("piped stdin")
        .write_all(b"int main(void) { return 9; }\n")
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait for compiler");
    assert!(
        out.status.success(),
        "stdin compile: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(exit_code(&s.0.join("progstdin")), 9);
}

#[test]
fn unknown_flags_are_errors() {
    let s = Scratch::new("unknownflags");
    s.write("m.c", "int main(void) { return 0; }\n");
    for flag in ["-Zfrobnicate", "-ffast-math", "-m32", "-fsanitize=address"] {
        let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-std=c17", flag, "m.c"])
            .output()
            .expect("execute compiler");
        assert!(!output.status.success(), "{flag} was accepted");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("unexpected argument"), "{flag}: {stderr}");
    }
    for flag in ["-x", "-l"] {
        let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-std=c17", flag])
            .output()
            .expect("execute compiler");
        assert!(!output.status.success(), "bare {flag} was accepted");
    }
}

#[test]
fn shared_library_builds_and_links() {
    let s = Scratch::new("shared");
    s.write("lib.c", "int answer(void) { return 42; }\n").write(
        "main.c",
        "int answer(void); int main(void) { return answer() == 42 ? 0 : 1; }\n",
    );
    chellsey(
        &s.0,
        &["-std=c17", "-shared", "lib.c", "-o", "libanswer.so"],
    );
    chellsey(
        &s.0,
        &[
            "-std=c17",
            "main.c",
            "libanswer.so",
            "-Wl,-rpath,$ORIGIN",
            "-o",
            "prog",
        ],
    );
    assert_eq!(exit_code(&s.0.join("prog")), 0);
}

#[test]
fn jump_tables_link_in_pie_executable_and_shared_library() {
    let s = Scratch::new("jump-tables");
    s.write(
        "switch.c",
        include_str!("../c_test_files/switch/table_clusters.c"),
    )
    .write(
        "main.c",
        "int check(void); int main(void) { return check(); }\n",
    );
    for flags in [vec![], vec!["--virtual-cfg", "--passes=mem2reg,sccp"]] {
        let mut args = flags.clone();
        args.extend([
            "--dump=asm",
            "-Dmain=check",
            "-c",
            "switch.c",
            "-o",
            "switch.o",
        ]);
        let asm = String::from_utf8(chellsey(&s.0, &args).stdout).unwrap();
        assert_eq!(asm.matches(".pushsection .rodata").count(), 3, "{asm}");
        for kind in ["-pie", "-no-pie"] {
            chellsey(&s.0, &[kind, "main.c", "switch.o", "-o", "prog"]);
            assert_eq!(run_switch_probe(&s), 0);
        }
        chellsey(&s.0, &["-shared", "switch.o", "-o", "libswitch.so"]);
        chellsey(
            &s.0,
            &["main.c", "libswitch.so", "-Wl,-rpath,$ORIGIN", "-o", "prog"],
        );
        assert_eq!(run_switch_probe(&s), 0);
    }
}

fn run_switch_probe(s: &Scratch) -> i32 {
    Command::new("sh")
        .current_dir(&s.0)
        .args(["-c", "ulimit -v 4194304; timeout 60 ./prog"])
        .status()
        .expect("run the jump-table probe")
        .code()
        .expect("exited normally")
}

// Weak definitions (STB_WEAK) are overridden by strong definitions in
// other translation units — Unity's weak test stubs rely on exactly
// this — in either link order.
#[test]
fn weak_definitions_are_overridden_by_strong_ones() {
    let s = Scratch::new("weakoverride");
    s.write(
        "weak.c",
        "__attribute__((weak)) int impl(void) { return 1; }\n\
         __attribute__((weak)) int wobj = 1;\n",
    )
    .write("strong.c", "int impl(void) { return 2; }\nint wobj = 2;\n")
    .write(
        "main.c",
        "int impl(void); extern int wobj;\n\
         int main(void) { return impl() == 2 && wobj == 2 ? 0 : 1; }\n",
    );
    for (weak_first, out) in [(true, "prog_wf"), (false, "prog_sf")] {
        let mut args = vec!["-std=c17", "main.c"];
        if weak_first {
            args.extend(["weak.c", "strong.c"]);
        } else {
            args.extend(["strong.c", "weak.c"]);
        }
        args.extend(["-o", out]);
        chellsey(&s.0, &args);
        assert_eq!(exit_code(&s.0.join(out)), 0, "weak_first={weak_first}");
    }
    // And the weak definition alone still links and runs.
    chellsey(
        &s.0,
        &["-std=c17", "main.c", "weak.c", "-o", "prog_weakonly"],
    );
    // (main expects the strong values, so this exits 1 by design)
    assert_eq!(exit_code(&s.0.join("prog_weakonly")), 1);
}

// C17 6.7.4p7: a function whose file-scope declarations are all bare
// `inline` has an inline definition only. It provides no external
// definition, so uses (calls and `&f`) refer to the one external
// definition another translation unit provides.
#[test]
fn inline_definitions_defer_to_the_external_definition() {
    let s = Scratch::new("inline-c99");
    s.write(
        "tu1.c",
        "inline int f(int x) { return x + 1; }\n\
         void *addr1(void) { return (void *)&f; }\n\
         int call1(int x) { return f(x); }\n",
    )
    .write(
        "tu2.c",
        "inline int f(int x) { return x + 1; }\n\
         extern inline int f(int x);\n\
         void *addr1(void);\n\
         int call1(int x);\n\
         int main(void) { return addr1() != (void *)&f || call1(2) != 3 || f(4) != 5; }\n",
    )
    .write(
        "lonely.c",
        "inline int g(int x) { return x * 2; }\n\
         int main(void) { return g(1) - 2; }\n",
    );
    chellsey(&s.0, &["-std=c17", "tu1.c", "tu2.c", "-o", "inline_two"]);
    assert_eq!(exit_code(&s.0.join("inline_two")), 0);
    // static inline stays internal, one copy per translation unit
    s.write(
        "st1.c",
        "static inline int h(void) { return 1; }\n\
         void *haddr1(void) { return (void *)&h; }\n",
    )
    .write(
        "st2.c",
        "static inline int h(void) { return 2; }\n\
         void *haddr1(void);\n\
         int main(void) { return haddr1() == (void *)&h || h() != 2; }\n",
    );
    chellsey(&s.0, &["-std=c17", "st1.c", "st2.c", "-o", "inline_static"]);
    assert_eq!(exit_code(&s.0.join("inline_static")), 0);
    // with no external definition anywhere the program must not link
    let output = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-std=c17", "lonely.c", "-o", "inline_lonely"])
        .output()
        .expect("execute compiler");
    assert!(
        !output.status.success(),
        "an inline-only definition linked as an external one"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("g"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.next() == Some('[') {
            for ch in chars.by_ref() {
                if ch == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn warning_flags_control_preprocessor_warnings() {
    let s = Scratch::new("warnflags");
    s.write("w.c", "#warning hello warn\nint main(void) { return 0; }\n");

    let run_raw = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(args)
            .output()
            .expect("execute compiler")
    };

    let out = run_raw(&["-c", "w.c", "-o", "w1.o"]);
    assert!(out.status.success());
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert!(
        err.contains("warning:") && err.contains("hello warn") && err.contains("w.c:1:"),
        "{err}"
    );

    let out = run_raw(&["-w", "-c", "w.c", "-o", "w2.o"]);
    assert!(out.status.success());
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = run_raw(&["-Werror", "-c", "w.c", "-o", "w3.o"]);
    assert!(!out.status.success());
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert!(
        err.contains("error:") && err.contains("hello warn"),
        "{err}"
    );

    let out = run_raw(&["-w", "-Werror", "-c", "w.c", "-o", "w4.o"]);
    assert!(out.status.success());
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn access_attribute_checks_buffer_extent_and_size() {
    let s = Scratch::new("access");
    s.write(
        "access.c",
        "void f(int *, int) __attribute__((access(write_only, 1, 2)));\n\
         void g(void) { int a[2]; f(a, 2); f(0, 0); f(a, 3); f(0, 1); f(a, -1); }\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-c", "access.c", "-o", "access.o"])
        .output()
        .expect("execute compiler");
    assert!(out.status.success());
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert_eq!(err.matches("warning:").count(), 3, "{err}");
    for expected in [
        "12 bytes in a region of size 8",
        "is null",
        "value -1 is negative",
    ] {
        assert!(err.contains(expected), "missing {expected:?} in {err}");
    }
}

#[test]
fn deprecated_attribute_warns_on_use_not_declaration() {
    let s = Scratch::new("deprecated");
    s.write(
        "d.c",
        "__attribute__((deprecated)) int oldfn(void);\n\
         __attribute__((deprecated(\"use newfn\"))) int oldvar;\n\
         typedef __attribute__((deprecated(\"old type\"))) int OldInt;\n\
         enum E { EA __attribute__((deprecated(\"old enum\"))), EB };\n\
         int main(void) {\n\
         \tint r = oldfn() + oldvar + EA + EB;\n\
         \tOldInt x = r;\n\
         \treturn x == 0;\n\
         }\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-c", "d.c", "-o", "d.o"])
        .output()
        .expect("execute compiler");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    for expected in [
        "`oldfn` is deprecated",
        "`oldvar` is deprecated: use newfn",
        "`OldInt` is deprecated: old type",
        "`EA` is deprecated: old enum",
    ] {
        assert!(err.contains(expected), "missing {expected:?} in {err}");
    }
    assert!(!err.contains("`EB` is deprecated"), "{err}");
    // Warnings, not errors: still produced an object, and -Werror bites.
    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-Werror", "-c", "d.c", "-o", "d2.o"])
        .output()
        .expect("execute compiler");
    assert!(!out.status.success());
}

#[test]
fn error_and_warning_attributes_diagnose_surviving_calls() {
    let s = Scratch::new("errwarnattr");
    let run = |file: &str| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-c", file, "-o", "x.o"])
            .output()
            .expect("execute compiler")
    };
    // An uncalled declaration is fine.
    s.write(
        "ok.c",
        "__attribute__((error(\"bad call\"))) void bad(void);\n\
         __attribute__((warning(\"careful\"))) void careful(void);\n\
         int main(void) { return 0; }\n",
    );
    let out = run("ok.c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A surviving call diagnoses; dead calls (constant-folded away,
    // unevaluated, after a return) stay silent, as with gcc.
    s.write(
        "dead.c",
        "__attribute__((error(\"bad call\"))) void bad(void);\n\
         __attribute__((warning(\"careful\"))) void careful(void);\n\
         void t(void) {\n\
         \tsizeof(bad());\n\
         \tint b = 0 && (bad(), 1);\n\
         \twhile (0) bad();\n\
         \tif (1) {} else bad();\n\
         \tif (0) careful();\n\
         \t(void)b;\n\
         \treturn;\n\
         \tbad();\n\
         }\n\
         int main(void) { return 0; }\n",
    );
    let out = run("dead.c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A live call to an `error` function fails compilation with its message.
    s.write(
        "live.c",
        "__attribute__((error(\"bad call\"))) void bad(void);\n\
         int main(void) { bad(); return 0; }\n",
    );
    let out = run("live.c");
    assert!(!out.status.success());
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert!(err.contains("attribute error: bad call"), "{err}");
    // A live call to a `warning` function warns but compiles.
    s.write(
        "warn.c",
        "__attribute__((warning(\"careful\"))) void careful(void);\n\
         int main(void) { careful(); return 0; }\n",
    );
    let out = run("warn.c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert!(err.contains("attribute warning: careful"), "{err}");
    // Through a known function address (`(&bad)()`) it also diagnoses.
    s.write(
        "addr.c",
        "__attribute__((error(\"bad call\"))) void bad(void);\n\
         int main(void) { (&bad)(); return 0; }\n",
    );
    let out = run("addr.c");
    assert!(!out.status.success());
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert!(err.contains("attribute error: bad call"), "{err}");
}

#[test]
fn valid_attribute_calls_are_warning_free() {
    let s = Scratch::new("validattrs");
    for fixture in [
        "nonnull_zero",
        "format_positions",
        "format_integers",
        "format_gnu",
    ] {
        let src = format!("c_test_files/attributes/{fixture}.c");
        let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .args(["-std=gnu17", "-c", &src, "-o"])
            .arg(s.0.join("test.o"))
            .output()
            .expect("execute compiler");
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && !err.contains("warning:"), "{err}");
    }
}

#[test]
fn nonnull_attribute_warns_on_literal_null_arguments() {
    let s = Scratch::new("nonnull");
    let run = |file: &str| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-c", file, "-o", "x.o"])
            .output()
            .expect("execute compiler")
    };
    s.write(
        "n.c",
        "__attribute__((nonnull)) void allnn(const char *a, const char *b);\n\
         __attribute__((nonnull(2))) void secondnn(const char *a, const char *b);\n\
         void t(void) {\n\
         \tallnn((const char *)0, \"x\");\n\
         \tsecondnn((const char *)0, \"x\");\n\
         \tsecondnn(\"x\", (const char *)0);\n\
         \tconst char *q = 0;\n\
         \tallnn(q, \"x\");\n\
         }\n\
         int main(void) { return 0; }\n",
    );
    let out = run("n.c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    // argument 1 via allnn, argument 2 via secondnn; the variable-held
    // null and the unlisted first parameter of secondnn stay silent.
    assert_eq!(
        err.matches("argument 1 null where non-null expected")
            .count(),
        1,
        "{err}"
    );
    assert_eq!(
        err.matches("argument 2 null where non-null expected")
            .count(),
        1,
        "{err}"
    );
}

#[test]
fn format_attribute_checks_printf_and_scanf_calls() {
    let s = Scratch::new("formatattr");
    let run = |file: &str| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-c", file, "-o", "x.o"])
            .output()
            .expect("execute compiler")
    };
    s.write(
        "f.c",
        "__attribute__((format(printf, 1, 2))) void myprintf(const char *fmt, ...);\n\
         __attribute__((format(scanf, 1, 2))) void myscan(const char *fmt, ...);\n\
         __attribute__((format(printf, 1, 2))) void (*fp)(const char *fmt, ...);\n\
         __attribute__((format_arg(1))) const char *tr(const char *s);\n\
         void t(void) {\n\
         \tmyprintf(\"%d %s\", 1, \"x\");\n\
         \tmyprintf(\"%d\", \"str\");\n\
         \tmyprintf(\"%ld\", 1);\n\
         \tmyprintf(\"%d %d\", 1);\n\
         \tmyprintf(\"hi\", 1);\n\
         \tmyprintf(\"%y\", 1);\n\
         \tfp(\"%s\", 42);\n\
         \tmyprintf(tr(\"%d\"), \"str\");\n\
         \tmyprintf(tr(\"%d\"), 3);\n\
         \tmyscan(\"%d %s\", (int *)0, (char *)0);\n\
         \tmyscan(\"%d\", (long *)0);\n\
         \tmyscan(\"%s\", 42);\n\
         }\n\
         int main(void) { return 0; }\n",
    );
    let out = run("f.c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    for expected in [
        "format '%d' expects argument of type 'int', but argument 2 has type 'char *'",
        "format '%ld' expects argument of type 'long', but argument 2 has type 'int'",
        "format '%d' expects a matching 'int' argument",
        "too many arguments for format",
        "unknown conversion type character 'y' in format",
        "format '%s' expects argument of type 'char *', but argument 2 has type 'int'",
        "format '%d' expects argument of type 'int *', but argument 2 has type 'long *'",
    ] {
        assert!(err.contains(expected), "missing {expected:?} in {err}");
    }
    // Builtin knowledge: a plain declaration of printf is checked too.
    s.write(
        "b.c",
        "int printf(const char *fmt, ...);\n\
         int main(void) { printf(\"%d\", \"str\"); return 0; }\n",
    );
    let out = run("b.c");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert!(
        err.contains(
            "format '%d' expects argument of type 'int', but argument 2 has type 'char *'"
        ),
        "{err}"
    );
}

#[test]
fn predefined_macro_families_match_gcc() {
    // Facts about the target and the supported types must spell and
    // value exactly what gcc predefines, for each standard mode.
    // Out of scope: macros for unimplemented features (__DEC*/decimal
    // floats, __BFLT16_*/bfloat16, __SIZEOF_INT128__/__BITINT_MAXWIDTH__
    // pending __int128/_BitInt), __OPTIMIZE__ (owned elsewhere), and
    // driver-mode macros (__pie__/__PIC__/_FORTIFY_SOURCE/…).
    fn dump(bin: &str, std: &str) -> Option<std::collections::HashMap<String, String>> {
        let out = Command::new(bin)
            .args(["-dM", "-E", "-x", "c", "/dev/null"])
            .args(["-std", std])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut map = std::collections::HashMap::new();
        for line in text.lines() {
            let Some(rest) = line.strip_prefix("#define ") else {
                continue;
            };
            let (name, value) = match rest.split_once(' ') {
                Some((n, v)) => (n, v.trim_end()),
                None => (rest, ""),
            };
            map.insert(name.to_string(), value.to_string());
        }
        Some(map)
    }
    fn in_scope(name: &str) -> bool {
        if name.starts_with("__DEC")
            || name.starts_with("__BFLT16")
            || name == "__SIZEOF_INT128__"
            || name == "__BITINT_MAXWIDTH__"
        {
            return false;
        }
        name.starts_with("__SIZEOF_")
            || name.ends_with("_MAX__")
            || name.ends_with("_MIN__")
            || name.contains("_WIDTH__")
            || name.ends_with("_TYPE__")
            || name.starts_with("__FLT")
            || name.starts_with("__ATOMIC_")
            || name.starts_with("__GCC_ATOMIC_")
            || name.starts_with("__GCC_IEC_559")
            || name.starts_with("__x86_64")
            || name.starts_with("__amd64")
            || name.starts_with("__SSE")
            || matches!(
                name,
                "__MMX__"
                    | "__MMX_WITH_SSE__"
                    | "__FXSR__"
                    | "__k8"
                    | "__k8__"
                    | "__BIGGEST_ALIGNMENT__"
                    | "__code_model_small__"
                    | "__GCC_ASM_FLAG_OUTPUTS__"
                    | "__GCC_CONSTRUCTIVE_SIZE"
                    | "__GCC_DESTRUCTIVE_SIZE"
                    | "__GCC_HAVE_DWARF2_CFI_ASM"
                    | "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_1"
                    | "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_2"
                    | "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_4"
                    | "__GCC_HAVE_SYNC_COMPARE_AND_SWAP_8"
                    | "__GNUC_EXECUTION_CHARSET_NAME"
                    | "__GNUC_WIDE_EXECUTION_CHARSET_NAME"
                    | "__GXX_ABI_VERSION"
                    | "__SEG_FS"
                    | "__SEG_GS"
            )
    }
    let Some(_) = Command::new("gcc")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
    else {
        return;
    };
    for std in ["gnu17", "c17", "c23"] {
        let (Some(gcc), Some(ch)) = (dump("gcc", std), dump(env!("CARGO_BIN_EXE_chellsey"), std))
        else {
            continue;
        };
        let mut problems = Vec::new();
        for (name, gval) in &gcc {
            if !in_scope(name) {
                continue;
            }
            match ch.get(name) {
                None => problems.push(format!("{std}: {name} missing (gcc: {gval})")),
                Some(cval) if cval != gval => {
                    problems.push(format!("{std}: {name}: gcc={gval:?} ch={cval:?}"))
                }
                _ => {}
            }
        }
        for name in ch.keys() {
            if in_scope(name) && !gcc.contains_key(name) {
                problems.push(format!("{std}: {name} defined by chellsey only"));
            }
        }
        problems.sort();
        assert!(
            problems.is_empty(),
            "macro family diffs:\n{}",
            problems.join("\n")
        );
    }
}

#[test]
fn versioned_shared_library_is_a_linker_input() {
    // `libfoo.so.1.4` has no recognized extension; gcc passes it to
    // the linker. chellsey must not try to compile it as source
    // (found linking zlib's examples against libz.so.1.4).
    let Some(_) = Command::new("gcc")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
    else {
        return;
    };
    let s = Scratch::new("versioned-so");
    s.write("lib.c", "int foo(void) { return 42; }\n");
    let out = Command::new("gcc")
        .args(["-shared", "-fPIC"])
        .arg(s.0.join("lib.c"))
        .arg("-o")
        .arg(s.0.join("libfoo.so.1.4"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "gcc lib build: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    s.write(
        "main.c",
        "int foo(void); int main(void) { return foo() == 42 ? 0 : 1; }\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(s.0.join("main.c"))
        .arg(s.0.join("libfoo.so.1.4"))
        .arg("-o")
        .arg(s.0.join("prog"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "chellsey link: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new(s.0.join("prog"))
        .env("LD_LIBRARY_PATH", &s.0)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "prog run: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn glibc_headers_compile_at_claimed_gnu_version() {
    // chellsey claims gcc 16.2.0; glibc's headers steer by that claim.
    // The eight surveyed headers must compile plain and with
    // _GNU_SOURCE, and a use-probe through the newly exposed
    // declarations (fortify wrappers, asm renames, _Float128 library
    // functions) must run correctly.
    let scratch = Scratch::new("glibc-headers");
    for header in [
        "stdio",
        "stdlib",
        "string",
        "math",
        "pthread",
        "sys/socket",
        "unistd",
        "fcntl",
    ] {
        for gnu in [false, true] {
            scratch.write(
                "tu.c",
                &format!("#include <{header}.h>\nint probe(void) {{ return 0; }}\n"),
            );
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_chellsey"));
            cmd.args(["-std=gnu17", "-c"])
                .arg(scratch.0.join("tu.c"))
                .arg("-o")
                .arg(scratch.0.join("tu.o"));
            if gnu {
                cmd.arg("-D_GNU_SOURCE=1");
            }
            let out = cmd.output().unwrap();
            assert!(
                out.status.success(),
                "{header}.h gnu={gnu}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    scratch.write(
        "use.c",
        r##"
#define _FORTIFY_SOURCE 3
#include <stdio.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>
#include <math.h>
int main(void) {
    char buf[32];
    sprintf(buf, "%d", 42);
    char dst[8];
    strcpy(dst, "hi");
    int fd = open("/dev/null", 0);
    if (fd < 0) return 1;
    pthread_yield();
    char b[64];
    int n = 7;
    double d = 1.5;
    if (sscanf("7 1.5", "%d %lf", &n, &d) != 2) return 2;
    if (strfromf128(b, sizeof b, "%f", 1.5q) < 0) return 3;
    _Float128 x = strtof128("2.5", 0);
    double s = (double)sinf128(x);
    printf("%s %s %d %f %f\n", buf, dst, n, d, s);
    return 0;
}
"##,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .args(["-O2", "-std=gnu17", "-D_GNU_SOURCE=1"])
        .arg(scratch.0.join("use.c"))
        .arg("-o")
        .arg(scratch.0.join("use"))
        .arg("-lm")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "use-probe compile: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new("sh")
        .current_dir(&scratch.0)
        .args(["-c", "ulimit -v 4194304; timeout 60 ./use"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "use-probe run: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("42 hi 7 1.500000 "),
        "use-probe output: {stdout}"
    );
}

#[test]
fn fortified_open_diagnoses_argument_counts_after_inlining() {
    let scratch = Scratch::new("fortified-open");
    for (args, diagnostic) in [
        ("O_RDONLY, 0, 0", "open can be called either with 2 or 3"),
        ("O_CREAT", "open with O_CREAT or O_TMPFILE"),
    ] {
        scratch.write(
            "open.c",
            &format!("#include <fcntl.h>\nint f(void) {{ return open(\"unused\", {args}); }}\n"),
        );
        let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&scratch.0)
            .args(["-std=gnu17", "-O2", "-D_FORTIFY_SOURCE=3", "-c", "open.c"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}

#[test]
fn format_and_nonnull_warnings_agree_with_gcc_over_corpus() {
    // gcc is the oracle: skip cleanly when it is unavailable.
    if Command::new("gcc").arg("--version").output().is_err() {
        return;
    }
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n == "errors") {
                    continue;
                }
                collect(&path, out);
            } else if path.extension().is_some_and(|e| e == "c") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    collect(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("c_test_files"),
        &mut files,
    );
    files.sort();
    assert!(!files.is_empty());
    fn chellsey_warns(err: &str) -> Option<&str> {
        err.lines().find(|line| {
            line.contains("expects argument of type")
                || line.contains("expects a matching")
                || line.contains("too many arguments for format")
                || line.contains("unknown conversion type character")
                || line.contains("missing terminating % character")
                || line.contains("null where non-null expected")
        })
    }
    let check = |file: &Path| -> Option<String> {
        let text = fs::read_to_string(file).ok()?;
        let std = text
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("// std:"))
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|| "gnu17".to_owned());
        let gcc = Command::new("gcc")
            .args([
                format!("-std={std}"),
                "-Wformat".into(),
                "-Wnonnull".into(),
                "-fsyntax-only".into(),
            ])
            .arg(file)
            .output()
            .ok()?;
        if !gcc.status.success() {
            return None; // no clean gcc baseline for this file
        }
        let gcc_err = String::from_utf8_lossy(&gcc.stderr);
        if gcc_err.contains("-Wformat") || gcc_err.contains("-Wnonnull") {
            return None; // gcc warns here too; nothing to agree on
        }
        let ours = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .args(["-c", file.to_str().unwrap(), "-o", "/dev/null"])
            .arg(format!("--std={std}"))
            .output()
            .ok()?;
        let err = strip_ansi(&String::from_utf8_lossy(&ours.stderr));
        chellsey_warns(&err).map(|line| format!("{}: {line}", file.display()))
    };
    let threads = 4;
    let chunks: Vec<&[PathBuf]> = files.chunks(files.len().div_ceil(threads)).collect();
    let violations: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                scope.spawn(move || chunk.iter().filter_map(|f| check(f)).collect::<Vec<_>>())
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(
        violations.is_empty(),
        "chellsey format/nonnull warnings where gcc is silent:\n{}",
        violations.join("\n")
    );
}

#[test]
fn nodiscard_warns_on_discarded_calls() {
    let s = Scratch::new("nodiscard");
    s.write(
        "n.c",
        "[[nodiscard]] int f(void);\n\
         [[nodiscard(\"check error\")]] int h(void);\n\
         [[_Noreturn]] void bad_nr(void) { return; }\n\
         __attribute__((warn_unused_result)) int g(void);\n\
         void t(void) {\n\
         \tf();\n\
         \th();\n\
         \tg();\n\
         \t(void)f();\n\
         \t(void)h();\n\
         \tint x = g();\n\
         \t(void)x;\n\
         }\n\
         int f(void) { return 0; }\n\
         int h(void) { return 0; }\n\
         int g(void) { return 0; }\n\
         int main(void) { t(); return f() + g() + h(); }\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["--std=c23", "-c", "n.c", "-o", "n.o"])
        .output()
        .expect("execute compiler");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        err.matches("ignoring return value of `f`, declared with attribute `nodiscard`")
            .count(),
        1,
        "{err}"
    );
    assert_eq!(
        err.matches(
            "ignoring return value of `h`, declared with attribute `nodiscard`: check error"
        )
        .count(),
        1,
        "{err}"
    );
    assert_eq!(
        err.matches("ignoring return value of `g`, declared with attribute `warn_unused_result`")
            .count(),
        1,
        "{err}"
    );
    assert_eq!(
        err.matches("function declared `noreturn` has a return statement")
            .count(),
        1,
        "{err}"
    );
}

#[test]
fn bitint_before_c23_is_pedantic_only() {
    let s = Scratch::new("bitintpedantic");
    s.write(
        "a.c",
        "_BitInt(8) x = 1wb;\nint main(void) { return (int)x - 1; }\n",
    );
    let run = |std: &str, pedantic: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_chellsey"));
        cmd.current_dir(&s.0).args([std, "-c", "a.c", "-o", "a.o"]);
        if pedantic {
            cmd.arg("-pedantic-errors");
        }
        cmd.output().expect("execute compiler")
    };
    for std in ["-std=gnu17", "-std=c17"] {
        assert!(run(std, false).status.success(), "{std}");
        let out = run(std, true);
        assert!(!out.status.success(), "{std}");
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert!(
            err.contains("ISO C does not support `_BitInt(8)` before C23"),
            "{err}"
        );
        assert!(
            err.contains("ISO C does not support literal `wb` suffixes before C23"),
            "{err}"
        );
    }
    let out = run("-std=c23", true);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn alignof_expression_is_pedantic_only() {
    let s = Scratch::new("alignofexpr");
    s.write("a.c", "int main(void) { return (int)_Alignof(1); }\n");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(args)
            .output()
            .expect("execute compiler")
    };
    // Strict C23: warns by default, errors under -pedantic-errors.
    let out = run(&["--std=c23", "-c", "a.c", "-o", "a.o"]);
    assert!(out.status.success());
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    assert!(
        err.contains("ISO C does not allow `_Alignof (expression)`"),
        "{err}"
    );
    let out = run(&["--std=c23", "-pedantic-errors", "-c", "a.c", "-o", "a.o"]);
    assert!(!out.status.success());
    // GNU mode: silent by default.
    let out = run(&["--std=gnu17", "-c", "a.c", "-o", "a.o"]);
    assert!(out.status.success());
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn flexible_array_member_misuse_is_pedantic_only() {
    // The three cases that used to live in c_test_files/errors/
    // flexible_array.c: ISO C forbids a struct with a flexible array
    // member as an array element or a struct member, but gcc accepts
    // both as a GNU extension (a pedantic warning only), so they are
    // not errors/ diagnostics — the errors/ harness compiles without
    // -pedantic-errors. The pedantic-errors rejection stays covered
    // here instead, cross-checked against gcc when REFCC is available.
    let s = Scratch::new("flexped");
    let cases = [
        (
            "array.c",
            "struct S { int n; char data[]; };\nint main(void) { struct S a[2]; return (int)sizeof(a); }\n",
        ),
        (
            "member.c",
            "struct Inner { int n; char data[]; };\nstruct Outer { struct Inner in; int x; };\nint main(void) { struct Outer o; return (int)sizeof(o); }\n",
        ),
        (
            "typedef.c",
            "typedef struct { int n; char data[]; } T;\nint main(void) { T a[2]; return (int)sizeof(a); }\n",
        ),
    ];
    let want = "invalid use of structure with flexible array member";
    let gcc: Option<(String, Vec<String>)> = std::env::var("REFCC").ok().map(|cc| {
        let flags = std::env::var("REFCC_FLAGS")
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        (cc, flags)
    });
    for (name, src) in cases {
        s.write(name, src);
        let obj = s.0.join("case.o");
        let _ = fs::remove_file(&obj);
        // -pedantic-errors: a clean exit-1 rejection naming the misuse,
        // never an internal error, and no object produced.
        let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-std=gnu17", "-pedantic-errors", "-c", name, "-o", "case.o"])
            .output()
            .expect("execute compiler");
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(1), "{name}: {err}");
        assert!(err.contains(want), "{name}: {err}");
        assert!(
            !err.to_lowercase().contains("internal") && !err.contains("panicked"),
            "{name}: {err}"
        );
        assert!(!obj.exists(), "{name}: object written despite rejection");
        // Plain GNU mode: the extension is accepted silently.
        let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-std=gnu17", "-c", name, "-o", "case.o"])
            .output()
            .expect("execute compiler");
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // gcc agrees on both modes.
        if let Some((cc, flags)) = &gcc {
            let gcc_run = |pedantic: bool| -> Output {
                let mut cmd = Command::new(cc);
                cmd.current_dir(&s.0).args(flags).arg("-std=gnu17");
                if pedantic {
                    cmd.arg("-pedantic-errors");
                }
                cmd.args(["-fsyntax-only", name])
                    .output()
                    .expect("execute gcc")
            };
            let gout = gcc_run(true);
            let gerr = String::from_utf8_lossy(&gout.stderr);
            assert_eq!(gout.status.code(), Some(1), "gcc {name}: {gerr}");
            assert!(gerr.contains(want), "gcc {name}: {gerr}");
            let gout = gcc_run(false);
            assert_eq!(
                gout.status.code(),
                Some(0),
                "gcc {name}: {}",
                String::from_utf8_lossy(&gout.stderr)
            );
        }
    }
}

#[test]
fn empty_braced_unsized_array_is_pedantic_only() {
    // `int a[] = {};` is a GNU zero-length array: gcc accepts it at block
    // and file scope and rejects it only under -pedantic-errors, so the
    // two cases that lived in c_test_files/errors/ are checked here.
    let s = Scratch::new("emptyarr");
    let cases = [
        (
            "local.c",
            "int main(void) { int a[] = {}; return (int)sizeof a; }\n",
        ),
        (
            "global.c",
            "int a[] = {};\nint main(void) { return (int)sizeof a; }\n",
        ),
    ];
    let want = "zero or negative size array";
    for (name, src) in cases {
        s.write(name, src);
        let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(["-pedantic-errors", "-c", name, "-o", "case.o"])
            .output()
            .expect("execute compiler");
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(1), "{name}: {err}");
        assert!(err.contains(want), "{name}: {err}");
        assert!(!err.to_lowercase().contains("internal"), "{name}: {err}");
        // Plain GNU mode accepts it, with size 0.
        let out = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args([name, "-o", "case"])
            .output()
            .expect("execute compiler");
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let run = Command::new(s.0.join("case")).output().expect("run case");
        assert_eq!(run.status.code(), Some(0), "{name}");
    }
}

#[test]
fn main_signature_deviations_are_pedantic_only() {
    // The sixteen cases that used to live in c_test_files/errors/
    // main.c: gcc accepts every deviant `main` signature with a
    // -Wmain warning in default modes and rejects them only under
    // -pedantic-errors, so they are not errors/ diagnostics.
    let s = Scratch::new("mainsig");
    let cases: [(&str, &str, &str); 16] = [
        (
            "void main(void) {}\n",
            "return type of `main` is not `int`",
            "ret_void.c",
        ),
        (
            "long main(void) { return 0; }\n",
            "return type of `main` is not `int`",
            "ret_long.c",
        ),
        (
            "char main(void) { return 0; }\n",
            "return type of `main` is not `int`",
            "ret_char.c",
        ),
        (
            "unsigned main(void) { return 0; }\n",
            "return type of `main` is not `int`",
            "ret_uint.c",
        ),
        (
            "_Bool main(void) { return 1; }\n",
            "return type of `main` is not `int`",
            "ret_bool.c",
        ),
        (
            "int *main(void) { return 0; }\n",
            "return type of `main` is not `int`",
            "ret_ptr.c",
        ),
        (
            "int main(int argc) { return argc; }\n",
            "`main` takes only zero, two, or three arguments",
            "one_arg.c",
        ),
        (
            "int main(int argc, char **argv, char **envp, char **extra) { return 0; }\n",
            "`main` takes only zero, two, or three arguments",
            "four_args.c",
        ),
        (
            "int main(char **argv) { return 0; }\n",
            "first argument of `main` should be `int`",
            "first_ptrptr.c",
        ),
        (
            "int main(long argc) { return 0; }\n",
            "first argument of `main` should be `int`",
            "first_long.c",
        ),
        (
            "int main(int *argc) { return 0; }\n",
            "first argument of `main` should be `int`",
            "first_ptr.c",
        ),
        (
            "int main(char *argv) { return 0; }\n",
            "first argument of `main` should be `int`",
            "first_char.c",
        ),
        (
            "int main(void *p) { return 0; }\n",
            "first argument of `main` should be `int`",
            "first_voidp.c",
        ),
        (
            "int main(int argc, long argv) { return 0; }\n",
            "second argument of `main` should be `char **`",
            "second_long.c",
        ),
        (
            "void main(int argc) {}\n",
            "return type of `main` is not `int`",
            "ret_and_arg.c",
        ),
        (
            "int main(int argc, char **argv, long **envp) { return 0; }\n",
            "third argument of `main` should be `char **`",
            "third_long.c",
        ),
    ];
    let gcc: Option<(String, Vec<String>)> = std::env::var("REFCC").ok().map(|cc| {
        let flags = std::env::var("REFCC_FLAGS")
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        (cc, flags)
    });
    for (src, want, name) in cases {
        s.write(name, src);
        let run = |extra: &[&str], ped: bool| -> Output {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_chellsey"));
            cmd.current_dir(&s.0).args(["-std=gnu17"]);
            if ped {
                cmd.arg("-pedantic-errors");
            }
            cmd.args(extra).args(["-c", name, "-o", "case.o"]);
            cmd.output().expect("run chellsey")
        };
        let out = run(&[], true);
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(1), "{name} pedantic: {err}");
        assert!(err.contains(want), "{name}: {err}");
        assert!(
            !err.to_lowercase().contains("internal") && !err.contains("panicked"),
            "{name}: {err}"
        );
        let out = run(&[], false);
        assert!(
            out.status.success(),
            "{name} plain: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert!(err.contains(want), "{name} plain should warn: {err}");
        if let Some((cc, flags)) = &gcc {
            let gcc_run = |ped: bool| -> Output {
                let mut cmd = Command::new(cc);
                cmd.current_dir(&s.0).args(flags).arg("-std=gnu17");
                if ped {
                    cmd.arg("-pedantic-errors");
                }
                cmd.args(["-fsyntax-only", name]).output().expect("run gcc")
            };
            assert_eq!(gcc_run(true).status.code(), Some(1), "gcc {name} pedantic");
            assert_eq!(gcc_run(false).status.code(), Some(0), "gcc {name} plain");
        }
    }
}

#[test]
fn pedantic_diagnostics_and_warning_flags() {
    let s = Scratch::new("pedantic");
    let run_raw = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(args)
            .output()
            .expect("execute compiler")
    };

    // Exercises all 9 pedantic items in one file; `sizeof(void)` sits before
    // the trailing label `end:` to verify deterministic source order even
    // though `collect_labels` runs before statement checking.
    s.write(
        "all9.c",
        "static void g(void) {}\n\
         static int omit(int) { return 0; }\n\
         static int bare(...) { return 0; }\n\
         int f(void *p, void *q, int c) {\n\
             int n = (int)sizeof(void) + (int)(p - q);\n\
             (void)(p + 1);\n\
             (void)p[0];\n\
             void *vp = g;\n\
             void (*fp)(void) = p;\n\
             int eq = (p == g) + ((c ? p : g) != 0);\n\
             int a[2] = {};\n\
             for (static int i = 0; i < 1; i++) {}\n\
             L: int after = n + eq + a[0] + omit(1) + bare() + (vp != 0) + (fp != 0);\n\
             { goto end; end: }\n\
             return after;\n\
         }\n",
    );

    // Strict c17: warns by default, exits 0, produces object, source order.
    let out = run_raw(&["-std=c17", "-c", "all9.c", "-o", "c17.o"]);
    assert!(out.status.success());
    assert!(is_relocatable_object(&s.0.join("c17.o")));
    let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    for needle in [
        "warning:",
        "all9.c:2:",
        "omitting parameter name",
        "named argument before `...`",
        "`sizeof` on `void`",
        "arithmetic on `void *`",
        "function pointer and `void *`",
        "empty initializer",
        "non-`auto`/`register`",
        "label before a declaration",
        "label at end of compound statement",
    ] {
        assert!(err.contains(needle), "missing `{needle}` in:\n{err}");
    }
    assert!(
        err.find("`sizeof` on `void`").unwrap()
            < err.find("label at end of compound statement").unwrap(),
        "expected source order in:\n{err}"
    );

    // `-w` suppresses all warnings.
    let out = run_raw(&["-std=c17", "-w", "-c", "all9.c", "-o", "w.o"]);
    assert!(out.status.success());
    assert!(out.stderr.is_empty());

    // `-Werror` and `-pedantic-errors` fail compilation and produce no object.
    for flag in ["-Werror", "-pedantic-errors"] {
        let obj = format!("fail_{}.o", flag.trim_start_matches('-'));
        let out = run_raw(&["-std=c17", flag, "-c", "all9.c", "-o", &obj]);
        assert!(!out.status.success(), "{flag} should fail");
        assert!(!s.0.join(&obj).exists());
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert!(err.contains("error:"), "{flag}:\n{err}");
    }

    // GNU mode is silent by default (even with `-Werror`), warns with
    // `-pedantic` / `-Wpedantic`, and errors with `-pedantic-errors`.
    for args in [
        &["-std=gnu17", "-c", "all9.c", "-o", "g1.o"][..],
        &["-std=gnu17", "-Werror", "-c", "all9.c", "-o", "g2.o"][..],
    ] {
        let out = run_raw(args);
        assert!(out.status.success(), "{args:?}");
        assert!(out.stderr.is_empty(), "{args:?}");
    }
    for flag in ["-pedantic", "-Wpedantic"] {
        let out = run_raw(&["-std=gnu17", flag, "-c", "all9.c", "-o", "gp.o"]);
        assert!(out.status.success(), "{flag}");
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert!(
            err.contains("warning:") && err.contains("`sizeof` on `void`"),
            "{err}"
        );
    }
    let out = run_raw(&[
        "-std=gnu17",
        "-pedantic-errors",
        "-c",
        "all9.c",
        "-o",
        "gpe.o",
    ]);
    assert!(!out.status.success());

    // C23 items (5–9) are silent in c23/gnu23 even under `-pedantic-errors`,
    // while GNU-only items (1–4) still error in c23/gnu23 under `-pedantic-errors`.
    s.write(
        "c23_only.c",
        "int omit(int) { return 0; }\n\
         int bare(...) { return 0; }\n\
         int f(void) { int a[2] = {}; for (static int i = 0; i < 1; i++) {} L: int x = a[0]; { goto e; e: } return x; }\n",
    );
    for std in ["-std=c23", "-std=gnu23"] {
        let out = run_raw(&[std, "-pedantic-errors", "-c", "c23_only.c", "-o", "c23.o"]);
        assert!(out.status.success(), "{std}");
        assert!(out.stderr.is_empty(), "{std}");
    }
    s.write(
        "gnu_only.c",
        "int f(void *p) { return (int)sizeof(void) + (p + 1 != 0); }\n",
    );
    for std in ["-std=c23", "-std=gnu23"] {
        let out = run_raw(&[std, "-pedantic-errors", "-c", "gnu_only.c", "-o", "go.o"]);
        assert!(
            !out.status.success(),
            "{std} -pedantic-errors should reject GNU-only"
        );
    }

    // Valid C17 adjacent constructs must stay silent even under `-pedantic-errors`.
    s.write(
        "valid_c17.c",
        "#include <stddef.h>\n\
         int decl(int);\n\
         int vdecl(int, ...);\n\
         void g(void) {}\n\
         int f(void *p, int c) {\n\
             (void)*p;\n\
             void (*fp)(void) = (void *)0;\n\
             void (*fp2)(void) = NULL;\n\
             int ok = (fp == NULL) + ((c ? g : (void *)0) != 0);\n\
             for (register int i = 0; i < 1; i++) ok += i;\n\
             L1: L2: ;\n\
             return ok + (fp2 == 0);\n\
         }\n",
    );
    let out = run_raw(&[
        "-std=c17",
        "-pedantic-errors",
        "-c",
        "valid_c17.c",
        "-o",
        "ok.o",
    ]);
    assert!(
        out.status.success(),
        "{}",
        strip_ansi(&String::from_utf8_lossy(&out.stderr))
    );
    assert!(out.stderr.is_empty());
}

// A plain `_Complex` is `double _Complex` with gcc's pedantic warning, one
// per specifier run, through the same channel as the items above: a
// warning in strict modes (gcc warns only under -pedantic there), silent
// in GNU modes unless `-pedantic`, an error under `-pedantic-errors`,
// nothing under `-w`, and never inside GNU `__extension__`.
#[test]
fn plain_complex_is_double_complex_with_a_pedantic_warning() {
    let s = Scratch::new("plain_complex");
    let run_raw = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(args)
            .output()
            .expect("execute compiler")
    };
    s.write(
        "plain.c",
        "_Complex g = 1.0;\n\
         static double f(_Complex z, const _Complex *p) { return __real__ z + __real__ *p; }\n\
         int main(void) {\n\
             _Complex a = 2.0, b;\n\
             b = (_Complex)3 + a;\n\
             return (int)f(b, &g) + (int)sizeof(_Complex) - 22;\n\
         }\n",
    );
    s.write(
        "extension.c",
        "__extension__ _Complex g = 1.0;\n\
         struct S { __extension__ _Complex z; };\n\
         int main(void) { return (int)__extension__ sizeof(_Complex) - 16; }\n",
    );
    let warned = |out: &std::process::Output| {
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        let lines: Vec<_> = err
            .lines()
            .filter_map(|l| l.trim_start().strip_prefix("--> plain.c:"))
            .map(str::to_owned)
            .collect();
        (err, lines)
    };
    let expected_at = ["1:1", "2:17", "2:35", "4:1", "5:6", "6:36"];

    for args in [
        &["-std=c17"][..],
        &["-std=gnu17", "-pedantic"],
        &["-std=gnu23", "-Wpedantic"],
    ] {
        let out = run_raw(&[args, &["plain.c", "-o", "prog"]].concat());
        assert!(out.status.success(), "{args:?}");
        let (err, at) = warned(&out);
        assert!(
            err.contains(
                "warning: ISO C does not support plain `_Complex` meaning `double _Complex`"
            ),
            "{args:?}:\n{err}"
        );
        assert_eq!(at, expected_at, "{args:?}:\n{err}");
        assert_eq!(exit_code(&s.0.join("prog")), 0, "{args:?}");
    }
    for args in [&["-std=gnu17"][..], &["-std=gnu23"], &["-std=c17", "-w"]] {
        let out = run_raw(&[args, &["plain.c", "-o", "quiet"]].concat());
        assert!(out.status.success(), "{args:?}");
        assert!(out.stderr.is_empty(), "{args:?}");
        assert_eq!(exit_code(&s.0.join("quiet")), 0, "{args:?}");
    }
    for std in ["-std=c17", "-std=gnu17", "-std=c23"] {
        let out = run_raw(&[std, "-pedantic-errors", "-c", "plain.c", "-o", "fail.o"]);
        assert!(!out.status.success(), "{std}");
        assert!(!s.0.join("fail.o").exists());
        let (err, at) = warned(&out);
        assert!(
            err.contains("error: ISO C does not support plain"),
            "{std}:\n{err}"
        );
        assert_eq!(at, expected_at, "{std}:\n{err}");
    }
    let out = run_raw(&["-std=c17", "-pedantic-errors", "extension.c", "-o", "ext"]);
    assert!(out.status.success());
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(exit_code(&s.0.join("ext")), 0);
}

// Signedness-only pointer conversions warn through the pedantic channel
// (as gcc's `-Wpointer-sign` under `-pedantic`, and chellsey's convention
// of pedantic warnings on by default in strict modes), while comparisons
// of distinct pointer types warn always (gcc's
// `-Wcompare-distinct-pointer-types`): an error under `-Werror` and under
// `-pedantic-errors`, nothing under `-w`.
#[test]
fn pointer_sign_and_distinct_comparison_warning_flags() {
    let s = Scratch::new("ptr_sign");
    let run_raw = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(args)
            .output()
            .expect("execute compiler")
    };
    let compile = |args: &[&str], src: &str, obj: &str| {
        let mut full: Vec<&str> = args.to_vec();
        full.extend(["-c", src, "-o", obj]);
        run_raw(&full)
    };
    s.write(
        "sign.c",
        "int take(unsigned int *p) { return *p; }\n\
         unsigned int *give(int *p) { return p; }\n\
         int main(void) { int x = 3; unsigned int *q = &x; char *c = (char *)q; return take(&x) + *give(&x) + *c - 9; }\n",
    );
    s.write(
        "distinct.c",
        "int main(void) { int a[2] = {1, 2}; long *lp = (long *)a; unsigned int *up = (unsigned int *)a; return (a == lp) + (a < up) - 2; }\n",
    );
    // The sign conversion: silent in GNU modes by default (even under
    // `-Werror`), warned in strict c17 by chellsey's pedantic convention
    // and under `-pedantic`/`-Wpedantic`, an error under `-pedantic-errors`
    // and (in strict modes, where it warns) under `-Werror`.
    for args in [
        &["-std=gnu17"][..],
        &["-std=gnu17", "-Werror"],
        &["-std=c17", "-w"],
    ] {
        let out = compile(args, "sign.c", "s.o");
        assert!(out.status.success(), "{args:?}");
        assert!(
            out.stderr.is_empty(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for args in [
        &["-std=c17"][..],
        &["-std=gnu17", "-pedantic"],
        &["-std=gnu17", "-Wpedantic"],
    ] {
        let out = compile(args, "sign.c", "s.o");
        assert!(out.status.success(), "{args:?}");
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert!(
            err.contains("warning:") && err.contains("differ in signedness"),
            "{args:?}:\n{err}"
        );
    }
    for args in [&["-pedantic-errors"][..], &["-Werror"]] {
        for std in ["-std=c17", "-std=gnu17"] {
            let out = compile(&[std, args[0]], "sign.c", "sfail.o");
            if std == "-std=gnu17" && args[0] == "-Werror" {
                continue;
            }
            assert!(!out.status.success(), "{std} {args:?}");
            assert!(!s.0.join("sfail.o").exists());
        }
    }
    // The distinct comparison: warned in every mode by default, promoted
    // by `-Werror` and by `-pedantic-errors`, silenced by `-w`.
    for args in [
        &["-std=c17"][..],
        &["-std=gnu17"],
        &["-std=gnu17", "-pedantic"],
        &["-std=c23"],
    ] {
        let out = compile(args, "distinct.c", "d.o");
        assert!(out.status.success(), "{args:?}");
        let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
        assert!(
            err.contains("warning:") && err.contains("distinct pointer types"),
            "{args:?}:\n{err}"
        );
    }
    for flag in ["-Werror", "-pedantic-errors"] {
        for std in ["-std=c17", "-std=gnu17"] {
            let out = compile(&[std, flag], "distinct.c", "dfail.o");
            assert!(!out.status.success(), "{std} {flag}");
            assert!(!s.0.join("dfail.o").exists());
            let err = strip_ansi(&String::from_utf8_lossy(&out.stderr));
            assert!(
                err.contains("error:") && err.contains("distinct pointer types"),
                "{err}"
            );
        }
    }
    let out = compile(&["-std=c17", "-w"], "distinct.c", "dw.o");
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    // Both link and run to gcc's values.
    let out = run_raw(&["-std=gnu17", "sign.c", "-o", "signprog"]);
    assert!(out.status.success());
    assert_eq!(exit_code(&s.0.join("signprog")), 0);
}

#[test]
fn stdatomic_pointer_fetch_scales_by_element_size() {
    let s = Scratch::new("stdatomic_ptr_scale");
    s.write(
        "main.c",
        "#include <stdatomic.h>\n\
         #include <stddef.h>\n\
         int main(void) {\n\
             int arr[8] = {10, 20, 30, 40, 50, 60, 70, 80};\n\
             _Atomic(int *) ap = &arr[1];\n\
             int *old1 = atomic_fetch_add(&ap, 3);\n\
             int *mid = atomic_load(&ap);\n\
             int *old2 = atomic_fetch_sub(&ap, 2);\n\
             int *fin = atomic_load(&ap);\n\
             if (old1 != &arr[1] || mid != &arr[4] || old2 != &arr[4] || fin != &arr[2]) return 1;\n\
             int *p = &arr[1];\n\
             int *raw_old = __atomic_fetch_add(&p, 4, __ATOMIC_SEQ_CST);\n\
             if (raw_old != &arr[1] || (char *)p - (char *)raw_old != 4) return 2;\n\
             return 0;\n\
         }\n",
    );
    chellsey(&s.0, &["-std=c17", "-O2", "main.c", "-o", "prog"]);
    assert_eq!(exit_code(&s.0.join("prog")), 0);
}

// GNU `always_inline` is honoured even at -O0 (no passes): a plain
// `inline` always_inline function with no external definition anywhere
// still links, because every call was inlined; a `noinline` static
// keeps its call at -O0 and at -O2 alike.
#[test]
fn always_inline_inlines_at_o0_and_noinline_never() {
    let s = Scratch::new("always-inline");
    s.write(
        "ai.c",
        "inline __attribute__((always_inline)) int ai(int x) {\n\
             int y = x;\n\
             for (int i = 0; i < 50; i++) { y += i; }\n\
             return y;\n\
         }\n\
         __attribute__((noinline)) static int ni(int x) { return x + 1; }\n\
         int main(void) { return ai(0) == 1225 && ni(4) == 5 ? 0 : 1; }\n",
    );
    for extra in [&[][..], &["-O2"][..]] {
        let mut args: Vec<&str> = extra.to_vec();
        args.extend(["--dump=opt", "-c", "ai.c"]);
        let out = chellsey(&s.0, &args);
        let dump = String::from_utf8(out.stdout).unwrap();
        assert!(!dump.contains("call signed i32 @ai("), "{dump}");
        assert!(dump.contains("call signed i32 @ni("), "{dump}");
    }
    // A recursive always_inline function cannot be inlined (gcc rejects
    // it outright); ours falls back to an ordinary call.
    s.write(
        "rec.c",
        "__attribute__((always_inline)) static int rec(int n) {\n\
             return n <= 0 ? 0 : rec(n - 1) + 1;\n\
         }\n\
         int main(void) { return rec(4) == 4 ? 0 : 1; }\n",
    );
    chellsey(&s.0, &["rec.c", "-o", "prog_rec"]);
    assert_eq!(exit_code(&s.0.join("prog_rec")), 0);
    chellsey(&s.0, &["ai.c", "-o", "prog0"]);
    assert_eq!(exit_code(&s.0.join("prog0")), 0);
    chellsey(&s.0, &["-O2", "ai.c", "-o", "prog2"]);
    assert_eq!(exit_code(&s.0.join("prog2")), 0);
}

// An atomic object libatomic accesses (here 24 bytes) makes the driver
// link `-latomic` after every input, whichever translation unit needs it;
// a link no unit needs it for does not depend on libatomic.
#[test]
fn links_libatomic_only_when_a_unit_needs_it() {
    let s = Scratch::new("libatomic_link");
    s.write(
        "big.c",
        "struct S24 { long a, b, c; };\n\
         static _Atomic struct S24 g;\n\
         long big(long x) {\n\
             g = (struct S24){ x, x + 1, x + 2 };\n\
             struct S24 v = g;\n\
             return v.c;\n\
         }\n",
    );
    s.write(
        "main.c",
        "long big(long);\n\
         int main(void) { _Atomic int i = 1; i += 1; return (int)big(i) - 4; }\n",
    );
    s.write(
        "plain.c",
        "int main(void) { _Atomic long n = 3; return (int)--n - 2; }\n",
    );
    chellsey(&s.0, &["main.c", "big.c", "-o", "prog"]);
    assert_eq!(exit_code(&s.0.join("prog")), 0);
    chellsey(&s.0, &["plain.c", "-o", "plain"]);
    assert_eq!(exit_code(&s.0.join("plain")), 0);
    let needs = |name: &str| {
        let bytes = fs::read(s.0.join(name)).unwrap();
        bytes.windows(9).any(|w| w == b"libatomic")
    };
    assert!(needs("prog"));
    assert!(!needs("plain"));
}

#[test]
fn oversized_decimal_constant_warns_and_errors_under_pedantic_errors() {
    let s = Scratch::new("oversized_decimal");
    s.write(
        "big.c",
        "int main(void) {\n\
             return _Generic(18446744073709551615, __int128: 0, default: 1)\n\
                 + _Generic(9223372036854775808L, __int128: 0, default: 1)\n\
                 + _Generic(18446744073709551615LL, __int128: 0, default: 1);\n\
         }\n",
    );
    for std in ["-std=gnu17", "-std=c17"] {
        let out = chellsey(&s.0, &[std, "big.c", "-o", "prog"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("integer constant is so large that it is unsigned"),
            "{std}: {stderr}"
        );
        assert_eq!(exit_code(&s.0.join("prog")), 0);
        let err = Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args([std, "-pedantic-errors", "-c", "big.c"])
            .output()
            .expect("execute compiler");
        assert!(!err.status.success(), "{std} -pedantic-errors should fail");
        let err_stderr = String::from_utf8_lossy(&err.stderr);
        assert!(
            err_stderr.contains("integer constant is so large that it is unsigned"),
            "{std} -pedantic-errors: {err_stderr}"
        );
    }
}

#[test]
fn discarded_qualifiers_warn_and_error_under_pedantic_errors() {
    let s = Scratch::new("discarded_qualifiers");
    s.write(
        "discard.c",
        "static char *id(const char *p) { return p; }\n\
         static int take(char *p) { return p != 0; }\n\
         int main(void) {\n\
             const char *s = \"x\";\n\
             char *p = s;\n\
             char *q; q = s;\n\
             char *r = id(s);\n\
             return !(p == q && q == r && take(s));\n\
         }\n",
    );
    let out = chellsey(&s.0, &["-std=gnu23", "discard.c", "-o", "prog"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for expected in [
        "initialization discards 'const' qualifier from pointer target type",
        "assignment discards 'const' qualifier from pointer target type",
        "passing argument 1 discards 'const' qualifier from pointer target type",
        "return discards 'const' qualifier from pointer target type",
    ] {
        assert!(stderr.contains(expected), "missing `{expected}`: {stderr}");
    }
    assert_eq!(exit_code(&s.0.join("prog")), 0);
    let err = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-std=gnu23", "-pedantic-errors", "-c", "discard.c"])
        .output()
        .expect("execute compiler");
    assert!(!err.status.success(), "-pedantic-errors should fail");
    let err_stderr = String::from_utf8_lossy(&err.stderr);
    assert!(
        err_stderr.contains("discards 'const' qualifier from pointer target type"),
        "{err_stderr}"
    );
    // Deeper qualifier differences are not downgraded: `char **` to
    // `const char **` remains a hard error without -pedantic-errors.
    s.write(
        "nested.c",
        "int main(void) { char *q = 0; const char **p = &q; return p != 0; }\n",
    );
    let err = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-std=gnu23", "-c", "nested.c"])
        .output()
        .expect("execute compiler");
    assert!(
        !err.status.success(),
        "nested qualifier mismatch should fail"
    );
}

#[test]
fn macro_redefinition_warns_and_errors_under_pedantic_errors() {
    let s = Scratch::new("macro_redefined");
    s.write(
        "redef.c",
        "#define X 1\n#define X 2\nint main(void) { return X != 2; }\n",
    );
    let out = chellsey(&s.0, &["-std=gnu23", "redef.c", "-o", "prog"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("\"X\" redefined"), "{stderr}");
    assert_eq!(exit_code(&s.0.join("prog")), 0, "the later definition wins");
    let err = Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .current_dir(&s.0)
        .args(["-std=gnu23", "-pedantic-errors", "-c", "redef.c"])
        .output()
        .expect("execute compiler");
    assert!(!err.status.success(), "-pedantic-errors should fail");
    assert!(
        String::from_utf8_lossy(&err.stderr).contains("\"X\" redefined"),
        "{}",
        String::from_utf8_lossy(&err.stderr)
    );
    // An identical redefinition is silent.
    s.write(
        "same.c",
        "#define X 1\n#define X 1\nint main(void) { return X != 1; }\n",
    );
    let out = chellsey(&s.0, &["-std=gnu23", "same.c", "-o", "prog"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("redefined"), "{stderr}");
    assert_eq!(exit_code(&s.0.join("prog")), 0);
}

#[test]
fn non_utf8_source_bytes_are_preserved_in_literals() {
    // Legacy-encoded source text (oniguruma's testc.c carries raw
    // EUC-JP bytes in string literals): gcc reads source as bytes, so
    // the byte values survive into narrow string literals. A file that
    // is not valid UTF-8 must not be a hard error.
    let s = Scratch::new("nonutf8");
    let mut src = b"int main(void) { const unsigned char *s = (const unsigned char *)\"".to_vec();
    src.extend([0xa4, 0xa2]);
    src.extend_from_slice(b"\"; return !(s[0] == 164 && s[1] == 162 && s[2] == 0); }");
    fs::write(s.0.join("bad.c"), &src).unwrap();
    let out = chellsey(&s.0, &["-std=gnu23", "bad.c", "-o", "prog"]);
    assert_eq!(
        exit_code(&s.0.join("prog")),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Invalid bytes in comments are likewise accepted.
    let mut src = b"/* ".to_vec();
    src.extend([0xa4, 0xa2, 0xff]);
    src.extend_from_slice(b" */ int main(void) { return 0; }");
    fs::write(s.0.join("comment.c"), &src).unwrap();
    let out = chellsey(&s.0, &["-std=gnu23", "comment.c", "-o", "prog"]);
    assert_eq!(
        exit_code(&s.0.join("prog")),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn freestanding_hosted_and_no_builtin_flags_match_gcc() {
    let s = Scratch::new("freestanding");
    s.write("empty.c", "");
    s.write(
        "creal.c",
        "double creal(double _Complex);\n\
         double f(double _Complex z) { return creal(z); }\n",
    );

    let dump_macros = |flags: &[&str]| {
        let mut args = flags.to_vec();
        args.extend(["-dM", "-E", "empty.c"]);
        String::from_utf8(chellsey(&s.0, &args).stdout).unwrap()
    };

    let hosted = dump_macros(&["-std=gnu17"]);
    assert!(hosted.contains("#define __STDC_HOSTED__ 1\n"), "{hosted}");
    assert!(hosted.contains("#define __STDC_IEC_559__ 1\n"), "{hosted}");
    assert!(
        hosted.contains("#define __GCC_IEC_559_COMPLEX 2\n"),
        "{hosted}"
    );

    for flags in [
        &["-std=gnu17", "-ffreestanding"][..],
        &["-std=gnu17", "-fno-hosted"][..],
        &["-std=gnu17", "-fhosted", "-ffreestanding"][..],
    ] {
        let free = dump_macros(flags);
        assert!(
            free.contains("#define __STDC_HOSTED__ 0\n"),
            "{flags:?}: {free}"
        );
        assert!(!free.contains("__STDC_IEC_559__"), "{flags:?}: {free}");
        assert!(!free.contains("__STDC_ISO_10646__"), "{flags:?}: {free}");
        assert!(
            free.contains("#define __GCC_IEC_559_COMPLEX 2\n"),
            "{flags:?}: {free}"
        );
    }

    for flags in [
        &["-std=gnu17", "-fhosted"][..],
        &["-std=gnu17", "-ffreestanding", "-fhosted"][..],
        &["-std=gnu17", "-ffreestanding", "-fno-freestanding"][..],
        &["-std=gnu17", "-fno-builtin"][..],
    ] {
        let m = dump_macros(flags);
        assert!(m.contains("#define __STDC_HOSTED__ 1\n"), "{flags:?}: {m}");
        assert!(m.contains("#define __STDC_IEC_559__ 1\n"), "{flags:?}: {m}");
    }

    // `-fno-builtin` and `-ffreestanding` suppress inline expansion of `creal`,
    // while default hosted mode (or `-ffreestanding -fbuiltin`) expands it.
    let hir_for = |flags: &[&str]| {
        let mut args = flags.to_vec();
        args.extend(["--dump=hir", "-c", "creal.c"]);
        String::from_utf8(chellsey(&s.0, &args).stdout).unwrap()
    };
    assert!(!hir_for(&[]).contains("call f64 @creal("));
    assert!(hir_for(&["-fno-builtin"]).contains("call f64 @creal("));
    assert!(hir_for(&["-ffreestanding"]).contains("call f64 @creal("));
    assert!(!hir_for(&["-ffreestanding", "-fbuiltin"]).contains("call f64 @creal("));
}

#[test]
fn bit_builtins_inline_without_libgcc_helper_references() {
    let s = Scratch::new("inline_bitops");
    s.write(
        "bits.c",
        "unsigned short b16(unsigned short x) { return __builtin_bswap16(x); }\n\
         unsigned b32(unsigned x) { return __builtin_bswap32(x); }\n\
         unsigned long b64(unsigned long x) { return __builtin_bswap64(x); }\n\
         int c32(unsigned x) { return __builtin_clz(x) + __builtin_ctz(x) + __builtin_popcount(x) + __builtin_parity(x); }\n\
         int c64(unsigned long x) { return __builtin_clzl(x) + __builtin_ctzl(x) + __builtin_popcountl(x) + __builtin_parityl(x); }\n\
         int c64ll(unsigned long long x) { return __builtin_clzll(x) + __builtin_ctzll(x) + __builtin_popcountll(x) + __builtin_parityll(x); }\n\
         int f(int x, long y, long long z) { return __builtin_ffs(x) + __builtin_ffsl(y) + __builtin_ffsll(z); }\n",
    );
    for opt in ["-O0", "-O2"] {
        let obj = format!("bits{opt}.o");
        chellsey(&s.0, &[opt, "-ffreestanding", "-c", "bits.c", "-o", &obj]);
        let bytes = fs::read(s.0.join(&obj)).unwrap();
        for helper in [
            b"__bswapsi2".as_slice(),
            b"__bswapdi2",
            b"__clzdi2",
            b"__ctzdi2",
            b"__popcountdi2",
            b"__paritydi2",
            b"__ffsdi2",
        ] {
            assert!(
                !bytes.windows(helper.len()).any(|w| w == helper),
                "{opt}: object still references {}",
                String::from_utf8_lossy(helper)
            );
        }
    }
}

// `-fsyntax-only`: front-end diagnostics and exit status as gcc,
// but no object or executable is ever produced (and `-o` is ignored).
#[test]
fn syntax_only_checks_without_output() {
    let s = Scratch::new("syntax-only");
    s.write("good.c", "int main(void) { return 0; }\n");
    s.write("bad.c", "int main(void) { return x; }\n");
    s.write("big.c", "void f(void) { char a[1L << 40]; a[0] = 1; }\n");

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .current_dir(&s.0)
            .args(args)
            .output()
            .expect("execute compiler")
    };

    // good input: exit 0, no a.out, no object from -o either
    let out = run(&["-std=gnu17", "-fsyntax-only", "good.c"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!s.0.join("a.out").exists());
    let out = run(&["-std=gnu17", "-fsyntax-only", "-o", "out.o", "good.c"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!s.0.join("out.o").exists());
    // -c does not revive output under -fsyntax-only
    let out = run(&["-std=gnu17", "-fsyntax-only", "-c", "good.c", "-o", "out.o"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!s.0.join("out.o").exists());
    // -o with several inputs is silently ignored, as gcc
    let out = run(&[
        "-std=gnu17",
        "-fsyntax-only",
        "-o",
        "out.o",
        "good.c",
        "big.c",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!s.0.join("out.o").exists());
    // errors still fail with diagnostics, and no output appears
    let out = run(&["-std=gnu17", "-fsyntax-only", "bad.c"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("use of undeclared identifier `x`"),
        "{stderr}"
    );
    assert!(!s.0.join("a.out").exists());
    // a frame the backend would reject is fine at the syntax stage
    let out = run(&["-std=gnu17", "-fsyntax-only", "big.c"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!s.0.join("big.o").exists());
    // -E wins over -fsyntax-only, as gcc
    let out = run(&["-std=gnu17", "-fsyntax-only", "-E", "good.c"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("int main"));
}

// At -O2, fortified string calls whose length and destination size
// are known constants fold to the plain functions (as gcc); a known
// overflow warns at compile time and keeps the checked call.
#[test]
fn fortify_checked_calls_fold_at_o2() {
    let s = Scratch::new("chk-fold");
    s.write(
        "fit.c",
        "#include <stdio.h>\n\
         #include <string.h>\n\
         int main(void) {\n\
             char d[8]; memcpy(d, \"ab\", 3);\n\
             char e[4]; memset(e, 'x', 4);\n\
             char f[4]; strcpy(f, \"abc\");\n\
             char g[8]; snprintf(g, sizeof g, \"%d\", 7);\n\
             return d[0] != 'a' || e[0] != 'x' || f[0] != 'a' || g[0] != '7';\n\
         }\n",
    );
    s.write(
        "over.c",
        "#include <string.h>\n\
         int main(void) { char d[4]; memcpy(d, \"abcdefgh\", 8); return d[0]; }\n",
    );
    let fortify = ["-D_FORTIFY_SOURCE=2"];

    // fits: no __*_chk references except the variadic __snprintf_chk,
    // which gcc also keeps; the program runs correctly
    let mut args: Vec<&str> = vec!["-std=gnu17", "-O2"];
    args.extend(fortify);
    args.extend(["-o", "fit", "fit.c"]);
    chellsey(&s.0, &args);
    assert_eq!(exit_code(&s.0.join("fit")), 0);
    let bytes = fs::read(s.0.join("fit")).unwrap();
    for folded in [b"__memcpy_chk".as_slice(), b"__memset_chk", b"__strcpy_chk"] {
        assert!(
            !bytes.windows(folded.len()).any(|w| w == folded),
            "still references {}",
            String::from_utf8_lossy(folded)
        );
    }
    assert!(
        bytes
            .windows(b"__snprintf_chk".len())
            .any(|w| w == b"__snprintf_chk")
    );

    // known overflow: the -Wstringop-overflow warning, and the checked
    // call stays (it aborts at run time, as gcc's does)
    let mut args: Vec<&str> = vec!["-std=gnu17", "-O2"];
    args.extend(fortify);
    args.extend(["-o", "over", "over.c"]);
    let out = chellsey(&s.0, &args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "`__builtin___memcpy_chk` writing 8 bytes into a region of size 4 overflows the destination"
        ),
        "{stderr}"
    );
    let bytes = fs::read(s.0.join("over")).unwrap();
    assert!(
        bytes
            .windows(b"__memcpy_chk".len())
            .any(|w| w == b"__memcpy_chk")
    );
}
