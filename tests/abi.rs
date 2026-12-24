//! Exercise SysV AMD64 integer ABI boundaries against GCC in both directions:
//! GCC calling chellsey and chellsey calling GCC with narrow and wide scalars.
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
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "{}-abi-{}-{nonce}",
            env!("CARGO_PKG_NAME"),
            std::process::id()
        )));
        fs::create_dir(&scratch.0).unwrap();
        scratch
    }
}

fn run(command: &mut Command) -> Output {
    let output = command.output().expect("execute compiler or ABI probe");
    assert!(
        output.status.success(),
        "{command:?}: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    output
}

#[test]
fn sysv_integer_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    fs::write(
        &chellsey_src,
        r#"
signed char gcc_ret_sc(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f);
unsigned char gcc_ret_uc(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f);
short gcc_ret_ss(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f);
unsigned short gcc_ret_us(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f);
int gcc_ret_si(long a, unsigned long b, int c, unsigned int d, short e, unsigned char f);
unsigned int gcc_ret_ui(long a, unsigned long b, int c, unsigned int d, short e, unsigned char f);
void gcc_void_side_effect(int *out, int a, int b, int c, int d, int e);

int call_gcc_all(void) {
    signed char sc = gcc_ret_sc(-5, 250, -1000, 60000, -70000, 3000000000u);
    if (sc != -5) return 1;
    unsigned char uc = gcc_ret_uc(-5, 250, -1000, 60000, -70000, 3000000000u);
    if (uc != 250) return 2;
    short ss = gcc_ret_ss(-5, 250, -1000, 60000, -70000, 3000000000u);
    if (ss != -1000) return 3;
    unsigned short us = gcc_ret_us(-5, 250, -1000, 60000, -70000, 3000000000u);
    if (us != 60000) return 4;
    int si = gcc_ret_si(-1234567890123l, 0x8000000000000000ul, -42, 4000000000u, -300, 200);
    if (si != -42) return 5;
    unsigned int ui = gcc_ret_ui(-1234567890123l, 0x8000000000000000ul, -42, 4000000000u, -300, 200);
    if (ui != 4000000000u) return 6;
    int sink = 0;
    gcc_void_side_effect(&sink, 1, 2, 3, 4, 5);
    if (sink != 15) return 7;
    return 0;
}

signed char chellsey_ret_sc(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f) {
    if (b != 200 || c != -500 || d != 50000 || e != -100000 || f != 3000000000u) return 0;
    return a;
}

unsigned short chellsey_ret_us(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f) {
    if (a != -7 || b != 200 || c != -500 || e != -100000 || f != 3000000000u) return 0;
    return d;
}

unsigned int chellsey_ret_ui(long a, unsigned long b, int c, unsigned int d, short e, unsigned char f) {
    if (a != -9999999999l || b != 0xfffffffffffffffful || c != -9 || e != -12 || f != 255) return 0;
    return d;
}
"#,
    )
    .unwrap();

    fs::write(
        &driver_src,
        r#"
#include <stdint.h>
#include <stdio.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

int call_gcc_all(void);
signed char chellsey_ret_sc(signed char, unsigned char, short, unsigned short, int, unsigned int);
unsigned short chellsey_ret_us(signed char, unsigned char, short, unsigned short, int, unsigned int);
unsigned int chellsey_ret_ui(long, unsigned long, int, unsigned int, short, unsigned char);

signed char gcc_ret_sc(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f) {
    if (b != 250 || c != -1000 || d != 60000 || e != -70000 || f != 3000000000u) return 0;
    return a;
}
unsigned char gcc_ret_uc(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f) {
    if (a != -5 || c != -1000 || d != 60000 || e != -70000 || f != 3000000000u) return 0;
    return b;
}
short gcc_ret_ss(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f) {
    if (a != -5 || b != 250 || d != 60000 || e != -70000 || f != 3000000000u) return 0;
    return c;
}
unsigned short gcc_ret_us(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f) {
    if (a != -5 || b != 250 || c != -1000 || e != -70000 || f != 3000000000u) return 0;
    return d;
}
int gcc_ret_si(long a, unsigned long b, int c, unsigned int d, short e, unsigned char f) {
    if (a != -1234567890123l || b != 0x8000000000000000ul || d != 4000000000u || e != -300 || f != 200) return 0;
    return c;
}
unsigned int gcc_ret_ui(long a, unsigned long b, int c, unsigned int d, short e, unsigned char f) {
    if (a != -1234567890123l || b != 0x8000000000000000ul || c != -42 || e != -300 || f != 200) return 0;
    return d;
}
void gcc_void_side_effect(int *out, int a, int b, int c, int d, int e) {
    *out = a + b + c + d + e;
}

int main(void) {
    CHECK(call_gcc_all() == 0);
    CHECK(chellsey_ret_sc(-7, 200, -500, 50000, -100000, 3000000000u) == -7);
    CHECK(chellsey_ret_us(-7, 200, -500, 50000, -100000, 3000000000u) == 50000);
    CHECK(chellsey_ret_ui(-9999999999l, 0xfffffffffffffffful, -9, 3500000000u, -12, 255) == 3500000000u);
    puts("abi OK");
    return 0;
}
"#,
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

#[test]
fn sysv_stack_args_match_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    fs::write(
        &chellsey_src,
        r#"
long gcc_stack7(int a, int b, int c, int d, int e, int f, signed char g);
long gcc_stack8(int a, int b, int c, int d, int e, int f, short g, unsigned short h);
long gcc_stack9(int a, int b, int c, int d, int e, int f, signed char g, long h, int *out);

int call_gcc_stack_args(void) {
    long r7 = gcc_stack7(1, 2, 3, 4, 5, 6, -19);
    if (r7 != 1 * 1 + 2 * 2 + 3 * 3 + 4 * 4 + 5 * 5 + 6 * 6 + (-19l) * 7) return 1;

    long r8 = gcc_stack8(2, 3, 5, 7, 11, 13, -300, 60000);
    if (r8 != 2 * 1 + 3 * 2 + 5 * 3 + 7 * 4 + 11 * 5 + 13 * 6 + (-300l) * 7 + 60000l * 8) return 2;

    int sink = 10;
    long r9 = gcc_stack9(3, 1, 4, 1, 5, 9, -7, -10000000000l, &sink);
    if (sink != 99) return 3;
    if (r9 != 3 * 1 + 1 * 2 + 4 * 3 + 1 * 4 + 5 * 5 + 9 * 6 + (-7l) * 7 + (-10000000000l) * 8) return 4;

    int acc = 0;
    for (int i = 1; i <= 4; ++i) {
        int slot = i * 5;
        long a = gcc_stack7(i, i + 1, i + 2, i + 3, i + 4, i + 5, (signed char)(-i));
        long b = gcc_stack8(i, i + 1, i + 2, i + 3, i + 4, i + 5, (short)(-i * 10), (unsigned short)(i * 100));
        long c = gcc_stack9(i, i + 1, i + 2, i + 3, i + 4, i + 5, (signed char)(-i), (long)(-i * 1000), &slot);
        if (slot != i * 5 + 89) return 5;
        acc += (int)((a + b + c) % 97);
    }
    if (acc == 0) return 6;
    return 0;
}

long chellsey_stack7(int a, int b, int c, int d, int e, int f, signed char g) {
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + (long)d * 4 + (long)e * 5 + (long)f * 6 + (long)g * 7;
}

long chellsey_stack8(int a, int b, int c, int d, int e, int f, short g, unsigned short h) {
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + (long)d * 4 + (long)e * 5 + (long)f * 6 + (long)g * 7 + (long)h * 8;
}

long chellsey_stack9(int a, int b, int c, int d, int e, int f, signed char g, long h, int *out) {
    *out += 42;
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + (long)d * 4 + (long)e * 5 + (long)f * 6 + (long)g * 7 + h * 8;
}

long chellsey_bridge7_to_9(int a, int b, int c, int d, int e, int f, signed char g) {
    int sink = 1;
    long r = gcc_stack9(f, e, d, c, b, a, g, (long)g * 1000l, &sink);
    if (sink != 90) return -1;
    return r + (long)g * 13;
}
"#,
    )
    .unwrap();

    fs::write(
        &driver_src,
        r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

int call_gcc_stack_args(void);
long chellsey_stack7(int, int, int, int, int, int, signed char);
long chellsey_stack8(int, int, int, int, int, int, short, unsigned short);
long chellsey_stack9(int, int, int, int, int, int, signed char, long, int *);
long chellsey_bridge7_to_9(int, int, int, int, int, int, signed char);

static void assert_aligned_stack(long tag) {
    // System V AMD64 psABI §3.2.2: aligned local and snprintf SSE spills fault or
    // misalign if the caller violated 16-byte %rsp alignment at `call`.
    _Alignas(16) volatile unsigned char probe[16];
    if (((uintptr_t)probe & 15) != 0) {
        fprintf(stderr, "misaligned stack on entry (%ld)\n", tag);
        abort();
    }
    char buf[64];
    snprintf(buf, sizeof(buf), "align=%ld", tag);
}

long gcc_stack7(int a, int b, int c, int d, int e, int f, signed char g) {
    assert_aligned_stack(7);
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + (long)d * 4 + (long)e * 5 + (long)f * 6 + (long)g * 7;
}

long gcc_stack8(int a, int b, int c, int d, int e, int f, short g, unsigned short h) {
    assert_aligned_stack(8);
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + (long)d * 4 + (long)e * 5 + (long)f * 6 + (long)g * 7 + (long)h * 8;
}

long gcc_stack9(int a, int b, int c, int d, int e, int f, signed char g, long h, int *out) {
    assert_aligned_stack(9);
    *out += 89;
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + (long)d * 4 + (long)e * 5 + (long)f * 6 + (long)g * 7 + h * 8;
}

int main(void) {
    CHECK(call_gcc_stack_args() == 0);

    CHECK(chellsey_stack7(1, 2, 3, 4, 5, 6, -19) ==
          1 * 1 + 2 * 2 + 3 * 3 + 4 * 4 + 5 * 5 + 6 * 6 + (-19l) * 7);
    CHECK(chellsey_stack8(2, 3, 5, 7, 11, 13, -300, 60000) ==
          2 * 1 + 3 * 2 + 5 * 3 + 7 * 4 + 11 * 5 + 13 * 6 + (-300l) * 7 + 60000l * 8);

    int sink = 5;
    CHECK(chellsey_stack9(3, 1, 4, 1, 5, 9, -7, -10000000000l, &sink) ==
          3 * 1 + 1 * 2 + 4 * 3 + 1 * 4 + 5 * 5 + 9 * 6 + (-7l) * 7 + (-10000000000l) * 8);
    CHECK(sink == 47);

    long expected_bridge =
        6 * 1 + 5 * 2 + 4 * 3 + 3 * 4 + 2 * 5 + 1 * 6 + (-11l) * 7 + (-11000l) * 8 + (-11l) * 13;
    CHECK(chellsey_bridge7_to_9(1, 2, 3, 4, 5, 6, -11) == expected_bridge);

    puts("abi stack OK");
    return 0;
}
"#,
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

#[test]
fn sysv_narrow_int_normalization_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    fs::write(
        &chellsey_src,
        r#"
// External (declared-only) callees returning narrow types with poisoned upper bits.
signed char dirty_ret_sc(void);
unsigned char dirty_ret_uc(void);
_Bool dirty_ret_bool_true(void);
_Bool dirty_ret_bool_false(void);
short dirty_ret_ss(void);
unsigned short dirty_ret_us(void);
int dirty_ret_si(void);
unsigned int dirty_ret_ui(void);

// External (declared-only) callees inspecting caller-extended 32-bit slots
// in registers and on the stack (>6 args).
int observe_raw_regs(signed char a, unsigned char b, _Bool c, short d, unsigned short e, _Bool f);
int observe_raw_stack(
    long x1, long x2, long x3, long x4, long x5, long x6,
    signed char a, unsigned char b, _Bool c, short d, unsigned short e, _Bool f
);

// External (declared-only) GCC C callee with >6 args covering all narrow types.
long gcc_ext_narrow_stack(
    signed char r0, unsigned char r1, _Bool r2, short r3, unsigned short r4, int r5,
    signed char s0, unsigned char s1, _Bool s2, short s3, unsigned short s4, int s5, unsigned int s6
);

int check_dirty_returns_from_external(void) {
    signed char sc = dirty_ret_sc();
    if ((long)sc != -5l || sc >= 0) return 1;

    unsigned char uc = dirty_ret_uc();
    if ((long)uc != 250l || uc < 200) return 2;

    _Bool bt = dirty_ret_bool_true();
    if (!bt || (long)bt != 1l) return 3;

    _Bool bf = dirty_ret_bool_false();
    if (bf || (long)bf != 0l) return 4;

    short ss = dirty_ret_ss();
    if ((long)ss != -1000l || ss >= 0) return 5;

    unsigned short us = dirty_ret_us();
    if ((long)us != 60000l || us < 50000) return 6;

    int si = dirty_ret_si();
    if ((long)si != -42l || si >= 0) return 7;

    unsigned int ui = dirty_ret_ui();
    if ((long)ui != 4000000000l || ui < 3000000000u) return 8;

    return 0;
}

int call_external_narrow_observers(long seed) {
    signed char sc = (signed char)(seed - 5);
    unsigned char uc = (unsigned char)(seed + 250);
    _Bool bt = (_Bool)(seed + 7);
    short ss = (short)(seed - 1000);
    unsigned short us = (unsigned short)(seed + 60000);
    _Bool bf = (_Bool)seed;

    if (observe_raw_regs(sc, uc, bt, ss, us, bf) != 0) return 1;
    if (observe_raw_stack(1, 2, 3, 4, 5, 6, sc, uc, bt, ss, us, bf) != 0) return 2;

    int si = (int)(seed - 42);
    unsigned int ui = (unsigned int)(seed + 4000000000u);
    long sum = gcc_ext_narrow_stack(sc, uc, bt, ss, us, si, sc, uc, bf, ss, us, si, ui);
    long expected = 2l * (-5l + 250l + (-1000l) + 60000l + (-42l)) + 1l + 0l + 4000000000l;
    if (sum != expected) return 3;
    return 0;
}

// Chellsey callees receiving poisoned upper bits in registers and stack slots.
int chellsey_check_narrow_regs(signed char a, unsigned char b, _Bool c, short d, unsigned short e, int f) {
    if ((long)a != -5l || a >= 0) return 1;
    if ((long)b != 250l) return 2;
    if (!c || (long)c != 1l) return 3;
    if ((long)d != -1000l || d >= 0) return 4;
    if ((long)e != 60000l) return 5;
    if ((long)f != -42l || f >= 0) return 6;
    return 0;
}

int chellsey_check_narrow_ui(unsigned int a, _Bool b) {
    if ((long)a != 4000000000l) return 1;
    if (b || (long)b != 0l) return 2;
    return 0;
}

int chellsey_check_narrow_stack(
    long x1, long x2, long x3, long x4, long x5, long x6,
    signed char a, unsigned char b, _Bool c, short d, unsigned short e, int f, unsigned int g
) {
    if (x1 != 1 || x2 != 2 || x3 != 3 || x4 != 4 || x5 != 5 || x6 != 6) return 10;
    if ((long)a != -5l || a >= 0) return 1;
    if ((long)b != 250l) return 2;
    if (!c || (long)c != 1l) return 3;
    if ((long)d != -1000l || d >= 0) return 4;
    if ((long)e != 60000l) return 5;
    if ((long)f != -42l || f >= 0) return 6;
    if ((long)g != 4000000000l) return 7;
    return 0;
}

// Chellsey callees returning narrow types truncated from wide inputs.
signed char chellsey_ret_narrow_sc(long x) { return (signed char)x; }
unsigned char chellsey_ret_narrow_uc(long x) { return (unsigned char)x; }
_Bool chellsey_ret_narrow_bool(long x) { return (_Bool)x; }
short chellsey_ret_narrow_ss(long x) { return (short)x; }
unsigned short chellsey_ret_narrow_us(long x) { return (unsigned short)x; }
int chellsey_ret_narrow_si(long x) { return (int)x; }
unsigned int chellsey_ret_narrow_ui(long x) { return (unsigned int)x; }
"#,
    )
    .unwrap();

    fs::write(
        &driver_src,
        r#"
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

int check_dirty_returns_from_external(void);
int call_external_narrow_observers(long seed);
int call_dirty_regs(void);
int call_dirty_ui(void);
int call_dirty_stack(void);

signed char chellsey_ret_narrow_sc(long x);
unsigned char chellsey_ret_narrow_uc(long x);
bool chellsey_ret_narrow_bool(long x);
short chellsey_ret_narrow_ss(long x);
unsigned short chellsey_ret_narrow_us(long x);
int chellsey_ret_narrow_si(long x);
unsigned int chellsey_ret_narrow_ui(long x);

__attribute__((used))
int check_raw_narrow(uint32_t a, uint32_t b, uint32_t c, uint32_t d, uint32_t e, uint32_t f) {
    if (a != (uint32_t)(int32_t)-5) return 1;
    if (b != 250u) return 2;
    if (c != 1u) return 3;
    if (d != (uint32_t)(int32_t)-1000) return 4;
    if (e != 60000u) return 5;
    if (f != 0u) return 6;
    return 0;
}

__asm__(
    // Callees returning narrow values with poisoned upper bits (valid per psABI §3.2.3).
    ".globl dirty_ret_sc\n"
    "dirty_ret_sc:\n"
    "    movabsq $0x55aa55aa55aa55fb, %rax\n"
    "    ret\n"
    ".globl dirty_ret_uc\n"
    "dirty_ret_uc:\n"
    "    movabsq $0xdeadbeefdeadbefa, %rax\n"
    "    ret\n"
    ".globl dirty_ret_bool_true\n"
    "dirty_ret_bool_true:\n"
    "    movabsq $0xdeadbeefdeadbe01, %rax\n"
    "    ret\n"
    ".globl dirty_ret_bool_false\n"
    "dirty_ret_bool_false:\n"
    "    movabsq $0xdeadbeefdeadbe00, %rax\n"
    "    ret\n"
    ".globl dirty_ret_ss\n"
    "dirty_ret_ss:\n"
    "    movabsq $0x55aa55aa55aafc18, %rax\n"
    "    ret\n"
    ".globl dirty_ret_us\n"
    "dirty_ret_us:\n"
    "    movabsq $0xdeadbeefdeadea60, %rax\n"
    "    ret\n"
    ".globl dirty_ret_si\n"
    "dirty_ret_si:\n"
    "    movl $-42, %eax\n"
    "    ret\n"
    ".globl dirty_ret_ui\n"
    "dirty_ret_ui:\n"
    "    movabsq $0xdeadbeefee6b2800, %rax\n"
    "    ret\n"

    // Observers checking that callers extend sub-int arguments to 32 bits.
    ".globl observe_raw_regs\n"
    "observe_raw_regs:\n"
    "    jmp check_raw_narrow\n"
    ".globl observe_raw_stack\n"
    "observe_raw_stack:\n"
    "    movl 8(%rsp), %edi\n"
    "    movl 16(%rsp), %esi\n"
    "    movl 24(%rsp), %edx\n"
    "    movl 32(%rsp), %ecx\n"
    "    movl 40(%rsp), %r8d\n"
    "    movl 48(%rsp), %r9d\n"
    "    jmp check_raw_narrow\n"

    // Callers passing poisoned upper bits into chellsey register and stack parameters.
    ".globl call_dirty_regs\n"
    "call_dirty_regs:\n"
    "    movabsq $0x55aa55aa55aa55fb, %rdi\n"
    "    movabsq $0xdeadbeefdeadbefa, %rsi\n"
    "    movabsq $0xdeadbeefdeadbe01, %rdx\n"
    "    movabsq $0x55aa55aa55aafc18, %rcx\n"
    "    movabsq $0xdeadbeefdeadea60, %r8\n"
    "    movl $-42, %r9d\n"
    "    jmp chellsey_check_narrow_regs\n"
    ".globl call_dirty_ui\n"
    "call_dirty_ui:\n"
    "    movabsq $0xdeadbeefee6b2800, %rdi\n"
    "    movabsq $0xdeadbeefdeadbe00, %rsi\n"
    "    jmp chellsey_check_narrow_ui\n"
    ".globl call_dirty_stack\n"
    "call_dirty_stack:\n"
    "    subq $56, %rsp\n"
    "    movabsq $0x55aa55aa55aa55fb, %rax\n"
    "    movq %rax, 0(%rsp)\n"
    "    movabsq $0xdeadbeefdeadbefa, %rax\n"
    "    movq %rax, 8(%rsp)\n"
    "    movabsq $0xdeadbeefdeadbe01, %rax\n"
    "    movq %rax, 16(%rsp)\n"
    "    movabsq $0x55aa55aa55aafc18, %rax\n"
    "    movq %rax, 24(%rsp)\n"
    "    movabsq $0xdeadbeefdeadea60, %rax\n"
    "    movq %rax, 32(%rsp)\n"
    "    movl $-42, %eax\n"
    "    movq %rax, 40(%rsp)\n"
    "    movabsq $0xdeadbeefee6b2800, %rax\n"
    "    movq %rax, 48(%rsp)\n"
    "    movl $1, %edi\n"
    "    movl $2, %esi\n"
    "    movl $3, %edx\n"
    "    movl $4, %ecx\n"
    "    movl $5, %r8d\n"
    "    movl $6, %r9d\n"
    "    call chellsey_check_narrow_stack\n"
    "    addq $56, %rsp\n"
    "    ret\n"
);

long gcc_ext_narrow_stack(
    signed char r0, unsigned char r1, bool r2, short r3, unsigned short r4, int r5,
    signed char s0, unsigned char s1, bool s2, short s3, unsigned short s4, int s5, unsigned int s6
) {
    _Alignas(16) volatile unsigned char probe[16];
    if (((uintptr_t)probe & 15) != 0) {
        fprintf(stderr, "misaligned stack on entry\n");
        abort();
    }
    return (long)r0 + (long)r1 + (long)r2 + (long)r3 + (long)r4 + (long)r5
         + (long)s0 + (long)s1 + (long)s2 + (long)s3 + (long)s4 + (long)s5 + (long)s6;
}

int main(void) {
    CHECK(check_dirty_returns_from_external() == 0);
    CHECK(call_external_narrow_observers(0) == 0);
    CHECK(call_dirty_regs() == 0);
    CHECK(call_dirty_ui() == 0);
    CHECK(call_dirty_stack() == 0);

    CHECK(chellsey_ret_narrow_sc(0x123456789abc00fbL) == -5);
    CHECK(chellsey_ret_narrow_uc(0x123456789abc00faL) == 250);
    CHECK(chellsey_ret_narrow_bool(0x100000000L) == true);
    CHECK(chellsey_ret_narrow_bool(0L) == false);
    CHECK(chellsey_ret_narrow_ss(0x123456789abcfc18L) == -1000);
    CHECK(chellsey_ret_narrow_us(0x123456789abcea60L) == 60000);
    CHECK(chellsey_ret_narrow_si(0x12345678ffffffd6L) == -42);
    CHECK(chellsey_ret_narrow_ui(0x12345678ee6b2800L) == 4000000000u);

    puts("abi narrow OK");
    return 0;
}
"#,
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

#[test]
fn sysv_adversarial_parity_r8_r9_bool_dirty_zero_and_libc() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    fs::write(
        &chellsey_src,
        r#"
// External GCC callees checking 16-byte stack alignment (movaps + _Alignas(16))
// across every stack-arg parity: 0, 1, 2, 3, 4, 5, 6, and 16 stack args.
long gcc_align6(long a0, long a1, long a2, long a3, long a4, long a5);
long gcc_align7(long a0, long a1, long a2, long a3, long a4, long a5, long s0);
long gcc_align8(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1);
long gcc_align9(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2);
long gcc_align10(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2, long s3);
long gcc_align11(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2, long s3, long s4);
long gcc_align12(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2, long s3, long s4, long s5);
long gcc_align22(
    signed char a0, unsigned char a1, short a2, unsigned short a3, signed char a4, unsigned char a5,
    _Bool s0, signed char s1, unsigned char s2, short s3, unsigned short s4, int s5,
    unsigned int s6, long s7, _Bool s8, signed char s9, unsigned char s10, short s11,
    unsigned short s12, int s13, unsigned int s14, long s15
);

// Dirty-upper-bits ZERO returns: low bits are 0, upper bits are 0xdeadbeef...
signed char dirty_zero_sc(void);
unsigned char dirty_zero_uc(void);
short dirty_zero_ss(void);
unsigned short dirty_zero_us(void);
int dirty_zero_si(void);
unsigned int dirty_zero_ui(void);

// Narrow values in r8/r9 (byte & word registers r8b/r9b/r8w/r9w).
int observe_r8_r9_bytes(long a0, long a1, long a2, long a3, signed char r8v, unsigned char r9v);
int observe_r8_r9_words(long a0, long a1, long a2, long a3, short r8v, unsigned short r9v);

// Real libc declarations.
int abs(int x);
long labs(long x);
int tolower(int c);
int toupper(int c);
void *memset(void *s, int c, unsigned long n);
int memcmp(void *a, void *b, unsigned long n);

// Empty-frame callers for every stack-arg parity.
long chellsey_empty6(void) { return gcc_align6(1, 2, 3, 4, 5, 6); }
long chellsey_empty7(void) { return gcc_align7(1, 2, 3, 4, 5, 6, 7); }
long chellsey_empty8(void) { return gcc_align8(1, 2, 3, 4, 5, 6, 7, 8); }
long chellsey_empty9(void) { return gcc_align9(1, 2, 3, 4, 5, 6, 7, 8, 9); }
long chellsey_empty10(void) { return gcc_align10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10); }
long chellsey_empty11(void) { return gcc_align11(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11); }
long chellsey_empty12(void) { return gcc_align12(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12); }

// 1-byte local + 16-byte array callers across odd/even stack args and disp32 (+128).
int chellsey_check_all(void) {
    signed char c = -3;
    char buf[32];
    memset(buf, 0x33, 32);
    char cmp[32];
    memset(cmp, 0x33, 32);
    if (memcmp(buf, cmp, 32) != 0) return 1;
    if (abs(-77) != 77 || labs(-9000000000l) != 9000000000l) return 2;
    if (tolower('M') != 'm' || toupper('q') != 'Q') return 3;

    // Directly branch on dirty-upper-bits zero returns (without storing to a local).
    if (dirty_zero_sc()) return 4;
    if (dirty_zero_uc()) return 5;
    if (dirty_zero_ss()) return 6;
    if (dirty_zero_us()) return 7;
    if (dirty_zero_si()) return 8;
    if (dirty_zero_ui()) return 9;
    if (!(!dirty_zero_sc() && !dirty_zero_ui())) return 10;

    // Exercise r8b/r9b and r8w/r9w caller normalization and encodings.
    if (observe_r8_r9_bytes(1, 2, 3, 4, c, (unsigned char)250) != 0) return 11;
    if (observe_r8_r9_words(1, 2, 3, 4, (short)-1234, (unsigned short)61234) != 0) return 12;

    long r22 = gcc_align22(
        -5, 250, -1000, 60000, -7, 200,
        (_Bool)0x100000000l, -9, 210, -2000, 55000, -70000,
        3000000000u, -10000000000l, (_Bool)0l, -128, 255, -32768,
        65535, -2000000000, 4000000000u, 9876543210l
    );
    long expected22 = -5l + 250l - 1000l + 60000l - 7l + 200l
        + 1l - 9l + 210l - 2000l + 55000l - 70000l
        + 3000000000l - 10000000000l + 0l - 128l + 255l - 32768l
        + 65535l - 2000000000l + 4000000000l + 9876543210l;
    if (r22 != expected22) return 13;

    return 0;
}

// Callee receiving narrow types in r8/r9 and 16 stack slots with poisoned upper bits.
long chellsey_recv_22(
    signed char a0, unsigned char a1, short a2, unsigned short a3, signed char a4, unsigned char a5,
    _Bool s0, signed char s1, unsigned char s2, short s3, unsigned short s4, int s5,
    unsigned int s6, long s7, _Bool s8, signed char s9, unsigned char s10, short s11,
    unsigned short s12, int s13, unsigned int s14, long s15
) {
    return (long)a0 + (long)a1 + (long)a2 + (long)a3 + (long)a4 + (long)a5
         + (long)s0 + (long)s1 + (long)s2 + (long)s3 + (long)s4 + (long)s5
         + (long)s6 + s7 + (long)s8 + (long)s9 + (long)s10 + (long)s11
         + (long)s12 + (long)s13 + (long)s14 + s15;
}
"#,
    )
    .unwrap();

    fs::write(
        &driver_src,
        r#"
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

long chellsey_empty6(void);
long chellsey_empty7(void);
long chellsey_empty8(void);
long chellsey_empty9(void);
long chellsey_empty10(void);
long chellsey_empty11(void);
long chellsey_empty12(void);
int chellsey_check_all(void);
long chellsey_recv_22(
    signed char, unsigned char, short, unsigned short, signed char, unsigned char,
    bool, signed char, unsigned char, short, unsigned short, int,
    unsigned int, long, bool, signed char, unsigned char, short,
    unsigned short, int, unsigned int, long
);

static void assert_aligned_movaps(long tag) {
    _Alignas(16) volatile unsigned char probe[16];
    if (((uintptr_t)probe & 15) != 0) {
        fprintf(stderr, "misaligned stack (%ld)\n", tag);
        abort();
    }
    // Execute an actual aligned SSE store to the stack probe (faults with SIGSEGV if misaligned).
    __asm__ volatile("pxor %%xmm0, %%xmm0\n\tmovaps %%xmm0, %0" : "=m"(probe) : : "xmm0");
}

long gcc_align6(long a0, long a1, long a2, long a3, long a4, long a5) {
    assert_aligned_movaps(6);
    return a0 + a1 + a2 + a3 + a4 + a5;
}
long gcc_align7(long a0, long a1, long a2, long a3, long a4, long a5, long s0) {
    assert_aligned_movaps(7);
    return a0 + a1 + a2 + a3 + a4 + a5 + s0;
}
long gcc_align8(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1) {
    assert_aligned_movaps(8);
    return a0 + a1 + a2 + a3 + a4 + a5 + s0 + s1;
}
long gcc_align9(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2) {
    assert_aligned_movaps(9);
    return a0 + a1 + a2 + a3 + a4 + a5 + s0 + s1 + s2;
}
long gcc_align10(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2, long s3) {
    assert_aligned_movaps(10);
    return a0 + a1 + a2 + a3 + a4 + a5 + s0 + s1 + s2 + s3;
}
long gcc_align11(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2, long s3, long s4) {
    assert_aligned_movaps(11);
    return a0 + a1 + a2 + a3 + a4 + a5 + s0 + s1 + s2 + s3 + s4;
}
long gcc_align12(long a0, long a1, long a2, long a3, long a4, long a5, long s0, long s1, long s2, long s3, long s4, long s5) {
    assert_aligned_movaps(12);
    return a0 + a1 + a2 + a3 + a4 + a5 + s0 + s1 + s2 + s3 + s4 + s5;
}
long gcc_align22(
    signed char a0, unsigned char a1, short a2, unsigned short a3, signed char a4, unsigned char a5,
    bool s0, signed char s1, unsigned char s2, short s3, unsigned short s4, int s5,
    unsigned int s6, long s7, bool s8, signed char s9, unsigned char s10, short s11,
    unsigned short s12, int s13, unsigned int s14, long s15
) {
    assert_aligned_movaps(22);
    return (long)a0 + (long)a1 + (long)a2 + (long)a3 + (long)a4 + (long)a5
         + (long)s0 + (long)s1 + (long)s2 + (long)s3 + (long)s4 + (long)s5
         + (long)s6 + s7 + (long)s8 + (long)s9 + (long)s10 + (long)s11
         + (long)s12 + (long)s13 + (long)s14 + s15;
}

__attribute__((used))
int check_r8_r9_bytes(uint32_t r8v, uint32_t r9v) {
    if (r8v != (uint32_t)(int32_t)-3) return 1;
    if (r9v != 250u) return 2;
    return 0;
}

__attribute__((used))
int check_r8_r9_words(uint32_t r8v, uint32_t r9v) {
    if (r8v != (uint32_t)(int32_t)-1234) return 1;
    if (r9v != 61234u) return 2;
    return 0;
}

__asm__(
    ".globl dirty_zero_sc\n"
    "dirty_zero_sc:\n"
    "    movabsq $0xdeadbeefdeadbe00, %rax\n"
    "    ret\n"
    ".globl dirty_zero_uc\n"
    "dirty_zero_uc:\n"
    "    movabsq $0xdeadbeefdeadbe00, %rax\n"
    "    ret\n"
    ".globl dirty_zero_ss\n"
    "dirty_zero_ss:\n"
    "    movabsq $0xdeadbeefdead0000, %rax\n"
    "    ret\n"
    ".globl dirty_zero_us\n"
    "dirty_zero_us:\n"
    "    movabsq $0xdeadbeefdead0000, %rax\n"
    "    ret\n"
    ".globl dirty_zero_si\n"
    "dirty_zero_si:\n"
    "    movabsq $0xdeadbeef00000000, %rax\n"
    "    ret\n"
    ".globl dirty_zero_ui\n"
    "dirty_zero_ui:\n"
    "    movabsq $0xdeadbeef00000000, %rax\n"
    "    ret\n"
    ".globl observe_r8_r9_bytes\n"
    "observe_r8_r9_bytes:\n"
    "    movl %r8d, %edi\n"
    "    movl %r9d, %esi\n"
    "    jmp check_r8_r9_bytes\n"
    ".globl observe_r8_r9_words\n"
    "observe_r8_r9_words:\n"
    "    movl %r8d, %edi\n"
    "    movl %r9d, %esi\n"
    "    jmp check_r8_r9_words\n"
);

int main(void) {
    CHECK(chellsey_empty6() == 21);
    CHECK(chellsey_empty7() == 28);
    CHECK(chellsey_empty8() == 36);
    CHECK(chellsey_empty9() == 45);
    CHECK(chellsey_empty10() == 55);
    CHECK(chellsey_empty11() == 66);
    CHECK(chellsey_empty12() == 78);
    CHECK(chellsey_check_all() == 0);

    long expected22 = -5l + 250l - 1000l + 60000l - 7l + 200l
        + 1l - 9l + 210l - 2000l + 55000l - 70000l
        + 3000000000l - 10000000000l + 0l - 128l + 255l - 32768l
        + 65535l - 2000000000l + 4000000000l + 9876543210l;
    CHECK(chellsey_recv_22(
        -5, 250, -1000, 60000, -7, 200,
        true, -9, 210, -2000, 55000, -70000,
        3000000000u, -10000000000l, false, -128, 255, -32768,
        65535, -2000000000, 4000000000u, 9876543210l
    ) == expected22);

    puts("abi adversarial OK");
    return 0;
}
"#,
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// Structures and unions by value (psABI §3.2.3): INTEGER records of one and
// two eightbytes (odd sizes included), MEMORY records on the stack and
// returned through the hidden pointer, and a record that no longer fits the
// remaining registers.
#[test]
fn sysv_struct_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let records = r#"
struct s3 { char c[3]; };
struct s12 { int a, b, c; };
struct s16 { long a; short b; };
struct big { long v[4]; char tail; };
union u12 { int i; char c[12]; };
struct dd { double x, y; };
struct ffi { float a, b; int c; };
struct ld { long tag; double v; };
struct dl { double v; int tag; };
struct fbig { double d[3]; };
"#;
    // SSE-class records: all-SSE, SSE+INTEGER and INTEGER+SSE eightbytes,
    // floats packed two to an eightbyte, and records pushed to the stack
    // once the SSE registers run out. Each side defines `PFX_*` with the
    // same bodies and calls the other side's.
    let sse_fns = r#"
struct dd PFX_dd(struct dd a, struct dd b) {
    struct dd r;
    r.x = a.x + b.y;
    r.y = a.y * b.x;
    return r;
}
struct ffi PFX_ffi(struct ffi s, float k) {
    s.a *= k;
    s.b += k;
    s.c *= 2;
    return s;
}
struct ld PFX_ld(struct ld r, double k) {
    r.tag += 1;
    r.v *= k;
    return r;
}
struct dl PFX_dl(int pad, struct dl r) {
    r.v = -r.v;
    r.tag += pad;
    return r;
}
double PFX_mix(double a, double b, double c, double d, double e, double f,
               struct dd x, struct dd y, struct ffi z, long n) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + x.x * 7 + x.y * 8 + y.x * 9
        + y.y * 10 + z.a * 11 + z.b * 12 + z.c * 13 + n * 14;
}
struct fbig PFX_fbig(struct fbig b) {
    for (int i = 0; i < 3; i++)
        b.d[i] *= 2;
    return b;
}
"#;
    let sse_protos = r#"
struct dd PFX_dd(struct dd a, struct dd b);
struct ffi PFX_ffi(struct ffi s, float k);
struct ld PFX_ld(struct ld r, double k);
struct dl PFX_dl(int pad, struct dl r);
double PFX_mix(double a, double b, double c, double d, double e, double f,
               struct dd x, struct dd y, struct ffi z, long n);
struct fbig PFX_fbig(struct fbig b);
"#;
    // Exercise the other side's `PFX_*` functions; 0 on success.
    let sse_calls = r#"
int PFX_call_sse(void) {
    struct dd a;
    a.x = 1.5;
    a.y = 2.0;
    struct dd b;
    b.x = 4.0;
    b.y = 0.25;
    struct dd r = OTHER_dd(a, b);
    if (r.x != 1.75 || r.y != 8.0) return 1;
    struct ffi s;
    s.a = 1.5f;
    s.b = 2.0f;
    s.c = 21;
    struct ffi t = OTHER_ffi(s, 2.0f);
    if (t.a != 3.0f || t.b != 4.0f || t.c != 42) return 2;
    struct ld l;
    l.tag = 9;
    l.v = 0.5;
    struct ld l2 = OTHER_ld(l, 8.0);
    if (l2.tag != 10 || l2.v != 4.0) return 3;
    struct dl d;
    d.v = 2.5;
    d.tag = 3;
    struct dl d2 = OTHER_dl(4, d);
    if (d2.v != -2.5 || d2.tag != 7) return 4;
    double m = OTHER_mix(1, 1, 1, 1, 1, 1, a, b, s, 2);
    if (m != 21 + 10.5 + 16 + 36 + 2.5 + 16.5 + 24 + 273 + 28) return 5;
    struct fbig g;
    g.d[0] = 0.5;
    g.d[1] = 1.0;
    g.d[2] = 1.5;
    struct fbig g2 = OTHER_fbig(g);
    if (g2.d[0] != 1.0 || g2.d[2] != 3.0 || g.d[2] != 1.5) return 6;
    return 0;
}
"#;
    let side = |me: &str, other: &str| {
        format!(
            "{}{}{}",
            sse_protos.replace("PFX", other),
            sse_fns.replace("PFX", me),
            sse_calls.replace("PFX", me).replace("OTHER", other)
        )
    };
    fs::write(
        &chellsey_src,
        format!(
            "{records}{}{}",
            side("chellsey", "gcc"),
            r#"
struct s3 gcc_s3(struct s3 x, int k);
struct s12 gcc_s12(struct s12 x, struct s12 y);
struct s16 gcc_s16(long pad1, struct s16 x);
struct big gcc_big(struct big x, long k);
long gcc_crowded(long a, long b, long c, long d, long e, struct s12 x, struct s3 y);
union u12 gcc_u12(union u12 u);

struct s3 chellsey_s3(struct s3 x, int k) {
    x.c[0] += k;
    x.c[2] -= k;
    return x;
}

struct s12 chellsey_s12(struct s12 x, struct s12 y) {
    x.a *= y.a;
    x.b *= y.b;
    x.c *= y.c;
    return x;
}

struct s16 chellsey_s16(long pad1, struct s16 x) {
    x.a += pad1;
    x.b = -x.b;
    return x;
}

struct big chellsey_big(struct big x, long k) {
    for (int i = 0; i < 4; i++)
        x.v[i] += k * i;
    x.tail++;
    return x;
}

long chellsey_crowded(long a, long b, long c, long d, long e, struct s12 x, struct s3 y) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + x.a * 6 + x.c * 7 + y.c[1] * 8;
}

union u12 chellsey_u12(union u12 u) {
    u.c[11] = (char)(u.i & 0x7f);
    return u;
}

int call_gcc_structs(void) {
    struct s3 a;
    a.c[0] = 1;
    a.c[1] = 2;
    a.c[2] = 3;
    struct s3 r3 = gcc_s3(a, 5);
    if (r3.c[0] != 6 || r3.c[1] != 2 || r3.c[2] != -2) return 1;
    struct s12 p;
    p.a = 2;
    p.b = 3;
    p.c = 4;
    struct s12 r12 = gcc_s12(p, p);
    if (r12.a != 4 || r12.b != 9 || r12.c != 16) return 2;
    struct s16 q;
    q.a = 100;
    q.b = 7;
    struct s16 r16 = gcc_s16(5, q);
    if (r16.a != 105 || r16.b != -7) return 3;
    struct big b;
    for (int i = 0; i < 4; i++)
        b.v[i] = i;
    b.tail = 'a';
    struct big rb = gcc_big(b, 10);
    if (rb.v[3] != 33 || rb.tail != 'b' || b.v[3] != 3) return 4;
    if (gcc_crowded(1, 2, 3, 4, 5, p, a) != 1 + 4 + 9 + 16 + 25 + 12 + 28 + 16) return 5;
    union u12 u;
    u.i = 0x41;
    if (gcc_u12(u).c[11] != 0x41) return 6;
    return 0;
}
"#
        ),
    )
    .unwrap();

    fs::write(
        &driver_src,
        format!(
            "{records}{}{}",
            side("gcc", "chellsey"),
            r#"
#include <stdio.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

int call_gcc_structs(void);
int chellsey_call_sse(void);
struct s3 chellsey_s3(struct s3 x, int k);
struct s12 chellsey_s12(struct s12 x, struct s12 y);
struct s16 chellsey_s16(long pad1, struct s16 x);
struct big chellsey_big(struct big x, long k);
long chellsey_crowded(long a, long b, long c, long d, long e, struct s12 x, struct s3 y);
union u12 chellsey_u12(union u12 u);

struct s3 gcc_s3(struct s3 x, int k) {
    x.c[0] += k;
    x.c[2] -= k;
    return x;
}

struct s12 gcc_s12(struct s12 x, struct s12 y) {
    x.a *= y.a;
    x.b *= y.b;
    x.c *= y.c;
    return x;
}

struct s16 gcc_s16(long pad1, struct s16 x) {
    x.a += pad1;
    x.b = -x.b;
    return x;
}

struct big gcc_big(struct big x, long k) {
    for (int i = 0; i < 4; i++)
        x.v[i] += k * i;
    x.tail++;
    return x;
}

long gcc_crowded(long a, long b, long c, long d, long e, struct s12 x, struct s3 y) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + x.a * 6 + x.c * 7 + y.c[1] * 8;
}

union u12 gcc_u12(union u12 u) {
    u.c[11] = (char)(u.i & 0x7f);
    return u;
}

int main(void) {
    CHECK(call_gcc_structs() == 0);
    struct s3 a = { { 1, 2, 3 } };
    struct s3 r3 = chellsey_s3(a, 5);
    CHECK(r3.c[0] == 6 && r3.c[1] == 2 && r3.c[2] == -2);
    struct s12 p = { 2, 3, 4 };
    struct s12 r12 = chellsey_s12(p, p);
    CHECK(r12.a == 4 && r12.b == 9 && r12.c == 16);
    struct s16 r16 = chellsey_s16(5, (struct s16){ 100, 7 });
    CHECK(r16.a == 105 && r16.b == -7);
    struct big b = { { 0, 1, 2, 3 }, 'a' };
    struct big rb = chellsey_big(b, 10);
    CHECK(rb.v[3] == 33 && rb.tail == 'b' && b.v[3] == 3);
    CHECK(chellsey_crowded(1, 2, 3, 4, 5, p, a) == 1 + 4 + 9 + 16 + 25 + 12 + 28 + 16);
    union u12 u = { .i = 0x41 };
    CHECK(chellsey_u12(u).c[11] == 0x41);
    CHECK(chellsey_call_sse() == 0);
    CHECK(gcc_call_sse() == 0);
    puts("struct abi OK");
    return 0;
}
"#
        ),
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// `long double` (class X87/X87UP): arguments in 16-byte, 16-aligned stack
// slots interleaved with overflowing integer/SSE arguments, the result in
// st(0); a record that is one `long double` returns in st(0) too, any other
// record holding one is MEMORY; calls through function pointers; the x87
// stack is left balanced and the control word restored after the
// truncating conversions.
#[test]
fn sysv_long_double_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let records = r#"
struct lone { long double x; };
struct wrap { struct lone in; };
struct tagged { char tag; long double x; };
union lu { long double x; int i; };
"#;
    // each side defines `PFX_*` with the same bodies and calls the other's
    let record_fns = r#"
struct lone PFX_lone(int pad, struct lone a, long double k) {
    a.x = a.x * k + pad;
    return a;
}
struct wrap PFX_wrap(struct wrap w) {
    w.in.x = -w.in.x;
    return w;
}
struct tagged PFX_tagged(struct tagged t, double d) {
    t.tag++;
    t.x += d;
    return t;
}
union lu PFX_lu(union lu u) {
    u.x = u.x / 4;
    return u;
}
long double PFX_through(long double (*f)(long double, long double), long double a) {
    return f(a, 0x1p-63L);
}
"#;
    let call_records = r#"
int PFX_call_records(void) {
    struct lone a = { 1.0L + 0x1p-63L };
    struct lone r = OTHER_lone(3, a, 2);
    if (r.x != 5.0L + 0x1p-62L || a.x != 1.0L + 0x1p-63L) return 11;
    struct wrap w = { { 0x1p-16400L } };
    if (OTHER_wrap(w).in.x != -0x1p-16400L) return 12;
    struct tagged t = { 'a', 0.5L };
    struct tagged rt = OTHER_tagged(t, 0.25);
    if (rt.tag != 'b' || rt.x != 0.75L) return 13;
    union lu u;
    u.x = 1.0L;
    if (OTHER_lu(u).x != 0.25L) return 14;
    if (OTHER_through(OTHER_pair, 1.0L) != 1.0L + 0x1p-62L) return 15;
    return 0;
}
"#;
    let unit = |pfx: &str, other: &str| {
        format!("{record_fns}{call_records}")
            .replace("PFX_", pfx)
            .replace("OTHER_", other)
    };

    fs::write(
        &chellsey_src,
        format!(
            r#"{records}
long double gcc_mix(int a, long double x, double d, int b, int c, int e, int f, int g,
                    long h, long double y, float s, int i);
long double gcc_pair(long double x, long double y);
struct lone gcc_lone(int, struct lone, long double);
struct wrap gcc_wrap(struct wrap);
struct tagged gcc_tagged(struct tagged, double);
union lu gcc_lu(union lu);
long double gcc_through(long double (*)(long double, long double), long double);

int call_gcc_long_double(void) {{
    long double r = gcc_mix(1, 1.0L + 0x1p-63L, 0.5, 2, 3, 4, 5, 6, -7, 0x1p-16400L, 0.25f, 8);
    if (r != 3.0L + 0x1p-63L) return 1;
    if (gcc_pair(1.0L, 0x1p-63L) != 1.0L + 0x1p-62L) return 2;
    for (int k = 0; k < 16; k++)
        gcc_pair(k, k);
    return 0;
}}

long double chellsey_mix(int a, long double x, double d, int b, int c, int e, int f, int g,
                         long h, long double y, float s, int i) {{
    if (a != 1 || d != 0.5 || b + c + e + f + g != 20 || h != -7 || s != 0.25f || i != 8)
        return -1;
    if (y != 0x1p-16400L) return -2;
    return x + 2;
}}

long double chellsey_pair(long double x, long double y) {{ return x + 2 * y; }}
unsigned long chellsey_to_u64(long double x) {{ return x; }}
long chellsey_to_i64(long double x) {{ return x; }}
long double chellsey_from_u64(unsigned long v) {{ return v; }}
{}"#,
            unit("chellsey_", "gcc_")
        ),
    )
    .unwrap();

    fs::write(
        &driver_src,
        format!(
            r#"
#include <stdio.h>

#define CHECK(cond) do {{ if (!(cond)) {{ \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
}} }} while (0)
{records}
int call_gcc_long_double(void);
long double chellsey_mix(int, long double, double, int, int, int, int, int, long, long double,
                         float, int);
