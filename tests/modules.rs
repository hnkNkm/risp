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
        fs::write(&path, content).expect("write temp file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build(tmp: &TempDir, entry: &Path) -> Output {
    let out = tmp.0.join("out");
    Command::new(PathBuf::from(env!("CARGO_BIN_EXE_risp")))
        .args([
            OsStr::new("build"),
            entry.as_os_str(),
            OsStr::new("-o"),
            out.as_os_str(),
        ])
        .output()
        .expect("spawn risp build")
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
