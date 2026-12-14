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