long double chellsey_pair(long double, long double);
unsigned long chellsey_to_u64(long double);
long chellsey_to_i64(long double);
long double chellsey_from_u64(unsigned long);
struct lone chellsey_lone(int, struct lone, long double);
struct wrap chellsey_wrap(struct wrap);
struct tagged chellsey_tagged(struct tagged, double);
union lu chellsey_lu(union lu);
long double chellsey_through(long double (*)(long double, long double), long double);
int chellsey_call_records(void);

long double gcc_mix(int a, long double x, double d, int b, int c, int e, int f, int g,
                    long h, long double y, float s, int i) {{
    if (a != 1 || d != 0.5 || b + c + e + f + g != 20 || h != -7 || s != 0.25f || i != 8)
        return -1;
    if (y != 0x1p-16400L) return -2;
    return x + 2;
}}

long double gcc_pair(long double x, long double y) {{ return x + 2 * y; }}
{}
static unsigned short control_word(void) {{
    unsigned short cw;
    __asm__ volatile("fnstcw %0" : "=m"(cw));
    return cw;
}}

int main(void) {{
    CHECK(call_gcc_long_double() == 0);
    CHECK(chellsey_mix(1, 1.0L + 0x1p-63L, 0.5, 2, 3, 4, 5, 6, -7, 0x1p-16400L, 0.25f, 8)
          == 3.0L + 0x1p-63L);
    unsigned short cw = control_word();
    CHECK(chellsey_to_u64(0x1.fffffffffffffffep63L) == 18446744073709551615ul);
    CHECK(chellsey_to_u64(0x1p63L + 1) == 9223372036854775809ul);
    CHECK(chellsey_to_u64(2.75L) == 2);
    CHECK(chellsey_to_i64(-2.75L) == -2);
    CHECK(control_word() == cw);
    CHECK(chellsey_from_u64(18446744073709551615ul) == 0x1.fffffffffffffffep63L);
    /* an unbalanced x87 stack would overflow into NaNs here */
    long double acc = 0;
    for (int k = 0; k < 20; k++)
        acc += chellsey_from_u64(k);
    CHECK(acc == 190);
    CHECK(chellsey_call_records() == 0);
    CHECK(gcc_call_records() == 0);
    puts("abi long double OK");
    return 0;
}}
"#,
            unit("gcc_", "chellsey_")
        ),
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// `_Float64x` (x87 class, like `long double`) and `_Float32` (SSE
// float class) crossing the boundary in both directions: spilled
// stack arguments interleaved with register ones, results in st(0)
// or xmm, and a one-member record holding `_Float64x`.
#[test]
fn sysv_floatn_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let records = r#"
struct lone64 { _Float64x x; };
"#;
    let record_fns = r#"
