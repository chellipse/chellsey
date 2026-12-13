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
