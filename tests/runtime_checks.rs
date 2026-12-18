//! End-to-end runtime checks for array bounds safety.
//!
//! These tests build and run small native programs so out-of-bounds accesses
//! abort inside the produced executable, never inside the test harness.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "risp-runtime-{}-{tag}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_and_run(tag: &str, src: &str) -> (bool, Option<i32>, String, String) {
    let dir = TempDir::new(tag);
    let rsp = dir.0.join(format!("{tag}.rsp"));
    let exe = dir.0.join(format!("{tag}.bin"));
    fs::write(&rsp, src).expect("write source");

    let build = Command::new(env!("CARGO_BIN_EXE_risp"))
        .arg("build")
        .arg(&rsp)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("spawn risp build");
    assert!(
        build.status.success(),
        "risp build failed for {tag}:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let out = Command::new(&exe).output().expect("run built binary");
    (
        out.status.success(),
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn assert_bounds_failure(tag: &str, src: &str, expected_detail: &str) {
    let (success, _, stdout, stderr) = build_and_run(tag, src);
    assert!(
        !success,
        "{tag}: expected runtime abort, stdout={stdout:?}, stderr={stderr:?}"
    );
    assert!(
        stderr.contains("array index") && stderr.contains(expected_detail),
        "{tag}: unexpected stderr:\n{stderr}"
    );
}

#[test]
fn aget_out_of_bounds_aborts() {
    let negative = r#"
(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3), i: i32 -1]
    (aget a i)))
"#;
    assert_bounds_failure(
        "aget-negative",
        negative,
        "array index -1 out of bounds for array of length 3",
    );

    let too_large = r#"
(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3), i: i32 3]
    (aget a i)))
"#;
    assert_bounds_failure(
        "aget-too-large",
        too_large,
        "array index 3 out of bounds for array of length 3",
    );
}

#[test]
fn aset_out_of_bounds_aborts() {
    let negative = r#"
(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3), i: i32 -1]
    (do
      (aset! a i 9)
      0)))
"#;
    assert_bounds_failure(
        "aset-negative",
        negative,
        "array index -1 out of bounds for array of length 3",
    );

    let too_large = r#"
(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3), i: i32 3]
    (do
      (aset! a i 9)
      0)))
"#;
    assert_bounds_failure(
        "aset-too-large",
        too_large,
        "array index 3 out of bounds for array of length 3",
    );
}

fn assert_arith_failure(tag: &str, src: &str, expected_detail: &str) {
    let (success, _, stdout, stderr) = build_and_run(tag, src);
    assert!(
        !success,
        "{tag}: expected runtime abort, stdout={stdout:?}, stderr={stderr:?}"
    );
    assert!(
        stderr.contains("risp runtime error") && stderr.contains(expected_detail),
        "{tag}: unexpected stderr:\n{stderr}"
    );
}

#[test]
fn division_by_zero_aborts() {
    let div = r#"
(defn main [] -> i32
  (/ 1 0))
"#;
    assert_arith_failure("div-zero", div, "division by zero");

    let rem = r#"
(defn main [] -> i32
  (mod 1 0))
"#;
    assert_arith_failure("mod-zero", rem, "division by zero");

    let div64 = r#"
(defn main [] -> i32
  (do
    (/ 1i64 0i64)
    0))
"#;
    assert_arith_failure("div64-zero", div64, "division by zero");
}

#[test]
fn integer_division_overflow_aborts() {
    let div = r#"
(defn main [] -> i32
  (/ -2147483648i32 -1))
"#;
    assert_arith_failure("div-overflow", div, "integer overflow");

    let rem = r#"
(defn main [] -> i32
  (mod -2147483648i32 -1))
"#;
    assert_arith_failure("mod-overflow", rem, "integer overflow");

    let div64 = r#"
(defn main [] -> i32
  (do
    (/ -9223372036854775808i64 -1i64)
    0))
"#;
    assert_arith_failure("div64-overflow", div64, "integer overflow");

    let rem64 = r#"
(defn main [] -> i32
  (do
    (mod -9223372036854775808i64 -1i64)
    0))
"#;
    assert_arith_failure("mod64-overflow", rem64, "integer overflow");
}

