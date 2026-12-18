//! Determinism checks for `risp emit-llvm`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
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
            "risp-det-{}-{tag}-{nanos}-{seq}",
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

fn emit_llvm(path: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_risp"))
        .arg("emit-llvm")
        .arg(path)
        .output()
        .expect("spawn risp emit-llvm");
    assert!(
        out.status.success(),
        "risp emit-llvm failed for {}:\n{}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("LLVM IR is UTF-8")
}

fn assert_deterministic(path: &Path, runs: usize) {
    let first = emit_llvm(path);
    assert!(!first.is_empty(), "empty IR for {}", path.display());
    for run in 1..runs {
        let next = emit_llvm(path);
        assert_eq!(
            first,
            next,
            "emit-llvm output differed on run {} for {}",
            run + 1,
            path.display()
        );
    }
}

#[test]
fn emit_llvm_is_deterministic_for_strings_and_generics() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    assert_deterministic(&examples.join("str_eq.rsp"), 4);
    assert_deterministic(&examples.join("generics_id.rsp"), 4);
    assert_deterministic(&examples.join("list_box.rsp"), 4);
    assert_deterministic(&examples.join("mangling_injective.rsp"), 4);
    assert_deterministic(&examples.join("vec_str.rsp"), 4);
}

#[test]
fn emit_llvm_is_deterministic_for_multiple_drop_functions() {
    let tmp = TempDir::new("drop-order");
    let rsp = tmp.0.join("drop_order.rsp");
    fs::write(
        &rsp,
        r#"
(struct StrA [s: str])
(struct StrB [s: str])
(enum Choice NoneA Text str)
(enum Boxed NoneB Full (Box i32))
(defn id [T] [x: T] -> T x)
(defn main [] -> i32
  (let [a: StrA (StrA "a")
        b: StrB (StrB (str-concat "b" "c"))]
    (do
      (println (id "done"))
      0)))
"#,
    )
    .expect("write fixture");
    assert_deterministic(&rsp, 4);
}
