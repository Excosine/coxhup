
use super::*;
use crate::core::LearningSelection;

const BASE: &str = "# 字\t音码\t形码\t分级\n\
比\tbi\tbb\t1\n\
俾\tbi\tru\t2\n\
毙\tbi\tbb\t1\n\
佖\tbi\trb\t2\n\
如\tru\tnk\t1\n\
连\tlm\tzi\t1\n\
绵\tmm\tsj\t1\n\
脸\tlm\toa\t1\n\
面\tmm\taa\t1\n";

const FREQ: &str = "# 字\t频次\n\
比\t1000\n\
俾\t5\n\
毙\t100\n\
佖\t1\n\
如\t500\n\
连\t300\n\
绵\t50\n\
脸\t200\n\
面\t400\n";

const WORDS: &str = "# 词\t音码\t频次\n\
比如\tbi ru\t1000\n\
连绵\tlm mm\t300\n\
脸面\tlm mm\t200\n";

fn decoder() -> Decoder {
    decoder_with_config(DecoderConfig::default())
}

fn decoder_with_config(config: DecoderConfig) -> Decoder {
    let chars = CharTable::from_tsv(BASE, FREQ).unwrap();
    let lexicon = Lexicon::parse(WORDS).unwrap();
    Decoder::from_parts(chars, lexicon, config)
}

/// 测试多词 DP 时允许在无 LM 的夹具上保留多词候选。
fn decoder_allowing_multiword() -> Decoder {
    let mut config = DecoderConfig::default();
    config.allow_multiword_without_lm = true;
    decoder_with_config(config)
}

fn texts(c: &[Candidate]) -> Vec<&str> {
    c.iter().map(|x| x.text.as_str()).collect()
}

fn find<'a>(c: &'a [Candidate], text: &str) -> &'a Candidate {
    c.iter()
        .find(|x| x.text == text)
        .unwrap_or_else(|| panic!("missing candidate {text:?} in {:?}", texts(c)))
}

#[test]
fn partial_selection_puts_words_before_chars() {
    let d = decoder();
    let candidates = d.partial_selection_candidates("birubi", 6);
    let word_index = candidates
        .iter()
        .position(|candidate| candidate.text == "比如")
        .expect("partial word 比如");
    let char_index = candidates
        .iter()
        .position(|candidate| candidate.text == "比")
        .expect("partial char 比");
    assert!(
        word_index < char_index,
        "首词应在首字之前: {:?}",
        texts(&candidates)
    );
}

#[test]
fn single_char_candidates_and_tail_hints() {
    let d = decoder();
    let c = d.candidates("bi");
    assert_eq!(texts(&c), vec!["比", "毙", "俾", "佖"]);
    assert_eq!(c[0].hint.as_deref(), Some("b"));
    assert_eq!(c[2].hint.as_deref(), Some("r"));
}

#[test]
fn middle_marker_and_last_marker_spellings() {
    let d = decoder();
    // 连绵：末字标记 s（lmmms），正常无标记 lmmm。
    let c = d.candidates("lmmm");
    assert_eq!(&texts(&c)[..2], &["连绵", "脸面"]);
    assert_eq!(c[0].consumed, 4);
    assert_eq!(c[0].predicted, None);
    assert_eq!(c[0].hint.as_deref(), Some("s"));
    assert_eq!(c[1].hint.as_deref(), Some("a"));
    // lmmm 也带有两步组词前缀：lm + mm。
    let lian = find(&c, "连");
    assert_eq!(lian.consumed, 2);
    assert_eq!(lian.predicted, None);

    // 中间标记（首字 z）也接受；末字仍可追加形码，提示只跟最后一个字。
    let c = d.candidates("lmzmm");
    assert_eq!(c[0].text, "连绵");
    assert_eq!(c[0].consumed, 5);
    assert_eq!(c[0].hint.as_deref(), Some("s"));

    let c = d.candidates("lmmms");
    assert_eq!(c[0].text, "连绵");
    assert_eq!(c[0].consumed, 5);
    assert_eq!(c[0].hint.as_deref(), Some("j"));

    // 错误标记无法形成完整候选；首字部分选择仍然保留。
    let c = d.candidates("lmxmm");
    assert!(c.iter().all(|candidate| candidate.consumed < "lmxmm".len()));
}