#[test]
fn integer_division_still_works() {
    let src = r#"
(defn main [] -> i32
  (if (and (= (/ 7 2) 3)
           (and (= (mod 7 2) 1)
                (and (= (/ -7 2) -3)
                     (and (= (mod -7 2) -1)
                          (= (/ -2147483648i32 1) -2147483648i32)))))
    (do (println "ok") 0)
    1))
"#;
    let (success, code, stdout, stderr) = build_and_run("div-works", src);
    assert!(success, "stdout={stdout:?} stderr={stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "ok");
}

fn assert_vec_failure(tag: &str, src: &str, expected_detail: &str) {
    let (success, _, stdout, stderr) = build_and_run(tag, src);
    assert!(
        !success,
        "{tag}: expected runtime abort, stdout={stdout:?}, stderr={stderr:?}"
    );
    assert!(
        stderr.contains("risp runtime error") && stderr.contains(expected_detail),
        "{tag}: unexpected stderr:\n{stderr}"
    );
}

#[test]
fn vget_out_of_bounds_aborts() {
    let negative = r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do
      (vpush! v 10)
      (vpush! v 20)
      (vpush! v 30)
      (vget v -1))))
"#;
    assert_vec_failure(
        "vget-negative",
        negative,
        "vector index -1 out of bounds for vector of length 3",
    );

    let too_large = r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do
      (vpush! v 10)
      (vpush! v 20)
      (vpush! v 30)
      (vget v 3))))
"#;
    assert_vec_failure(
        "vget-too-large",
        too_large,
        "vector index 3 out of bounds for vector of length 3",
    );
}

#[test]
fn vpop_on_empty_vector_aborts() {
    let src = r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do
      (vpush! v 7)
      (vpop! v)
      (vpop! v))))
"#;
    assert_vec_failure("vpop-empty", src, "cannot pop from an empty vector");
}

#[test]
fn in_bounds_vector_ops_still_work() {
    let src = r#"
(defn main [] -> i32
  (let [v: (Vec i64) (vec i64)]
    (do
      (vpush! v 10i64)
      (vpush! v 20i64)
      (if (and (= (vlen v) 2) (= (vget v 1) 20i64))
        (do (println "ok") 0)
        1))))
"#;
    let (success, code, stdout, stderr) = build_and_run("vec-in-bounds", src);
    assert!(success, "stdout={stdout:?} stderr={stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "ok");
}

#[test]
fn rc_deref_of_dead_upgrade_aborts() {
    let scalar = r#"
(defn main [] -> i32
  (let [a: (Rc i32) (rc 1)]
    (let [w: (Weak i32) (downgrade a)]
      (do
        (set! a (rc 2))
        (rc-deref (upgrade w))))))
"#;
    let (success, _, stdout, stderr) = build_and_run("rc-deref-null-scalar", scalar);
    assert!(
        !success,
        "rc-deref-null-scalar: expected runtime abort, stdout={stdout:?}, stderr={stderr:?}"
    );
    assert!(
        stderr.contains("risp runtime error") && stderr.contains("rc-deref on null Rc"),
        "rc-deref-null-scalar: unexpected stderr:\n{stderr}"
    );

    let named = r#"
(struct Point [x: i32])

(defn main [] -> i32
  (let [p: (Rc Point) (rc (Point 1))]
    (let [w: (Weak Point) (downgrade p)]
      (do
        (set! p (rc (Point 2)))
        (let [dead: (Rc Point) (upgrade w)]
          (field (rc-deref dead) x))))))
"#;
    let (success, _, stdout, stderr) = build_and_run("rc-deref-null-named", named);
    assert!(
        !success,
        "rc-deref-null-named: expected runtime abort, stdout={stdout:?}, stderr={stderr:?}"
    );
    assert!(
        stderr.contains("risp runtime error") && stderr.contains("rc-deref on null Rc"),
        "rc-deref-null-named: unexpected stderr:\n{stderr}"
    );
}

#[test]
fn in_bounds_array_access_still_works() {
    let src = r#"
(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3)]
    (do
      (aset! a 2 30)
      (if (and (= (aget a 0) 1) (= (aget a 2) 30))
        (do (println "ok") 0)
        1))))
