//! End-to-end tests for `examples/`.
//!
//! Two suites:
//!   1. `examples_match_expectations` — happy-path examples in `examples/*.rsp`.
//!      Builds, runs, compares stdout + exit code.
//!      Headers:
//!        ;;! stdout: <expected line>   (repeatable; matched line-by-line)
//!        ;;! exit: <code>
//!
//!   2. `error_examples_match_diagnostics` — failure-path examples in
//!      `examples/errors/*.rsp`. Compilation must fail with a diagnostic
//!      pointing at the expected line:col.
//!      Headers:
//!        ;;! error_at: <line>:<col>
//!        ;;! error_contains: <substring>   (repeatable)

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Per-process, per-test unique temp directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "risp-e2e-{}-{tag}-{nanos}-{seq}",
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

#[derive(Default, Debug)]
struct Expect {
    stdout: Vec<String>,
    exit: Option<i32>,
}

fn parse_expect(src: &str) -> Result<Expect, String> {
    let mut e = Expect::default();
    for line in src.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix(";;!") else {
            continue;
        };
        let rest = rest.trim();
        if let Some(v) = rest.strip_prefix("stdout:") {
            e.stdout.push(v.trim_start().to_string());
        } else if let Some(v) = rest.strip_prefix("exit:") {
            let v = v.trim();
            let code = v
                .parse::<i32>()
                .map_err(|_| format!("malformed `exit:` header: {line:?}"))?;
            e.exit = Some(code);
        }
    }
    Ok(e)
}

fn risp_bin() -> PathBuf {
    // Cargo sets CARGO_BIN_EXE_<name> for integration tests.
    PathBuf::from(env!("CARGO_BIN_EXE_risp"))
}

fn run_example(rsp: &Path, tmp: &Path) -> (String, i32) {
    let stem = rsp.file_stem().unwrap().to_string_lossy().into_owned();
    let out = tmp.join(&stem);

    let status = Command::new(risp_bin())
        .args([
            OsStr::new("build"),
            rsp.as_os_str(),
            OsStr::new("-o"),
            out.as_os_str(),
        ])
        .status()
        .expect("failed to spawn risp build");
    assert!(status.success(), "risp build failed for {}", rsp.display());

    let output = Command::new(&out)
        .output()
        .expect("failed to run built binary");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let code = output.status.code().unwrap_or(-1);
    (stdout, code)
}