struct lone64 PFX_lone64(int pad, struct lone64 a, _Float64x k) {
    a.x = a.x * k + pad;
    return a;
}
_Float64x PFX_pair64x(_Float64x x, _Float64x y) { return x + 2 * y; }
_Float32 PFX_mix32(float a, _Float32 b, double c, int d, _Float32 e, float f,
                   _Float32 g, double h, _Float32 i, float j, _Float32 k, int l) {
    if (a != 0.5f || c != 1.5 || d != 3 || f != 2.5f || h != 3.5 || j != 4.5f || l != 9)
        return -1;
    return b + e + g + i + k;
}
"#;
    let call_records = r#"
int PFX_call_floatn(void) {
    struct lone64 a = { 1.5f64x };
    struct lone64 r = OTHER_lone64(3, a, 2.0f64x);
    if (r.x != 6.0f64x || a.x != 1.5f64x) return 11;
    if (OTHER_pair64x(1.0f64x, 0.25f64x) != 1.5f64x) return 12;
    if (OTHER_mix32(0.5f, 1.0f32, 1.5, 3, 2.0f32, 2.5f, 3.0f32, 3.5, 4.0f32, 4.5f, 5.0f32, 9)
        != 15.0f32)
        return 13;
    return 0;
}
"#;
    let unit = |pfx: &str, other: &str| {
        format!("{record_fns}{call_records}")
            .replace("PFX_", pfx)
            .replace("OTHER_", other)
    };

    fs::write(
        &chellsey_src,
        format!(
            r#"{records}
_Float64x gcc_mix64x(int a, _Float64x x, double d, int b, int c, int e, int f, int g,
                    long h, _Float64x y, float s, int i);
_Float64x gcc_pair64x(_Float64x, _Float64x);
struct lone64 gcc_lone64(int, struct lone64, _Float64x);
_Float32 gcc_mix32(float, _Float32, double, int, _Float32, float, _Float32, double, _Float32,
                   float, _Float32, int);

int call_gcc_floatn(void) {{
    _Float64x r = gcc_mix64x(1, 1.0f64x, 0.5, 2, 3, 4, 5, 6, -7, 0x1p-63f64x, 0.25f, 8);
    if (r != 3.0f64x) return 1;
    if (gcc_pair64x(1.0f64x, 0.25f64x) != 1.5f64x) return 2;
    return 0;
}}

_Float64x chellsey_mix64x(int a, _Float64x x, double d, int b, int c, int e, int f, int g,
                         long h, _Float64x y, float s, int i) {{
    if (a != 1 || d != 0.5 || b + c + e + f + g != 20 || h != -7 || s != 0.25f || i != 8)
        return -1;
    if (y != 0x1p-63f64x) return -2;
    return x + 2;
}}
{}"#,
            unit("chellsey_", "gcc_")
        ),
    )
    .unwrap();

    fs::write(
        &driver_src,
        format!(
            r#"
#include <stdio.h>

#define CHECK(cond) do {{ if (!(cond)) {{ \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
}} }} while (0)
{records}
int call_gcc_floatn(void);
int chellsey_call_floatn(void);
int gcc_call_floatn(void);
_Float64x chellsey_mix64x(int, _Float64x, double, int, int, int, int, int, long, _Float64x,
                         float, int);
_Float64x chellsey_pair64x(_Float64x, _Float64x);
struct lone64 chellsey_lone64(int, struct lone64, _Float64x);
_Float32 chellsey_mix32(float, _Float32, double, int, _Float32, float, _Float32, double,
                        _Float32, float, _Float32, int);

_Float64x gcc_mix64x(int a, _Float64x x, double d, int b, int c, int e, int f, int g,
                    long h, _Float64x y, float s, int i) {{
    if (a != 1 || d != 0.5 || b + c + e + f + g != 20 || h != -7 || s != 0.25f || i != 8)
        return -1;
    if (y != 0x1p-63f64x) return -2;
    return x + 2;
}}

{}
int main(void) {{
    CHECK(call_gcc_floatn() == 0);
    CHECK(chellsey_mix64x(1, 1.0f64x, 0.5, 2, 3, 4, 5, 6, -7, 0x1p-63f64x, 0.25f, 8)
          == 3.0f64x);
    CHECK(chellsey_pair64x(1.0f64x, 0.25f64x) == 1.5f64x);
    CHECK(chellsey_call_floatn() == 0);
    CHECK(gcc_call_floatn() == 0);
    puts("abi floatn OK");
    return 0;
}}
"#,
            unit("gcc_", "chellsey_")
        ),
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg("--std=c23")
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// `_Float128` (SSE class in one XMM register, overflowing to
// 16-byte stack slots past xmm7) crossing the boundary in both
// directions, with a one-member record holding it.
#[test]
fn sysv_float128_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let records = r#"
struct Lone128 { _Float128 x; };
struct Nest128 { struct Lone128 in; };
struct Arr128 { _Float128 a[1]; };
union U128 { _Float128 x; double d[2]; };
"#;
    let record_fns = r#"
