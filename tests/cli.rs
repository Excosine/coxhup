use std::io::Write;
use std::process::{Command, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_coxhup")
}

fn run_cli(input: &str, args: &[&str]) -> String {
    let mut child = Command::new(bin())
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn coxhup");

    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    drop(child.stdin.take());

    let out = child.wait_with_output().expect("wait coxhup");
    assert!(
        out.status.success(),
        "coxhup failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("stdout must be utf-8")
}

fn line_for<'a>(out: &'a str, needle: &str) -> &'a str {
    out.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("missing line containing {needle:?} in output:\n{out}"))
}

#[test]
fn bi_lists_bi_with_hint_and_totals() {
    let out = run_cli("bi\n", &["--limit", "100"]);
    assert!(out.contains(" 1. 比  (bb)"), "output:\n{out}");
    assert!(
        out.contains(" 2. 毙  (bb)"),
        "second candidate should be 毙:\n{out}"
    );
    assert!(out.contains("俾  (ru)"), "output:\n{out}");
    assert!(out.contains("共 69 个候选"), "output:\n{out}");
    assert!(
        !out.contains("显示前"),
        "limit large enough, output:\n{out}"
    );
}

#[test]
fn default_limit_truncates_and_reports_total() {
    let out = run_cli("bi\n", &[]);
    assert!(out.contains(" 1. 比  (bb)"));
    assert!(out.contains("20. 笔  (vm)"), "output:\n{out}");
    assert!(
        !out.lines()
            .any(|l| l.starts_with(" 21.") || l.starts_with("21.")),
        "default limit 20 should stop at 20:\n{out}"
    );
    assert!(
        out.contains("共 69 个候选（显示前 20 个）"),
        "output:\n{out}"
    );
}

#[test]
fn prefixes_narrow_candidates() {
    let out = run_cli("bib\n", &[]);
    assert!(out.contains("共 8 个候选"), "output:\n{out}");
    assert!(out.contains("比  (bb)"));
    assert!(!out.contains("俾"), "bib must not match 俾:\n{out}");

    let out = run_cli("bibb\n", &[]);
    assert!(out.contains("共 4 个候选"), "output:\n{out}");
    assert_eq!(
        out.lines()
            .filter(|l| l.starts_with(" 1.") || l.starts_with(" 2.") || l.starts_with(" 3."))
            .collect::<Vec<_>>()
            .len(),
        3,
        "bibb should list 4 candidates without auto-commit:\n{out}"
    );
    for ch in ["比", "毙", "毖", "皕"] {
        assert!(out.contains(ch), "{ch} missing from bibb:\n{out}");
    }

    let out = run_cli("bir\n", &[]);
    assert!(out.contains("共 2 个候选"), "output:\n{out}");
    assert!(out.contains("俾  (ru)"));
    assert!(out.contains("佖"));

    let out = run_cli("biru\n", &[]);
    assert!(out.contains("共 1 个候选"), "output:\n{out}");
    assert!(out.contains(" 1. 俾  (ru)"), "output:\n{out}");
}

#[test]
fn over_four_keys_is_rejected_in_m1() {
    let out = run_cli("bibib\n", &[]);
    assert_eq!(out, "输入超过 4 键：多字解码将在 M2 支持\n");
}

#[test]
fn invalid_input_and_no_quit_command() {
    let out = run_cli("b1\n:q\n\n", &[]);
    let msg = "请输入 a-z 的码串";
    assert_eq!(out.matches(msg).count(), 2, "output:\n{out}");
    assert!(!out.contains("个候选"), "output:\n{out}");
}

#[test]
fn uppercase_is_normalized_to_lowercase() {
    let out = run_cli("BI\n", &["--limit", "5"]);
    assert!(out.contains(" 1. 比  (bb)"), "output:\n{out}");
    assert!(out.contains("共 69 个候选"), "output:\n{out}");
}

#[test]
fn batch_processes_multiple_lines_and_ends_at_eof() {
    let out = run_cli("biru\nbi\n", &["--limit", "1"]);
    let lines: Vec<&str> = out.lines().collect();
    // biru: 1 candidate; bi: limited to 1 shown
    assert!(out.contains(" 1. 俾  (ru)"), "output:\n{out}");
    assert!(out.contains(" 1. 比  (bb)"), "output:\n{out}");
    assert!(out.contains("共 1 个候选"));
    assert!(out.contains("共 69 个候选（显示前 1 个）"));
    assert!(lines.len() >= 4, "output:\n{out}");
}

#[test]
fn help_flag_prints_usage() {
    let out = run_cli("", &["--help"]);
    assert!(out.contains("用法: coxhup"), "output:\n{out}");
    assert!(out.contains("--limit"), "output:\n{out}");
}

#[test]
fn candidate_line_format_matches_spec() {
    let out = run_cli("biru\n", &[]);
    assert_eq!(line_for(&out, "1."), " 1. 俾  (ru)");
}
