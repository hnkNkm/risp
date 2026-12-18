//! Smoke test for `risp repl` via piped stdin.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "risp-repl-{}-{tag}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(&path, content).expect("write temp file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_repl(include_dirs: &[&Path], risp_path: Option<&std::ffi::OsStr>, input: &str) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_risp"));
    cmd.env_remove("RISP_PATH");
    cmd.arg("repl");
    for dir in include_dirs {
        cmd.arg("-I").arg(dir);
    }
    if let Some(p) = risp_path {
        cmd.env("RISP_PATH", p);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn risp repl");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input.as_bytes()).expect("write stdin");
    }
    child.wait_with_output().expect("wait")
}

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

#[test]
fn repl_rc_deref_uses_jit_runtime_mapping() {
    let out = run_repl(
        &[],
        None,
        "(println (rc-deref (rc 7)))\n\
         (println (rc-deref (rc \"hi\")))\n\
         (rc-deref (rc 9))\n\
         (struct Point [x: i32])\n\
         (let [r: (Rc Point) (rc (Point 12))] (field (rc-deref r) x))\n\
         :quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for expected in ["7", "hi", "9", "12"] {
        assert!(
            stdout
                .lines()
                .any(|line| line.trim_end().ends_with(expected)),
            "missing {expected:?} in stdout:\n{stdout}"
        );
    }
}

#[test]
fn repl_to_str_uses_jit_runtime_mapping() {
    let out = run_repl(
        &[],
        None,
        "(println (str-concat \"x=\" (to-str 123456.789)))\n(to-str 42)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.lines().any(|line| line.ends_with("x=123456.789")),
        "missing to-str float output in stdout:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with("42")),
        "missing to-str int output in stdout:\n{stdout}"
    );
}

