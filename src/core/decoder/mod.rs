use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

mod dp;
mod learning;
mod partial;
mod predict;
mod score;
mod segment;
mod tokenize;

use crate::core::personal_lm::{now_seconds, PersonalLm};
use crate::core::{
    Backend, Candidate, CharInfo, CharTable, LearningRecord, Lexicon, OctagramLm, TableError,
    UserMemory,
};

/// 打分的额外先验。词/字的基础分使用归一化后的 log 概率：
/// 词：ln(weight / 词频总和)，字：ln(字频 / 字频总和)。
#[derive(Debug, Clone, Copy)]
pub struct ScoringWeights {
    /// p = 0,1,2 个形码去重键的先验。
    pub marker_len: [f64; 3],
    /// 去重标记不在最后一个字时的额外惩罚。
    pub marker_not_last: f64,
    /// 每增加一个词边界（分词）的得分惩罚；用于抑制 2+2 等组合候选过量。
    pub segmentation_penalty: f64,
}

impl Default for ScoringWeights {
    fn default() -> Self {
        Self {
            marker_len: [0.0, 0.0, -0.3],
            marker_not_last: -0.5,
            segmentation_penalty: -0.8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecoderConfig {
    pub max_chars: usize,
    pub max_input_len: usize,
    pub max_candidates: usize,
    pub k_per_state: usize,
    pub max_words_per_base: usize,
    /// 多词组合（如 2+2）在完整候选中最多保留多少个；单字/单词候选不受此限制。
    pub max_multiword_candidates: usize,
    /// 部分选择中首词候选的数量上限；首字候选不限制，放在最后兜底。
    pub max_partial_words: usize,
    /// 部分选择候选的输入覆盖精确分权重；只影响部分选择排序。
    pub partial_precision_weight: f64,
    /// 是否启用本地个性化上下文语言模型。
    pub personal_lm_enabled: bool,
    /// 上下文残差分的权重；只做小幅修正。
    pub personal_lm_weight: f64,
    /// 上下文保留多少个词。
    pub personal_lm_context_len: usize,
    /// 个人上下文统计的半衰期（天）。
    pub personal_lm_half_life_days: f64,
    /// 一个 bigram 至少出现多少次才参与残差分。
    pub personal_lm_min_pair_count: f64,
    /// 单个候选上下文残差分的上限。
    pub personal_lm_cap: f64,
    /// 预测候选每补出一个未输入键的轻微惩罚。
    pub prediction_untyped_penalty: f64,
    /// 预测候选被选中时的用户计数权重。
    pub prediction_user_weight: f64,
    /// 用户选择计数带来的得分增益系数。
    pub user_boost: f64,
    /// 用户选择计数达到该值后进入高频候选优先。
    pub user_high_frequency_threshold: f64,
    /// 高频候选在原有用户增益之上追加的系数。
    pub user_high_frequency_boost: f64,
    /// 用户自组词的额外初始增益。
    pub user_word_boost: f64,
    /// 输入超过这个键数后开始自适应降低每状态 beam。
    pub long_input_threshold: usize,
    /// 长输入的每状态 beam 上限。
    pub long_input_k: usize,
    /// 多词候选的 LM 最低分；低于此值时作为低质量句子隐藏。
    pub sentence_lm_threshold: f64,
    /// 仅用于测试/调试：允许没有 LM 时保留多词候选。默认关闭。
    pub allow_multiword_without_lm: bool,
    /// LM 得分加入候选总分的权重。
    pub lm_weight: f64,
    /// 被跳过候选每次降低的用户计数。
    pub negative_feedback_weight: f64,
    /// 可选的 octagram `.gram` 词序列模型路径。
    pub language_model: Option<PathBuf>,
    /// 普通用户词从临时库晋升半永久库的考察次数阈值。
    pub user_word_promotion_threshold: f64,
    /// 疑似句子的用户词从临时库晋升半永久库的考察次数阈值（更严格）。
    pub sentence_word_promotion_threshold: f64,
    pub scoring: ScoringWeights,
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            max_chars: 8,
            max_input_len: 32,
            max_candidates: 100,
            k_per_state: 128,
            max_words_per_base: 64,
            max_multiword_candidates: 20,
            max_partial_words: 5,
            partial_precision_weight: 0.1,
            personal_lm_enabled: false,
            personal_lm_weight: 0.1,
            personal_lm_context_len: 2,
            personal_lm_half_life_days: 90.0,
            personal_lm_min_pair_count: 1.0,
            personal_lm_cap: 2.0,
            prediction_untyped_penalty: 0.1,
            prediction_user_weight: 0.5,
            user_boost: 0.6,
            user_high_frequency_threshold: 2.0,
            user_high_frequency_boost: 0.8,
            user_word_boost: 1.0,
            long_input_threshold: 8,
            long_input_k: 32,
            sentence_lm_threshold: -8.0,
            allow_multiword_without_lm: false,
            lm_weight: 1.0,
            negative_feedback_weight: 0.2,
            language_model: None,
            user_word_promotion_threshold: 2.0,
            sentence_word_promotion_threshold: 8.0,
            scoring: ScoringWeights::default(),
        }
    }
}

/// 第二版核心：词/字候选 + 码串分词。
///
/// 输入串 S 的候选是若干词的拼写：
///   - 每个字都是 2 键双拼 + 可选的 0/1/2 键形码前缀，任意字都可以带形码；
///   - 单字 token 候选长度 1；词 token 的词表长度由词表决定（当前支持 2–8）；
/// 由 DP 在输入串上切分词 token；单字 token 只能单独成为候选，
/// 词句由若干词 token 组成。多字候选的总字数上限为 `max_chars`。
#[derive(Debug, Clone)]
pub struct Decoder {
    chars: CharTable,
    lexicon: Lexicon,
    config: DecoderConfig,
    char_log_total: f64,
    word_log_total: f64,
    /// 用户记忆独立于静态词表；`RefCell` 让 `Backend::learn_commit(&self)` 能更新它。
    user: RefCell<UserMemory>,
    user_path: Option<PathBuf>,
    personal_lm: RefCell<PersonalLm>,
    personal_lm_path: Option<PathBuf>,
    lm: Option<OctagramLm>,
}

/// 候选拼写中一个字结束的位置。`pinyin_end..char_end` 是这个字已经输入的
/// 形码前缀区间；光标落在 `pinyin_end..=char_end` 时可以继续补该字的形码。
#[derive(Debug, Clone)]
struct HintSpan {
    pinyin_end: usize,
    char_end: usize,
    ch: char,
}

#[derive(Debug, Clone)]
struct TokenOption {
    end: usize,
    text: String,
    char_len: usize,
    score: f64,
    spans: Vec<HintSpan>,
    base: String,
    segments: Vec<String>,
}

#[derive(Debug, Clone)]
struct PartialTokenGroup {
    text: String,
    char_len: usize,
    score: f64,
    variants: Vec<TokenOption>,
}

fn token_shape_marker(s: &str, token: &TokenOption) -> String {
    let mut marker = String::new();
    for span in &token.spans {
        if span.char_end > span.pinyin_end {
            if let Some(part) = s.get(span.pinyin_end..span.char_end) {
                marker.push_str(part);
            }
        }
    }
    marker
}

#[derive(Debug, Clone)]
struct PartialPath {
    score: f64,
    text: String,
    spans: Vec<HintSpan>,
    base: String,
    segments: Vec<String>,
}

#[derive(Debug, Clone)]
struct CandidatePath {
    text: String,
    score: f64,
    spans: Vec<HintSpan>,
    base: String,
    segments: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct InputSegment {
    start: usize,
    end: usize,
    /// Raw end position after any delimiters following this segment. Selecting a
    /// partial candidate for this segment should consume these delimiters too.
    next_start: usize,
}

fn split_input_segments(s: &str) -> Vec<InputSegment> {
    let bytes = s.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0usize;
    for i in 0..=bytes.len() {
        if i == bytes.len() || bytes[i] == b'\'' {
            if i > start {
                segments.push(InputSegment {
                    start,
                    end: i,
                    next_start: 0,
                });
            }
            start = i + 1;
        }
    }
    for idx in 0..segments.len() {
        segments[idx].next_start = segments
            .get(idx + 1)
            .map(|next| next.start)
            .unwrap_or(bytes.len());
    }
    segments
}

fn personal_lm_sidecar(user_path: &Path) -> PathBuf {
    let stem = user_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("user_memory");
    user_path.with_file_name(format!("{stem}.lm.tsv"))
}

fn combine_paths(
    left: &CandidatePath,
    right: &CandidatePath,
    right_offset: usize,
) -> CandidatePath {
    let mut text = String::with_capacity(left.text.len() + right.text.len());
    text.push_str(&left.text);
    text.push_str(&right.text);
    let mut base = String::with_capacity(left.base.len() + right.base.len());
    base.push_str(&left.base);
    base.push_str(&right.base);
    let mut spans = left.spans.clone();
    spans.extend(right.spans.iter().map(|span| HintSpan {
        pinyin_end: span.pinyin_end + right_offset,
        char_end: span.char_end + right_offset,
        ch: span.ch,
    }));
    let mut segments = left.segments.clone();
    segments.extend(right.segments.iter().cloned());
    CandidatePath {
        text,
        score: left.score + right.score,
        spans,
        base,
        segments,
    }
}

#[derive(Debug, Clone)]
struct PredictionPath {
    text: String,
    key: String,
    path: CandidatePath,
}

impl Decoder {
    pub fn load(base_table: &Path, char_freq: &Path, lexicon: &Path) -> Result<Self, TableError> {
        Self::load_with_index(
            base_table,
            char_freq,
            lexicon,
            None,
            DecoderConfig::default(),
        )
    }

