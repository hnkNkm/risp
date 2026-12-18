//! Integration tests for module import diagnostics.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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
            "risp-modules-{}-{tag}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write temp file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn risp_cmd() -> Command {
    let mut cmd = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_risp")));
    cmd.env_remove("RISP_PATH");
    cmd
}

fn build_with_options(
    tmp: &TempDir,
    entry: &Path,
    include_dirs: &[&Path],
    risp_path: Option<&OsStr>,
    include_before_subcommand: bool,
) -> Output {
    let out = tmp.0.join("out");
    let mut cmd = risp_cmd();
    if let Some(p) = risp_path {
        cmd.env("RISP_PATH", p);
    }
    if include_before_subcommand {
        for dir in include_dirs {
            cmd.arg("-I").arg(dir);
        }
        cmd.arg("build");
    } else {
        cmd.arg("build");
        for dir in include_dirs {
            cmd.arg("-I").arg(dir);
        }
    }
    cmd.arg(entry).arg("-o").arg(&out);
    cmd.output().expect("spawn risp build")
}

fn build(tmp: &TempDir, entry: &Path) -> Output {
    build_with_options(tmp, entry, &[], None, false)
}

fn run_built(tmp: &TempDir) -> Output {
    Command::new(tmp.0.join("out"))
        .output()
        .expect("run built binary")
}

#[test]
fn imported_parse_error_reports_module_file_line_col_and_caret() {
    let tmp = TempDir::new("parse-error");
    let entry = tmp.write("main.rsp", "(import bad)\n(defn main [] -> i32 0)\n");
    tmp.write(
        "bad.rsp",
        "(module bad)\n(defn broken [] -> i32\n  (let [x 1] x))\n",
    );
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("bad.rsp:3:11"), "{stderr}");
    assert!(stderr.contains("expected ':'"), "{stderr}");
    assert!(stderr.contains("  (let [x 1] x))"), "{stderr}");
    assert!(
        stderr.lines().last().is_some_and(|l| l.contains('^')),
        "missing caret: {stderr}"
    );
    assert!(!stderr.contains("main.rsp"), "{stderr}");
}

#[test]
fn imported_type_error_reports_module_file_line_col_and_caret() {
    let tmp = TempDir::new("type-error");
    let entry = tmp.write(
        "main.rsp",
        "(import tymod)\n(defn main [] -> i32 (tymod/bad))\n",
    );
    tmp.write(
        "tymod.rsp",
        "(module tymod)\n(defn bad [] -> i32 (+ 1 true))\n",
    );
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("tymod.rsp:2:"), "{stderr}");
    assert!(stderr.contains("type mismatch"), "{stderr}");
    assert!(
        stderr.contains("(defn bad [] -> i32 (+ 1 true))"),
        "{stderr}"
    );
    assert!(
        stderr.lines().last().is_some_and(|l| l.contains('^')),
        "missing caret: {stderr}"
    );
    assert!(!stderr.contains("main.rsp"), "{stderr}");
}

#[test]
fn nested_import_type_error_points_to_leaf_module() {
    let tmp = TempDir::new("nested-type-error");
    let entry = tmp.write("main.rsp", "(import a)\n(defn main [] -> i32 (a/fa))\n");
    tmp.write(
        "a.rsp",
        "(module a)\n(import b)\n(defn fa [] -> i32 (b/fb))\n",
    );
    tmp.write("b.rsp", "(module b)\n(defn fb [] -> i32 (+ 1 true))\n");
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("b.rsp:2:"), "{stderr}");
    assert!(
        stderr.contains("(defn fb [] -> i32 (+ 1 true))"),
        "{stderr}"
    );
    assert!(
        stderr.lines().last().is_some_and(|l| l.contains('^')),
        "missing caret: {stderr}"
    );
    assert!(!stderr.contains("main.rsp"), "{stderr}");
    assert!(!stderr.contains("a.rsp:"), "{stderr}");
}

#[test]
fn imported_macro_error_points_to_module_call() {
    let tmp = TempDir::new("macro-error");
    let entry = tmp.write("main.rsp", "(import macmod)\n(defn main [] -> i32 0)\n");
    tmp.write(
        "macmod.rsp",
        "(module macmod)\n(defmacro twice [x] (+ x x))\n(defn bad [] -> i32 (twice))\n",
    );
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("macmod.rsp:3:"), "{stderr}");
    assert!(stderr.contains("macro arity mismatch"), "{stderr}");
    assert!(stderr.contains("(defn bad [] -> i32 (twice))"), "{stderr}");
    assert!(
        stderr.lines().last().is_some_and(|l| l.contains('^')),
        "missing caret: {stderr}"
    );
    assert!(!stderr.contains("main.rsp"), "{stderr}");
}