_Float128 PFX_lone(struct Lone128 s) { return s.x; }
struct Lone128 PFX_make_lone(_Float128 x) { struct Lone128 s; s.x = x; return s; }
_Float128 PFX_nest(struct Nest128 s) { return s.in.x; }
_Float128 PFX_arr(struct Arr128 s) { return s.a[0]; }
_Float128 PFX_union(union U128 u) { return u.x; }
_Float128 PFX_pair128(_Float128 x, _Float128 y) { return x + 2 * y; }
_Float128 PFX_many128(_Float128 a, _Float128 b, _Float128 c, _Float128 d, _Float128 e,
                      _Float128 f, _Float128 g, _Float128 h, _Float128 i, _Float128 j) {
    return a + b + c + d + e + f + g + h + i + j;
}
"#;
    let call_records = r#"
int PFX_call_float128(void) {
    if (OTHER_pair128(1.0q, 0.25q) != 1.5q) return 12;
    if (OTHER_many128(1.0q, 2.0q, 3.0q, 4.0q, 5.0q, 6.0q, 7.0q, 8.0q, 9.0q, 10.0q) != 55.0q)
        return 13;
    if (OTHER_lone((struct Lone128){1.5q}) != 1.5q) return 14;
    if (OTHER_make_lone(2.5q).x != 2.5q) return 15;
    if (OTHER_nest((struct Nest128){{3.5q}}) != 3.5q) return 16;
    if (OTHER_arr((struct Arr128){{4.5q}}) != 4.5q) return 17;
    { union U128 u; u.x = 5.5q; if (OTHER_union(u) != 5.5q) return 18; }
    return 0;
}
"#;
    let unit = |pfx: &str, other: &str| {
        format!("{record_fns}{call_records}")
            .replace("PFX_", pfx)
            .replace("OTHER_", other)
    };

    fs::write(
        &chellsey_src,
        format!(
            r#"{records}
_Float128 gcc_mix128(int a, _Float128 x, double d, int b, int c, int e, int f, int g,
                    long h, _Float128 y, float s, int i);
_Float128 gcc_pair128(_Float128, _Float128);
_Float128 gcc_many128(_Float128, _Float128, _Float128, _Float128, _Float128, _Float128,
                      _Float128, _Float128, _Float128, _Float128);
_Float128 gcc_lone(struct Lone128);
struct Lone128 gcc_make_lone(_Float128);
_Float128 gcc_nest(struct Nest128);
_Float128 gcc_arr(struct Arr128);
_Float128 gcc_union(union U128);

int call_gcc_float128(void) {{
    _Float128 r = gcc_mix128(1, 1.0q, 0.5, 2, 3, 4, 5, 6, -7, 0x1p-63q, 0.25f, 8);
    if (r != 3.0q) return 1;
    if (gcc_pair128(1.0q, 0.25q) != 1.5q) return 2;
    return 0;
}}

_Float128 chellsey_mix128(int a, _Float128 x, double d, int b, int c, int e, int f, int g,
                         long h, _Float128 y, float s, int i) {{
    if (a != 1 || d != 0.5 || b + c + e + f + g != 20 || h != -7 || s != 0.25f || i != 8)
        return -1;
    if (y != 0x1p-63q) return -2;
    return x + 2;
}}
{}"#,
            unit("chellsey_", "gcc_")
        ),
    )
    .unwrap();

    fs::write(
        &driver_src,
        format!(
            r#"
#include <stdio.h>

#define CHECK(cond) do {{ if (!(cond)) {{ \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
}} }} while (0)
{records}
int call_gcc_float128(void);
int chellsey_call_float128(void);
int gcc_call_float128(void);
_Float128 chellsey_mix128(int, _Float128, double, int, int, int, int, int, long, _Float128,
                         float, int);
_Float128 chellsey_lone(struct Lone128);
struct Lone128 chellsey_make_lone(_Float128);
_Float128 chellsey_nest(struct Nest128);
_Float128 chellsey_arr(struct Arr128);
_Float128 chellsey_union(union U128);
_Float128 chellsey_pair128(_Float128, _Float128);
_Float128 chellsey_many128(_Float128, _Float128, _Float128, _Float128, _Float128, _Float128,
                           _Float128, _Float128, _Float128, _Float128);

_Float128 gcc_mix128(int a, _Float128 x, double d, int b, int c, int e, int f, int g,
                    long h, _Float128 y, float s, int i) {{
    if (a != 1 || d != 0.5 || b + c + e + f + g != 20 || h != -7 || s != 0.25f || i != 8)
        return -1;
    if (y != 0x1p-63q) return -2;
    return x + 2;
}}
{}
int main(void) {{
    CHECK(call_gcc_float128() == 0);
    CHECK(chellsey_mix128(1, 1.0q, 0.5, 2, 3, 4, 5, 6, -7, 0x1p-63q, 0.25f, 8) == 3.0q);
    CHECK(chellsey_pair128(1.0q, 0.25q) == 1.5q);
    CHECK(chellsey_call_float128() == 0);
    CHECK(gcc_call_float128() == 0);
    puts("abi float128 OK");
    return 0;
}}
"#,
            unit("gcc_", "chellsey_")
        ),
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg("--std=c23")
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// `_Float16` crossing the boundary in both directions: values travel
// in the low half of XMM registers, spilling to 8-byte stack slots
// past xmm7.
#[test]
fn sysv_float16_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let fns = r#"
_Float16 PFX_pair16(_Float16 x, _Float16 y) { return x + 2 * y; }
_Float16 PFX_many16(_Float16 a, _Float16 b, _Float16 c, _Float16 d, _Float16 e,
                    _Float16 f, _Float16 g, _Float16 h, _Float16 i, _Float16 j) {
    return a + b + c + d + e + f + g + h + i + j;
}
_Float16 PFX_mix16(float a, _Float16 b, double c, int d, _Float16 e, float f,
                   _Float16 g, double h, _Float16 i, float j, _Float16 k, int l) {
    if (a != 0.5f || c != 1.5 || d != 3 || f != 2.5f || h != 3.5 || j != 4.5f || l != 9)
        return -1;
    return b + e + g + i + k;
}
"#;
    let call_fns = r#"
int PFX_call_float16(void) {
    if (OTHER_pair16(1.0f16, 0.25f16) != 1.5f16) return 12;
    if (OTHER_many16(1.0f16, 2.0f16, 3.0f16, 4.0f16, 5.0f16, 6.0f16, 7.0f16, 8.0f16, 9.0f16,
                     10.0f16) != 55.0f16)
        return 13;
    if (OTHER_mix16(0.5f, 1.0f16, 1.5, 3, 2.0f16, 2.5f, 3.0f16, 3.5, 4.0f16, 4.5f, 5.0f16, 9)
        != 15.0f16)
        return 14;
    return 0;
}
"#;
    let unit = |pfx: &str, other: &str| {
        format!("{fns}{call_fns}")
            .replace("PFX_", pfx)
            .replace("OTHER_", other)
    };

    fs::write(
        &chellsey_src,
        format!(
            r#"_Float16 gcc_pair16(_Float16, _Float16);
_Float16 gcc_many16(_Float16, _Float16, _Float16, _Float16, _Float16, _Float16, _Float16,
                    _Float16, _Float16, _Float16);
_Float16 gcc_mix16(float, _Float16, double, int, _Float16, float, _Float16, double, _Float16,
                   float, _Float16, int);
{}
"#,
            unit("chellsey_", "gcc_")
        ),
    )
    .unwrap();

    fs::write(
        &driver_src,
        format!(
            r#"
#include <stdio.h>

#define CHECK(cond) do {{ if (!(cond)) {{ \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
}} }} while (0)
_Float16 chellsey_pair16(_Float16, _Float16);
_Float16 chellsey_many16(_Float16, _Float16, _Float16, _Float16, _Float16, _Float16, _Float16,
                         _Float16, _Float16, _Float16);
_Float16 chellsey_mix16(float, _Float16, double, int, _Float16, float, _Float16, double,
                        _Float16, float, _Float16, int);
int chellsey_call_float16(void);
int gcc_call_float16(void);
{}
int main(void) {{
    CHECK(chellsey_pair16(1.0f16, 0.25f16) == 1.5f16);
    CHECK(chellsey_many16(1.0f16, 2.0f16, 3.0f16, 4.0f16, 5.0f16, 6.0f16, 7.0f16, 8.0f16,
                          9.0f16, 10.0f16) == 55.0f16);
    CHECK(chellsey_call_float16() == 0);
    CHECK(gcc_call_float16() == 0);
    puts("abi float16 OK");
    return 0;
}}
"#,
            unit("gcc_", "chellsey_")
        ),
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg("--std=c23")
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// Variadic calls and `va_list`s crossing the boundary: GCC calling our
// variadic functions and we calling GCC's, past the six integer and eight
// vector registers, and each side consuming a `va_list` the other started.
#[test]
fn sysv_variadic_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    fs::write(
        &chellsey_src,
        r#"
#define va_list __builtin_va_list
#define va_start __builtin_va_start
#define va_arg __builtin_va_arg
#define va_end __builtin_va_end

double gcc_vsum(const char *kinds, ...);
double gcc_vlist(const char *kinds, va_list ap);

/* kinds: i int, u unsigned, l long, p int pointer (pointee), d double */
double ch_vlist(const char *kinds, va_list ap) {
    double s = 0;
    for (int i = 0; kinds[i]; i++) {
        s *= 2;
        if (kinds[i] == 'i')
            s += va_arg(ap, int);
        else if (kinds[i] == 'u')
            s += va_arg(ap, unsigned);
        else if (kinds[i] == 'l')
            s += va_arg(ap, long);
        else if (kinds[i] == 'p')
            s += *va_arg(ap, int *);
        else
            s += va_arg(ap, double);
    }
    return s;
}

double ch_vsum(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = ch_vlist(kinds, ap);
    va_end(ap);
    return s;
}

double ch_via_gcc(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = gcc_vlist(kinds, ap);
    va_end(ap);
    return s;
}

double call_gcc_vsum(void) {
    int x = -77;
    return gcc_vsum("idididididididididlupd", -1, 0.5, 2, 1.25, -3, 2.0, 4, 0.125, -5,
                    8.0, 6, 0.75, -7, 16.0, 8, 3.5, -9, 4.5f, -123456789012L, 4000000000u,
                    &x, 9.75);
}
"#,
    )
    .unwrap();

    fs::write(
        &driver_src,
        r#"
#include <stdarg.h>
#include <stdio.h>

double ch_vsum(const char *kinds, ...);
double ch_via_gcc(const char *kinds, ...);
double ch_vlist(const char *kinds, va_list ap);
double call_gcc_vsum(void);

double gcc_vlist(const char *kinds, va_list ap) {
    double s = 0;
    for (int i = 0; kinds[i]; i++) {
        s *= 2;
        if (kinds[i] == 'i')
            s += va_arg(ap, int);
        else if (kinds[i] == 'u')
            s += va_arg(ap, unsigned);
        else if (kinds[i] == 'l')
            s += va_arg(ap, long);
        else if (kinds[i] == 'p')
            s += *va_arg(ap, int *);
        else
            s += va_arg(ap, double);
    }
    return s;
}

double gcc_vsum(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = gcc_vlist(kinds, ap);
    va_end(ap);
    return s;
}

double gcc_via_ch(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = ch_vlist(kinds, ap);
    va_end(ap);
    return s;
}

int main(void) {
    int x = 31;
    printf("%.4f\n", ch_vsum("iiiiiiiidddddddddd", 1, -2, 3, -4, 5, -6, 7, -8,
                             0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 9.5));
    printf("%.4f\n", ch_vsum("dldupidididi", 0.25, -9000000000L, 3.0, 4000000000u, &x,
                             -1, 2.0, 3, 4.0, -5, 6.0, 7));
    printf("%.4f\n", ch_via_gcc("ididididididididdddd", 1, 0.5, 2, 1.5, 3, 2.5, 4, 3.5, 5,
                                4.5, 6, 5.5, 7, 6.5, 8, 7.5, 8.5, 9.5, 10.5, 11.5));
    printf("%.4f\n", gcc_via_ch("ididididididididdddd", 1, 0.5, 2, 1.5, 3, 2.5, 4, 3.5, 5,
                                4.5, 6, 5.5, 7, 6.5, 8, 7.5, 8.5, 9.5, 10.5, 11.5));
    printf("%.4f\n", call_gcc_vsum());
    return 0;
}
"#,
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// Structures, unions and long double through `...` across the boundary:
// each side's variadic reader fetches what the other side's call passed,
// from registers (INTEGER, SSE, mixed) or memory (MEMORY, x87, or when the
// remaining registers cannot hold every eightbyte).
#[test]
fn sysv_variadic_records_match_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    // the types, the reader (named per side), and calls into the other side
    let unit = |me: &str, other: &str| {
        r#"
#include <stdarg.h>
int printf(const char *fmt, ...);
struct ii { int a, b; };
struct ll { long a, b; };
struct dd { double x, y; };
struct di { double d; int i; };
struct big { long a, b, c; };
union u { long l; double d; };
struct ldm { long double x; int tag; };

double OTHER_take(const char *kinds, ...);

double ME_take(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = 0;
    for (int k = 0; kinds[k]; k++) {
        s *= 3;
        switch (kinds[k]) {
        case 'i': { struct ii v = va_arg(ap, struct ii); s += v.a - v.b; break; }
        case 'l': { struct ll v = va_arg(ap, struct ll); s += v.a - v.b; break; }
        case 'd': { struct dd v = va_arg(ap, struct dd); s += v.x - v.y; break; }
        case 'm': { struct di v = va_arg(ap, struct di); s += v.d - v.i; break; }
        case 'b': { struct big v = va_arg(ap, struct big); s += v.a - v.b + v.c; break; }
        case 'u': { union u v = va_arg(ap, union u); s += v.l; break; }
        case 'x': s += (double)va_arg(ap, long double); break;
        case 'X': { struct ldm v = va_arg(ap, struct ldm); s += (double)v.x + v.tag; break; }
        case 'n': s += va_arg(ap, int); break;
        default: s += va_arg(ap, double); break;
        }
    }
    va_end(ap);
    return s;
}

void ME_calls(void) {
    struct ii i1 = { 7, 2 };
    struct ll l1 = { 100, 1 };
    struct dd d1 = { 2.5, 0.25 };
    struct di m1 = { 4.5, 3 };
    struct big b1 = { 10, 20, 40 };
    union u u1 = { .l = 77 };
    struct ldm x1 = { 2.75L, 5 };
    printf("%.4f\n", OTHER_take("ildmbu", i1, l1, d1, m1, b1, u1));
    printf("%.4f\n", OTHER_take("xXnxg", 1.25L, x1, 3, -0.5L, 0.125));
    printf("%.4f\n", OTHER_take("nnnnlinl", 1, 2, 3, 4, l1, i1, 5, l1));
    printf("%.4f\n", OTHER_take("ggggggdgmd", 0.5, 1.5, 2.5, 3.5, 4.5, 5.5, d1, 6.5, m1, d1));
}
"#
        .replace("ME_", me)
        .replace("OTHER_", other)
    };
    fs::write(&chellsey_src, unit("ch_", "gcc_")).unwrap();
    let main = "void ch_calls(void);\nint main(void) {\n    gcc_calls();\n    ch_calls();\n}\n";
    let driver = unit("gcc_", "ch_") + main;
    fs::write(&driver_src, driver).unwrap();

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let include = run(Command::new(&cc).arg("-print-file-name=include")).stdout;
    let include = String::from_utf8(include).unwrap();
    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg("-isystem")
        .arg(include.trim())
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// The three complex types across the boundary, each side calling the
// other: `float _Complex` packed in one SSE register, `double _Complex`
// in two (or memory once fewer than two are left), `long double _Complex`
// in memory and returned in st0/st1 (COMPLEX_X87); as members of records
// (classified as the record), through `...` and `va_arg`, and through
// function pointers.
#[test]
fn sysv_complex_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let unit = |me: &str, other: &str| {
        r#"
#include <stdarg.h>
int printf(const char *fmt, ...);
typedef float _Complex fc;
typedef double _Complex dc;
typedef long double _Complex ldc;
struct ff { fc a, b; };
struct fi { fc z; int i; };
struct d1 { dc z; };
struct l1 { ldc z; };
struct fff { fc a, b, c; };
union ud { dc z; double d[2]; };

fc OTHER_fc(fc a, fc b);
dc OTHER_dc(dc a, double x, dc b);
ldc OTHER_ldc(ldc a, int i, ldc b);
dc OTHER_spill(dc a, dc b, dc c, fc d, dc e, double f, dc g);
ldc OTHER_mixed(int i, fc a, long double l, dc b, ldc c, float f);
struct ff OTHER_ff(struct ff s);
struct fi OTHER_fi(struct fi s);
struct d1 OTHER_d1(struct d1 s);
struct l1 OTHER_l1(struct l1 s);
struct fff OTHER_fff(struct fff s);
union ud OTHER_ud(union ud u);
ldc OTHER_va(const char *kinds, ...);

static void ME_show(const char *what, ldc z) {
    printf("ME %s: %La %La\n", what, __real__ z, __imag__ z);
}

fc ME_fc(fc a, fc b) { return a * b + 1.0f; }
dc ME_dc(dc a, double x, dc b) { return a - x * b; }
ldc ME_ldc(ldc a, int i, ldc b) { return a * i - ~b; }
dc ME_spill(dc a, dc b, dc c, fc d, dc e, double f, dc g) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g;
}
ldc ME_mixed(int i, fc a, long double l, dc b, ldc c, float f) {
    return i + a * l + b - c / f;
}
struct ff ME_ff(struct ff s) { struct ff r = { s.b, -s.a }; return r; }
struct fi ME_fi(struct fi s) { s.z *= s.i; s.i++; return s; }
struct d1 ME_d1(struct d1 s) { s.z = ~s.z; return s; }
struct l1 ME_l1(struct l1 s) { s.z = s.z * 1.0iL; return s; }
struct fff ME_fff(struct fff s) { struct fff r = { s.c, s.a, s.b }; return r; }
union ud ME_ud(union ud u) { u.d[0] += 1; return u; }
ldc ME_va(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    ldc s = 0;
    for (int k = 0; kinds[k]; k++) {
        s *= 2;
        switch (kinds[k]) {
        case 'f': s += va_arg(ap, fc); break;
        case 'd': s += va_arg(ap, dc); break;
        case 'l': s += va_arg(ap, ldc); break;
        case 'S': { struct ff v = va_arg(ap, struct ff); s += v.a - v.b; break; }
        case 'i': s += va_arg(ap, int); break;
        default: s += va_arg(ap, double); break;
        }
    }
    va_end(ap);
    return s;
}

void ME_calls(void) {
    ME_show("fc", OTHER_fc(1.5f + 2.0fi, -0.5f + 4.0fi));
    ME_show("dc", OTHER_dc(1.0 + 2.0i, 0.5, 3.0 - 4.0i));
    ME_show("ldc", OTHER_ldc(1.0L + 0.25iL, 3, -2.0L + 8.0iL));
    ME_show("spill", OTHER_spill(1.0i, 2.0, 3.0i, 4.0f, 5.0i, 6.0, 7.0 + 7.0i));
    ME_show("mixed", OTHER_mixed(9, 1.0f + 1.0fi, 2.5L, 3.0i, 4.0L + 4.0iL, 0.5f));
    struct ff ff = OTHER_ff((struct ff){ 1.0f + 2.0fi, 3.0f + 4.0fi });
    ME_show("ff.a", ff.a);
    ME_show("ff.b", ff.b);
    struct fi fi = OTHER_fi((struct fi){ 2.0f - 1.0fi, 5 });
    printf("ME fi.i: %d\n", fi.i);
    ME_show("fi.z", fi.z);
    ME_show("d1", OTHER_d1((struct d1){ 6.0 + 7.0i }).z);
    ME_show("l1", OTHER_l1((struct l1){ 6.0L + 7.0iL }).z);
    struct fff fff = OTHER_fff((struct fff){ 1.0f, 2.0fi, 3.0f + 3.0fi });
    ME_show("fff.a", fff.a);
    ME_show("fff.c", fff.c);
    ME_show("ud", OTHER_ud((union ud){ .z = 0.5 + 0.25i }).z);
    struct ff sf = { 1.0f, 1.0fi };
    ME_show("va", OTHER_va("fdlSid", 1.0f + 1.0fi, 2.0 + 2.0i, 3.0L + 3.0iL, sf, 4, 0.5));
    // the registers run out: the last values arrive in memory
    ME_show("va2", OTHER_va("ddddlfff", 1.0i, 2.0i, 3.0i, 4.0i, (ldc)5.0L, (fc)6.0f, 7.0fi,
                            (fc)8.0f));
    ldc (*fp)(ldc, int, ldc) = OTHER_ldc;
    ME_show("fp", fp(1.0L, 2, 1.0iL));
    dc (*gp)(dc, double, dc) = OTHER_dc;
    ME_show("gp", gp(1.0, 2.0, 3.0));
}
"#
        .replace("ME_", me)
        .replace("OTHER_", other)
    };
    fs::write(&chellsey_src, unit("ch_", "gcc_")).unwrap();
    let main = "void ch_calls(void);\nint main(void) {\n    gcc_calls();\n    ch_calls();\n}\n";
    let driver = unit("gcc_", "ch_") + main;
    fs::write(&driver_src, driver).unwrap();

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let include = run(Command::new(&cc).arg("-print-file-name=include")).stdout;
    let include = String::from_utf8(include).unwrap();
    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg("-isystem")
        .arg(include.trim())
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=gnu17", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(
        String::from_utf8_lossy(&actual.stdout),
        String::from_utf8_lossy(&expected.stdout)
    );
    assert_eq!(actual.stderr, expected.stderr);
}

