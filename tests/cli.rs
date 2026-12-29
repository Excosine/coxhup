use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

mod support;

use coxhup::{Backend, Decoder, DecoderConfig, LearningRecord, LearningSelection};
use support::{VirtualIme, PAGE_SIZE};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_coxhup")
}

fn run_cli(input: &str, args: &[&str]) -> String {
    static RUN_ID: AtomicUsize = AtomicUsize::new(0);
    let test_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    std::fs::create_dir_all(&test_dir).expect("create test tmp");
    let user_path = test_dir.join(format!(
        "cli-user-{}-{}.tsv",
        std::process::id(),
        RUN_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&user_path);
    let mut child = Command::new(bin())
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .arg("--user")
        .arg(&user_path)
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
    let _ = std::fs::remove_file(&user_path);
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
    // bi：无标记单字，按字频排序（比 第一）；提示是下一个有效键
    assert!(out.contains(" 1. 比  (b)"), "output:\n{out}");
    assert!(out.contains(" 2. 必  (d)"), "output:\n{out}");
    assert!(out.contains(" 3. 毕  (b)"), "output:\n{out}");
    assert!(out.contains("共 69 个候选"), "output:\n{out}");

    // bib：8 个完整单字候选之后，末键 b 也作为半音节给出词预测。
    assert!(out.contains(" 1. 比  (b)"), "output:\n{out}");
    assert!(out.contains(" 9. 必备  (w)"), "output:\n{out}");
    assert!(out.contains("共 99 个候选"), "output:\n{out}");

    // bibb：完整单字候选之后，也有半音节预测。
    assert!(out.contains(" 1. 比\n"), "output:\n{out}");
    assert!(out.contains(" 2. 毙\n"), "output:\n{out}");
    assert!(out.contains(" 5. 比比  (i)"), "output:\n{out}");
    assert!(out.contains("共 72 个候选"), "output:\n{out}");

    // bir：完整单字之后，r 也可以视为下一字半音，预测 比如(u)。
    assert!(out.contains(" 1. 俾  (u)"), "output:\n{out}");
    assert!(out.contains(" 2. 佖  (b)"), "output:\n{out}");
    assert!(out.contains(" 3. 比如  (u)"), "output:\n{out}");
    assert!(out.contains("共 85 个候选"), "output:\n{out}");

    // biru：两字词“比如”排在单字“俾”之前；之后附带前缀候选（bi 的单字）
    assert!(out.contains(" 1. 比如  (n)"), "output:\n{out}");
    assert!(out.contains(" 2. 俾\n"), "output:\n{out}");
    assert!(out.contains(" 3. 必入  (p)"), "output:\n{out}");
    assert!(out.contains(" 4. 比\n"), "output:\n{out}");
    assert!(out.contains("共 71 个候选"), "output:\n{out}");
}

#[test]
fn word_segmentation_with_prefix_candidates() {
    let out = run_cli("lmmm\nlmzmm\nlmmms\nlmmmsj\n", &[]);
    // lmmm：同拼音词由词频排序，提示只给末尾可追加的形码；
    // 其后附带两步组词用的前缀候选（lm 的单字）。
    assert!(out.contains(" 1. 连绵  (s)"), "output:\n{out}");
    assert!(out.contains(" 2. 脸面  (a)"), "output:\n{out}");
    assert!(out.contains(" 3. 连\n"), "output:\n{out}");
    assert!(
        out.contains("共 31 个候选（显示前 20 个）"),
        "output:\n{out}"
    );

    // 中间形码（首字 z）、末字形码（s / sj）都接受；
    // 完整候选的提示统一为下一个有效键。
    assert_eq!(out.matches(" 1. 连绵  (s)").count(), 2, "output:\n{out}");
    assert_eq!(out.matches(" 1. 连绵  (j)").count(), 1, "output:\n{out}");
    assert_eq!(out.matches(" 1. 连绵\n").count(), 1, "output:\n{out}");
}

#[test]
fn five_key_input_is_not_rejected_by_frontend() {
    let out = run_cli("bibib\n", &[]);
    assert!(out.contains(" 1. 比比  (b)"), "output:\n{out}");
    assert!(out.contains(" 2. 逼逼\n"), "output:\n{out}");
    assert!(out.contains(" 6. 比\n"), "output:\n{out}");
    assert!(
        out.contains("共 74 个候选（显示前 20 个）"),
        "output:\n{out}"
    );
}

#[test]
fn multi_word_candidates() {
    let out = run_cli("birubiru\n", &["--limit", "100"]);
    // 没有用户高权重时，2+2 等句子模式候选默认被软剪枝；
    // 前缀候选仍然保留，供用户分两次选择。
    assert!(!out.contains("比如比如"), "output:\n{out}");
    assert!(out.contains("比如"), "output:\n{out}");
    assert!(out.contains("必入"), "output:\n{out}");
    assert!(out.contains("共 72 个候选\n"), "output:\n{out}");
}

#[test]
fn prefix_candidates_allow_two_step_composition() {
    let out = run_cli("ufp\nufpli\n", &[]);
    // 末键 p 也作为半音预测，ufp 在 神/身 之后还有一批预测词。
    assert!(
        out.contains(" 1. 神  (u)\n 2. 身  (p)\n 3. 审批  (i)"),
        "output:\n{out}"
    );
    assert!(
        out.contains("共 63 个候选（显示前 20 个）"),
        "output:\n{out}"
    );
    assert!(
        out.contains(" 1. 神力  (v)\n 2. 身历  (i)\n 3. 神\n 4. 深\n 5. 身\n 6. 甚\n"),
        "output:\n{out}"
    );
    assert!(
        out.contains("共 42 个候选（显示前 20 个）"),
        "output:\n{out}"
    );
}

#[test]
fn half_typed_pinyin_prediction() {
    let out = run_cli("qrm\nqrml\nq\n", &[]);
    assert!(
        out.contains(" 1. 权  (y)\n 2. 棬  (v)\n 3. 全面  (m)"),
        "output:\n{out}"
    );
    assert!(
        out.contains("共 54 个候选（显示前 20 个）"),
        "output:\n{out}"
    );
    assert!(
        out.contains(
            " 1. 权利  (i)\n 2. 权力  (i)\n 3. 权略  (t)\n 4. 权量  (l)\n 5. 全\n 6. 权\n"
        ),
        "output:\n{out}"
    );
    assert!(
        out.contains("共 31 个候选（显示前 20 个）"),
        "output:\n{out}"
    );
    // 单独一个首键现在是半音节预测：给出常用字顺序的单字预测。
    assert!(out.contains(" 1. 请  (k)"), "output:\n{out}");
    assert!(
        out.contains("共 100 个候选（显示前 20 个）"),
        "output:\n{out}"
    );
}

fn select_text(ime: &mut VirtualIme, decoder: &Decoder, text: &str) {
    let candidates = ime.candidates(decoder);
    let index = candidates
        .iter()
        .position(|candidate| candidate.text == text)
        .unwrap_or_else(|| {
            panic!(
                "missing candidate {text:?}; buffer={:?}, candidates={:?}",
                ime.buffer(),
                candidates.iter().map(|c| &c.text).collect::<Vec<_>>()
            )
        });
    while ime.page() < index / PAGE_SIZE {
        assert!(ime.next_page(decoder));
    }
    ime.select(decoder, index % PAGE_SIZE);
}

#[test]
fn partial_selection_builds_name_one_character_at_a_time() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let mut ime = VirtualIme::new();
    for ch in "annasitaxx".chars() {
        ime.push_char(ch);
    }
    for ch in ["安", "娜", "丝", "塔", "夏"] {
        let candidates = ime.candidates(&decoder);
        let candidate = candidates
            .iter()
            .find(|candidate| candidate.text == ch)
            .unwrap_or_else(|| {
                panic!(
                    "partial candidate {ch:?} missing; buffer={:?}",
                    ime.buffer()
                )
            });
        assert_eq!(candidate.consumed, 2, "candidate {ch:?}");
        select_text(&mut ime, &decoder, ch);
    }
    assert_eq!(ime.committed(), "安娜丝塔夏");
}