#[test]
fn entry_type_error_with_import_still_reports_entry_file() {
    let tmp = TempDir::new("entry-type-error");
    let entry = tmp.write(
        "main.rsp",
        "(import util)\n(defn main [] -> i32 (+ 1 true))\n",
    );
    tmp.write("util.rsp", "(module util)\n(defn ok [] -> i32 1)\n");
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("main.rsp:2:"), "{stderr}");
    assert!(stderr.contains("type mismatch"), "{stderr}");
    assert!(
        stderr.contains("(defn main [] -> i32 (+ 1 true))"),
        "{stderr}"
    );
    assert!(!stderr.contains("util.rsp"), "{stderr}");
}

#[test]
fn imported_module_name_mismatch_points_to_imported_file() {
    let tmp = TempDir::new("name-mismatch");
    let entry = tmp.write("main.rsp", "(import wrongmod)\n(defn main [] -> i32 0)\n");
    tmp.write("wrongmod.rsp", "(module actual)\n(defn f [] -> i32 1)\n");
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("wrongmod.rsp:1:1"), "{stderr}");
    assert!(stderr.contains("module name mismatch"), "{stderr}");
    assert!(stderr.contains("(module actual)"), "{stderr}");
    assert!(!stderr.contains("main.rsp"), "{stderr}");
}

#[test]
fn imported_module_missing_dependency_points_to_importer_module() {
    let tmp = TempDir::new("nested-missing");
    let entry = tmp.write("main.rsp", "(import a)\n(defn main [] -> i32 0)\n");
    tmp.write(
        "a.rsp",
        "(module a)\n(import missing)\n(defn fa [] -> i32 1)\n",
    );
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("a.rsp:2:1"), "{stderr}");
    assert!(stderr.contains("not found"), "{stderr}");
    assert!(stderr.contains("(import missing)"), "{stderr}");
    assert!(!stderr.contains("main.rsp"), "{stderr}");
}

#[test]
fn absolute_import_path_is_rejected_before_filesystem_lookup() {
    let tmp = TempDir::new("absolute-import");
    let entry = tmp.write(
        "main.rsp",
        "(import /tmp/definitely-not-a-risp-module)\n(defn main [] -> i32 0)\n",
    );
    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("invalid module name"), "{stderr}");
    assert!(stderr.contains("main.rsp:1:1"), "{stderr}");
    assert!(!stderr.contains("not found"), "{stderr}");
    assert!(!stderr.contains("searched"), "{stderr}");
}

#[test]
fn cli_include_dir_resolves_import_for_build() {
    let tmp = TempDir::new("include-build");
    tmp.write(
        "lib/util.rsp",
        "(module util)\n(defn answer [] -> i32 42)\n",
    );
    let entry = tmp.write(
        "main.rsp",
        "(import util)\n(defn main [] -> i32 (do (println (util/answer)) 0))\n",
    );

    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not found"), "{stderr}");

    let lib = tmp.0.join("lib");
    let out = build_with_options(&tmp, &entry, &[lib.as_path()], None, false);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "42");

    // Global `-I` is accepted before the subcommand as well.
    let out = build_with_options(&tmp, &entry, &[lib.as_path()], None, true);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "42");
}

#[test]
fn risp_path_resolves_and_cli_include_wins() {
    let tmp = TempDir::new("risp-path");
    tmp.write(
        "env1/util.rsp",
        "(module util)\n(defn answer [] -> i32 5)\n",
    );
    tmp.write(
        "env2/util.rsp",
        "(module util)\n(defn answer [] -> i32 6)\n",
    );
    tmp.write("cli/util.rsp", "(module util)\n(defn answer [] -> i32 7)\n");
    let entry = tmp.write(
        "main.rsp",
        "(import util)\n(defn main [] -> i32 (do (println (util/answer)) 0))\n",
    );
    let env1 = tmp.0.join("env1");
    let env2 = tmp.0.join("env2");
    let cli = tmp.0.join("cli");
    let risp_path = std::env::join_paths([env1.as_path(), Path::new(""), env2.as_path()]).unwrap();

    let out = build_with_options(&tmp, &entry, &[], Some(&risp_path), false);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "5");

    let out = build_with_options(&tmp, &entry, &[cli.as_path()], Some(&risp_path), false);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "7");
}