#[test]
fn array_variables_are_sixteen_byte_aligned_across_the_gcc_boundary() {
    let scratch = Scratch::new();
    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    fs::write(
        &chellsey_src,
        r#"
char shared_buf[32] = "shared-buffer!";
char tentative_buf[24];
static char hidden_buf[100];

int chellsey_array_alignment_ok(void) {
    char local16[16];
    char local24[24];
    char local100[100];
    static char local_static[32];
    if ((unsigned long)shared_buf % 16) return 1;
    if ((unsigned long)tentative_buf % 16) return 2;
    if ((unsigned long)hidden_buf % 16) return 3;
    if ((unsigned long)local16 % 16) return 4;
    if ((unsigned long)local24 % 16) return 5;
    if ((unsigned long)local100 % 16) return 6;
    if ((unsigned long)local_static % 16) return 7;
    return 0;
}
"#,
    )
    .unwrap();

    fs::write(
        &driver_src,
        r#"
#include <emmintrin.h>
#include <stdint.h>
#include <stdio.h>

extern char shared_buf[32];
int chellsey_array_alignment_ok(void);

int main(void) {
    if (chellsey_array_alignment_ok()) return 1;
    if ((uintptr_t)shared_buf % 16) return 2;
    // gcc-compiled code may use aligned SSE moves on our global array
    __m128i v = _mm_load_si128((const __m128i *)shared_buf);
    _mm_store_si128((__m128i *)(shared_buf + 16), v);
    if (shared_buf[16] != shared_buf[0]) return 3;
    if (shared_buf[16] != 's') return 4;
    puts("array alignment OK");
    return 0;
}
"#,
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));
    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }
    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// Mixed-compiler ABI under the allocator (R6a-2): the same unit compiled
// by chellsey with --regalloc (and each stress mode) against a GCC
// driver, and by GCC against itself as reference.
#[test]
fn sysv_allocated_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();
    let body = r#"
struct II { long a, b; };
struct DD { double x, y; };
struct MD { long a; double x; };
struct DM { double x; long a; };
struct MEM { long a, b, c; };
void qsort(void *, unsigned long, unsigned long, int (*)(const void *, const void *));
long gcc_sink(long);
int gcc_align_check(void);
struct II gcc_ii(struct II s);
struct DD gcc_dd(struct DD s);
struct MD gcc_md(struct MD s);
struct DM gcc_dm(struct DM s);
struct MEM gcc_mem(struct MEM s);
long double gcc_ld(long double x);
long gcc_vsum(int n, ...);
long gcc_allregs(long a, long b, long c, long d, long e, long f,
                 double g, double h, double i, double jj, double k, double l, double m, double n2,
                 long o, double p, long q);
long PREFIX_allregs(long a, long b, long c, long d, long e, long f,
                    double g, double h, double i, double jj, double k, double l, double m, double n2,
                    long o, double p, long q) {
    return a + 2*b + 3*c + 4*d + 5*e + 6*f + (long)(g + h + i + jj + k + l + m + n2) + o + (long)p + q;
}
struct II PREFIX_ii(struct II s) { s.a += s.b; s.b *= 3; return s; }
struct DD PREFIX_dd(struct DD s) { s.x += s.y; s.y *= 2.5; return s; }
struct MD PREFIX_md(struct MD s) { s.a += 7; s.x *= 1.5; return s; }
struct DM PREFIX_dm(struct DM s) { s.x += 0.25; s.a *= 9; return s; }
struct MEM PREFIX_mem(struct MEM s) { s.a += s.c; s.b *= 5; s.c -= 2; return s; }
long double PREFIX_ld(long double x) { return x * 2.0L + 1.0L; }
long PREFIX_pressure(long x) {
    long a = x + 1, b = x + 2, c = x + 3, d = x + 4, e = x + 5, f = x + 6;
    long r = gcc_sink(a);
    return r + b*2 + c*3 + d*5 + e*7 + f*11;
}
int PREFIX_cmp(const void *pa, const void *pb) {
    long a = *(const long *)pa, b = *(const long *)pb;
    return (a > b) - (a < b);
}
long PREFIX_sort(long *a, long n) {
    qsort(a, (unsigned long)n, sizeof(long), PREFIX_cmp);
    return a[0] * 1000 + a[n - 1];
}
long PREFIX_align(long x) {
    _Alignas(16) double v[2] = {(double)x, (double)x + 1.0};
    return (long)(v[0] + v[1]) + gcc_align_check();
}
"#;
    let unit = format!(
        "{}\n{}",
        body.replace("PREFIX_", "ch_"),
        r#"
long ch_vsum(int n, ...) {
    __builtin_va_list ap; __builtin_va_start(ap, n);
    long s = n;
    for (int i = 0; i < n; i++) s += __builtin_va_arg(ap, long);
    __builtin_va_end(ap);
    return s;
}
long call_gcc_everything(void) {
    long t = 0;
    t += gcc_allregs(1,2,3,4,5,6, 1,2,3,4,5,6,7,8, 9, 10.0, 11);
    struct II ii = gcc_ii((struct II){3, 4}); t += ii.a + ii.b;
    struct DD dd = gcc_dd((struct DD){1.5, 2.5}); t += (long)(dd.x + dd.y);
    struct MD md = gcc_md((struct MD){5, 2.0}); t += md.a + (long)md.x;
    struct MEM mm = gcc_mem((struct MEM){1, 2, 3}); t += mm.a + mm.b + mm.c;
    t += (long)gcc_ld(2.5L);
    t += gcc_vsum(4, 10L, 20L, 30L, 40L);
    long keep_a = 111, keep_b = 222, keep_c = 333;
    long r = gcc_sink(keep_a);
    t += r + keep_b + keep_c;
    return t;
}
"#
    );
    let driver = format!(
        "{}\n{}",
        body.replace("PREFIX_", "gcc_"),
        r#"
#include <stdio.h>
long gcc_sink(long x) { return x * 3 + 1; }
int gcc_align_check(void) {
    _Alignas(16) double buf[2] = {0, 0};
    __asm__ volatile("movaps %0, %%xmm0" :: "m"(buf));
    return 7;
}
long gcc_vsum(int n, ...) {
    __builtin_va_list ap; __builtin_va_start(ap, n);
    long s = n;
    for (int i = 0; i < n; i++) s += __builtin_va_arg(ap, long);
    __builtin_va_end(ap);
    return s;
}
static long canary(long (*fn)(long)) {
    long ok;
    __asm__ volatile(
        "movabs $0x1122334455667788, %%rbx\n\t"
        "movabs $0x2233445566778899, %%r12\n\t"
        "movabs $0x33445566778899aa, %%r13\n\t"
        "movabs $0x445566778899aabb, %%r14\n\t"
        "movabs $0x5566778899aabbcc, %%r15\n\t"
        "call *%1\n\t"
        "movabs $0x1122334455667788, %%rax\n\t"
        "cmp %%rax, %%rbx\n\t"
        "jne 1f\n\t"
        "movabs $0x2233445566778899, %%rax\n\t"
        "cmp %%rax, %%r12\n\t"
        "jne 1f\n\t"
        "movabs $0x33445566778899aa, %%rax\n\t"
        "cmp %%rax, %%r13\n\t"
        "jne 1f\n\t"
        "movabs $0x445566778899aabb, %%rax\n\t"
        "cmp %%rax, %%r14\n\t"
        "jne 1f\n\t"
        "movabs $0x5566778899aabbcc, %%rax\n\t"
        "cmp %%rax, %%r15\n\t"
        "jne 1f\n\t"
        "mov $1, %0\n\t"
        "jmp 2f\n\t"
        "1: mov $0, %0\n\t"
        "2:\n\t"
        : "=r"(ok)
        : "m"(fn), "D"(21L)
        : "rbx", "r12", "r13", "r14", "r15", "rax", "rcx", "rdx", "rsi", "r8", "r9", "r10", "r11", "xmm0", "xmm1", "xmm2", "xmm3", "xmm4", "xmm5", "xmm6", "xmm7", "xmm8", "xmm9", "xmm10", "xmm11", "xmm12", "xmm13", "xmm14", "xmm15", "memory", "cc");
    return ok;
}
long call_gcc_everything(void);
long ch_allregs(long, long, long, long, long, long, double, double, double, double, double, double, double, double, long, double, long);
struct II ch_ii(struct II s);
struct DD ch_dd(struct DD s);
struct MD ch_md(struct MD s);
struct DM ch_dm(struct DM s);
struct MEM ch_mem(struct MEM s);
long double ch_ld(long double x);
long ch_vsum(int n, ...);
long ch_pressure(long x);
long ch_sort(long *a, long n);
long ch_align(long x);
int main(void) {
    long fails = 0;
    long v = ch_allregs(1,2,3,4,5,6, 1,2,3,4,5,6,7,8, 9, 10.0, 11);
    if (v != 1+4+9+16+25+36 + 36 + 9 + 10 + 11) fails++;
    struct II ii = ch_ii((struct II){3, 4}); if (ii.a != 7 || ii.b != 12) fails++;
    struct DD dd = ch_dd((struct DD){1.5, 2.5}); if (dd.x != 4.0 || dd.y != 6.25) fails++;
    struct MD md = ch_md((struct MD){5, 2.0}); if (md.a != 12 || md.x != 3.0) fails++;
    struct DM dm = ch_dm((struct DM){0.75, 3}); if (dm.x != 1.0 || dm.a != 27) fails++;
    struct MEM mm = ch_mem((struct MEM){1, 2, 3}); if (mm.a != 4 || mm.b != 10 || mm.c != 1) fails++;
    if (ch_ld(2.5L) != 6.0L) fails++;
    if (ch_vsum(4, 10L, 20L, 30L, 40L) != 104) fails++;
    if (ch_pressure(21) != 67 + 46 + 72 + 125 + 182 + 297) fails++;
    if (!canary(ch_pressure)) fails++;
    long arr[5] = {5, 3, 9, 1, 7};
    if (ch_sort(arr, 5) != 1009) fails++;
    if (ch_align(10) != 21 + 7) fails++;
    long t = call_gcc_everything();
    printf("fails=%ld t=%ld canary=%d\n", fails, t, (int)canary(ch_pressure));
    return fails != 0;
}
"#
    );
    let unit_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    fs::write(&unit_src, &unit).unwrap();
    fs::write(&driver_src, &driver).unwrap();
    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let reference = scratch.0.join("reference");
    run(Command::new(&cc)
        .args(flags.split_whitespace())
        .args(["-fuse-ld=mold", "-O2", "-std=gnu23", "-Wl,-z,noexecstack"])
        .arg(&driver_src)
        .arg(&unit_src)
        .arg("-o")
        .arg(&reference));
    let expected = run(&mut Command::new(&reference));
    for (mode, tag) in [
        ("--regalloc", "ra"),
        ("--regalloc-stress=restricted", "restricted"),
        ("--regalloc-stress=spill-all", "spillall"),
        ("--regalloc-stress=shuffle:7", "shuffle"),
    ] {
        let object = scratch.0.join(format!("unit_{tag}.o"));
        let ours = scratch.0.join(format!("ours_{tag}"));
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .arg(mode)
            .arg(&unit_src)
            .arg("-o")
            .arg(&object));
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=gnu23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(&object)
            .arg("-o")
            .arg(&ours));
        let actual = run(&mut Command::new(&ours));
        assert_eq!(actual.stdout, expected.stdout, "mode {mode}");
        assert_eq!(actual.stderr, expected.stderr, "mode {mode}");
    }
}

// psABI §3.2.3: an aggregate whose second eightbyte is only padding has a
// NO_CLASS eightbyte, which takes no register: the aggregate travels in
// its first eightbyte's register alone, in registers, on the stack once
// they run out (16-aligned), as a return value, nested in a larger
// aggregate (over two eightbytes: memory) and through `...`.
#[test]
fn sysv_padded_eightbyte_aggregates_match_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let unit = |me: &str, other: &str| {
        r#"
#include <stdarg.h>
int printf(const char *fmt, ...);
struct pc { _Alignas(16) char c; };
struct pf { _Alignas(16) float f; };
struct pl { _Alignas(16) long l; };
struct ps { _Alignas(16) short a; short b; };
union pu { _Alignas(16) int i; float f; };
struct wrap { struct pc in; };
struct two { struct pc a; struct pl b; };

long OTHER_regs(int a, struct pc x, int b, struct pf y, double c, struct pl z, struct ps w, long d);
long OTHER_stack(long a, long b, long c, long d, long e, struct pc x, long f, struct pl y,
                 struct ps z, double g, struct pf w);
struct pc OTHER_ret_pc(int);
struct pf OTHER_ret_pf(float);
struct pl OTHER_ret_pl(long);
struct ps OTHER_ret_ps(short, short);
union pu OTHER_ret_pu(int);
struct wrap OTHER_ret_wrap(char);
struct two OTHER_ret_two(char, long);
long OTHER_nested(struct wrap w, struct two t, int tail);
double OTHER_take(const char *kinds, ...);

long ME_regs(int a, struct pc x, int b, struct pf y, double c, struct pl z, struct ps w, long d) {
    return a + 3 * x.c + 5 * b + (long)(7 * y.f) + (long)(11 * c) + 13 * z.l + 17 * w.a
           + 19 * w.b + 23 * d;
}
long ME_stack(long a, long b, long c, long d, long e, struct pc x, long f, struct pl y,
              struct ps z, double g, struct pf w) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * x.c + 7 * f + 8 * y.l + 9 * z.a + 10 * z.b
           + (long)(11 * g) + (long)(12 * w.f);
}
struct pc ME_ret_pc(int v) { struct pc r = { (char)v }; return r; }
struct pf ME_ret_pf(float v) { struct pf r = { v * 2 }; return r; }
struct pl ME_ret_pl(long v) { struct pl r = { v - 1 }; return r; }
struct ps ME_ret_ps(short a, short b) { struct ps r = { a, b }; return r; }
union pu ME_ret_pu(int v) { union pu r; r.i = v; return r; }
struct wrap ME_ret_wrap(char c) { struct wrap r = { { c } }; return r; }
struct two ME_ret_two(char c, long l) { struct two r = { { c }, { l } }; return r; }
long ME_nested(struct wrap w, struct two t, int tail) {
    return w.in.c + 3 * t.a.c + 5 * t.b.l + 7 * tail;
}
double ME_take(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = 0;
    for (int k = 0; kinds[k]; k++) {
        s *= 3;
        switch (kinds[k]) {
        case 'c': s += va_arg(ap, struct pc).c; break;
        case 'f': s += va_arg(ap, struct pf).f; break;
        case 'l': s += va_arg(ap, struct pl).l; break;
        case 's': { struct ps v = va_arg(ap, struct ps); s += v.a - v.b; break; }
        case 't': { struct two v = va_arg(ap, struct two); s += v.a.c + v.b.l; break; }
        case 'n': s += va_arg(ap, int); break;
        default: s += va_arg(ap, double); break;
        }
    }
    va_end(ap);
    return s;
}