#[test]
fn examples_match_expectations() {
    let examples_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let tmp = TempDir::new("happy");

    // Only top-level .rsp; subdirs (e.g. errors/) are handled by other tests.
    let mut entries: Vec<PathBuf> = fs::read_dir(&examples_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("rsp"))
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "no .rsp examples found");

    let mut failures: Vec<String> = Vec::new();
    for rsp in &entries {
        let src = fs::read_to_string(rsp).unwrap();
        let exp = match parse_expect(&src) {
            Ok(exp) => exp,
            Err(err) => {
                failures.push(format!("{}: {err}", rsp.display()));
                continue;
            }
        };
        if exp.stdout.is_empty() && exp.exit.is_none() {
            // No expectations declared — skip silently.
            continue;
        }

        let (stdout, code) = run_example(rsp, &tmp.0);
        let actual_lines: Vec<&str> = stdout.lines().collect();

        for (i, want) in exp.stdout.iter().enumerate() {
            match actual_lines.get(i) {
                Some(got) if got == want => {}
                Some(got) => failures.push(format!(
                    "{}: stdout line {} mismatch\n  expected: {:?}\n  actual:   {:?}",
                    rsp.display(),
                    i + 1,
                    want,
                    got
                )),
                None => failures.push(format!(
                    "{}: stdout line {} missing\n  expected: {:?}\n  full stdout: {:?}",
                    rsp.display(),
                    i + 1,
                    want,
                    stdout
                )),
            }
        }
        if !exp.stdout.is_empty() && actual_lines.len() > exp.stdout.len() {
            failures.push(format!(
                "{}: stdout has {} unexpected extra line(s) (expected {}, got {})\n  expected: {:?}\n  actual:   {:?}",
                rsp.display(),
                actual_lines.len() - exp.stdout.len(),
                exp.stdout.len(),
                actual_lines.len(),
                exp.stdout,
                actual_lines
            ));
        }

        if let Some(want) = exp.exit {
            if code != want {
                failures.push(format!(
                    "{}: exit code mismatch (expected {}, got {})",
                    rsp.display(),
                    want,
                    code
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "e2e failures:\n{}",
        failures.join("\n")
    );
}

#[derive(Default, Debug)]
struct ErrExpect {
    error_at: Option<(usize, usize)>,
    contains: Vec<String>,
}

fn parse_err_expect(src: &str) -> Result<ErrExpect, String> {
    let mut e = ErrExpect::default();
    for line in src.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix(";;!") else {
            continue;
        };
        let rest = rest.trim();
        if let Some(v) = rest.strip_prefix("error_at:") {
            let v = v.trim();
            let Some((l, c)) = v.split_once(':') else {
                return Err(format!("malformed `error_at:` header: {line:?}"));
            };
            let l: usize = l
                .trim()
                .parse()
                .map_err(|_| format!("malformed `error_at:` header: {line:?}"))?;
            let c: usize = c
                .trim()
                .parse()
                .map_err(|_| format!("malformed `error_at:` header: {line:?}"))?;
            if l == 0 || c == 0 {
                return Err(format!("`error_at:` line/column must be 1-based: {line:?}"));
            }
            e.error_at = Some((l, c));
        } else if let Some(v) = rest.strip_prefix("error_contains:") {
            e.contains.push(v.trim().to_string());
        }
    }
    Ok(e)
}

#[test]
fn error_examples_match_diagnostics() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("errors");
    let tmp = TempDir::new("errors");

    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("rsp"))
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "no error examples found");

    let mut failures: Vec<String> = Vec::new();
    for rsp in &entries {
        let src = fs::read_to_string(rsp).unwrap();
        let exp = match parse_err_expect(&src) {
            Ok(exp) => exp,
            Err(err) => {
                failures.push(format!("{}: {err}", rsp.display()));
                continue;
            }
        };
        if exp.error_at.is_none() && exp.contains.is_empty() {
            continue;
        }

        let stem = rsp.file_stem().unwrap().to_string_lossy().into_owned();
        let out = tmp.0.join(&stem);
        let output = Command::new(risp_bin())
            .args([
                OsStr::new("build"),
                rsp.as_os_str(),
                OsStr::new("-o"),
                out.as_os_str(),
            ])
            .output()
            .expect("failed to spawn risp build");

        if output.status.success() {
            failures.push(format!(
                "{}: expected compile failure, but build succeeded",
                rsp.display()
            ));
            continue;
        }
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

        if let Some((line, col)) = exp.error_at {
            // Match `--> <path>:LINE:COL` — our diagnostic format.
            let needle = format!(":{line}:{col}");
            if !stderr.contains(&needle) {
                failures.push(format!(
                    "{}: expected error at {}:{}\n  stderr:\n{}",
                    rsp.display(),
                    line,
                    col,
                    indent(&stderr)
                ));
            }
        }
        for sub in &exp.contains {
            if !stderr.contains(sub) {
                failures.push(format!(
                    "{}: stderr missing expected substring {:?}\n  stderr:\n{}",
                    rsp.display(),
                    sub,
                    indent(&stderr)
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "error-example failures:\n{}",
        failures.join("\n")
    );
}

fn indent(s: &str) -> String {
    s.lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn parses_happy_headers() {
    let src = "; comment\n;;! stdout: hello\n;;! stdout: world\n;;! exit: 0\n";
    let exp = parse_expect(src).expect("valid headers");
    assert_eq!(exp.stdout, vec!["hello", "world"]);
    assert_eq!(exp.exit, Some(0));
}

#[test]
fn rejects_malformed_happy_headers() {
    assert!(parse_expect(";;! exit: nope\n").is_err());
    assert!(parse_expect(";;! exit:\n").is_err());
}

#[test]
fn parses_error_headers() {
    let src = ";;! error_at: 7:14\n;;! error_contains: undefined variable\n;;! error_contains: x\n";
    let exp = parse_err_expect(src).expect("valid headers");
    assert_eq!(exp.error_at, Some((7, 14)));
    assert_eq!(exp.contains, vec!["undefined variable", "x"]);
}

#[test]
fn rejects_malformed_error_headers() {
    for bad in [
        ";;! error_at: 7\n",
        ";;! error_at: a:b\n",
        ";;! error_at: 0:1\n",
        ";;! error_at: 1:0\n",
        ";;! error_at: 1:2:3\n",
    ] {
        assert!(parse_err_expect(bad).is_err(), "should reject {bad:?}");
    }
}