#[test]
fn import_search_precedence_entry_dir_then_include_dirs() {
    let tmp = TempDir::new("search-precedence");
    tmp.write(
        "entry/util.rsp",
        "(module util)\n(defn answer [] -> i32 1)\n",
    );
    tmp.write(
        "inc1/util.rsp",
        "(module util)\n(defn answer [] -> i32 2)\n",
    );
    tmp.write(
        "inc2/util.rsp",
        "(module util)\n(defn answer [] -> i32 3)\n",
    );
    let entry = tmp.write(
        "entry/main.rsp",
        "(import util)\n(defn main [] -> i32 (do (println (util/answer)) 0))\n",
    );
    let entry_dir = tmp.0.join("entry");
    let inc1 = tmp.0.join("inc1");
    let inc2 = tmp.0.join("inc2");

    let out = build_with_options(&tmp, &entry, &[inc1.as_path(), inc2.as_path()], None, false);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "1");

    fs::remove_file(entry_dir.join("util.rsp")).unwrap();
    let out_path = tmp.0.join("out");
    let build_out = risp_cmd()
        .args(["build", "--include"])
        .arg(&inc1)
        .arg("--include")
        .arg(&inc2)
        .arg(&entry)
        .arg("-o")
        .arg(&out_path)
        .output()
        .expect("spawn risp build");
    assert!(
        build_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    let run = run_built(&tmp);
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "2");

    let out = build_with_options(&tmp, &entry, &[inc2.as_path()], None, false);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "3");
}

#[test]
fn cli_include_dir_resolves_import_for_run() {
    let tmp = TempDir::new("include-run");
    tmp.write(
        "lib/util.rsp",
        "(module util)\n(defn answer [] -> i32 42)\n",
    );
    tmp.write(
        "main.rsp",
        "(import util)\n(defn main [] -> i32 (do (println (util/answer)) 0))\n",
    );
    let lib = tmp.0.join("lib");
    let out = risp_cmd()
        .current_dir(&tmp.0)
        .args(["run", "-I"])
        .arg(&lib)
        .arg("main.rsp")
        .output()
        .expect("spawn risp run");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
}

#[test]
fn reexport_through_facades_builds_and_runs() {
    let tmp = TempDir::new("reexport-run");
    tmp.write(
        "lib.rsp",
        r#"
        (module lib)
        (defn add [a: i32, b: i32] -> i32 (+ a b))
        (def ANSWER: i32 40)
        (struct Point [x: i32, y: i32])
        (enum Color Red Blue)
        (defmacro twice [e] (+ e e))
        (defn classify [c: Color] -> i32 (match c (Red 1) (Blue 2)))
        "#,
    );
    tmp.write(
        "facade1.rsp",
        r#"
        (module facade1)
        (import lib)
        (reexport lib)
        (reexport lib/add as sum)
        (defn plus1 [x: i32] -> i32 (add x 1))
        "#,
    );
    tmp.write("facade2.rsp", "(module facade2)\n(reexport facade1)\n");
    let entry = tmp.write(
        "main.rsp",
        r#"
        (import facade2)
        (reexport facade2)
        (reexport lib/ANSWER as BASE)
        (defn main [] -> i32
          (do
            (let [p: Point (Point 1 2)]
              (println (add (field p x) (field p y))))
            (println (plus1 (sum 1 2)))
            (println BASE)
            (println (twice 21))
            (println (classify (Red)))
            0))
        "#,
    );

    let out = build(&tmp, &entry);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert!(run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "3\n4\n40\n42\n1"
    );
}

#[test]
fn sequential_let_reexport_alias_is_not_rewritten_in_initializer() {
    let tmp = TempDir::new("sequential-let-reexport");
    tmp.write("lib.rsp", "(module lib)\n(def bar: i32 100)\n");
    let entry = tmp.write(
        "main.rsp",
        r#"
        (reexport lib/bar as bar)
        (defn main [] -> i32
          (do
            (println (let [bar: i32 1, y: i32 bar] (+ y bar)))
            (println (let [bar: i32 1, bar: i32 (+ bar 1)] bar))
            (println (let [bar: i32 1]
                       (let [bar: i32 (+ bar 1), y: i32 bar]
                         (+ y bar))))
            0))
        "#,
    );

    let out = build(&tmp, &entry);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "2\n2\n4");
}