#[test]
fn every_character_can_have_its_own_marker() {
    let d = decoder();
    // 连 lm+zi、绵 mm+sj → 完整拼写 lmzimmsj。
    let c = d.candidates("lmzimmsj");
    let word = find(&c, "连绵");
    assert_eq!(word.consumed, 8);
    assert_eq!(word.predicted, None);
    assert_eq!(word.hint, None);

    // 首字只给 z、末字只给 s：两个字各自都带形码。
    let c = d.candidates("lmzmms");
    let word = find(&c, "连绵");
    assert_eq!(word.consumed, 6);
    assert_eq!(word.hint.as_deref(), Some("j"));
}

#[test]
fn word_versus_single_char_ranking() {
    let d = decoder();
    let c = d.candidates("biru");
    assert_eq!(&texts(&c)[..2], &["比如", "俾"]);
    assert_eq!(c[0].hint.as_deref(), Some("n"));
    assert_eq!(c[0].consumed, 4);
    assert_eq!(c[0].predicted, None);
    let bi = find(&c, "比");
    assert_eq!(bi.consumed, 2);
    assert_eq!(bi.predicted, None);
    assert_eq!(c.iter().filter(|x| x.text == "俾").count(), 1);
    assert_eq!(find(&c, "俾").hint, None);
}

#[test]
fn half_typed_pinyin_prediction() {
    let d = decoder();
    // lmm：第一字连/脸完整，第二字只输入了 m，补 m 得到 lmmm。
    let c = d.candidates("lmm");
    let lianmian = find(&c, "连绵");
    assert_eq!(lianmian.consumed, 3);
    assert_eq!(lianmian.predicted.as_deref(), Some("m"));
    assert_eq!(lianmian.hint.as_deref(), Some("m"));
    let lianmian2 = find(&c, "脸面");
    assert_eq!(lianmian2.consumed, 3);
    assert_eq!(lianmian2.predicted.as_deref(), Some("m"));
    // 同时保留前缀候选。光标在末尾时，前缀候选不能提示（继续输入不会保持它）。
    let lian = find(&c, "连");
    assert_eq!(lian.consumed, 2);
    assert_eq!(lian.predicted, None);
    assert_eq!(lian.hint, None);
    // 光标移到前缀末尾（lmm 的前两键）后，提示才有效。
    let at_prefix = d.candidates_at("lmm", 2);
    assert_eq!(find(&at_prefix, "连").hint.as_deref(), Some("z"));
    // 光标在完整词内部时，提示属于光标前那个字，而不是候选最后一个字。
    let at_inner = d.candidates_at("lmmm", 2);
    assert_eq!(find(&at_inner, "连绵").hint.as_deref(), Some("z"));
    assert_eq!(find(&at_inner, "脸面").hint.as_deref(), Some("o"));
    assert_eq!(find(&at_inner, "连").hint.as_deref(), Some("z"));
}

#[test]
fn predictions_are_added_with_complete_candidates() {
    let d = decoder();
    // bir 有完整单字候选（俾/佖），但最后键 r 也可以视为 ru 的半音，
    // 因此同时预测 比如(u)。
    let c = d.candidates("bir");
    assert_eq!(texts(&c), vec!["俾", "佖", "比如", "比", "毙"]);
    assert!(c[0].predicted.is_none());
    assert!(c[1].predicted.is_none());
    let biru = find(&c, "比如");
    assert_eq!(biru.predicted.as_deref(), Some("u"));
    assert_eq!(biru.hint.as_deref(), Some("u"));
    assert_eq!(biru.consumed, 3);
    // 单独一个首键做半音节预测：按常用字（字频）顺序给出单字。
    let c = d.candidates("b");
    assert_eq!(texts(&c), vec!["比", "毙", "俾", "佖"]);
    assert!(c
        .iter()
        .all(|x| x.predicted.as_deref() == Some("i") && x.hint.as_deref() == Some("i")));
}