    pub fn load_with_config(
        base_table: &Path,
        char_freq: &Path,
        lexicon: &Path,
        config: DecoderConfig,
    ) -> Result<Self, TableError> {
        Self::load_with_index(base_table, char_freq, lexicon, None, config)
    }

    /// TSV 回退加载入口：用户记忆可选，词表/字表为 TSV。
    pub fn load_with_index(
        base_table: &Path,
        char_freq: &Path,
        lexicon: &Path,
        user_path: Option<&Path>,
        config: DecoderConfig,
    ) -> Result<Self, TableError> {
        let chars = CharTable::load(base_table, char_freq)?;
        let lexicon = Lexicon::load(lexicon)?;
        let user = match user_path {
            Some(path) => UserMemory::load(path)?,
            None => UserMemory::default(),
        };
        Ok(Self::from_parts_with_user(
            chars,
            lexicon,
            config,
            user,
            user_path.map(Path::to_path_buf),
        ))
    }

    /// 发布加载入口：使用紧凑词表 `lexicon.bin`。
    pub fn load_with_compact(
        base_table: &Path,
        char_freq: &Path,
        lexicon_bin: &Path,
        user_path: Option<&Path>,
        config: DecoderConfig,
    ) -> Result<Self, TableError> {
        let chars = CharTable::load(base_table, char_freq)?;
        let lexicon = Lexicon::load_compact(lexicon_bin)?;
        let user = match user_path {
            Some(path) => UserMemory::load(path)?,
            None => UserMemory::default(),
        };
        Ok(Self::from_parts_with_user(
            chars,
            lexicon,
            config,
            user,
            user_path.map(Path::to_path_buf),
        ))
    }

