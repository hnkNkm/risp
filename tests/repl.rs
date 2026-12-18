//! Smoke test for `risp repl` via piped stdin.

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn repl_piped_session() {
    let bin = env!("CARGO_BIN_EXE_risp");
    let mut child = Command::new(bin)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn risp repl");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, "(defn add [x: i32, y: i32] -> i32 (+ x y))").unwrap();
        writeln!(stdin, "(add 20 22)").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }

    let out = child.wait_with_output().expect("wait");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("; ok") && stdout.contains("42"),
        "unexpected stdout:\n{stdout}"
    );
}

#[test]
fn repl_comments_with_parens_and_trivia_only() {
    let bin = env!("CARGO_BIN_EXE_risp");
    let mut child = Command::new(bin)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn risp repl");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, "; a comment with an unmatched ) paren").unwrap();
        writeln!(stdin, "; another comment with (").unwrap();
        writeln!(stdin, "   ").unwrap();
        writeln!(stdin, "(+ 1 ; trailing comment )").unwrap();
        writeln!(stdin, "   2)").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }

    let out = child.wait_with_output().expect("wait");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "unexpected stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.lines().any(|line| line.ends_with('3')),
        "missing result 3 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_prints_printable_and_accepts_unit_or_non_printable() {
    let bin = env!("CARGO_BIN_EXE_risp");
    let mut child = Command::new(bin)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn risp repl");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, r#"(println "hi")"#).unwrap();
        writeln!(stdin, r#"(vec i32)"#).unwrap();
        writeln!(stdin, "(+ 20 22)").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }

    let out = child.wait_with_output().expect("wait");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("error"),
        "unexpected error output:\n{stderr}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.lines().any(|line| line.ends_with("hi")),
        "missing side-effect output in stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("42"),
        "printable expression result missing in stdout:\n{stdout}"
    );
}

#[test]
fn repl_eof_with_unfinished_buffer_reports_error() {
    let bin = env!("CARGO_BIN_EXE_risp");
    let mut child = Command::new(bin)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn risp repl");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, "(+ 1 2").unwrap();
    }

    let out = child.wait_with_output().expect("wait");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "unfinished input should fail; stdout={:?} stderr={:?}",
        String::from_utf8_lossy(&out.stdout),
        stderr
    );
    assert!(
        stderr.contains("unexpected end of input"),
        "stderr missing EOF error:\n{stderr}"
    );
    assert!(
        stderr.contains("<repl>:1:7"),
        "stderr missing EOF position:\n{stderr}"
    );
}

#[test]
fn repl_piped_runtime_ops() {
    let bin = env!("CARGO_BIN_EXE_risp");
    let mut child = Command::new(bin)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn risp repl");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, r#"(str-concat "こんにちは" "!")"#).unwrap();
        writeln!(stdin, r#"(str-len "hello")"#).unwrap();
        writeln!(stdin, r#"(= "abc" "abc")"#).unwrap();
        writeln!(stdin, "(let [b: (Box i32) (box 9)] (unbox b))").unwrap();
        writeln!(
            stdin,
            "(let [v: (Vec i32) (vec i32)] (do (vpush! v 7) (vget v 0)))"
        )
        .unwrap();
        writeln!(
            stdin,
            "(let [v: (Vec i64) (vec i64)] (do (vpush! v 5000000000i64) (vget v 0)))"
        )
        .unwrap();
        writeln!(
            stdin,
            r#"(let [v: (Vec str) (vec str)] (do (vpush! v (str-concat "vec" "-str")) (if (= (vlen v) 1) (str-concat (vget v 0) "-ok") "bad")))"#
        )
        .unwrap();
        writeln!(
            stdin,
            "(let [a: (Rc i32) (rc 1)] (rc-is-null (upgrade (downgrade a))))"
        )
        .unwrap();
        writeln!(stdin, "(mod 5.5 2.0)").unwrap();
        writeln!(stdin, "(mod 7.5f32 4.0f32)").unwrap();
        writeln!(stdin, "(as i32 (* 12345.0f32 1.0f32))").unwrap();
        writeln!(stdin, "(as i64 (* 54321.0f32 1.0f32))").unwrap();
        writeln!(stdin, "(as i32 (* 3000000000.0 1.0))").unwrap();
        writeln!(stdin, "(as i64 (* 10000000000000000000.0 1.0))").unwrap();
        writeln!(stdin, "(/ 12345 5)").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }

    let out = child.wait_with_output().expect("wait");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for expected in [
        "こんにちは!",
        "5",
        "true",
        "9",
        "7",
        "5000000000",
        "vec-str-ok",
        "false",
        "1.5",
        "3.5",
        "12345",
        "54321",
        "2147483647",
        "9223372036854775807",
        "2469",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in stdout:\n{stdout}"
        );
    }
}