#[test]
fn partial_selection_uses_consumption_precision_score() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut config = DecoderConfig::default();
    config.partial_precision_weight = 10.0;
    let decoder = Decoder::load_with_config(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
        config,
    )
    .expect("load real decoder data");

    let candidates = decoder.candidates("anbbb");
    assert_eq!(
        (candidates[0].text.as_str(), candidates[0].consumed),
        ("安", 3),
        "candidates: {:?}",
        candidates
    );
}

#[test]
fn apostrophe_creates_hard_dp_boundaries_and_allows_full_or_partial_candidates() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let candidates = decoder.candidates("wod'yaniua");
    let wo: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.text == "沃")
        .collect();
    assert_eq!(wo.len(), 1, "candidates: {:?}", candidates);
    assert_eq!(wo[0].consumed, 4);

    let candidates = decoder.candidates("an'bo");
    let an_bo = candidates
        .iter()
        .find(|candidate| candidate.text == "安柏")
        .expect("full candidate across a hard boundary");
    assert_eq!(an_bo.consumed, 5);
    assert_eq!(an_bo.base.as_deref(), Some("anbo"));
    let an = candidates
        .iter()
        .find(|candidate| candidate.text == "安")
        .expect("partial candidate at the first boundary");
    assert_eq!(an.consumed, 3);
}