    pub fn from_parts(chars: CharTable, lexicon: Lexicon, config: DecoderConfig) -> Self {
        Self::from_parts_with_user(chars, lexicon, config, UserMemory::default(), None)
    }

    fn from_parts_with_user(
        chars: CharTable,
        lexicon: Lexicon,
        config: DecoderConfig,
        user: UserMemory,
        user_path: Option<PathBuf>,
    ) -> Self {
        let char_log_total = chars.total_freq().ln();
        let word_log_total = lexicon.total_weight().ln();
        let lm = config
            .language_model
            .as_deref()
            .and_then(|path| OctagramLm::load(path).ok());
        let personal_lm_path = user_path.as_deref().map(personal_lm_sidecar);
        let personal_lm = personal_lm_path
            .as_deref()
            .map(|path| PersonalLm::load(path, now_seconds(), config.personal_lm_half_life_days))
            .unwrap_or_default();
        Self {
            chars,
            lexicon,
            config,
            char_log_total,
            word_log_total,
            user: RefCell::new(user),
            user_path,
            personal_lm: RefCell::new(personal_lm),
            personal_lm_path,
            lm,
        }
    }

    pub fn user_memory(&self) -> std::cell::Ref<'_, UserMemory> {
        self.user.borrow()
    }

    pub fn query(&self, input: &str) -> Vec<Candidate> {
        self.query_at(input, usize::MAX)
    }