void ME_calls(void) {
    struct pc c = { 9 };
    struct pf f = { 1.5f };
    struct pl l = { 1000 };
    struct ps s = { -3, 4 };
    struct wrap w = { { 6 } };
    struct two t = { { 2 }, { 300 } };
    printf("%ld\n", OTHER_regs(1, c, 2, f, 0.5, l, s, 40));
    printf("%ld\n", OTHER_stack(1, 2, 3, 4, 5, c, 6, l, s, 2.5, f));
    printf("%d %.2f %ld\n", OTHER_ret_pc(-7).c, OTHER_ret_pf(1.25f).f, OTHER_ret_pl(5).l);
    struct ps rs = OTHER_ret_ps(-8, 9);
    printf("%d %d %d\n", rs.a, rs.b, OTHER_ret_pu(123456).i);
    struct two rt = OTHER_ret_two(5, -77);
    printf("%d %d %ld\n", OTHER_ret_wrap(33).in.c, rt.a.c, rt.b.l);
    printf("%ld\n", OTHER_nested(w, t, 8));
    printf("%.2f\n", OTHER_take("cnflsgt", c, 4, f, l, s, 0.25, t));
    printf("%.2f\n", OTHER_take("nnnnnncclgff", 1, 2, 3, 4, 5, 6, c, c, l, 7.5, f, f));
}
"#
        .replace("ME_", me)
        .replace("OTHER_", other)
    };
    fs::write(&chellsey_src, unit("ch_", "gcc_")).unwrap();
    let main = "void ch_calls(void);\nint main(void) {\n    gcc_calls();\n    ch_calls();\n}\n";
    let driver = unit("gcc_", "ch_") + main;
    fs::write(&driver_src, driver).unwrap();

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let include = run(Command::new(&cc).arg("-print-file-name=include")).stdout;
    let include = String::from_utf8(include).unwrap();
    for (mode, opt) in [("O0", "-O0"), ("O2", "-O2")] {
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .arg(opt)
            .arg("-isystem")
            .arg(include.trim())
            .arg(&chellsey_src)
            .arg("-o")
            .arg(&object));
        for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
            run(Command::new(&cc)
                .args(flags.split_whitespace())
                .args(["-fuse-ld=mold", "-O2", "-std=c17", "-Wl,-z,noexecstack"])
                .arg(&driver_src)
                .arg(input)
                .arg("-o")
                .arg(output));
        }
        let expected = run(&mut Command::new(&reference));
        let actual = run(&mut Command::new(&ours));
        assert_eq!(actual.stdout, expected.stdout, "mode {mode}");
        assert_eq!(actual.stderr, expected.stderr, "mode {mode}");
    }
}

// Packed records by value: a member off its natural alignment makes even a
// small record class MEMORY, while a packed record whose members all
// happen to sit aligned (or are bit-fields) still travels in registers; an
// array member is judged by its first element only, as gcc does. Records
// under `#pragma pack` likewise, by where their members land.
#[test]
fn packed_struct_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let unit = |me: &str, other: &str| {
        r#"
#include <stdarg.h>
int printf(const char *fmt, ...);
struct __attribute__((packed)) cs { char c; short s; };
struct __attribute__((packed)) sc { short s; char c; };
struct __attribute__((packed)) cd { char c; double d; };
struct __attribute__((packed)) ff { float a, b; };
struct __attribute__((packed)) ici { int a; char b; int c; };
struct __attribute__((packed, aligned(4))) ci4 { char c; int i; };
struct __attribute__((packed)) cbf { char c; int x : 20; unsigned y : 12; };
struct __attribute__((packed)) five { int i; char c; };
struct two5 { struct five a[2]; };
struct __attribute__((packed)) ld { long double x; };
union __attribute__((packed)) cu { char c[3]; short s; };
struct holder { char c; struct cs in __attribute__((packed)); };
#pragma pack(push, 2)
struct p2i { char c; int i; };
struct p2s { char c; short s; long l; };
#pragma pack(pop)

long OTHER_regs(int a, struct cs x, struct sc y, double b, struct cd z, struct ff w,
                struct ici v, long c);
long OTHER_more(struct ci4 a, struct cbf b, struct two5 c, int d, union cu e, struct holder f);
struct cs OTHER_ret_cs(int);
struct sc OTHER_ret_sc(int);
struct cd OTHER_ret_cd(double);
struct ff OTHER_ret_ff(float);
struct ici OTHER_ret_ici(int);
struct ci4 OTHER_ret_ci4(int);
struct cbf OTHER_ret_cbf(int);
struct two5 OTHER_ret_two5(int);
struct ld OTHER_ret_ld(long double);
struct p2i OTHER_pragma(struct p2i a, struct p2s b, int c);
double OTHER_take(const char *kinds, ...);

long ME_regs(int a, struct cs x, struct sc y, double b, struct cd z, struct ff w,
             struct ici v, long c) {
    return a + 3 * x.c + 5 * x.s + 7 * y.s + 11 * y.c + (long)(13 * b) + 17 * z.c
           + (long)(19 * z.d) + (long)(23 * w.a) + (long)(29 * w.b) + 31 * v.a + 37 * v.b
           + 41 * v.c + 43 * c;
}
long ME_more(struct ci4 a, struct cbf b, struct two5 c, int d, union cu e, struct holder f) {
    return a.c + 3 * a.i + 5 * b.c + 7 * b.x + 11 * b.y + 13 * c.a[0].i + 17 * c.a[0].c
           + 19 * c.a[1].i + 23 * c.a[1].c + 29 * d + 31 * e.s + 37 * f.c + 41 * f.in.c
           + 43 * f.in.s;
}
struct cs ME_ret_cs(int v) { struct cs r = { (char)v, (short)(v * 100) }; return r; }
struct sc ME_ret_sc(int v) { struct sc r = { (short)(v * 100), (char)v }; return r; }
struct cd ME_ret_cd(double v) { struct cd r = { 'd', v * 2 }; return r; }
struct ff ME_ret_ff(float v) { struct ff r = { v, -v }; return r; }
struct ici ME_ret_ici(int v) { struct ici r = { v, (char)(v + 1), v * 3 }; return r; }
struct ci4 ME_ret_ci4(int v) { struct ci4 r = { (char)v, v * 7 }; return r; }
struct cbf ME_ret_cbf(int v) { struct cbf r = { (char)v, v * 1000, (unsigned)v }; return r; }
struct two5 ME_ret_two5(int v) { struct two5 r = { { { v, 'a' }, { -v, 'b' } } }; return r; }
struct ld ME_ret_ld(long double v) { struct ld r = { v / 4 }; return r; }
struct p2i ME_pragma(struct p2i a, struct p2s b, int c) {
    struct p2i r = { (char)(a.c + b.c), a.i * 3 + b.s * 5 + (int)b.l * 7 + c };
    return r;
}
double ME_take(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = 0;
    for (int k = 0; kinds[k]; k++) {
        s *= 3;
        switch (kinds[k]) {
        case 'c': { struct cs v = va_arg(ap, struct cs); s += v.c + v.s; break; }
        case 's': { struct sc v = va_arg(ap, struct sc); s += v.s - v.c; break; }
        case 'd': { struct cd v = va_arg(ap, struct cd); s += v.c + v.d; break; }
        case 'f': { struct ff v = va_arg(ap, struct ff); s += v.a - v.b; break; }
        case 'i': { struct ici v = va_arg(ap, struct ici); s += v.a + v.b + v.c; break; }
        case 'b': { struct cbf v = va_arg(ap, struct cbf); s += v.c + v.x + v.y; break; }
        case 'n': s += va_arg(ap, int); break;
        default: s += va_arg(ap, double); break;
        }
    }
    va_end(ap);
    return s;
}

void ME_calls(void) {
    struct cs x = { 3, -4 };
    struct sc y = { 500, 6 };
    struct cd z = { 7, 0.5 };
    struct ff w = { 1.5f, 2.5f };
    struct ici v = { -9, 10, 11 };
    struct ci4 a = { 12, -13 };
    struct cbf b = { 14, -15, 16 };
    struct two5 c = { { { 17, 18 }, { 19, 20 } } };
    union cu e;
    e.s = 21;
    struct holder f = { 22, { 23, 24 } };
    printf("%ld\n", OTHER_regs(1, x, y, 2.0, z, w, v, 3));
    printf("%ld\n", OTHER_more(a, b, c, 25, e, f));
    struct cs rcs = OTHER_ret_cs(5);
    struct sc rsc = OTHER_ret_sc(6);
    struct cd rcd = OTHER_ret_cd(1.25);
    struct ff rff = OTHER_ret_ff(3.5f);
    printf("%d %d %d %d %d %.2f %.2f %.2f\n", rcs.c, rcs.s, rsc.s, rsc.c, rcd.c, rcd.d,
           rff.a, rff.b);
    struct ici rici = OTHER_ret_ici(7);
    struct ci4 rci4 = OTHER_ret_ci4(8);
    struct cbf rcbf = OTHER_ret_cbf(9);
    struct two5 rtwo = OTHER_ret_two5(10);
    printf("%d %d %d %d %d %d %d %u %d %d %d %d\n", rici.a, rici.b, rici.c, rci4.c, rci4.i,
           rcbf.c, rcbf.x, rcbf.y, rtwo.a[0].i, rtwo.a[0].c, rtwo.a[1].i, rtwo.a[1].c);
    printf("%.3Lf\n", OTHER_ret_ld(3.0L).x);
    struct p2i pi = { 1, 2 };
    struct p2s ps = { 3, 4, 5 };
    struct p2i rp = OTHER_pragma(pi, ps, 6);
    printf("%d %d\n", rp.c, rp.i);
    printf("%.2f\n", OTHER_take("csdfibn", x, y, z, w, v, b, 4));
    printf("%.2f\n", OTHER_take("nnnnnnccddff", 1, 2, 3, 4, 5, 6, x, x, z, z, w, w));
}
"#
        .replace("ME_", me)
        .replace("OTHER_", other)
    };
    fs::write(&chellsey_src, unit("ch_", "gcc_")).unwrap();
    let main = "void ch_calls(void);\nint main(void) {\n    gcc_calls();\n    ch_calls();\n}\n";
    let driver = unit("gcc_", "ch_") + main;
    fs::write(&driver_src, driver).unwrap();

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let include = run(Command::new(&cc).arg("-print-file-name=include")).stdout;
    let include = String::from_utf8(include).unwrap();
    for (mode, opt) in [("O0", "-O0"), ("O2", "-O2")] {
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .arg(opt)
            .arg("-isystem")
            .arg(include.trim())
            .arg(&chellsey_src)
            .arg("-o")
            .arg(&object));
        for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
            run(Command::new(&cc)
                .args(flags.split_whitespace())
                .args(["-fuse-ld=mold", "-O2", "-std=gnu17", "-Wl,-z,noexecstack"])
                .arg(&driver_src)
                .arg(input)
                .arg("-o")
                .arg(output));
        }
        let expected = run(&mut Command::new(&reference));
        let actual = run(&mut Command::new(&ours));
        assert_eq!(actual.stdout, expected.stdout, "mode {mode}");
        assert_eq!(actual.stderr, expected.stderr, "mode {mode}");
    }
}

#[test]
fn overaligned_struct_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();
    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let unit = |me: &str, other: &str| {
        r#"
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>

struct s32 { _Alignas(32) long a, b, c, d; };
struct s64 { _Alignas(64) long a, b, c, d, e, f, g, h; };

static struct s32 g32 = { 11, 22, 33, 44 };
static struct s64 g64 = { 55, 66, 77, 88, 99, 110, 121, 132 };

struct s32 OTHER_va32(int n, ...);
struct s64 OTHER_va64(int n, ...);
struct s32 OTHER_dir32(int a, int b, int c, int d, int e, int f, int g, struct s32 v);
struct s64 OTHER_dir64(int a, long double ld, struct s64 v);

struct s32 ME_va32(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long sum = 0;
    for (int i = 0; i < n; i++) sum += va_arg(ap, int);
    struct s32 v = va_arg(ap, struct s32);
    va_end(ap);
    v.a += sum;
    return v;
}

struct s64 ME_va64(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long sum = 0;
    for (int i = 0; i < n; i++) sum += va_arg(ap, int);
    long double ld = va_arg(ap, long double);
    struct s32 v32 = va_arg(ap, struct s32);
    int mid = va_arg(ap, int);
    struct s64 v64 = va_arg(ap, struct s64);
    va_end(ap);
    v64.a += sum + (long)ld + v32.a + v32.d + mid;
    return v64;
}

struct s32 ME_dir32(int a, int b, int c, int d, int e, int f, int g, struct s32 v) {
    if (((uintptr_t)&v & 31u) != 0) printf("BAD32\n");
    v.a += a + b + c + d + e + f + g;
    return v;
}

struct s64 ME_dir64(int a, long double ld, struct s64 v) {
    if (((uintptr_t)&v & 63u) != 0) printf("BAD64\n");
    v.h += a + (long)ld;
    return v;
}

void ME_calls(void) {
    struct s32 r1 = OTHER_va32(0, g32);
    struct s32 r2 = OTHER_va32(7, 1, 2, 3, 4, 5, 6, 7, g32);
    struct s64 r3 = OTHER_va64(6, 1, 2, 3, 4, 5, 6, 9.0L, g32, 8, g64);
    struct s32 d1 = OTHER_dir32(1, 2, 3, 4, 5, 6, 7, g32);
    struct s64 d2 = OTHER_dir64(3, 4.0L, g64);
    printf("%ld,%ld %ld,%ld %ld,%ld %ld,%ld %ld,%ld\n",
           r1.a, r1.d, r2.a, r2.d, r3.a, r3.h, d1.a, d1.d, d2.a, d2.h);
}
"#
        .replace("ME_", me)
        .replace("OTHER_", other)
    };
    fs::write(&chellsey_src, unit("ch_", "gcc_")).unwrap();
    let main = "void ch_calls(void);\nint main(void) {\n    gcc_calls();\n    ch_calls();\n}\n";
    fs::write(&driver_src, unit("gcc_", "ch_") + main).unwrap();

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let include = run(Command::new(&cc).arg("-print-file-name=include")).stdout;
    let include = String::from_utf8(include).unwrap();
    for (mode, opt) in [("O0", "-O0"), ("O2", "-O2")] {
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .arg(opt)
            .arg("-isystem")
            .arg(include.trim())
            .arg(&chellsey_src)
            .arg("-o")
            .arg(&object));
        for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
            run(Command::new(&cc)
                .args(flags.split_whitespace())
                .args(["-fuse-ld=mold", "-O2", "-std=c17", "-Wl,-z,noexecstack"])
                .arg(&driver_src)
                .arg(input)
                .arg("-o")
                .arg(output));
        }
        let expected = run(&mut Command::new(&reference));
        let actual = run(&mut Command::new(&ours));
        assert_eq!(actual.stdout, expected.stdout, "mode {mode}");
        assert_eq!(actual.stderr, expected.stderr, "mode {mode}");
    }
}

#[test]
fn overaligned_sret_with_vla_caller_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();
    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let unit = |me: &str, other: &str| {
        r#"
#include <stdint.h>
#include <stdio.h>

struct s32 { _Alignas(32) long a, b, c, d; };
struct s64 { _Alignas(64) long a, b, c, d, e, f, g, h; };

struct s32 OTHER_ret32(int n);
struct s64 OTHER_ret64(long n);
struct s32 OTHER_callee_vla(int n);
int OTHER_take32(struct s32 v);
struct s32 OTHER_with_stack64(int a, int b, int c, int d, int e, int f, struct s64 v);

struct s32 ME_ret32(int n) {
    struct s32 r = { n, n + 1, n + 2, n + 3 };
    r.a += (((uintptr_t)&r % 32) != 0) * 1000;
    return r;
}

struct s64 ME_ret64(long n) {
    struct s64 r = { n, n + 1, n + 2, n + 3, n + 4, n + 5, n + 6, n + 7 };
    r.a += (((uintptr_t)&r % 64) != 0) * 1000;
    return r;
}

struct s32 ME_callee_vla(int n) {
    int v[n];
    v[0] = n;
    struct s32 r = { v[0], v[0] + 1, v[0] + 2, v[0] + 3 };
    r.a += (((uintptr_t)&r % 32) != 0) * 1000;
    return r;
}

int ME_take32(struct s32 v) {
    return (int)(v.a + v.d);
}

struct s32 ME_with_stack64(int a, int b, int c, int d, int e, int f, struct s64 v) {
    if (((uintptr_t)&v % 64) != 0) printf("BAD64\n");
    struct s32 r = { a + b + c + d + e + f + v.a, v.b, v.c, v.h };
    return r;
}

void ME_calls(void) {
    int n = 5;
    int vla[n];
    vla[0] = 1;
    vla[4] = 9;
    _Alignas(128) long loc128[2] = { 3, 4 };
    struct s32 r1 = OTHER_ret32(n + vla[0]);
    OTHER_ret64(7);
    int u = OTHER_take32(OTHER_ret32(10));
    struct s32 r3 = OTHER_with_stack64(1, 2, 3, 4, 5, 6, OTHER_ret64(20));
    struct s64 (*fp)(long) = OTHER_ret64;
    struct s64 r2 = fp(40);
    long acc = 0;
    int bad = 0;
    for (int k = 0; k < 20; k++) {
        long buf[k + 3];
        for (int i = 0; i < k + 3; i++) buf[i] = i + k;
        struct s64 lr;
        if (k % 2)
            lr = fp(k);
        else
            lr = OTHER_ret64(k);
        bad += ((uintptr_t)&lr % 64) != 0;
        struct s32 l32 = OTHER_ret32(k);
        bad += ((uintptr_t)&l32 % 32) != 0;
        acc += lr.a + lr.b + buf[0] + buf[k + 2] + l32.a + l32.d;
    }
    struct s32 m = OTHER_callee_vla(12);
    char *p = __builtin_alloca(37);
    p[0] = 5;
    struct s32 after = OTHER_ret32(90 + p[0]);
    printf("%ld,%ld %d %ld %ld,%ld %d %ld %ld %d %ld\n",
           r1.a, r1.d, u, r3.a, r2.a, r2.b, bad, acc, loc128[0] + loc128[1], vla[0] + vla[4], m.a);
    printf("%d %d %d %ld\n", (int)after.a, (int)((uintptr_t)&after % 32),
           (int)((uintptr_t)loc128 % 128), m.d);
}
"#
        .replace("ME_", me)
        .replace("OTHER_", other)
    };
    fs::write(&chellsey_src, unit("ch_", "gcc_")).unwrap();
    let main = "void ch_calls(void);\nint main(void) {\n    gcc_calls();\n    ch_calls();\n}\n";
    fs::write(&driver_src, unit("gcc_", "ch_") + main).unwrap();

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let include = run(Command::new(&cc).arg("-print-file-name=include")).stdout;
    let include = String::from_utf8(include).unwrap();
    for (mode, opt) in [("O0", "-O0"), ("O2", "-O2")] {
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .arg(opt)
            .arg("-isystem")
            .arg(include.trim())
            .arg(&chellsey_src)
            .arg("-o")
            .arg(&object));
        for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
            run(Command::new(&cc)
                .args(flags.split_whitespace())
                .args(["-fuse-ld=mold", "-O2", "-std=c17", "-Wl,-z,noexecstack"])
                .arg(&driver_src)
                .arg(input)
                .arg("-o")
                .arg(output));
        }
        let expected = run(&mut Command::new(&reference));
        let actual = run(&mut Command::new(&ours));
        assert_eq!(actual.stdout, expected.stdout, "mode {mode}");
        assert_eq!(actual.stderr, expected.stderr, "mode {mode}");
    }
}