#[test]
fn partial_selection_keeps_variant_when_suffix_is_a_legal_prefix() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let candidates = decoder.candidates("wodyaniua");
    let wo: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.text == "沃")
        .collect();
    assert_eq!(wo.len(), 3, "candidates: {:?}", candidates);
    assert_eq!(
        wo.iter()
            .map(|candidate| candidate.consumed)
            .collect::<Vec<_>>(),
        vec![4, 3, 2]
    );
    assert_eq!(wo[0].hint.as_deref(), Some("-dy"));
    assert_eq!(wo[1].hint.as_deref(), Some("-d"));
    assert_eq!(wo[2].hint.as_deref(), None);
}

#[test]
fn partial_selection_keeps_ambiguous_variants_with_shape_marker() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let candidates = decoder.candidates("anbbb");
    let ans: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.text == "安")
        .collect();
    assert_eq!(ans.len(), 2, "candidates: {:?}", candidates);
    assert!(
        ans[0].consumed > ans[1].consumed,
        "longer consumption should come first: {:?}",
        ans
    );
    assert_eq!(ans[0].hint.as_deref(), Some("-b"));
    assert_eq!(ans[1].hint.as_deref(), None);
}

#[test]
fn partial_selection_prefers_plain_character_when_shape_overlaps_next_code() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let mut ime = VirtualIme::new();
    for ch in "anbo".chars() {
        ime.push_char(ch);
    }
    let candidates = ime.candidates(&decoder);
    let an = candidates
        .iter()
        .find(|candidate| candidate.text == "安")
        .expect("partial candidate 安");
    assert_eq!(an.consumed, 2, "安 should consume only an, not shape b");
    select_text(&mut ime, &decoder, "安");
    let after = ime.candidates(&decoder);
    assert!(
        after.iter().any(|candidate| candidate.text == "柏"),
        "remaining bo should offer 柏: {:?}",
        after.iter().map(|c| &c.text).collect::<Vec<_>>()
    );
    select_text(&mut ime, &decoder, "柏");
    assert_eq!(ime.committed(), "安柏");
}

#[test]
fn default_limit_truncates_and_reports_total() {
    let out = run_cli("bi\n", &[]);
    assert!(out.contains(" 1. 比  (b)"), "output:\n{out}");
    assert!(out.contains("20. 毙  (b)"), "output:\n{out}");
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
    let long = "b".repeat(33);
    let input = format!("b1\n:q\n\n{long}\n");
    let out = run_cli(&input, &[]);
    assert_eq!(out, "共 0 个候选\n".repeat(4), "output:\n{out}");
}