#[test]
fn repl_vpop_uses_jit_runtime_mapping() {
    let out = run_repl(
        &[],
        None,
        "(let [v: (Vec i32) (vec i32)] (do (vpush! v 7) (vpop! v)))\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.lines().any(|line| line.ends_with('7')),
        "missing result 7 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_import_from_include_dir() {
    let tmp = TempDir::new("repl-include");
    tmp.write(
        "lib/util.rsp",
        "(module util)\n(defn double [x: i32] -> i32 (* x 2))\n",
    );
    let lib = tmp.0.join("lib");
    let out = run_repl(
        &[lib.as_path()],
        None,
        "(import util)\n(util/double 21)\n(defn quad [x: i32] -> i32 (util/double (util/double x)))\n(quad 10)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("; ok"), "missing ; ok in stdout:\n{stdout}");
    assert!(
        stdout.lines().any(|line| line.ends_with("42")),
        "missing result 42 in stdout:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with("40")),
        "missing result 40 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_import_from_risp_path() {
    let tmp = TempDir::new("repl-risp-path");
    tmp.write(
        "lib/util.rsp",
        "(module util)\n(defn answer [] -> i32 42)\n",
    );
    let lib = tmp.0.join("lib");
    let out = run_repl(
        &[],
        Some(lib.as_os_str()),
        "(import util)\n(util/answer)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("; ok"), "missing ; ok in stdout:\n{stdout}");
    assert!(
        stdout.lines().any(|line| line.ends_with("42")),
        "missing result 42 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_import_type_error_points_to_module() {
    let tmp = TempDir::new("repl-import-type-error");
    tmp.write(
        "lib/tymod.rsp",
        "(module tymod)\n(defn bad [] -> i32 (+ 1 true))\n",
    );
    let lib = tmp.0.join("lib");
    let out = run_repl(&[lib.as_path()], None, "(import tymod)\n:quit\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("tymod.rsp:2:"), "{stderr}");
    assert!(stderr.contains("type mismatch"), "{stderr}");
    assert!(
        stderr.contains("(defn bad [] -> i32 (+ 1 true))"),
        "{stderr}"
    );
    assert!(
        stderr.lines().any(|l| l.contains('^')),
        "missing caret: {stderr}"
    );
    assert!(!stderr.contains("<repl>"), "{stderr}");
    assert!(out.status.success(), "stderr={stderr}");
}

#[test]
fn repl_import_macro_error_points_to_module() {
    let tmp = TempDir::new("repl-import-macro-error");
    tmp.write(
        "lib/macmod.rsp",
        "(module macmod)\n(defmacro twice [x] (+ x x))\n(defn bad [] -> i32 (twice))\n",
    );
    let lib = tmp.0.join("lib");
    let out = run_repl(&[lib.as_path()], None, "(import macmod)\n:quit\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("macmod.rsp:3:"), "{stderr}");
    assert!(stderr.contains("macro arity mismatch"), "{stderr}");
    assert!(stderr.contains("(defn bad [] -> i32 (twice))"), "{stderr}");
    assert!(!stderr.contains("<repl>"), "{stderr}");
    assert!(out.status.success(), "stderr={stderr}");
}

#[test]
fn repl_entry_type_error_still_reports_repl() {
    let out = run_repl(&[], None, "(+ 1 true)\n:quit\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("<repl>:1:"), "{stderr}");
    assert!(stderr.contains("type mismatch"), "{stderr}");
    assert!(out.status.success(), "stderr={stderr}");
}

#[test]
fn repl_reexport_makes_bare_aliases_usable() {
    let tmp = TempDir::new("repl-reexport");
    tmp.write(
        "lib/util.rsp",
        "(module util)\n(defn double [x: i32] -> i32 (* x 2))\n(defn triple [x: i32] -> i32 (* x 3))\n",
    );
    let lib = tmp.0.join("lib");
    let out = run_repl(
        &[lib.as_path()],
        None,
        "(import util)\n(reexport util/double as dbl)\n(dbl 21)\n(reexport util)\n(triple 4)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("; ok"), "missing ; ok in stdout:\n{stdout}");
    assert!(
        stdout.lines().any(|line| line.ends_with("42")),
        "missing result 42 in stdout:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with("12")),
        "missing result 12 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_reexport_implicitly_loads_module() {
    let tmp = TempDir::new("repl-reexport-implicit");
    tmp.write(
        "lib/implicit.rsp",
        "(module implicit)\n(defn answer [] -> i32 42)\n",
    );
    let lib = tmp.0.join("lib");
    let out = run_repl(
        &[lib.as_path()],
        None,
        "(reexport implicit/answer as ans)\n(ans)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("; ok"), "missing ; ok in stdout:\n{stdout}");
    assert!(
        stdout.lines().any(|line| line.ends_with("42")),
        "missing result 42 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_crash_isolation_preserves_session() {
    let out = run_repl(
        &[],
        None,
        "(defn f [] -> i32 7)\n(let [v: (Vec i32) (vec i32)] (vget v 5))\n(f)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stdout.contains("; ok"), "missing ; ok in stdout:\n{stdout}");
    assert!(
        stdout.lines().any(|line| line.ends_with('7')),
        "missing result 7 in stdout:\n{stdout}"
    );
    assert!(
        stderr.contains("risp runtime error"),
        "missing runtime error in stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("aborted"),
        "missing abort message in stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("signal") && stderr.contains("SIGABRT"),
        "missing signal detail in stderr:\n{stderr}"
    );
    assert!(
        !stdout.contains("repl-main") && !stderr.contains("repl-main"),
        "leaked synthetic wrapper name:\nstdout={stdout}\nstderr={stderr}"
    );
}

#[test]
fn repl_crash_flushes_pre_crash_output_and_continues() {
    let out = run_repl(
        &[],
        None,
        "(let [v: (Vec i32) (vec i32)] (do (println \"before\") (vget v 5)))\n(+ 1 2)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.contains("before"),
        "pre-crash println output missing from stdout:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with('3')),
        "REPL did not continue after crash:\n{stdout}"
    );
    assert!(
        stderr.contains("risp runtime error"),
        "missing runtime error in stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("aborted"),
        "missing abort message in stderr:\n{stderr}"
    );
}

#[test]
fn repl_redefinition_last_wins_and_failed_trial_preserves_old() {
    let out = run_repl(
        &[],
        None,
        "(defn f [] -> i32 11)\n(defn f [] -> i32 22)\n(f)\n(defn f [] -> i32 true)\n(f)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stdout.lines().filter(|line| line.ends_with("22")).count(),
        2,
        "redefined function result 22 should print before and after failed redefinition:\n{stdout}"
    );
    assert!(
        !stderr.contains("duplicate definition"),
        "redefinition was rejected as duplicate:\n{stderr}"
    );
    assert!(
        stderr.contains("type mismatch"),
        "failed redefinition did not report type error:\n{stderr}"
    );
    assert!(
        stderr.contains("<repl>:1:"),
        "failed redefinition did not point at input:\n{stderr}"
    );
    assert!(
        stderr.contains("(defn f [] -> i32 true)"),
        "failed redefinition did not show input line:\n{stderr}"
    );
    assert!(
        !stderr.contains("repl-main"),
        "leaked synthetic wrapper in diagnostic:\n{stderr}"
    );
}

#[test]
fn repl_definition_forms_can_be_redefined() {
    let out = run_repl(
        &[],
        None,
        "(def c: i32 1)\n(def c: i32 42)\nc\n\
         (defmacro m [x] (+ x 1))\n(defmacro m [x] (+ x 2))\n(m 5)\n\
         (struct S [x: i32])\n(struct S [x: i32])\n\
         (enum E A B)\n(enum E A)\n\
         (trait T (get [self] -> i32))\n\
         (impl T for i32 (get [self] -> i32 1))\n\
         (impl T for i32 (get [self] -> i32 33))\n(get 0)\n\
         :quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("error"),
        "redefinition reported an error:\n{stderr}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with("42")),
        "const redefinition result 42 missing:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with('7')),
        "macro redefinition result 7 missing:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with("33")),
        "impl redefinition result 33 missing:\n{stdout}"
    );
}

#[test]
fn repl_import_and_reexport_redefinition() {
    let tmp = TempDir::new("repl-redef-import");
    tmp.write(
        "lib/util.rsp",
        "(module util)\n(defn double [x: i32] -> i32 (* x 2))\n",
    );
    let lib = tmp.0.join("lib");
    let out = run_repl(
        &[lib.as_path()],
        None,
        "(import util)\n(import util)\n(reexport util)\n(reexport util)\n(double 21)\n\
         (reexport util/double as dbl)\n(reexport util/double as dbl)\n(dbl 10)\n:quit\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    assert!(
        stdout.lines().any(|line| line.ends_with("42")),
        "module-wide reexport result 42 missing:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|line| line.ends_with("20")),
        "explicit reexport result 20 missing:\n{stdout}"
    );
}

#[test]
fn repl_trailing_comment_expression_evaluates() {
    let out = run_repl(&[], None, "(+ 1 2) ; (\n:quit\n");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    assert!(
        stdout.lines().any(|line| line.ends_with('3')),
        "missing result 3 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_defn_prefix_identifier_is_expression() {
    let out = run_repl(&[], None, "(defn defnx [] -> i32 1)\n(defnx)\n:quit\n");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "unexpected stderr:\n{stderr}");
    assert!(stdout.contains("; ok"), "missing ; ok in stdout:\n{stdout}");
    assert!(
        stdout.lines().any(|line| line.ends_with('1')),
        "missing result 1 in stdout:\n{stdout}"
    );
}

#[test]
fn repl_expression_error_shows_user_input_not_wrapper() {
    let out = run_repl(&[], None, "(defn f [] -> i32 1)\n(+ unknown 1)\n:quit\n");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("<repl>:1:"),
        "diagnostic missing user input location:\n{stderr}"
    );
    assert!(
        stderr.contains("(+ unknown 1)"),
        "diagnostic missing user input line:\n{stderr}"
    );
    assert!(stderr.contains('^'), "diagnostic missing caret:\n{stderr}");
    assert!(
        !stderr.contains("repl-main"),
        "diagnostic leaked synthetic wrapper:\n{stderr}"
    );
    assert!(
        !stderr.contains("(defn f [] -> i32 1)"),
        "diagnostic should show only the failing input line:\n{stderr}"
    );
}