#[test]
fn full_marker_and_normalization() {
    let d = decoder();
    let c = d.candidates("bibb");
    assert_eq!(texts(&c), vec!["比", "毙", "俾", "佖"]);
    assert!(c.iter().all(|x| x.hint.is_none()));
    let up = d.candidates("BI");
    assert!(texts(&up).contains(&"比"));
}

#[test]
fn multi_word_segmentation() {
    let d = decoder_allowing_multiword();
    let c = d.candidates("birubiru");
    assert!(
        texts(&c).contains(&"比如比如"),
        "candidates: {:?}",
        texts(&c)
    );
}

#[test]
fn multiword_cap_segments_and_user_word_overlay() {
    let c = decoder_allowing_multiword().candidates("birubiru");
    let combo = find(&c, "比如比如");
    assert_eq!(combo.segments, vec!["比如".to_string(), "比如".to_string()]);
    assert_eq!(combo.base.as_deref(), Some("birubiru"));

    let chars = CharTable::from_tsv(BASE, FREQ).unwrap();
    let lexicon = Lexicon::parse(WORDS).unwrap();
    let mut config = DecoderConfig::default();
    config.max_multiword_candidates = 1;
    config.allow_multiword_without_lm = true;
    let limited = Decoder::from_parts(chars, lexicon, config);
    let c = limited.candidates("lmmmlmmm");
    assert_eq!(
        c.iter()
            .filter(|candidate| candidate.segments.len() > 1)
            .count(),
        1,
        "candidates: {:?}",
        texts(&c)
    );

    let d = decoder();
    let record = LearningRecord {
        input: "lmlm".to_string(),
        text: "连脸".to_string(),
        selections: vec![
            LearningSelection {
                text: "连".to_string(),
                segments: vec!["连".to_string()],
                consumed: 2,
                predicted: None,
                rank: None,
                base: Some("lm".to_string()),
            },
            LearningSelection {
                text: "脸".to_string(),
                segments: vec!["脸".to_string()],
                consumed: 2,
                predicted: None,
                rank: None,
                base: Some("lm".to_string()),
            },
        ],
    };
    d.learn_commit(&record);
    assert!(d.user_memory().has_word("连脸", "lmlm"));
    let c = d.candidates("lmlm");
    assert!(
        c.iter().any(|c| c.text == "连脸"),
        "candidates: {:?}",
        texts(&c)
    );
}

#[test]
fn personal_lm_learns_context_from_commits() {
    let mut config = DecoderConfig::default();
    config.personal_lm_enabled = true;
    let d = decoder_with_config(config);

    let commit = |text: &str| LearningRecord {
        input: "test".to_string(),
        text: text.to_string(),
        selections: vec![LearningSelection {
            text: text.to_string(),
            segments: vec![text.to_string()],
            consumed: 4,
            predicted: None,
            rank: None,
            base: Some("test".to_string()),
        }],
    };
    d.learn_commit(&commit("比如"));
    d.learn_commit(&commit("连绵"));
    d.learn_commit(&commit("比如"));

    // Context is now “比如”, and “比如 -> 连绵” was observed.
    assert!(
        d.personal_lm_bonus(&["连绵".to_string()]) > 0.0,
        "personal LM should score the contextual continuation"
    );
    // No “比如 -> 比如” pair: unigram frequency alone must not create a bonus.
    assert_eq!(d.personal_lm_bonus(&["比如".to_string()]), 0.0);
}