#[test]
fn uppercase_and_batch_multiple_lines() {
    let out = run_cli("BI\nbi\n", &["--limit", "1"]);
    assert_eq!(out.matches(" 1. 比  (b)").count(), 2, "output:\n{out}");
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

#[test]
fn multi_marker_and_unified_hints() {
    let out = run_cli("qrmli\nqrmliv\nqrmlih\n", &["--limit", "10"]);
    assert!(
        out.contains(" 1. 权利  (h)\n 2. 权力  (v)\n 3. 全\n 4. 权\n"),
        "output:\n{out}"
    );
    assert!(
        out.contains(" 1. 权力  (p)\n 2. 权利状  (l)\n 3. 权利者  (e)\n 4. 权利\n 5. 全\n 6. 权\n"),
        "output:\n{out}"
    );
    assert!(
        out.contains(" 1. 权利  (d)\n 2. 权力\n 3. 全\n 4. 权\n"),
        "output:\n{out}"
    );
    assert_eq!(
        out.matches("共 29 个候选（显示前 10 个）").count(),
        2,
        "output:\n{out}"
    );
    assert_eq!(
        out.matches("共 31 个候选（显示前 10 个）").count(),
        1,
        "output:\n{out}"
    );
}

#[test]
fn hints_follow_caret_position() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let mut ime = VirtualIme::new();
    for ch in "hxru".chars() {
        ime.push_char(ch);
    }
    assert_eq!(ime.caret(), 4);

    // 光标在末尾：话是消费 hx 的前缀候选，最后一个字不在光标前，不能提示 y。
    let candidates = ime.candidates(&decoder);
    let hua = candidates
        .iter()
        .find(|c| c.text == "话")
        .expect("prefix candidate 话");
    assert_eq!(hua.consumed, 2);
    assert_eq!(hua.hint, None);
    let huaren = candidates
        .iter()
        .find(|c| c.text == "划入")
        .expect("full candidate 划入");
    assert_eq!(huaren.consumed, 4);
    assert_eq!(huaren.hint.as_deref(), Some("p"));

    // 光标移到 hx 后面：话的最后一个字现在正好在光标前，提示 y 才有效。
    assert!(ime.move_left());
    assert!(ime.move_left());
    assert_eq!(ime.caret(), 2);
    let candidates = ime.candidates(&decoder);
    let hua = candidates
        .iter()
        .find(|c| c.text == "话")
        .expect("prefix candidate 话");
    assert_eq!(hua.hint.as_deref(), Some("y"));
    // 光标前是划/华，完整候选即使还有后面的“入”，也提示当前字的下一形码键。
    let hua_char = candidates
        .iter()
        .find(|c| c.text == "华")
        .expect("full candidate 华");
    assert_eq!(hua_char.hint.as_deref(), Some("r"));
    let huaren = candidates
        .iter()
        .find(|c| c.text == "划入")
        .expect("full candidate 划入");
    assert_eq!(huaren.hint.as_deref(), Some("g"));
    assert!(
        ime.render(&decoder).contains(">hx‸ru\n"),
        "render:\n{}",
        ime.render(&decoder)
    );

    // 光标处输入提示键，话保持为候选；输入缓冲变成 hxyru。
    ime.push_char('y');
    assert_eq!(ime.buffer(), "hxyru");
    assert_eq!(ime.caret(), 3);
    assert!(ime.candidates(&decoder).iter().any(|c| c.text == "话"));
}

#[test]
fn real_decoder_two_step_composition_and_prediction() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    // 半音码预测：qrml 补 i 后得到权利/权力；qrm 的完整单字和预测同时存在。
    let qrm = decoder.candidates("qrm");
    assert!(qrm.iter().any(|c| c.text == "权" && c.predicted.is_none()));
    assert!(qrm
        .iter()
        .any(|c| c.text == "全面" && c.predicted.as_deref() == Some("m")));
    let qrml = decoder.candidates("qrml");
    let power = qrml
        .iter()
        .find(|c| c.text == "权力")
        .expect("权力 predicted from qrml");
    assert_eq!(power.consumed, 4);
    assert_eq!(power.predicted.as_deref(), Some("i"));
    // 预测只来自词表；权+莉不是词，不能在预测阶段被拼出来。
    assert!(qrml.iter().all(|c| c.text != "权莉"));

    // 完整候选存在时也要做“末键视为半音”的预测：ksb(空) + g(格首键)
    // 同时给出 空 和 空格(e)。
    let ksbg = decoder.candidates("ksbg");
    assert!(ksbg.iter().any(|c| c.text == "空" && c.predicted.is_none()));
    let kongge = ksbg
        .iter()
        .find(|c| c.text == "空格")
        .expect("空格 predicted from ksbg");
    assert_eq!(kongge.predicted.as_deref(), Some("e"));
    assert_eq!(kongge.hint.as_deref(), Some("e"));
    assert_eq!(kongge.consumed, 4);

    // 非二字词同样支持：笔记本电脑的后半音预测。
    let five = decoder.candidates("bijibfdmn");
    let laptop = five
        .iter()
        .find(|c| c.text == "笔记本电脑")
        .expect("笔记本电脑 predicted");
    assert_eq!(laptop.predicted.as_deref(), Some("c"));
    assert_eq!(laptop.hint.as_deref(), Some("c"));

    // 两步自组词：ufpli → 神（消费 ufp）→ 里（消费 li）→ 整体上屏神里。
    let mut ime = VirtualIme::new();
    for ch in "ufpli".chars() {
        ime.push_char(ch);
    }
    let candidates = ime.candidates(&decoder);
    let shen = candidates
        .iter()
        .position(|c| c.text == "神")
        .expect("prefix candidate 神");
    assert_eq!(candidates[shen].consumed, 3);
    assert!(shen < PAGE_SIZE);
    ime.select(&decoder, shen);
    assert_eq!(ime.composition(), "神");
    assert_eq!(ime.buffer(), "li");
    assert_eq!(ime.committed(), "");

    let candidates = ime.candidates(&decoder);
    let li = candidates
        .iter()
        .position(|c| c.text == "里")
        .expect("candidate 里");
    assert_eq!(candidates[li].consumed, 2);
    assert!(li < PAGE_SIZE);
    ime.select(&decoder, li);
    assert_eq!(ime.composition(), "");
    assert_eq!(ime.buffer(), "");
    assert_eq!(ime.committed(), "神里");
    let records = ime.compositions();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].input, "ufpli");
    assert_eq!(records[0].text, "神里");
    assert_eq!(records[0].selections.len(), 2);
    assert_eq!(records[0].selections[0].base.as_deref(), Some("uf"));
    assert_eq!(records[0].selections[1].base.as_deref(), Some("li"));

    // 多步组出来的词进入用户组词 overlay；下次输入其基础码 ufli 应能命中。
    {
        let memory = decoder.user_memory();
        assert!(memory.count("神里") > 0.0);
        assert!(memory.has_word("神里", "ufli"));
        // 一次组出来的新词先进入临时用户库，不立刻晋升半永久库。
        assert!(memory.has_provisional_word("神里", "ufli"));
        assert!(!memory.has_permanent_word("神里", "ufli"));
    }
    assert!(
        decoder.candidates("ufli").iter().any(|c| c.text == "神里"),
        "用户自组词 神里 应进入候选中"
    );
}

