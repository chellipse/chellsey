//! Exercise real object boundaries and the SysV ABI against a GCC-built caller.
//! Run in the repository's `nix develop` shell, like the differential C suite.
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
    let output = command.output().expect("execute compiler or memory probe");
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
fn scalar_objects_match_gcc_at_memory_and_abi_boundaries() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-memory-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let source = fixtures.join("sized_memory.c");
    let driver = fixtures.join("sized_memory_driver.c");
    let object = scratch.0.join("memory.o");
    let ours = scratch.0.join("ours");
    let reference = scratch.0.join("reference");

    run(Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&source)
        .arg("-o")
        .arg(&object));
    let cc = std::env::var("REFCC").expect("run this test with nix develop --command cargo test");
    // flake.nix defines REFCC_FLAGS as space-separated, unquoted store paths.
    let flags = std::env::var("REFCC_FLAGS").expect("REFCC_FLAGS from the dev shell");
    for (input, output) in [(&source, &reference), (&object, &ours)] {
        run(Command::new(&cc)
            .args(flags.split_whitespace())
            .args(["-fuse-ld=mold", "-O0", "-std=c23", "-Wl,-z,noexecstack"])
            .arg(&driver)
            .arg(input)
            .arg("-o")
            .arg(output));
    }

    // Separate processes keep a guard-page fault from hiding store or ABI results.
    let mut failures = Vec::new();
    for scenario in ["stores", "loads", "params"] {
        let expected = run(Command::new(&reference).arg(scenario));
        let actual = Command::new(&ours).arg(scenario).output().unwrap();
        if !actual.status.success()
            || actual.stdout != expected.stdout
            || actual.stderr != expected.stderr
        {
            failures.push(format!(
                "{scenario}: {}\nstdout:\n{}\nstderr:\n{}",
                actual.status,
                String::from_utf8_lossy(&actual.stdout),
                String::from_utf8_lossy(&actual.stderr),
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
