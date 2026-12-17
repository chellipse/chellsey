//! Complex arithmetic where gcc and clang take different paths, so the
//! differential corpus (which also compares clang) cannot pin it: Annex G
//! infinities and NaNs through `*` and `/`, whose recovery gcc leaves to
//! libgcc, checked here against gcc alone at -O0 and -O2.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::path::PathBuf;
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
            "{}-complex-{name}-{}-{nonce}",
            env!("CARGO_PKG_NAME"),
            std::process::id()
        )));
        fs::create_dir(&scratch.0).unwrap();
        scratch
    }
}

fn run(command: &mut Command) -> Output {
    let output = command.output().expect("execute compiler or probe");
    assert!(
        output.status.success(),
        "{command:?}: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    output
}

// Build `source` with gcc and with chellsey (at -O0 and -O2, linked by
// gcc) and check every build prints what gcc's does.
fn matches_gcc(name: &str, source: &str) {
    let scratch = Scratch::new(name);
    let src = scratch.0.join("prog.c");
    fs::write(&src, source).unwrap();
    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let link = |input: &PathBuf, output: &PathBuf, opt: &str| {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", opt, "-Wl,-z,noexecstack"])
            .arg(input)
            .arg("-o")
            .arg(output)
            .arg("-lm"));
    };
    let reference = scratch.0.join("reference");
    link(&src, &reference, "-O0");
    let expected = run(&mut Command::new(&reference)).stdout;
    let reference2 = scratch.0.join("reference2");
    link(&src, &reference2, "-O2");
    assert_eq!(
        String::from_utf8_lossy(&run(&mut Command::new(&reference2)).stdout),
        String::from_utf8_lossy(&expected),
        "gcc -O0 and -O2 disagree"
    );
    for opt in ["-O0", "-O2"] {
        let object = scratch.0.join(format!("prog{opt}.o"));
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .arg(opt)
            .arg(&src)
            .arg("-o")
            .arg(&object));
        let ours = scratch.0.join(format!("ours{opt}"));
        link(&object, &ours, "-O0");
        let actual = run(&mut Command::new(&ours)).stdout;
        assert_eq!(
            String::from_utf8_lossy(&actual),
            String::from_utf8_lossy(&expected),
            "chellsey {opt}"
        );
    }
}

// Infinite and NaN operands of `*` and `/` (Annex G.5.1): the inline
// product of two complex values is kept unless both its parts are NaN,
// when libgcc recovers the infinities; division always goes through
// libgcc, a real dividend with a zero imaginary part.
#[test]
fn annex_g_multiplication_and_division_match_gcc() {
    matches_gcc(
        "annex-g",
        r#"
#include <math.h>
#include <stdio.h>

typedef float _Complex fc;
typedef double _Complex dc;

volatile double inf = INFINITY, nan_ = NAN, zero = 0.0, one = 1.0;
volatile float finf = INFINITY, fnan = NAN, fzero = 0.0f;

static dc mk(double a, double b) { return __builtin_complex(a, b); }
static fc mkf(float a, float b) { return __builtin_complex(a, b); }
static void show(const char *what, dc z) { printf("%s: %a %a\n", what, __real__ z, __imag__ z); }
static void showf(const char *what, fc z) {
    printf("%s: %a %a\n", what, (double)__real__ z, (double)__imag__ z);
}

int main(void) {
    double vals[] = {inf, -inf, nan_, zero, -zero, one, -2.5};
    int n = sizeof vals / sizeof vals[0];
    for (int i = 0; i < n; i++)
        for (int j = 0; j < n; j++) {
            dc x = mk(vals[i], vals[j]);
            dc p = x * mk(one, 2.0), q = mk(inf, one) * x;
            dc r = x / mk(one, -3.0), s = mk(one, one) / x;
            printf("%d %d: ", i, j);
            show("p", p);
            show("   q", q);
            show("   r", r);
            show("   s", s);
            show("   real/x", 2.0 / x);
            show("   x/real", x / -4.0);
            show("   real*x", inf * x);
        }
    showf("f inf*nan", mkf(finf, fnan) * mkf(2.0f, 0.0f));
    showf("f nan*nan", mkf(fnan, fnan) * mkf(finf, 1.0f));
    showf("f /0", mkf(1.0f, 2.0f) / mkf(fzero, fzero));
    showf("f /inf", mkf(1.0f, 2.0f) / mkf(finf, fnan));
    dc z = mk(inf, nan_);
    z *= mk(one, one);
    show("z *=", z);
    z = mk(one, one);
    z /= mk(zero, zero);
    show("z /=", z);
    double d = 3.0;
    d /= mk(zero, zero);
    printf("d /= %a\n", d);
    return 0;
}
"#,
    );
}