#[test]
fn module_and_generic_mangling_does_not_collide() {
    let tmp = TempDir::new("mangling");
    tmp.write(
        "a-b.rsp",
        "(module a-b)\n(defn foo-bar [T] [x: T] -> T (+ x 1))\n",
    );
    tmp.write(
        "a_b.rsp",
        "(module a_b)\n(defn foo_bar [T] [x: T] -> T (+ x 2))\n",
    );
    let entry = tmp.write(
        "main.rsp",
        r#"
        (import a-b)
        (import a_b)
        (defn main [] -> i32
          (do
            (println (+ (a-b/foo-bar 10) (a_b/foo_bar 20)))
            0))
        "#,
    );

    let out = build(&tmp, &entry);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = run_built(&tmp);
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "33");
}

#[test]
fn reexport_error_diagnostics_point_at_source() {
    let tmp = TempDir::new("reexport-errors");
    tmp.write("lib.rsp", "(module lib)\n(defn add [] -> i32 1)\n");

    // Unknown item inside an imported module points at that module's form.
    tmp.write("facade.rsp", "(module facade)\n(reexport lib/nope)\n");
    let main = tmp.write(
        "main_unknown.rsp",
        "(import facade)\n(defn main [] -> i32 0)\n",
    );
    let out = build(&tmp, &main);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("facade.rsp:2:1"), "{stderr}");
    assert!(stderr.contains("has no exported item"), "{stderr}");
    assert!(stderr.contains("(reexport lib/nope)"), "{stderr}");
    assert!(!stderr.contains("main_unknown.rsp"), "{stderr}");

    // Alias colliding with an entry-level definition is rejected with a caret.
    let main = tmp.write(
        "main_collision.rsp",
        "(reexport lib/add as add)\n(defn add [] -> i32 0)\n(defn main [] -> i32 0)\n",
    );
    let out = build(&tmp, &main);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("main_collision.rsp:1:1"), "{stderr}");
    assert!(
        stderr.contains("collides with a top-level definition"),
        "{stderr}"
    );
    assert!(stderr.contains("(reexport lib/add as add)"), "{stderr}");

    // Module alias syntax is rejected before any filesystem lookup.
    let main = tmp.write(
        "main_alias.rsp",
        "(reexport missing as x)\n(defn main [] -> i32 0)\n",
    );
    let out = build(&tmp, &main);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("main_alias.rsp:1:1"), "{stderr}");
    assert!(stderr.contains("not supported"), "{stderr}");
    assert!(!stderr.contains("not found"), "{stderr}");
    assert!(!stderr.contains("missing.rsp"), "{stderr}");
}

#[test]
fn import_cycle_reports_importer_line_col_and_caret() {
    let tmp = TempDir::new("import-cycle");
    let entry = tmp.write("main.rsp", "(import a)\n(defn main [] -> i32 0)\n");
    tmp.write("a.rsp", "(module a)\n(import b)\n(defn fa [] -> i32 1)\n");
    tmp.write("b.rsp", "(module b)\n(import a)\n(defn fb [] -> i32 2)\n");

    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("b.rsp:2:1"), "{stderr}");
    assert!(stderr.contains("circular import"), "{stderr}");
    assert!(stderr.contains("(import a)"), "{stderr}");
    assert!(
        stderr.lines().last().is_some_and(|l| l.contains('^')),
        "missing caret: {stderr}"
    );
    assert!(!stderr.contains("main.rsp"), "{stderr}");
}

#[test]
fn direct_self_import_reports_entry_line_col_and_caret() {
    let tmp = TempDir::new("self-import");
    let entry = tmp.write("main.rsp", "(import main)\n(defn main [] -> i32 0)\n");

    let out = build(&tmp, &entry);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("main.rsp:1:1"), "{stderr}");
    assert!(stderr.contains("circular import"), "{stderr}");
    assert!(stderr.contains("(import main)"), "{stderr}");
    assert!(
        stderr.lines().last().is_some_and(|l| l.contains('^')),
        "missing caret: {stderr}"
    );
}
