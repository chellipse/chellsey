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
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-abi-stack-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();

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