// Atomic objects libatomic accesses (16- and 24-byte structures, `long
// double`) shared by a gcc-built and a chellsey-built object: each side
// reads what the other stored, and a thread running each side's CAS and
// compound-assignment loops loses no update and sees no torn value. The
// objects are defined on the side under test, so their layout must agree.
#[test]
fn libatomic_objects_are_shared_with_gcc_across_threads() {
    let scratch = Scratch::new();
    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let common = |prefix: &str, storage: &str| {
        format!(
            r#"
#include <stdatomic.h>
#include <stddef.h>
struct S16 {{ long a, b; }};
struct S24 {{ long a, b, c; }};
{storage}_Atomic struct S16 g16;
{storage}_Atomic struct S24 g24;
{storage}_Atomic long double gld;

void {prefix}store(long x) {{
    g16 = (struct S16){{ x, -x }};
    atomic_store(&g24, ((struct S24){{ x, x + 1, x + 2 }}));
    gld = x;
}}

long {prefix}check(void) {{
    struct S16 a = atomic_load(&g16);
    struct S24 b = g24;
    long double c = gld;
    if (a.b != -a.a || b.b != b.a + 1 || b.c != b.a + 2) return -1;
    return a.a + b.a + (long)c;
}}

void *{prefix}worker(void *arg) {{
    (void)arg;
    for (int i = 0; i < 20000; i++) {{
        gld += 1;
        struct S16 c16 = g16, n16;
        do {{
            if (c16.b != -c16.a) return "torn16";
            n16 = (struct S16){{ c16.a + 1, -(c16.a + 1) }};
        }} while (!atomic_compare_exchange_weak(&g16, &c16, n16));
        struct S24 c24 = atomic_load(&g24), n24;
        do {{
            if (c24.b != c24.a + 1 || c24.c != c24.a + 2) return "torn24";
            n24 = (struct S24){{ c24.a + 2, c24.a + 3, c24.a + 4 }};
        }} while (!atomic_compare_exchange_strong(&g24, &c24, n24));
    }}
    return NULL;
}}
"#
        )
    };
    fs::write(&chellsey_src, common("ch_", "")).unwrap();
    let main = r#"
#include <pthread.h>
#include <stdio.h>
void ch_store(long x);
long ch_check(void);
void *ch_worker(void *arg);

int main(void) {
    ch_store(5);
    printf("%ld\n", gcc_check());
    gcc_store(7);
    printf("%ld\n", ch_check());
    gcc_store(0);
    pthread_t a, b;
    pthread_create(&a, NULL, ch_worker, NULL);
    pthread_create(&b, NULL, gcc_worker, NULL);
    void *ra, *rb;
    pthread_join(a, &ra);
    pthread_join(b, &rb);
    printf("%s %s %ld %ld\n", ra ? (char *)ra : "ok", rb ? (char *)rb : "ok",
           ch_check(), gcc_check());
    return 0;
}
"#;
    fs::write(&driver_src, common("gcc_", "extern ") + main).unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg("-O2")
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args([
                "-fuse-ld=mold",
                "-O2",
                "-std=c17",
                "-pthread",
                "-Wl,-z,noexecstack",
            ])
            .arg(&driver_src)
            .arg(input)
            .args(["-latomic", "-o"])
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(
        String::from_utf8_lossy(&expected.stdout),
        "15\n21\nok ok 160000 160000\n"
    );
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// `_Atomic` complex objects (8 bytes lock-free, 16 and 32 through
// libatomic) shared by a gcc-built and a chellsey-built object, as the
// test above shares structures: each side reads what the other stored,
// and a thread running each side's compound assignments (complex and real
// places, `++`) and compare-exchange loops loses no update and sees no
// torn value (an imaginary part always the negated real part). Atomic
// complex parameters, and records with atomic members, pass by value as
// their plain types do, in both directions.
#[test]
fn atomic_complex_objects_are_shared_with_gcc_across_threads() {
    let scratch = Scratch::new();
    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let common = |prefix: &str, other: &str, storage: &str| {
        format!(
            r#"
#include <complex.h>
#include <stdatomic.h>
#include <stddef.h>
struct H {{ _Atomic float _Complex z; _Atomic float w; }};
struct D {{ _Atomic double d; long k; }};
{storage}_Atomic float _Complex gf;
{storage}_Atomic double _Complex gd;
{storage}_Atomic long double _Complex gl;
{storage}_Atomic(double _Complex) gn;
{storage}_Atomic long double gr;

void {prefix}store(double x) {{
    gf = x - x * I;
    atomic_store(&gd, x - x * I);
    gl = x - x * I;
    gn = x + 7 * I;
    gr = x;
}}

long {prefix}check(void) {{
    float _Complex f = atomic_load(&gf);
    double _Complex d = gd;
    long double _Complex l = gl;
    double _Complex n = atomic_load(&gn);
    if (cimagf(f) != -crealf(f) || cimag(d) != -creal(d) || cimagl(l) != -creall(l)
        || cimag(n) != 7)
        return -1;
    return (long)(crealf(f) + creal(d) + creall(l) + creal(n) + gr);
}}

void *{prefix}worker(void *arg) {{
    (void)arg;
    for (int i = 0; i < 20000; i++) {{
        gf += 1 - I;
        gl += 1.0L - 1.0L * I;
        gn++;
        gr += 1 + 2 * I;
        double _Complex cd = gd, nd;
        do {{
            if (cimag(cd) != -creal(cd)) return "torn16";
            nd = cd + (1 - I);
        }} while (!atomic_compare_exchange_weak(&gd, &cd, nd));
        long double _Complex cl = atomic_load(&gl), nl;
        do {{
            if (cimagl(cl) != -creall(cl)) return "torn32";
            nl = cl + (1 - I);
        }} while (!atomic_compare_exchange_strong(&gl, &cl, nl));
        float _Complex cf = gf;
        if (cimagf(cf) != -crealf(cf)) return "torn8";
    }}
    return NULL;
}}

double {prefix}take(_Atomic float _Complex f, _Atomic double _Complex d,
                    _Atomic long double _Complex l, struct H h, struct D e) {{
    f *= 2;
    float _Complex hz = h.z;
    return crealf(f) + cimagf(f) + creal(d) + 10 * cimag(d) + creall(l)
        + 100 * cimagl(l) + crealf(hz) + cimagf(hz) + h.w + e.d + e.k;
}}

double {other}take(_Atomic float _Complex f, _Atomic double _Complex d,
                   _Atomic long double _Complex l, struct H h, struct D e);

double {prefix}call(void) {{
    struct H h = {{ 1 + 2 * I, 3 }};
    struct D e = {{ 4, 5 }};
    return {other}take(gf, gd, gl, h, e);
}}
"#
        )
    };
    fs::write(&chellsey_src, common("ch_", "gcc_", "")).unwrap();
    let main = r#"
#include <pthread.h>
#include <stdio.h>
void ch_store(double x);
long ch_check(void);
void *ch_worker(void *arg);
double ch_call(void);

int main(void) {
    ch_store(5);
    printf("%ld\n", gcc_check());
    gcc_store(7);
    printf("%ld\n", ch_check());
    printf("%g %g\n", ch_call(), gcc_call());
    gcc_store(0);
    pthread_t a, b;
    pthread_create(&a, NULL, ch_worker, NULL);
    pthread_create(&b, NULL, gcc_worker, NULL);
    void *ra, *rb;
    pthread_join(a, &ra);
    pthread_join(b, &rb);
    printf("%s %s %ld %ld\n", ra ? (char *)ra : "ok", rb ? (char *)rb : "ok",
           ch_check(), gcc_check());
    return 0;
}
"#;
    fs::write(&driver_src, common("gcc_", "ch_", "extern ") + main).unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg("-O2")
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args([
                "-fuse-ld=mold",
                "-O2",
                "-std=c17",
                "-pthread",
                "-Wl,-z,noexecstack",
            ])
            .arg(&driver_src)
            .arg(input)
            .args(["-latomic", "-o"])
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(
        String::from_utf8_lossy(&expected.stdout),
        "25\n35\n-741 -741\nok ok 240000 240000\n"
    );
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

// `__int128` and `unsigned __int128` across the chellsey/gcc boundary in both
// directions at -O0 and -O2: GPR pairs, spilling to 16-byte aligned stack
// slots without consuming a lone remaining GPR, `rax:rdx` returns, aggregates
// (2-eightbyte INTEGER struct/union and >16B MEMORY struct with hidden sret),
// indirect calls, and `va_arg` across both the GP register save area and the
// 16-byte aligned overflow area.
#[test]
fn sysv_int128_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    let common_decls = r#"
#include <stdarg.h>
#include <stdint.h>

struct Box128 { __int128 x; };
struct Big128 { char tag; __int128 x; };
union Mix128 { unsigned __int128 u; double d; };

static unsigned __int128 mk128(uint64_t hi, uint64_t lo) {
    return ((unsigned __int128)hi << 64) | (unsigned __int128)lo;
}
"#;

    let side_fns = r#"
__int128 PFX_add3(__int128 a, __int128 b, __int128 c) {
    return a + b * 3 - c;
}

unsigned __int128 PFX_overflow(long a, long b, long c, long d, long e,
                               unsigned __int128 s0, long f_in_r9,
                               long s_odd, unsigned __int128 s1) {
    return (unsigned __int128)a + (unsigned __int128)b * 2
         + (unsigned __int128)c * 3 + (unsigned __int128)d * 4
         + (unsigned __int128)e * 5 + (unsigned __int128)f_in_r9 * 6
         + (unsigned __int128)s_odd * 7 + (s0 ^ (s1 << 1));
}

struct Box128 PFX_box(struct Box128 b, __int128 k) {
    b.x += k;
    return b;
}

struct Big128 PFX_big(struct Big128 b, __int128 a, __int128 c, __int128 d, long in_r9) {
    b.tag++;
    b.x += a - c + d + in_r9;
    return b;
}

union Mix128 PFX_union(union Mix128 m) {
    m.u ^= mk128(0x1111222233334444ULL, 0x5555666677778888ULL);
    return m;
}

__int128 PFX_through(__int128 (*fn)(__int128, __int128, __int128), __int128 x) {
    return fn(x, x + 1, x + 2);
}

unsigned __int128 PFX_va_regs(int n, ...) {
    va_list ap;
    va_start(ap, n);
    unsigned __int128 acc = 0;
    for (int i = 0; i < n; i++) {
        unsigned __int128 v = va_arg(ap, unsigned __int128);
        acc = (acc * 131) ^ v;
    }
    va_end(ap);
    return acc;
}

// 5 fixed ints fill rdi..r8 (gp_offset=40): the first __int128 overflows
// onto the stack, the following int still reads r9 from the save area, then
// a stack int + 16-aligned stack __int128 come from overflow_arg_area.
unsigned __int128 PFX_va_split(long a, long b, long c, long d, long e, ...) {
    va_list ap;
    va_start(ap, e);
    unsigned __int128 x = va_arg(ap, unsigned __int128);
    long r9v = va_arg(ap, long);
    long stk_i = va_arg(ap, long);
    unsigned __int128 y = va_arg(ap, unsigned __int128);
    va_end(ap);
    return (unsigned __int128)(a + b + c + d + e + r9v * 10 + stk_i * 100)
         + x + (y << 3);
}

int PFX_call_other(void) {
    unsigned __int128 u0 = mk128(0x0123456789abcdefULL, 0xfedcba9876543210ULL);
    unsigned __int128 u1 = mk128(0x1020304050607080ULL, 0x90a0b0c0d0e0f001ULL);
    unsigned __int128 u2 = mk128(0x0011223344556677ULL, 0x8899aabbccddeeffULL);
    __int128 r1 = OTHER_add3((__int128)u0, (__int128)u1, (__int128)u2);
    if (r1 != (__int128)u0 + (__int128)u1 * 3 - (__int128)u2) return 1;

    unsigned __int128 r2 = OTHER_overflow(1, 2, 3, 4, 5, u0, 6, 7, u1);
    unsigned __int128 e2 = (unsigned __int128)(1 + 4 + 9 + 16 + 25 + 36 + 49)
                         + (u0 ^ (u1 << 1));
    if (r2 != e2) return 2;

    struct Box128 bx = { (__int128)u0 };
    if (OTHER_box(bx, (__int128)u1).x != (__int128)u0 + (__int128)u1) return 3;

    struct Big128 bg = { 'a', (__int128)u0 };
    struct Big128 rbg = OTHER_big(bg, (__int128)u1, (__int128)u2, -(__int128)u1, 42);
    if (rbg.tag != 'b' || rbg.x != (__int128)u0 - (__int128)u2 + 42) return 4;

    union Mix128 m;
    m.u = u0;
    if (OTHER_union(m).u != (u0 ^ mk128(0x1111222233334444ULL, 0x5555666677778888ULL)))
        return 5;

    if (OTHER_through(OTHER_add3, (__int128)u0) != (__int128)u0 * 3 + 1) return 6;

    unsigned __int128 rv = OTHER_va_regs(4, u0, u1, u2, u0 ^ u1);
    unsigned __int128 ev = (((((0 * 131) ^ u0) * 131) ^ u1) * 131 ^ u2) * 131 ^ (u0 ^ u1);
    if (rv != ev) return 7;

    unsigned __int128 sv = OTHER_va_split(1, 2, 3, 4, 5, u0, 77L, 88L, u1);
    unsigned __int128 esv = (unsigned __int128)(15 + 770 + 8800) + u0 + (u1 << 3);
    if (sv != esv) return 8;

    return 0;
}
"#;
    let unit = |pfx: &str, other: &str| side_fns.replace("PFX_", pfx).replace("OTHER_", other);
    let protos = |pfx: &str| {
        format!(
            r#"
__int128 {pfx}add3(__int128, __int128, __int128);
unsigned __int128 {pfx}overflow(long, long, long, long, long,
                                unsigned __int128, long, long, unsigned __int128);
struct Box128 {pfx}box(struct Box128, __int128);
struct Big128 {pfx}big(struct Big128, __int128, __int128, __int128, long);
union Mix128 {pfx}union(union Mix128);
__int128 {pfx}through(__int128 (*)(__int128, __int128, __int128), __int128);
unsigned __int128 {pfx}va_regs(int, ...);
unsigned __int128 {pfx}va_split(long, long, long, long, long, ...);
int {pfx}call_other(void);
"#
        )
    };

    fs::write(
        &chellsey_src,
        format!(
            "{common_decls}{}{}",
            protos("gcc_"),
            unit("chellsey_", "gcc_")
        ),
    )
    .unwrap();

    fs::write(
        &driver_src,
        format!(
            "{common_decls}\n#include <stdio.h>\n{}{}\n{}",
            protos("chellsey_"),
            unit("gcc_", "chellsey_"),
            r#"
int main(void) {
    int a = chellsey_call_other();
    int b = gcc_call_other();
    if (a != 0 || b != 0) {
        fprintf(stderr, "fail: chellsey=%d gcc=%d\n", a, b);
        return 1;
    }
    puts("abi int128 OK");
    return 0;
}
"#
        ),
    )
    .unwrap();

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");

    run(Command::new(&cc)
        .args(flags.split_whitespace())
        .args(["-fuse-ld=mold", "-O2", "-std=gnu17", "-Wl,-z,noexecstack"])
        .arg(&driver_src)
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&reference));
    let expected = run(&mut Command::new(&reference));
    assert_eq!(String::from_utf8_lossy(&expected.stdout), "abi int128 OK\n");

    for opt in ["-O0", "-O2"] {
        let object = scratch.0.join(format!("unit_{opt}.o"));
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .arg(opt)
            .arg(&chellsey_src)
            .arg("-o")
            .arg(&object));
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=gnu17", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(&object)
            .arg("-o")
            .arg(&ours));
        let actual = run(&mut Command::new(&ours));
        assert_eq!(actual.stdout, expected.stdout, "failed at {opt}");
        assert_eq!(actual.stderr, expected.stderr, "failed at {opt}");
    }
}