// glibc's <complex.h> functions from libm (which the corpus does not
// link), called directly and through <tgmath.h>: both builds call the
// same libm, so the results agree exactly when the arguments and results
// cross the call as gcc passes them.
#[test]
fn complex_h_and_tgmath_call_libm_as_gcc_does() {
    matches_gcc(
        "libm",
        r#"
#include <complex.h>
#include <math.h>
#include <stdio.h>
#include <tgmath.h>

static void show(const char *what, double complex z) {
    printf("%s: %a %a\n", what, creal(z), cimag(z));
}
static void showf(const char *what, float complex z) {
    printf("%s: %a %a\n", what, (double)crealf(z), (double)cimagf(z));
}
static void showl(const char *what, long double complex z) {
    printf("%s: %La %La\n", what, creall(z), cimagl(z));
}

// opaque, so gcc -O2 cannot fold the calls (exactly, unlike libm)
static volatile double v[] = {3.0, 4.0, -4.0, -0.0, 0.5, 1.0, INFINITY, -2.0};
static volatile float vf[] = {0.5f, -1.5f};
static volatile long double vl[] = {-2.0L, 0.25L};

int main(void) {
    double complex z = CMPLX(v[0], v[1]);
    float complex f = CMPLXF(vf[0], vf[1]);
    long double complex l = CMPLXL(vl[0], vl[1]);
    printf("cabs: %a %a %La\n", cabs(z), (double)cabsf(f), cabsl(l));
    printf("carg: %a %a %La\n", carg(z), (double)cargf(f), cargl(l));
    show("cexp", cexp(z));
    showf("cexpf", cexpf(f));
    showl("cexpl", cexpl(l));
    show("clog", clog(z));
    show("csqrt", csqrt(CMPLX(v[2], v[3])));
    show("cpow", cpow(z, CMPLX(v[4], v[5])));
    show("cproj", cproj(CMPLX(v[6], v[7])));
    show("cproj finite", cproj(z));
    show("csin", csin(z));
    showl("ccoshl", ccoshl(l));
    showf("catanf", catanf(f));
    // <tgmath.h> picks the complex function for a complex argument
    show("sqrt(z)", sqrt(z));
    showf("exp(f)", exp(f));
    showl("log(l)", log(l));
    show("pow(z, z)", pow(z, z));
    printf("fabs: %a %a %La\n", fabs(z), (double)fabs(f), fabs(l));
    show("sin(z)", sin(z));
    showf("acos(f)", acos(f));
    printf("real: %a %a\n", sqrt(v[0]), (double)exp(vf[0]));
    return 0;
}
"#,
    );
}

// A bit-field with a complex right operand computes in the complex type
// and stores the converted real part (clang 21 miscompiles this).
#[test]
fn bit_field_compound_assignment_of_a_complex_value_matches_gcc() {
    matches_gcc(
        "bit-field",
        r#"
#include <stdio.h>

struct Bits {
    int lo : 5;
    unsigned hi : 7;
    long long wide : 40;
};

int main(void) {
    struct Bits b = {3, 100, -5};
    b.lo += 1.0 + 4.0i;
    b.hi -= 1.5 + 1.0i;
    b.wide *= 2.0 - 3.0i;
    printf("%d %u %lld\n", b.lo, b.hi, (long long)b.wide);
    int v = (b.lo -= 0.5 + 0.5i);
    unsigned w = b.hi++;
    printf("%d %d %u %u\n", v, b.lo, w, b.hi);
    return 0;
}
"#,
    );
}