#[test]
fn missing_lm_hides_multiword_but_keeps_partial() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let c = decoder.candidates("uzvuddtu");
    assert!(
        c.iter().any(|x| x.text == "守株待兔"),
        "candidates: {:?}",
        c
    );
    assert!(
        !c.iter()
            .any(|x| x.text == "守住歹徒" || x.text == "受助歹徒"),
        "没有 LM 时不应展示多词候选: {:?}",
        c
    );
    // 部分选择候选仍然保留，用户可先选 守住，再选 歹徒。
    assert!(c.iter().any(|x| x.text == "守住"));
}

#[test]
fn prefix_selection_composes_soft_pruned_multiword() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let mut ime = VirtualIme::new();
    for ch in "uzvuddtu".chars() {
        ime.push_char(ch);
    }
    let c = ime.candidates(&decoder);
    let shou = c
        .iter()
        .position(|x| x.text == "守住")
        .expect("prefix candidate 守住");
    while ime.page() < shou / PAGE_SIZE {
        assert!(ime.next_page(&decoder));
    }
    ime.select(&decoder, shou % PAGE_SIZE);
    assert_eq!(ime.composition(), "守住");
    assert_eq!(ime.buffer(), "ddtu");
    let c = ime.candidates(&decoder);
    let dai = c
        .iter()
        .position(|x| x.text == "歹徒")
        .expect("candidate 歹徒");
    while ime.page() < dai / PAGE_SIZE {
        assert!(ime.next_page(&decoder));
    }
    ime.select(&decoder, dai % PAGE_SIZE);
    assert_eq!(ime.committed(), "守住歹徒");
    {
        let memory = decoder.user_memory();
        assert!(memory.has_word("守住歹徒", "uzvuddtu"));
        assert!(memory.has_provisional_word("守住歹徒", "uzvuddtu"));
        assert!(!memory.has_permanent_word("守住歹徒", "uzvuddtu"));
        let word = memory
            .provisional_words()
            .iter()
            .find(|word| word.text == "守住歹徒")
            .expect("provisional 守住歹徒");
        assert!(word.suspected_sentence);
    }
    assert!(decoder
        .candidates("uzvuddtu")
        .iter()
        .any(|x| x.text == "守住歹徒"));
}

#[test]
fn expanded_words_up_to_eight_chars() {
    let out = run_cli("yifavvjqxkuizerf\n", &["--limit", "5"]);
    assert!(out.contains("依法追究刑事责任"), "8 字词扩展未命中:\n{out}");
}