#[test]
fn gnu_vector_abi_matches_gcc_in_both_directions() {
    let scratch = Scratch::new();

    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let object = scratch.0.join("unit.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    fs::write(
        &chellsey_src,
        r#"
#include <stdarg.h>

typedef int v4i __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
typedef int v8i __attribute__((vector_size(32)));
typedef double v4d __attribute__((vector_size(32)));

struct W16 { v4i v; };
struct W32 { v8i v; };
struct Mix { int n; v2d d; char c; };
struct Two { v4i a; v4i b; };

long gcc_many(long i, v4i a, v2d b, v4f c, v4i d, v2d e, v4f f, v4i g, v2d h, v4i k);
double gcc_sumva(int n, ...);
int gcc_take8(v8i a, int x);
v8i gcc_give8(int x);

int call_gcc_all(void) {
    long m = gcc_many(100, (v4i){1, 2, 3, 4}, (v2d){10, 20}, (v4f){1, 2, 3, 4},
                      (v4i){5, 6, 7, 8}, (v2d){30, 40}, (v4f){5, 6, 7, 8},
                      (v4i){9, 10, 11, 12}, (v2d){50, 60}, (v4i){13, 14, 15, 16});
    if (m != 100 + 2 + 10 + 3 + 8 + 40 + 5 + 11 + 60 + 13) return 1;
    double s = gcc_sumva(3, (v4i){1, 2, 3, 4}, (v2d){10, 20}, (v4f){1, 2, 3, 4},
                         (v8i){1, 2, 3, 4, 5, 6, 7, 8});
    if (s != 3 + 10 + 3 + 8) return 2;
    if (gcc_take8((v8i){1, 2, 3, 4, 5, 6, 7, 8}, 100) != 108) return 3;
    v8i g8 = gcc_give8(20);
    if (g8[0] != 20 || g8[7] != 27) return 4;
    return 0;
}

int ch_take4(v4i a, int x) { return a[0] + a[3] * 10 + x; }
v4i ch_give4(int x) { v4i r = {x, x + 1, x + 2, x + 3}; return r; }
float ch_takef(v4f a, float x) { return a[1] + a[2] + x; }
v4f ch_givef(float x) { v4f r = {x, x * 2, x * 3, x * 4}; return r; }
double ch_taked(v2d a, double x) { return a[0] * 10 + a[1] + x; }
v2d ch_gived(double x) { v2d r = {x + 1, x + 2}; return r; }
v4d ch_give4d(double x) { v4d r = {x, x + 1, x + 2, x + 3}; return r; }
double ch_take4d(v4d a, double x) { return a[3] + x; }
int ch_take8(v8i a, int x) { return a[7] + x; }
v8i ch_give8(int x) { v8i r = {x, x, x, x, x, x, x, x + 7}; return r; }

long ch_many(long i, v4i a, v2d b, v4f c, v4i d, v2d e, v4f f, v4i g, v2d h, v4i k) {
    return i + a[1] + (long)b[0] + (long)c[2] + d[3] + (long)e[1] + (long)f[0] + g[2]
        + (long)h[1] + k[0];
}

struct W16 ch_givew16(int x) { struct W16 w = {{x, x + 1, x + 2, x + 3}}; return w; }
int ch_takew16(struct W16 w, int x) { return w.v[2] + x; }
struct W32 ch_givew32(int x) { struct W32 w = {{x, x, x, x, x, x, x, x + 9}}; return w; }
int ch_takew32(struct W32 w, int x) { return w.v[0] + w.v[7] + x; }
struct Mix ch_givemix(int x) { struct Mix m = {x, {x + 0.5, x + 1.5}, (char)(x + 2)}; return m; }
int ch_takemix(struct Mix m) { return m.n + (int)m.d[1] + m.c; }
struct Two ch_givetwo(int x) { struct Two t = {{x, x + 1, x + 2, x + 3}, {x + 4, x + 5, x + 6, x + 7}}; return t; }
int ch_taketwo(struct Two t) { return t.a[3] + t.b[0]; }

double ch_sumva(int n, ...) {
    va_list ap;
    va_start(ap, n);
    v4i a = va_arg(ap, v4i);
    v2d b = va_arg(ap, v2d);
    v4f c = va_arg(ap, v4f);
    v8i d = va_arg(ap, v8i);
    va_end(ap);
    (void)n;
    return a[2] + b[0] + c[2] + d[7];
}

long ch_sumva_many(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long s = n;
    for (int i = 0; i < 10; i++) {
        v2d v = va_arg(ap, v2d);
        s += (long)v[1];
    }
    va_end(ap);
    return s;
}
"#,
    )
    .unwrap();

    fs::write(
        &driver_src,
        r#"
#include <stdarg.h>
#include <stdio.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

typedef int v4i __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
typedef int v8i __attribute__((vector_size(32)));
typedef double v4d __attribute__((vector_size(32)));

struct W16 { v4i v; };
struct W32 { v8i v; };
struct Mix { int n; v2d d; char c; };
struct Two { v4i a; v4i b; };

int call_gcc_all(void);
int ch_take4(v4i, int);
v4i ch_give4(int);
float ch_takef(v4f, float);
v4f ch_givef(float);
double ch_taked(v2d, double);
v2d ch_gived(double);
v4d ch_give4d(double);
double ch_take4d(v4d, double);
int ch_take8(v8i, int);
v8i ch_give8(int);
long ch_many(long, v4i, v2d, v4f, v4i, v2d, v4f, v4i, v2d, v4i);
struct W16 ch_givew16(int);
int ch_takew16(struct W16, int);
struct W32 ch_givew32(int);
int ch_takew32(struct W32, int);
struct Mix ch_givemix(int);
int ch_takemix(struct Mix);
struct Two ch_givetwo(int);
int ch_taketwo(struct Two);
double ch_sumva(int, ...);
long ch_sumva_many(int, ...);

long gcc_many(long i, v4i a, v2d b, v4f c, v4i d, v2d e, v4f f, v4i g, v2d h, v4i k) {
    return i + a[1] + (long)b[0] + (long)c[2] + d[3] + (long)e[1] + (long)f[0] + g[2]
        + (long)h[1] + k[0];
}

double gcc_sumva(int n, ...) {
    va_list ap;
    va_start(ap, n);
    v4i a = va_arg(ap, v4i);
    v2d b = va_arg(ap, v2d);
    v4f c = va_arg(ap, v4f);
    v8i d = va_arg(ap, v8i);
    va_end(ap);
    (void)n;
    return a[2] + b[0] + c[2] + d[7];
}

int gcc_take8(v8i a, int x) { return a[7] + x; }
v8i gcc_give8(int x) { v8i r = {x, x, x, x, x, x, x, x + 7}; return r; }

int main(void) {
    CHECK(call_gcc_all() == 0);
    CHECK(ch_take4((v4i){1, 2, 3, 4}, 100) == 141);
    v4i g = ch_give4(10);
    CHECK(g[0] == 10 && g[1] == 11 && g[3] == 13);
    CHECK(ch_takef((v4f){1, 2, 3, 4}, 0.5f) == 5.5f);
    v4f gf = ch_givef(2.0f);
    CHECK(gf[0] == 2.0f && gf[3] == 8.0f);
    CHECK(ch_taked((v2d){3, 4}, 100.0) == 134.0);
    v2d gd = ch_gived(10.0);
    CHECK(gd[0] == 11.0 && gd[1] == 12.0);
    v4d g4d = ch_give4d(5.0);
    CHECK(g4d[0] == 5.0 && g4d[3] == 8.0);
    CHECK(ch_take4d((v4d){1, 2, 3, 4}, 100.0) == 104.0);
    CHECK(ch_take8((v8i){1, 2, 3, 4, 5, 6, 7, 8}, 1) == 9);
    v8i g8 = ch_give8(20);
    CHECK(g8[0] == 20 && g8[7] == 27);
    long m = ch_many(100, (v4i){1, 2, 3, 4}, (v2d){10, 20}, (v4f){1, 2, 3, 4},
                     (v4i){5, 6, 7, 8}, (v2d){30, 40}, (v4f){5, 6, 7, 8},
                     (v4i){9, 10, 11, 12}, (v2d){50, 60}, (v4i){13, 14, 15, 16});
    CHECK(m == 100 + 2 + 10 + 3 + 8 + 40 + 5 + 11 + 60 + 13);
    struct W16 w16 = ch_givew16(7);
    CHECK(w16.v[0] == 7 && w16.v[3] == 10);
    CHECK(ch_takew16((struct W16){{1, 2, 3, 4}}, 100) == 103);
    struct W32 w32 = ch_givew32(30);
    CHECK(w32.v[0] == 30 && w32.v[7] == 39);
    CHECK(ch_takew32((struct W32){{1, 2, 3, 4, 5, 6, 7, 8}}, 100) == 109);
    struct Mix mix = ch_givemix(10);
    CHECK(mix.n == 10 && mix.d[0] == 10.5 && mix.c == 12);
    CHECK(ch_takemix((struct Mix){20, {1.0, 2.0}, 3}) == 25);
    struct Two two = ch_givetwo(40);
    CHECK(two.a[3] == 43 && two.b[0] == 44 && two.b[3] == 47);
    CHECK(ch_taketwo((struct Two){{1, 2, 3, 4}, {5, 6, 7, 8}}) == 9);
    double s = ch_sumva(3, (v4i){1, 2, 3, 4}, (v2d){10, 20}, (v4f){1, 2, 3, 4},
                        (v8i){1, 2, 3, 4, 5, 6, 7, 8});
    CHECK(s == 3 + 10 + 3 + 8);
    long sm = ch_sumva_many(50,
        (v2d){0, 1}, (v2d){0, 2}, (v2d){0, 3}, (v2d){0, 4}, (v2d){0, 5},
        (v2d){0, 6}, (v2d){0, 7}, (v2d){0, 8}, (v2d){0, 9}, (v2d){0, 10});
    CHECK(sm == 50 + 55);
    puts("vector abi OK");
    return 0;
}
"#,
    )
    .unwrap();

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&chellsey_src)
        .arg("-o")
        .arg(&object));

    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&chellsey_src, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    let expected = run(&mut Command::new(&reference));
    let actual = run(&mut Command::new(&ours));
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
}

#[test]
fn narrow_bitint_unspecified_bits_match_gcc_in_both_directions() {
    // psABI: the bits of a `_BitInt(N)` above N are unspecified in
    // registers and memory, so values from gcc-side code arrive dirty.
    gcc_boundary(
        r#"
typedef _BitInt(5) s5;
typedef unsigned _BitInt(5) u5;
typedef _BitInt(12) s12;
typedef _BitInt(37) s37;
typedef unsigned _BitInt(37) u37;

s5 dirty_s5(void);
u5 dirty_u5(void);
s37 dirty_s37(void);
u37 dirty_u37(void);

int check_dirty_returns(void) {
    s5 a = dirty_s5();
    if (a != -3 || a >= 0 || (long)a != -3 || a >> 1 != -2 || a / 3 != -1) return 1;
    u5 b = dirty_u5();
    if (b != 29 || (long)b != 29 || b % 8 != 5 || (double)b != 29.0) return 2;
    s37 c = dirty_s37();
    if (c != -5 || (long)c != -5 || c >> 1 != -3) return 3;
    u37 d = dirty_u37();
    if (d != 0x123456789 || d >> 32 != 1 || (unsigned long)d != 0x123456789) return 4;
    switch (dirty_s5()) {
    case -3: break;
    default: return 5;
    }
    return 0;
}

int chellsey_check_args(s5 a, u5 b, s37 c, u37 d, s12 e, u5 f, s5 g, u37 h) {
    if (a != -3 || (long)a != -3) return 1;
    if (b != 29 || b < 20) return 2;
    if (c != -5 || c > 0) return 3;
    if (d != 0x123456789) return 4;
    if (e != -2047 || (long)e != -2047) return 5;
    if (f != 29) return 6;
    if (g != -3 || g >= 0) return 7;
    if (h != 0x1ffffffff9 || (unsigned long)h != 0x1ffffffff9) return 8;
    return 0;
}

long sum_s12(const s12 *p, int n) {
    long sum = 0;
    for (int i = 0; i < n; i++)
        sum += p[i];
    return sum;
}

int eq_u37(u37 *p, u37 v) { return *p == v; }
"#,
        r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

int check_dirty_returns(void);
int call_dirty_args(void);
long sum_s12(const _BitInt(12) *p, int n);
int eq_u37(unsigned _BitInt(37) *p, unsigned _BitInt(37) v);

__asm__(
    ".globl dirty_s5\n"
    "dirty_s5:\n"
    "    movabsq $0x55aa55aa55aa55fd, %rax\n"
    "    ret\n"
    ".globl dirty_u5\n"
    "dirty_u5:\n"
    "    movabsq $0xdeadbeefdeadbefd, %rax\n"
    "    ret\n"
    ".globl dirty_s37\n"
    "dirty_s37:\n"
    "    movabsq $0xb4b4b4bffffffffb, %rax\n"
    "    ret\n"
    ".globl dirty_u37\n"
    "dirty_u37:\n"
    "    movabsq $0xb4b4b4a123456789, %rax\n"
    "    ret\n"
    ".globl call_dirty_args\n"
    "call_dirty_args:\n"
    "    subq $24, %rsp\n"
    "    movabsq $0x55aa55aa55aa55fd, %rax\n"
    "    movq %rax, 0(%rsp)\n"
    "    movabsq $0x7878787ffffffff9, %rax\n"
    "    movq %rax, 8(%rsp)\n"
    "    movabsq $0x55aa55aa55aa55fd, %rdi\n"
    "    movabsq $0xdeadbeefdeadbefd, %rsi\n"
    "    movabsq $0xb4b4b4bffffffffb, %rdx\n"
    "    movabsq $0xb4b4b4a123456789, %rcx\n"
    "    movabsq $0x123456789abc5801, %r8\n"
    "    movabsq $0x00000000000000fd, %r9\n"
    "    call chellsey_check_args\n"
    "    addq $24, %rsp\n"
    "    ret\n"
);

int main(void) {
    CHECK(check_dirty_returns() == 0);
    CHECK(call_dirty_args() == 0);
    uint16_t raw[3] = { 0x5801, 0xafff, 0x07ff };
    _BitInt(12) arr[3];
    memcpy(arr, raw, sizeof raw);
    CHECK(sum_s12(arr, 3) == -2047 - 1 + 2047);
    uint64_t raw37 = 0xb4b4b4a123456789;
    unsigned _BitInt(37) v;
    memcpy(&v, &raw37, sizeof v);
    CHECK(eq_u37(&v, 0x123456789uwb));
    puts("abi narrow bitint OK");
    return 0;
}
"#,
    );
}

#[test]
fn wide_bitint_abi_matches_gcc_in_both_directions() {
    // psABI: `_BitInt(65..=128)` travels like `__int128` in a register
    // pair, but in memory (structs, stack arguments, va_arg) it is two
    // 8-byte limbs aligned to 8, and the bits above N are unspecified.
    let common = r#"
#include <stdarg.h>
#include <stddef.h>
typedef _BitInt(100) s100;
typedef unsigned _BitInt(65) u65;
struct L { char c; s100 x; u65 y; };
struct R { s100 x; };
static long mix(long r, unsigned __int128 v) {
    return r * 31 + (long)v + (long)(v >> 64);
}
"#;
    let var_body = r#"(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    long r = 0;
    for (; *fmt; fmt++) {
        if (*fmt == 'l') r = mix(r, (unsigned __int128)va_arg(ap, long));
        else if (*fmt == 'b') r = mix(r, (unsigned __int128)va_arg(ap, s100));
        else r = mix(r, va_arg(ap, u65));
    }
    va_end(ap);
    return r;
}
"#;
    let unit = format!(
        r#"{common}
long chellsey_var{var_body}
long gcc_var(const char *fmt, ...);
long gcc_stack(long a, long b, long c, long d, long e, long f, long g, s100 x, u65 y);
s100 dirty_s100(void);
struct R gcc_pass_r(struct R r, s100 v);

int check_stack(long a, long b, long c, long d, long e, long f, long g, s100 x, u65 y) {{
    if (a != 1 || b != 2 || c != 3 || d != 4 || e != 5 || f != 6 || g != 7) return 1;
    if (x != -3 || x >> 64 != -1 || x >= 0) return 2;
    if (y != ((u65)1 << 64) + 5 || y >> 64 != 1) return 3;
    return 0;
}}

int check_dirty_return(void) {{
    s100 v = dirty_s100();
    if (v != -3 || v >> 64 != -1 || (long)(v >> 32) != -1) return 1;
    return 0;
}}

long call_gcc(void) {{
    long r = gcc_stack(1, 2, 3, 4, 5, 6, 7, -((s100)1 << 90), ((u65)1 << 64) | 9);
    r = mix(r, (unsigned __int128)gcc_var("lllllllbub", 1L, 2L, 3L, 4L, 5L, 6L, 7L,
                                         (s100)-77 << 70, ((u65)3 << 63), (s100)12345));
    struct R p = gcc_pass_r((struct R){{ (s100)-1 << 80 }}, (s100)1 << 99);
    return mix(r, (unsigned __int128)p.x);
}}

struct R chellsey_pass_r(struct R r, s100 v) {{ r.x ^= v; return r; }}
struct L chellsey_pass_l(struct L l) {{ l.c++; l.x = -l.x; l.y >>= 1; return l; }}
long layout(void) {{
    return (long)offsetof(struct L, x) * 10000 + (long)offsetof(struct L, y) * 100
        + (long)sizeof(struct L) + (long)_Alignof(struct L) * 1000000;
}}
"#
    );
    let driver = format!(
        r#"{common}
#include <stdio.h>
#define CHECK(cond) do {{ if (!(cond)) {{ \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
}} }} while (0)

long chellsey_var(const char *fmt, ...);
int check_stack(long a, long b, long c, long d, long e, long f, long g, s100 x, u65 y);
int check_dirty_return(void);
int call_dirty_stack(void);
long call_gcc(void);
struct R chellsey_pass_r(struct R r, s100 v);
struct L chellsey_pass_l(struct L l);
long layout(void);

long gcc_var{var_body}
long gcc_stack(long a, long b, long c, long d, long e, long f, long g, s100 x, u65 y) {{
    return mix(mix(a + b + c + d + e + f + g, (unsigned __int128)x), y);
}}
struct R gcc_pass_r(struct R r, s100 v) {{ r.x += v; return r; }}

__asm__(
    ".globl dirty_s100\n"
    "dirty_s100:\n"
    "    movq $-3, %rax\n"
    "    movabsq $0x5a5a5a5fffffffff, %rdx\n"
    "    ret\n"
    ".globl call_dirty_stack\n"
    "call_dirty_stack:\n"
    "    subq $40, %rsp\n"
    "    movq $7, 0(%rsp)\n"
    "    movq $-3, 8(%rsp)\n"
    "    movabsq $0x5a5a5a5fffffffff, %rax\n"
    "    movq %rax, 16(%rsp)\n"
    "    movq $5, 24(%rsp)\n"
    "    movabsq $0xdeadbeefdeadbeef, %rax\n"
    "    movq %rax, 32(%rsp)\n"
    "    movl $1, %edi\n"
    "    movl $2, %esi\n"
    "    movl $3, %edx\n"
    "    movl $4, %ecx\n"
    "    movl $5, %r8d\n"
    "    movl $6, %r9d\n"
    "    call check_stack\n"
    "    addq $40, %rsp\n"
    "    ret\n"
);

int main(void) {{
    CHECK(check_dirty_return() == 0);
    CHECK(call_dirty_stack() == 0);
    CHECK(check_stack(1, 2, 3, 4, 5, 6, 7, -3, ((u65)1 << 64) + 5) == 0);
    printf("%ld\n", chellsey_var("lllllllbublb", 1L, 2L, 3L, 4L, 5L, 6L, 7L,
                                 (s100)-77 << 70, ((u65)3 << 63), (s100)12345, 8L, (s100)-9));
    printf("%ld\n", chellsey_var("bbbbl", (s100)1, (s100)-2, (s100)3 << 80, (s100)4, 5L));
    printf("%ld\n", call_gcc());
    struct R r = chellsey_pass_r((struct R){{ (s100)5 << 70 }}, (s100)-1);
    printf("%lld\n", (long long)(r.x >> 40));
    struct L l = chellsey_pass_l((struct L){{ 'a', (s100)7 << 90, ((u65)1 << 64) | 6 }});
    printf("%c %lld %llu\n", l.c, (long long)(l.x >> 80), (unsigned long long)l.y);
    printf("%ld\n", layout());
    return 0;
}}
"#
    );
    gcc_boundary(&unit, &driver);
}

// Compile `unit` with chellsey (at -O0 and -O2) and with gcc, link each
// against the gcc-compiled `driver`, and require the programs to behave
// the same.
fn gcc_boundary(unit: &str, driver: &str) {
    let scratch = Scratch::new();
    let chellsey_src = scratch.0.join("unit.c");
    let driver_src = scratch.0.join("driver.c");
    let reference = scratch.0.join("reference");
    fs::write(&chellsey_src, unit).unwrap();
    fs::write(&driver_src, driver).unwrap();
    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    let link = |input: &PathBuf, output: &PathBuf| {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O2", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver_src)
            .arg(input)
            .arg("-o")
            .arg(output));
    };
    link(&chellsey_src, &reference);
    let expected = run(&mut Command::new(&reference));
    for opt in ["-O0", "-O2"] {
        let object = scratch.0.join(format!("unit{opt}.o"));
        let ours = scratch.0.join(format!("ours{opt}"));
        run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
            .args(["-std=c23", opt, "-c"])
            .arg(&chellsey_src)
            .arg("-o")
            .arg(&object));
        link(&object, &ours);
        let actual = run(&mut Command::new(&ours));
        assert_eq!(actual.stdout, expected.stdout, "{opt}");
        assert_eq!(actual.stderr, expected.stderr, "{opt}");
    }
}