    pub fn query_at(&self, input: &str, caret: usize) -> Vec<Candidate> {
        let normalized = input.to_ascii_lowercase();
        if normalized.is_empty()
            || normalized.len() > self.config.max_input_len
            || !normalized
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'\'')
        {
            return Vec::new();
        }
        let caret = caret.min(normalized.len());
        if normalized.contains('\'') {
            self.query_segmented(&normalized, caret)
        } else {
            self.query_normalized(&normalized, caret)
        }
    }

    /// Manual segmentation with `'` is a hard DP boundary: tokens may not cross
    /// a segment, but complete candidates can be formed by concatenating the
    /// complete candidates of each segment.

    fn query_normalized(&self, s: &str, caret: usize) -> Vec<Candidate> {
        let mut cache: HashMap<String, Vec<CandidatePath>> = HashMap::new();
        let full = self.decode_complete(s);
        cache.insert(s.to_string(), full.clone());

        // 预测不再只在完整候选为空时启动：最后一个键始终可以尝试当作
        // “下一字半音”，前面的输入 + 这个半音能对上一个词条就给出预测。
        // 单独一个首键走另一套上下文无关的单字预测。
        let predictions = if s.len() == 1 {
            self.half_syllable_single_char_predictions(s)
        } else {
            self.half_syllable_word_predictions(s, &mut cache)
        };
        let partial = self.partial_selection_candidates(s, caret);

        let mut out: Vec<Candidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        if !full.is_empty() {
            for candidate in self.candidates_from_paths(&full, s.len(), None, caret) {
                push_unique(&mut out, &mut seen, candidate);
            }
        }
        for candidate in self.candidates_from_predictions(&predictions, s.len(), caret) {
            push_unique(&mut out, &mut seen, candidate);
        }
        // 部分选择服务于生僻字、专名和句子，放在最后，不抢占常用完整候选。
        // 同一文本允许出现不同消费长度的歧义变体；只按 (text, consumed, hint)
        // 去重，不能用全局文本去重把变体吃掉。
        let mut partial_seen: HashSet<(String, usize, Option<String>)> = HashSet::new();
        for candidate in partial {
            if seen.contains(&candidate.text) {
                continue;
            }
            let key = (
                candidate.text.clone(),
                candidate.consumed,
                candidate.hint.clone(),
            );
            if partial_seen.insert(key) {
                out.push(candidate);
            }
        }

        // 不截断最后的部分选择组：首字候选可以排到后面的页。
        out
    }

}

impl Backend for Decoder {
    fn candidates(&self, input: &str) -> Vec<Candidate> {
        self.query(input)
    }

    fn candidates_at(&self, input: &str, caret: usize) -> Vec<Candidate> {
        self.query_at(input, caret)
    }

    fn learn_commit(&self, record: &LearningRecord) {
        self.learn_commit_record(record);
    }
}

fn push_unique(out: &mut Vec<Candidate>, seen: &mut HashSet<String>, candidate: Candidate) {
    if seen.insert(candidate.text.clone()) {
        out.push(candidate);
    }
}

#[cfg(test)]
mod tests {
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
        let expected = d.user.borrow().boost("比如")
            * (d.config.user_boost + d.config.user_high_frequency_boost);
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
}