#[test]
fn half_syllable_prediction_is_context_independent() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    // 单独输入一个首键：按字频给出单字预测。
    let t = decoder.candidates("t");
    assert_eq!(t[0].text, "他");
    assert_eq!(t[0].hint.as_deref(), Some("a"));
    assert_eq!(t[0].predicted.as_deref(), Some("a"));
    let plain_l: Vec<String> = decoder
        .candidates("l")
        .into_iter()
        .map(|c| c.text)
        .collect();

    // 先选 神，再剩下一个半音节 l：预测结果必须与单独输入 l 完全相同。
    let mut ime = VirtualIme::new();
    for ch in "ufpl".chars() {
        ime.push_char(ch);
    }
    let candidates = ime.candidates(&decoder);
    let shen = candidates
        .iter()
        .position(|c| c.text == "神")
        .expect("prefix candidate 神");
    while ime.page() < shen / PAGE_SIZE {
        assert!(ime.next_page(&decoder));
    }
    ime.select(&decoder, shen % PAGE_SIZE);
    assert_eq!(ime.composition(), "神");
    assert_eq!(ime.buffer(), "l");

    let context_l: Vec<String> = ime
        .candidates(&decoder)
        .into_iter()
        .map(|c| c.text)
        .collect();
    assert_eq!(context_l, plain_l);
}

#[test]
fn user_memory_persists_and_reloads() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let user_path = std::env::temp_dir().join(format!(
        "coxhup-user-memory-integration-{}.tsv",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&user_path);

    let decoder = Decoder::load_with_index(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
        Some(&user_path),
        coxhup::DecoderConfig::default(),
    )
    .expect("load decoder with user path");
    decoder.learn_commit(&LearningRecord {
        input: "ufpli".to_string(),
        text: "神里".to_string(),
        selections: vec![
            LearningSelection {
                text: "神".to_string(),
                segments: vec!["神".to_string()],
                consumed: 3,
                predicted: None,
                rank: None,
                base: Some("uf".to_string()),
            },
            LearningSelection {
                text: "里".to_string(),
                segments: vec!["里".to_string()],
                consumed: 2,
                predicted: None,
                rank: None,
                base: Some("li".to_string()),
            },
        ],
    });
    drop(decoder);
    assert!(user_path.exists());

    let reloaded = Decoder::load_with_index(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
        Some(&user_path),
        coxhup::DecoderConfig::default(),
    )
    .expect("reload decoder with user path");
    assert!(reloaded.user_memory().has_word("神里", "ufli"));
    assert!(reloaded.candidates("ufli").iter().any(|c| c.text == "神里"));
    let _ = std::fs::remove_file(user_path);
}

#[test]
fn user_high_frequency_boost_promotes_selected_word() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decoder = Decoder::load(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
    )
    .expect("load real decoder data");

    let before = decoder.candidates("qrli");
    let before_rank = before
        .iter()
        .position(|candidate| candidate.text == "权力")
        .expect("权力 before learning");
    let record = LearningRecord {
        input: "qrli".to_string(),
        text: "权力".to_string(),
        selections: vec![LearningSelection {
            text: "权力".to_string(),
            segments: vec!["权力".to_string()],
            consumed: 4,
            predicted: None,
            rank: Some(0),
            base: Some("qrli".to_string()),
        }],
    };
    for _ in 0..4 {
        decoder.learn_commit(&record);
    }
    let after = decoder.candidates("qrli");
    let after_rank = after
        .iter()
        .position(|candidate| candidate.text == "权力")
        .expect("权力 after learning");
    assert!(
        after_rank < before_rank,
        "高频选择应提升排序: {before_rank} -> {after_rank}"
    );
}

#[test]
fn user_memory_records_selected_multiword() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut config = DecoderConfig::default();
    // 这个测试只覆盖多词 DP/用户记忆，不依赖 LM。
    config.allow_multiword_without_lm = true;
    let decoder = Decoder::load_with_config(
        &root.join("data/base_table.tsv"),
        &root.join("data/char_freq.tsv"),
        &root.join("data/word_lexicon.tsv"),
        config,
    )
    .expect("load real decoder data");

    let before = decoder.candidates("birubiru");
    assert!(
        before.iter().any(|c| c.text == "必入必入"),
        "测试配置应允许显示多词候选: {before:?}"
    );
    let record = LearningRecord {
        input: "birubiru".to_string(),
        text: "必入必入".to_string(),
        selections: vec![LearningSelection {
            text: "必入必入".to_string(),
            segments: vec!["必入".to_string(), "必入".to_string()],
            consumed: 8,
            predicted: None,
            rank: None,
            base: Some("birubiru".to_string()),
        }],
    };
    for _ in 0..20 {
        decoder.learn_commit(&record);
    }
    assert_eq!(decoder.user_memory().count("必入必入"), 20.0);
    assert!(decoder
        .candidates("birubiru")
        .iter()
        .any(|c| c.text == "必入必入"));
}