"#;
    let (success, code, stdout, stderr) = build_and_run("array-in-bounds", src);
    assert!(success, "stdout={stdout:?} stderr={stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "ok");
}

fn run_in_fresh_cwd(tag: &str, src: &str) -> (TempDir, Output, PathBuf, PathBuf) {
    let tmp = TempDir::new(tag);
    let work = tmp.0.join("work");
    let temp_root = tmp.0.join("tmp");
    fs::create_dir_all(&work).expect("create work dir");
    fs::create_dir_all(&temp_root).expect("create isolated temp dir");
    fs::write(work.join("main.rsp"), src).expect("write source");

    let out = Command::new(env!("CARGO_BIN_EXE_risp"))
        .arg("run")
        .arg("main.rsp")
        .current_dir(&work)
        .env("TMPDIR", &temp_root)
        .output()
        .expect("spawn risp run");
    (tmp, out, work, temp_root)
}

fn assert_only_source(work: &Path) {
    let mut entries: Vec<_> = fs::read_dir(work)
        .expect("read work dir")
        .map(|e| {
            e.expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        vec!["main.rsp"],
        "unexpected files in cwd: {entries:?}"
    );
}

fn assert_temp_clean(temp_root: &Path) {
    let entries: Vec<_> = fs::read_dir(temp_root)
        .expect("read temp dir")
        .map(|e| {
            e.expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(entries.is_empty(), "leftover temp artifacts: {entries:?}");
}

#[test]
fn run_success_leaves_only_source_in_cwd() {
    let src = r#"
(defn main [] -> i32
  (do (println "ok") 0))
"#;
    let (_tmp, out, work, temp_root) = run_in_fresh_cwd("run-success", src);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
    assert_only_source(&work);
    assert_temp_clean(&temp_root);
}

#[test]
fn run_runtime_abort_reports_diagnostic_and_signal() {
    let src = r#"
(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3), i: i32 5]
    (aget a i)))
"#;
    let (_tmp, out, work, temp_root) = run_in_fresh_cwd("run-abort", src);
    assert!(!out.status.success(), "expected runtime abort");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("risp runtime error"), "stderr={stderr}");
    assert!(
        stderr.contains("array index 5 out of bounds"),
        "stderr={stderr}"
    );
    #[cfg(unix)]
    {
        assert!(stderr.contains("killed by signal"), "stderr={stderr}");
        assert!(stderr.contains("SIGABRT"), "stderr={stderr}");
        assert!(stderr.contains("(6)"), "stderr={stderr}");
    }
    assert_only_source(&work);
    assert_temp_clean(&temp_root);
}

#[test]
fn run_propagates_nonzero_exit_code() {
    let src = r#"
(defn main [] -> i32 7)
"#;
    let (_tmp, out, work, temp_root) = run_in_fresh_cwd("run-exit7", src);
    assert!(!out.status.success());
    assert_eq!(out.status.code(), Some(7));
    assert_only_source(&work);
    assert_temp_clean(&temp_root);
}

#[test]
fn run_compile_error_leaves_no_artifacts() {
    let src = r#"
(defn main [] -> i32 (+ 1 true))
"#;
    let (_tmp, out, work, temp_root) = run_in_fresh_cwd("run-compile-error", src);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error:"), "stderr={stderr}");
    assert_only_source(&work);
    assert_temp_clean(&temp_root);
}
