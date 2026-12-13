//! Nesting past the parser's limit is a clean diagnostic, and nesting right up
//! to it compiles: no input may exhaust the compiler's stack. (gcc accepts
//! the over-limit programs, so they cannot be `// error:` cases.)

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

// ast::MAX_NESTING_DEPTH
const LIMIT: usize = 16_384;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile(name: &str, body: &str) -> Output {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "{}-nesting-{name}-{}-{nonce}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    )));
    fs::create_dir(&scratch.0).unwrap();
    let src = scratch.0.join("deep.c");
    fs::write(&src, format!("int main(void) {{\n{body}\n}}\n")).unwrap();
    Command::new(env!("CARGO_BIN_EXE_chellsey"))
        .arg(&src)
        .arg("-o")
        .arg(scratch.0.join("deep.o"))
        .output()
        .expect("execute compiler")
}

fn parens(n: usize) -> String {
    format!("return {}0{};", "(".repeat(n), ")".repeat(n))
}

fn pointers(n: usize) -> String {
    format!(
        "int {}p{} = 0; return p != 0;",
        "(*".repeat(n),
        ")".repeat(n)
    )
}

fn blocks(n: usize) -> String {
    format!("{}{} return 0;", "{".repeat(n), "}".repeat(n))
}

#[test]
fn nesting_up_to_the_limit_compiles() {
    // A statement in the function body is one level deep; a block in it two.
    // The `return` expression adds one, and so does each parenthesis; the
    // pointer declaration one per `(*`.
    for (name, body) in [
        ("parens", parens(LIMIT - 2)),
        ("pointers", pointers(LIMIT - 1)),
        ("blocks", blocks(LIMIT)),
    ] {
        let out = compile(name, &body);
        assert!(
            out.status.success(),
            "{name}: {}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn nesting_past_the_limit_is_a_diagnostic() {
    for (name, body, what) in [
        ("parens", parens(LIMIT - 1), "expression"),
        ("pointers", pointers(LIMIT), "declarator"),
        ("blocks", blocks(LIMIT + 1), "statement"),
    ] {
        let out = compile(name, &body);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(1),
            "{name}: {}\n{stderr}",
            out.status
        );
        assert!(
            stderr.contains(&format!("{what} nesting exceeds {LIMIT}")),
            "{name}: {stderr}"
        );
    }
}
