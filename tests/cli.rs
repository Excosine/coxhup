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
fn single_char_lists_and_narrowing() {
    let out = run_cli("bi\nbib\nbibb\nbir\nbiru\n", &["--limit", "100"]);
    // bi：无标记单字，按字频排序（比 第一）
    assert!(out.contains(" 1. 比  (bb)"), "output:\n{out}");
    assert!(out.contains(" 2. 必  (dd)"), "output:\n{out}");
    assert!(out.contains(" 3. 毕  (bu)"), "output:\n{out}");
    assert!(out.contains("共 69 个候选"), "output:\n{out}");

    // bib：多 1 个去重键，收窄到 8 个；提示只剩未输入的 b
    assert!(out.contains(" 1. 比  (b)"), "output:\n{out}");
    assert!(out.contains("共 8 个候选"), "output:\n{out}");

    // bibb：标记已完整，没有后续提示；仍然列出全部候选，不自动上屏
    assert!(out.contains(" 1. 比\n"), "output:\n{out}");
    assert!(out.contains(" 2. 毙\n"), "output:\n{out}");
    assert!(out.contains("共 4 个候选"), "output:\n{out}");

    // bir：收窄到 俾/佖
    assert!(out.contains(" 1. 俾  (u)"), "output:\n{out}");
    assert!(out.contains(" 2. 佖  (b)"), "output:\n{out}");
    assert!(out.contains("共 2 个候选"), "output:\n{out}");

    // biru：两字词“比如”排在单字“俾”之前
    assert!(out.contains(" 1. 比如  (n)"), "output:\n{out}");
    assert!(out.contains(" 2. 俾\n"), "output:\n{out}");
    assert!(out.contains(" 3. 必入  (p)"), "output:\n{out}");
    assert!(out.contains("共 3 个候选"), "output:\n{out}");
}

#[test]
fn word_segmentation_and_tail_hints() {
    let out = run_cli("lmmm\nlmzmm\nlmmms\nlmmmsj\nlmxmm\n", &[]);
    // lmmm：同拼音词由词频排序，提示只给末尾可追加的形码
    assert!(out.contains(" 1. 连绵  (s)"), "output:\n{out}");
    assert!(out.contains(" 2. 脸面  (a)"), "output:\n{out}");
    assert!(out.contains("共 2 个候选"), "output:\n{out}");

    // 中间形码（首字 z）、末字形码（s / sj）都接受；
    // 只剩一个候选且末尾没有可追加提示时不再显示提示。
    assert_eq!(out.matches(" 1. 连绵\n").count(), 3, "output:\n{out}");
    assert_eq!(out.matches("共 1 个候选").count(), 3, "output:\n{out}");

    // 错误标记 x 不接受
    assert!(out.ends_with("共 0 个候选\n"), "output:\n{out}");
}

#[test]
fn five_key_input_is_not_rejected_by_frontend() {
    let out = run_cli("bibib\n", &[]);
    assert!(out.contains(" 1. 比比"), "output:\n{out}");
    assert!(out.contains("共 1 个候选"), "output:\n{out}");
}

#[test]
fn multi_word_candidates() {
    let out = run_cli("birubiru\n", &[]);
    assert!(out.contains(" 1. 比如比如  (nk)"), "output:\n{out}");
    assert!(out.contains("共 4 个候选"), "output:\n{out}");
}

#[test]
fn default_limit_truncates_and_reports_total() {
    let out = run_cli("bi\n", &[]);
    assert!(out.contains(" 1. 比  (bb)"), "output:\n{out}");
    assert!(out.contains("20. 毙  (bb)"), "output:\n{out}");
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
fn input_passthrough_and_backend_limits() {
    let long = "b".repeat(13);
    let input = format!("b1\n:q\n\n{long}\n");
    let out = run_cli(&input, &[]);
    assert_eq!(out, "共 0 个候选\n".repeat(4), "output:\n{out}");
}

#[test]
fn uppercase_and_batch_multiple_lines() {
    let out = run_cli("BI\nbi\n", &["--limit", "1"]);
    assert_eq!(out.matches(" 1. 比  (bb)").count(), 2, "output:\n{out}");
    assert!(
        out.contains("共 69 个候选（显示前 1 个）"),
        "output:\n{out}"
    );
}

#[test]
fn help_flag_prints_usage() {
    let out = run_cli("", &["--help"]);
    assert!(out.contains("用法: coxhup"), "output:\n{out}");
    assert!(out.contains("--char-freq"), "output:\n{out}");
    assert!(out.contains("--lexicon"), "output:\n{out}");
}

#[test]
fn candidate_line_format_matches_spec() {
    let out = run_cli("lmmm\n", &[]);
    assert_eq!(line_for(&out, "1."), " 1. 连绵  (s)");
}