#[test]
fn manual_full_composite_is_learned_as_user_word() {
    let d = decoder();
    let record = LearningRecord {
        input: "lmlm".to_string(),
        text: "连脸".to_string(),
        selections: vec![LearningSelection {
            text: "连脸".to_string(),
            segments: vec!["连".to_string(), "脸".to_string()],
            consumed: 4,
            predicted: None,
            rank: None,
            base: Some("lmlm".to_string()),
        }],
    };
    d.learn_commit(&record);
    assert!(d.user_memory().has_word("连脸", "lmlm"));
    assert!(d.user_memory().count("连脸") > 0.0);
}

#[test]
fn forget_candidate_removes_user_word_and_count() {
    let d = decoder();
    let record = LearningRecord {
        input: "lmlm".to_string(),
        text: "连脸".to_string(),
        selections: vec![
            LearningSelection {
                text: "连".to_string(),
                segments: vec!["连".to_string()],
                consumed: 2,
                predicted: None,
                rank: None,
                base: Some("lm".to_string()),
            },
            LearningSelection {
                text: "脸".to_string(),
                segments: vec!["脸".to_string()],
                consumed: 2,
                predicted: None,
                rank: None,
                base: Some("lm".to_string()),
            },
        ],
    };
    d.learn_commit(&record);
    assert!(d.user_memory().has_word("连脸", "lmlm"));
    assert!(d.user_memory().count("连脸") > 0.0);
    assert!(d.forget_candidate("连脸"));
    assert!(!d.user_memory().has_word("连脸", "lmlm"));
    assert_eq!(d.user_memory().count("连脸"), 0.0);
    assert!(!d.forget_candidate("连脸"));
}

#[test]
fn user_memory_boosts_combination_ranking() {
    let d = decoder_allowing_multiword();
    let before = d.candidates("lmmmlmmm");
    let old_rank = before
        .iter()
        .position(|c| c.text == "脸面脸面")
        .expect("candidate 脸面脸面");
    let record = LearningRecord {
        input: "lmmmlmmm".to_string(),
        text: "脸面脸面".to_string(),
        selections: vec![LearningSelection {
            text: "脸面脸面".to_string(),
            segments: vec!["脸面".to_string(), "脸面".to_string()],
            consumed: 8,
            predicted: None,
            rank: None,
            base: Some("lmmmlmmm".to_string()),
        }],
    };
    for _ in 0..10 {
        d.learn_commit(&record);
    }
    let after = d.candidates("lmmmlmmm");
    let new_rank = after
        .iter()
        .position(|c| c.text == "脸面脸面")
        .expect("candidate 脸面脸面 after learning");
    assert!(
        new_rank < old_rank,
        "用户记忆应提升常用组合排名: {old_rank} -> {new_rank}, before={:?}, after={:?}",
        texts(&before),
        texts(&after)
    );
}

#[test]
fn high_frequency_counts_get_extra_boost() {
    let d = decoder();
    d.user.borrow_mut().bump_weighted("比如", 1.0);
    let one = d.user_boost("比如");
    d.user.borrow_mut().bump_weighted("比如", 1.0);
    let two = d.user_boost("比如");
    let expected =
        d.user.borrow().boost("比如") * (d.config.user_boost + d.config.user_high_frequency_boost);
    assert!(two > one);
    assert!((two - expected).abs() < 1e-9);
}

#[test]
fn prediction_selection_has_lower_memory_weight() {
    let d = decoder();
    let record = LearningRecord {
        input: "bi".to_string(),
        text: "比".to_string(),
        selections: vec![LearningSelection {
            text: "比".to_string(),
            segments: vec!["比".to_string()],
            consumed: 2,
            predicted: Some("i".to_string()),
            rank: Some(0),
            base: Some("bi".to_string()),
        }],
    };
    d.learn_commit(&record);
    assert!((d.user_memory().count("比") - 0.5).abs() < 1e-9);
}

#[test]
fn permissive_on_bad_input() {
    let d = decoder();
    for bad in ["", "bi1", "bi ru", "lmxmm", "zzzz", "b".repeat(13).as_str()] {
        assert!(
            d.candidates(bad)
                .iter()
                .all(|candidate| candidate.consumed < bad.len()),
            "input {bad:?}"
        );
    }
}
