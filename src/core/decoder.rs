use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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
    fn query_segmented(&self, s: &str, caret: usize) -> Vec<Candidate> {
        let segments = split_input_segments(s);
        if segments.is_empty() {
            return Vec::new();
        }
        let segment_paths: Vec<Vec<CandidatePath>> = segments
            .iter()
            .map(|segment| self.decode_complete_internal(&s[segment.start..segment.end], false))
            .collect();

        let mut out = Vec::new();
        let mut seen = HashSet::new();

        if segment_paths.iter().all(|paths| !paths.is_empty()) {
            let mut combinations = vec![CandidatePath {
                text: String::new(),
                score: 0.0,
                spans: Vec::new(),
                base: String::new(),
                segments: Vec::new(),
            }];
            for (idx, paths) in segment_paths.iter().enumerate() {
                let offset = segments[idx].start;
                let mut next = Vec::new();
                for left in &combinations {
                    for right in paths {
                        next.push(combine_paths(left, right, offset));
                    }
                }
                next.sort_by(|a, b| {
                    b.score
                        .total_cmp(&a.score)
                        .then_with(|| a.text.cmp(&b.text))
                });
                next.truncate(self.config.max_candidates);
                combinations = next;
            }
            for path in &mut combinations {
                path.score += self.personal_lm_bonus(&path.segments);
            }
            combinations.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.text.cmp(&b.text))
            });
            for path in combinations {
                for candidate in
                    self.candidates_from_paths(std::slice::from_ref(&path), s.len(), None, caret)
                {
                    push_unique(&mut out, &mut seen, candidate);
                }
            }
        }

        // A candidate that ends exactly at the first segment is a partial
        // candidate for the whole composition. Its consumed range includes the
        // delimiters so Rime leaves the next segment ready for selection.
        if segments.len() > 1 {
            let first = segments[0];
            let mut first_paths = segment_paths[0].clone();
            for path in &mut first_paths {
                path.score += self.personal_lm_bonus(&path.segments);
            }
            first_paths.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.text.cmp(&b.text))
            });
            for path in &first_paths {
                let mut mapped = path.clone();
                for span in &mut mapped.spans {
                    span.pinyin_end += first.start;
                    span.char_end += first.start;
                }
                for candidate in self.candidates_from_paths(
                    std::slice::from_ref(&mapped),
                    first.next_start,
                    None,
                    caret,
                ) {
                    push_unique(&mut out, &mut seen, candidate);
                }
            }
        }

        out
    }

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

    fn decode_cached<'a>(
        &self,
        cache: &'a mut HashMap<String, Vec<CandidatePath>>,
        s: &str,
    ) -> &'a [CandidatePath] {
        if !cache.contains_key(s) {
            let paths = self.decode_complete(s);
            cache.insert(s.to_string(), paths);
        }
        cache.get(s).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 当前输入段的部分选择候选：首个 token 只消费输入前缀，剩余输入继续
    /// 由 Rime 作为下一段处理。首词在前，首字在后；整体放在完整/预测候选之后。
    fn partial_selection_candidates(&self, s: &str, caret: usize) -> Vec<Candidate> {
        if s.len() < 3 {
            return Vec::new();
        }

        let mut by_text: HashMap<String, Vec<(TokenOption, bool)>> = HashMap::new();
        for token in self.tokens_at(s, 0) {
            if token.end >= s.len() {
                continue;
            }
            // 同一文本可能有多个 token，例如“安”既可以只消费 an，也可以
            // 消费 anb（把 b 当形码）。先保留能让剩余输入继续成立的变体；
            // 这里不能要求剩余输入已经能组成完整候选：用户可能还在继续输入。
            let suffix_legal = self.has_legal_prefix(&s[token.end..]);
            by_text
                .entry(token.text.clone())
                .or_default()
                .push((token, suffix_legal));
        }

        let mut groups: Vec<PartialTokenGroup> = Vec::new();
        for (text, variants) in by_text {
            let has_complete = variants.iter().any(|(_, complete)| *complete);
            let mut selected: Vec<TokenOption> = if has_complete {
                variants
                    .into_iter()
                    .filter_map(|(token, complete)| if complete { Some(token) } else { None })
                    .collect()
            } else {
                let mut fallback: Vec<TokenOption> =
                    variants.into_iter().map(|(token, _)| token).collect();
                fallback.sort_by(|a, b| {
                    b.end
                        .cmp(&a.end)
                        .then_with(|| b.score.total_cmp(&a.score))
                        .then_with(|| a.text.cmp(&b.text))
                });
                fallback.truncate(1);
                fallback
            };
            // 同一组内消费多的在前；同长度按原分数排序。
            selected.sort_by(|a, b| {
                b.end
                    .cmp(&a.end)
                    .then_with(|| b.score.total_cmp(&a.score))
                    .then_with(|| a.text.cmp(&b.text))
            });
            selected.dedup_by(|a, b| a.end == b.end);
            if selected.is_empty() {
                continue;
            }
            let score = selected
                .iter()
                .map(|token| {
                    // 部分选择的精确性：覆盖的输入越多，剩余越少。
                    let precision = token.end as f64 / s.len() as f64;
                    token.score
                        + self.config.partial_precision_weight * precision
                        + self.personal_lm_bonus(&token.segments)
                })
                .fold(f64::NEG_INFINITY, f64::max);
            let char_len = selected[0].char_len;
            groups.push(PartialTokenGroup {
                text,
                char_len,
                score,
                variants: selected,
            });
        }

        let mut chars: Vec<PartialTokenGroup> = Vec::new();
        let mut words: Vec<PartialTokenGroup> = Vec::new();
        for group in groups {
            if group.char_len == 1 {
                chars.push(group);
            } else {
                words.push(group);
            }
        }
        let sort_groups = |a: &PartialTokenGroup, b: &PartialTokenGroup| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        };
        chars.sort_by(sort_groups);
        words.sort_by(sort_groups);
        words.truncate(self.config.max_partial_words);

        let mut out = Vec::new();
        // 首词候选数量受限，放在首字候选之前；首字候选不限数量，放在最后兜底。
        for group in words.into_iter().chain(chars) {
            let ambiguous = group.variants.len() > 1;
            for token in group.variants {
                let marker = if ambiguous {
                    let shape = token_shape_marker(s, &token);
                    if shape.is_empty() {
                        String::new()
                    } else {
                        format!("-{shape}")
                    }
                } else {
                    String::new()
                };
                let path = CandidatePath {
                    text: token.text,
                    score: token.score,
                    spans: token.spans,
                    base: token.base,
                    segments: token.segments,
                };
                if let Some(mut candidate) = self
                    .candidates_from_paths(std::slice::from_ref(&path), token.end, None, caret)
                    .into_iter()
                    .next()
                {
                    if !marker.is_empty() {
                        candidate.hint = Some(match candidate.hint.take() {
                            Some(hint) if !hint.is_empty() => format!("{marker} {hint}"),
                            _ => marker,
                        });
                    }
                    out.push(candidate);
                }
            }
        }
        out
    }

    /// 预测阶段的第一层早期剪枝：只用词表基础码前缀判断哪些第二键
    /// 有可能补成一个真实词的后缀，绝不把“权莉”这类非词组合当成预测候选。
    fn prediction_second_keys(&self, s: &str) -> Vec<u8> {
        let mut seen = [false; 26];
        if s.len() >= 3 {
            for m in 2..=self.max_word_chars() {
                let mut marker_lens = vec![0u8; m - 1];
                self.collect_prediction_keys(s, m, 0, &mut marker_lens, &mut seen);
            }
        }
        seen.iter()
            .enumerate()
            .filter_map(|(i, &hit)| if hit { Some(b'a' + i as u8) } else { None })
            .collect()
    }

    fn collect_prediction_keys(
        &self,
        s: &str,
        m: usize,
        idx: usize,
        marker_lens: &mut Vec<u8>,
        seen: &mut [bool; 26],
    ) {
        let l = s.len();
        if idx == m - 1 {
            let sum_prev: usize = marker_lens.iter().map(|&p| p as usize).sum();
            let suffix_len = 2 * m - 1 + sum_prev;
            if suffix_len > l {
                return;
            }
            let suffix_start = l - suffix_len;
            let bytes = s.as_bytes();
            let mut prefix = String::with_capacity(2 * m - 1);
            let mut marker_starts = Vec::with_capacity(m - 1);
            let mut offset = suffix_start;
            for &p in marker_lens.iter() {
                if offset + 2 > l {
                    return;
                }
                prefix.push_str(&s[offset..offset + 2]);
                marker_starts.push(offset + 2);
                offset += 2 + p as usize;
            }
            if offset >= l {
                return;
            }
            prefix.push(bytes[offset] as char);

            let mut bases: Vec<String> = self
                .lexicon
                .bases_with_prefix_and_length(&prefix, 2 * m)
                .into_iter()
                .map(str::to_string)
                .collect();
            {
                let user = self.user.borrow();
                for word in user.all_words() {
                    if word.base.starts_with(&prefix) && word.base.len() == 2 * m {
                        bases.push(word.base.clone());
                    }
                }
            }
            bases.sort();
            bases.dedup();
            for base in bases {
                if base.len() != 2 * m {
                    continue;
                }
                for (word_text, _weight, _is_user_word) in self.word_choices_for_base(&base) {
                    if word_text.chars().count() != m {
                        continue;
                    }
                    let mut valid = true;
                    for (i, &p) in marker_lens.iter().enumerate() {
                        if p == 0 {
                            continue;
                        }
                        let Some(ch) = word_text.chars().nth(i) else {
                            valid = false;
                            break;
                        };
                        let Some(info) = self.chars.get(ch) else {
                            valid = false;
                            break;
                        };
                        let start = marker_starts[i];
                        if start + p as usize > l
                            || !info
                                .shape
                                .as_bytes()
                                .starts_with(&bytes[start..start + p as usize])
                        {
                            valid = false;
                            break;
                        }
                    }
                    if valid {
                        let key = base.as_bytes()[2 * m - 1];
                        if key.is_ascii_lowercase() {
                            seen[(key - b'a') as usize] = true;
                        }
                    }
                }
            }
            return;
        }

        for p in 0u8..=2 {
            let min_suffix = 2 * m - 1
                + marker_lens[..idx]
                    .iter()
                    .map(|&v| v as usize)
                    .sum::<usize>()
                + p as usize;
            if min_suffix > l {
                continue;
            }
            marker_lens[idx] = p;
            self.collect_prediction_keys(s, m, idx + 1, marker_lens, seen);
        }
    }

    /// 孤立半音节单字预测：只剩一个音码首键时，直接预测所有以该键开头的常用字。
    /// 这是上下文无关的（前面已经选择了什么都不影响），预测结果与单独输入这个键
    /// 完全一致，顺序按字频（常用字优先）。
    fn half_syllable_single_char_predictions(&self, s: &str) -> Vec<PredictionPath> {
        let Some(&first) = s.as_bytes().first() else {
            return Vec::new();
        };
        if !first.is_ascii_lowercase() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for info in self.chars.chars() {
            let Some(code) = info.readings.iter().find(|code| {
                code.len() == 2
                    && code.as_bytes()[0] == first
                    && code.as_bytes()[1].is_ascii_lowercase()
            }) else {
                continue;
            };
            let key = (code.as_bytes()[1] as char).to_string();
            let text = info.ch.to_string();
            let segment = text.clone();
            let score = self.char_score(info)
                + self.personal_lm_bonus(std::slice::from_ref(&segment))
                - self.config.prediction_untyped_penalty;
            out.push(PredictionPath {
                text: text.clone(),
                key,
                path: CandidatePath {
                    text,
                    score,
                    spans: vec![HintSpan {
                        pinyin_end: s.len(),
                        char_end: s.len(),
                        ch: info.ch,
                    }],
                    base: code.clone(),
                    segments: vec![segment],
                },
            });
        }
        out.sort_by(|a, b| {
            b.path
                .score
                .total_cmp(&a.path.score)
                .then_with(|| a.text.cmp(&b.text))
                .then_with(|| a.key.cmp(&b.key))
        });
        out.truncate(self.config.max_candidates);
        out
    }

    /// 末尾半音词预测：把最后一键当成下一字的音码首键，先由词表前缀筛出可能的
    /// 第二键，再补一码复用完整解码。候选必须至少两个字；单独一个首键不进入这里，
    /// 而走上面的 `half_syllable_single_char_predictions`。
    fn half_syllable_word_predictions(
        &self,
        s: &str,
        cache: &mut HashMap<String, Vec<CandidatePath>>,
    ) -> Vec<PredictionPath> {
        let mut best: HashMap<String, PredictionPath> = HashMap::new();
        for second in self.prediction_second_keys(s) {
            let mut completed = String::with_capacity(s.len() + 1);
            completed.push_str(s);
            completed.push(second as char);
            let paths = self.decode_cached(cache, &completed);
            for path in paths {
                if path.text.chars().count() < 2 {
                    continue;
                }
                // 预测只做单词补全，不预测多词句子。
                if path.segments.len() > 1 {
                    continue;
                }
                let score = path.score - self.config.prediction_untyped_penalty;
                let replace = best
                    .get(&path.text)
                    .map_or(true, |old| score > old.path.score);
                if replace {
                    let mut scored_path = path.clone();
                    scored_path.score = score;
                    best.insert(
                        path.text.clone(),
                        PredictionPath {
                            text: path.text.clone(),
                            key: (second as char).to_string(),
                            path: scored_path,
                        },
                    );
                }
            }
        }
        let mut out: Vec<PredictionPath> = best.into_values().collect();
        out.sort_by(|a, b| {
            b.path
                .score
                .total_cmp(&a.path.score)
                .then_with(|| a.text.cmp(&b.text))
                .then_with(|| a.key.cmp(&b.key))
        });
        out
    }

    fn candidates_from_paths(
        &self,
        paths: &[CandidatePath],
        consumed: usize,
        predicted: Option<&str>,
        caret: usize,
    ) -> Vec<Candidate> {
        // 提示只在候选拼写中“光标前的最后一个字”正好可以继续补形码时给出：
        // 提示键会插在光标处，必须仍是该字当前形码前缀的下一个键。
        paths
            .iter()
            .map(|path| Candidate {
                text: path.text.clone(),
                hint: predicted
                    .map(str::to_string)
                    .or_else(|| self.hint_for_path_at(path, caret)),
                consumed,
                predicted: predicted.map(str::to_string),
                segments: path.segments.clone(),
                base: Some(path.base.clone()),
            })
            .collect()
    }

    fn candidates_from_predictions(
        &self,
        predictions: &[PredictionPath],
        consumed: usize,
        caret: usize,
    ) -> Vec<Candidate> {
        predictions
            .iter()
            .map(|prediction| Candidate {
                text: prediction.text.clone(),
                hint: if caret == consumed {
                    Some(prediction.key.clone())
                } else {
                    None
                },
                consumed,
                predicted: Some(prediction.key.clone()),
                segments: prediction.path.segments.clone(),
                base: Some(prediction.path.base.clone()),
            })
            .collect()
    }

    /// 在候选已经输入的字中查找光标前最后一个字：
    /// - 光标落在该字的 `[双拼结束, 形码结束]` 区间内，且该字还有下一个形码键，
    ///   就提示它（即使候选后面还有别的字已经输入）；
    /// - 光标在双拼中间、已超过候选消费范围、或形码已完整，则没有提示。
    fn hint_for_path_at(&self, path: &CandidatePath, caret: usize) -> Option<String> {
        for span in &path.spans {
            if caret >= span.pinyin_end && caret <= span.char_end {
                let offset = caret - span.pinyin_end;
                let info = self.chars.get(span.ch)?;
                return info
                    .shape
                    .get(offset..)?
                    .chars()
                    .next()
                    .map(|ch| ch.to_string());
            }
        }
        None
    }

    fn char_score(&self, info: &CharInfo) -> f64 {
        info.freq.ln() - self.char_log_total
    }

    fn word_score(&self, weight: f64) -> f64 {
        weight.ln() - self.word_log_total
    }

    /// Score the transitions of a multiword path. The first word has no
    /// preceding context and is intentionally skipped; the LM layer is about
    /// whether adjacent words collocate.
    fn lm_sequence_score(&self, segments: &[String]) -> Option<f64> {
        let lm = self.lm.as_ref()?;
        if segments.len() < 2 {
            return None;
        }
        let mut context = String::new();
        let mut total = 0.0;
        for (i, segment) in segments.iter().enumerate() {
            if i > 0 {
                // Use collocation score only. The rear score is a unigram-like
                // tail bonus and would let nonsense pairs such as 仪器+努力 pass
                // the sentence threshold.
                total += lm.query(&context, segment, false);
            }
            context.push_str(segment);
        }
        Some(total)
    }

    /// 多词候选只由 LM 质量门槛控制。没有 LM 时不展示多词候选，
    /// 由打开会话/初始化时的警告提示用户。
    fn multiword_is_hidden(&self, segments: &[String]) -> bool {
        if segments.len() <= 1 {
            return false;
        }
        match self.lm_sequence_score(segments) {
            Some(score) => score < self.config.sentence_lm_threshold,
            None => !self.config.allow_multiword_without_lm,
        }
    }

    fn marker_prior(&self, p: u8, is_last: bool) -> f64 {
        if p == 0 {
            return 0.0;
        }
        self.config.scoring.marker_len[p as usize]
            + if is_last {
                0.0
            } else {
                self.config.scoring.marker_not_last
            }
    }

    fn max_word_chars(&self) -> usize {
        self.config
            .max_chars
            .min(self.lexicon.max_word_len())
            .max(1)
    }

    /// 输入越长，每个 DP 状态保留的路径越少（部分自适应 beam）。
    fn effective_k(&self, input_len: usize) -> usize {
        if input_len <= self.config.long_input_threshold {
            self.config.k_per_state
        } else if input_len <= self.config.long_input_threshold * 2 {
            (self.config.k_per_state / 2).max(self.config.long_input_k)
        } else {
            self.config.long_input_k.min(self.config.k_per_state)
        }
    }

    fn has_token_base_prefix(&self, prefix: &str, total_len: usize) -> bool {
        if self
            .lexicon
            .has_base_of_length_with_prefix(prefix, total_len)
        {
            return true;
        }
        let user = self.user.borrow();
        let found = user
            .all_words()
            .any(|word| word.base.len() == total_len && word.base.starts_with(prefix));
        found
    }

    fn personal_lm_bonus(&self, segments: &[String]) -> f64 {
        if !self.config.personal_lm_enabled {
            return 0.0;
        }
        let lm = self.personal_lm.borrow();
        self.config.personal_lm_weight
            * lm.score(
                segments,
                self.config.personal_lm_min_pair_count,
                self.config.personal_lm_cap,
            )
    }

    fn user_boost(&self, text: &str) -> f64 {
        let user = self.user.borrow();
        let count = user.count(text);
        let mut weight = self.config.user_boost;
        if self.config.user_high_frequency_threshold > 0.0
            && count >= self.config.user_high_frequency_threshold
        {
            weight += self.config.user_high_frequency_boost;
        }
        user.boost(text) * weight
    }

    fn dynamic_char_score(&self, info: &CharInfo) -> f64 {
        self.char_score(info) + self.user_boost(&info.ch.to_string())
    }

    fn word_choices_for_base(&self, base: &str) -> Vec<(String, f64, bool)> {
        let mut choices = Vec::new();
        let words = self.lexicon.words_for_base(base);
        let take = words.len().min(self.config.max_words_per_base);
        for word in &words[..take] {
            choices.push((word.text.to_string(), word.weight, false));
        }
        let user = self.user.borrow();
        for word in user
            .words_for_base(base)
            .into_iter()
            .take(self.config.max_words_per_base)
        {
            choices.push((word.text.clone(), word.weight, true));
        }
        choices
    }

    fn tokens_at(&self, s: &str, pos: usize) -> Vec<TokenOption> {
        let bytes = s.as_bytes();
        let l = bytes.len();
        let mut out = Vec::new();

        // 单字 token：2 键双拼 + p 键形码。单字只能单独成为候选，
        // 所以只有根位置（pos == 0）才需要生成。
        if pos == 0 && pos + 2 <= l {
            let base = &s[pos..pos + 2];
            for p in 0u8..=2 {
                let end = pos + 2 + p as usize;
                if end > l {
                    break;
                }
                let marker = &bytes[pos + 2..end];
                for &idx in self.chars.by_code(base) {
                    let info = self.chars.char_at(idx);
                    if p > 0 && !info.shape.as_bytes().starts_with(marker) {
                        continue;
                    }
                    out.push(TokenOption {
                        end,
                        text: info.ch.to_string(),
                        char_len: 1,
                        score: self.dynamic_char_score(info) + self.marker_prior(p, true),
                        spans: vec![HintSpan {
                            pinyin_end: pos + 2,
                            char_end: end,
                            ch: info.ch,
                        }],
                        base: base.to_string(),
                        segments: vec![info.ch.to_string()],
                    });
                }
            }
        }

        // 词 token：m 字词，每个字 2 键，且每个字都可独立带 0/1/2 键形码。
        // 枚举每个字的形码长度组合（m<=4 时最多 3^4=81 种），从输入串中
        // 取出各字的双拼拼回基础码，再按每个字的形码前缀校验词条。
        for m in 2..=self.max_word_chars() {
            let mut marker_lens = vec![0u8; m];
            self.push_word_tokens_for_patterns(s, pos, m, 0, &mut marker_lens, &mut out);
        }
        out
    }

    fn push_word_tokens_for_patterns(
        &self,
        s: &str,
        pos: usize,
        m: usize,
        idx: usize,
        marker_lens: &mut Vec<u8>,
        out: &mut Vec<TokenOption>,
    ) {
        // 已经确定前 idx 个字的形码长度后，基础码前缀也就确定了；
        // 词表中不存在任何长度 2m 的基础码时，提前终止这一组形码分割。
        if idx > 0 {
            let bytes = s.as_bytes();
            let mut prefix = String::with_capacity(2 * idx);
            let mut offset = pos;
            for j in 0..idx {
                let p = marker_lens[j] as usize;
                if offset + 2 > bytes.len() {
                    return;
                }
                prefix.push_str(&s[offset..offset + 2]);
                offset += 2 + p;
            }
            if !self.has_token_base_prefix(&prefix, 2 * m) {
                return;
            }
        }

        if idx == m {
            let bytes = s.as_bytes();
            let mut span = 0usize;
            for &p in marker_lens.iter() {
                span += 2 + p as usize;
            }
            if pos + span > bytes.len() {
                return;
            }

            let mut base = String::with_capacity(2 * m);
            let mut marker_starts = Vec::with_capacity(m);
            let mut offset = pos;
            for &p in marker_lens.iter() {
                base.push_str(&s[offset..offset + 2]);
                let marker_start = offset + 2;
                marker_starts.push(marker_start);
                offset = marker_start + p as usize;
            }

            for (word_text, weight, is_user_word) in self.word_choices_for_base(&base) {
                if word_text.chars().count() != m {
                    continue;
                }
                let mut valid = true;
                let mut spans = Vec::with_capacity(m);
                for (i, &p) in marker_lens.iter().enumerate() {
                    let Some(ch) = word_text.chars().nth(i) else {
                        valid = false;
                        break;
                    };
                    let Some(info) = self.chars.get(ch) else {
                        valid = false;
                        break;
                    };
                    let marker_start = marker_starts[i];
                    if p > 0
                        && !info
                            .shape
                            .as_bytes()
                            .starts_with(&bytes[marker_start..marker_start + p as usize])
                    {
                        valid = false;
                        break;
                    }
                    spans.push(HintSpan {
                        pinyin_end: marker_start,
                        char_end: marker_start + p as usize,
                        ch,
                    });
                }
                if !valid {
                    continue;
                }
                let mut score = self.word_score(weight) + self.user_boost(&word_text);
                if is_user_word {
                    score += self.config.user_word_boost;
                }
                for (i, &p) in marker_lens.iter().enumerate() {
                    score += self.marker_prior(p, i + 1 == m);
                }
                out.push(TokenOption {
                    end: pos + span,
                    text: word_text.clone(),
                    char_len: m,
                    score,
                    spans,
                    base: base.clone(),
                    segments: vec![word_text],
                });
            }
            return;
        }

        for p in 0u8..=2 {
            // 已经不可能塞进剩余输入时提前剪掉。
            let min_span: usize = marker_lens[..idx]
                .iter()
                .map(|&v| v as usize + 2)
                .sum::<usize>()
                + 2 * (m - idx)
                + p as usize;
            if pos + min_span > s.len() {
                continue;
            }
            marker_lens[idx] = p;
            self.push_word_tokens_for_patterns(s, pos, m, idx + 1, marker_lens, out);
        }
    }

    fn prune(vec: &mut Vec<PartialPath>, k: usize) {
        if vec.is_empty() {
            return;
        }
        vec.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<PartialPath> = Vec::with_capacity(vec.len().min(k));
        for path in vec.drain(..) {
            if seen.insert(path.text.clone()) {
                out.push(path);
                if out.len() >= k {
                    break;
                }
            }
        }
        *vec = out;
    }

    fn has_complete_decode(&self, s: &str) -> bool {
        !s.is_empty() && !self.decode_complete(s).is_empty()
    }

    /// Whether `s` is a legal input prefix, not necessarily a complete word.
    /// For example `yaniua` is not complete, but it can be parsed as `亚妮` plus
    /// the still-incomplete prefix `ua`, so partial selection must keep variants
    /// that leave it as the remaining input.
    fn has_legal_prefix(&self, s: &str) -> bool {
        if s.is_empty() {
            return false;
        }
        if self.has_complete_decode(s) {
            return true;
        }
        self.tokens_at(s, 0).iter().any(|token| token.end < s.len())
    }

    fn decode_complete(&self, s: &str) -> Vec<CandidatePath> {
        self.decode_complete_internal(s, true)
    }

    fn decode_complete_internal(&self, s: &str, apply_personal: bool) -> Vec<CandidatePath> {
        let l = s.len();
        let max_chars = self.config.max_chars;
        let beam_k = self.effective_k(l);
        let mut dp: Vec<Vec<Vec<PartialPath>>> = (0..=l)
            .map(|_| (0..=max_chars).map(|_| Vec::new()).collect())
            .collect();
        dp[0][0].push(PartialPath {
            score: 0.0,
            text: String::new(),
            spans: Vec::new(),
            base: String::new(),
            segments: Vec::new(),
        });

        for pos in 0..l {
            for c in 0..=max_chars {
                Self::prune(&mut dp[pos][c], beam_k);
            }
            // 没有任何可继续扩展的状态时，直接跳过该输入位置的 token 生成：
            // 不可能从这里继续的分割不进入后续 DP。
            let extendable = (pos == 0 && !dp[pos][0].is_empty())
                || (2..=max_chars).any(|c| !dp[pos][c].is_empty());
            if !extendable {
                continue;
            }
            let tokens = self.tokens_at(s, pos);
            if tokens.is_empty() {
                continue;
            }
            for c in 0..=max_chars {
                if dp[pos][c].is_empty() {
                    continue;
                }
                let from_root = pos == 0 && c == 0;
                let current = dp[pos][c].clone();
                for tok in &tokens {
                    if c + tok.char_len > max_chars {
                        continue;
                    }
                    let allowed = if tok.char_len == 1 {
                        // 单字 token 只允许单独成为候选。
                        from_root
                    } else {
                        // 词 token 可以从开头开始，也可以在已经由词组成的前缀后继续。
                        from_root || c >= 2
                    };
                    if !allowed {
                        continue;
                    }
                    let dest_chars = c + tok.char_len;
                    let dest = &mut dp[tok.end][dest_chars];
                    for path in &current {
                        let mut text = String::with_capacity(path.text.len() + tok.text.len());
                        text.push_str(&path.text);
                        text.push_str(&tok.text);
                        let mut spans = path.spans.clone();
                        spans.extend_from_slice(&tok.spans);
                        let mut base = String::with_capacity(path.base.len() + tok.base.len());
                        base.push_str(&path.base);
                        base.push_str(&tok.base);
                        let mut segments = path.segments.clone();
                        segments.extend(tok.segments.iter().cloned());
                        let boundary_penalty = if path.segments.is_empty() {
                            0.0
                        } else {
                            self.config.scoring.segmentation_penalty
                        };
                        dest.push(PartialPath {
                            score: path.score + tok.score + boundary_penalty,
                            text,
                            spans,
                            base,
                            segments,
                        });
                    }
                }
            }
        }

        for c in 1..=max_chars {
            Self::prune(&mut dp[l][c], beam_k);
        }

        let mut all: Vec<PartialPath> = Vec::new();
        for c in 1..=max_chars {
            all.extend(dp[l][c].iter().cloned());
        }
        // 用户反复选择的完整组合（例如某个高频 2+2）在候选层额外加权，
        // 必须在最终排序之前应用。
        for path in &mut all {
            if path.segments.len() > 1 {
                if let Some(lm_score) = self.lm_sequence_score(&path.segments) {
                    path.score += self.config.lm_weight * lm_score;
                }
                path.score += self.user_boost(&path.text);
            }
            if apply_personal {
                path.score += self.personal_lm_bonus(&path.segments);
            }
        }
        all.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });

        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<CandidatePath> = Vec::new();
        let mut multiword_count = 0usize;
        // 多词组合不再做固定句子判定；有 LM 时按 LM 分数排序，
        // 没有 LM 时按基础分数排序，数量由 max_multiword_candidates 控制。
        for path in all {
            if !seen.insert(path.text.clone()) {
                continue;
            }
            if path.spans.is_empty() {
                continue;
            }
            if path.segments.len() > 1 {
                if self.multiword_is_hidden(&path.segments) {
                    continue;
                }
                if multiword_count >= self.config.max_multiword_candidates {
                    continue;
                }
                multiword_count += 1;
            }
            out.push(CandidatePath {
                text: path.text,
                score: path.score,
                spans: path.spans,
                base: path.base,
                segments: path.segments,
            });
            if out.len() >= self.config.max_candidates {
                break;
            }
        }
        out
    }

    /// Delete a candidate's learned memory: user words from both libraries and
    /// its selection count. Returns whether anything changed.
    pub fn forget_candidate(&self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let changed = {
            let mut user = self.user.borrow_mut();
            let removed_word = user.remove_word(text);
            let removed_count = user.remove_count(text);
            removed_word || removed_count
        };
        if changed {
            if let Some(path) = &self.user_path {
                let user = self.user.borrow();
                if let Err(e) = user.save(path) {
                    eprintln!("保存用户记忆失败: {e}");
                }
            }
            if self.config.personal_lm_enabled {
                self.personal_lm.borrow_mut().forget(text);
                if let Some(path) = &self.personal_lm_path {
                    if let Err(e) = self.personal_lm.borrow().save(path) {
                        eprintln!("保存个人语言模型失败: {e}");
                    }
                }
            }
        }
        changed
    }

    /// Apply negative feedback for candidates skipped before a selection.
    pub fn learn_rejection(&self, texts: &[String]) {
        if texts.is_empty() {
            return;
        }
        let mut user = self.user.borrow_mut();
        for text in texts {
            user.penalize(text, self.config.negative_feedback_weight);
        }
        if let Some(path) = &self.user_path {
            if let Err(e) = user.save(path) {
                eprintln!("保存用户记忆失败: {e}");
            }
        }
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
        let mut user = self.user.borrow_mut();
        for step in &record.selections {
            // 第一版反馈：越靠前的候选（排名越小）贡献越大；翻页/跳过暂未参与。
            let mut weight = match step.rank {
                Some(0) => 1.0,
                Some(rank) if rank < 10 => 0.8,
                Some(_) => 0.5,
                None => 1.0,
            };
            if step.predicted.is_some() {
                weight *= self.config.prediction_user_weight;
            }
            user.bump_weighted(&step.text, weight);
            // 单步选中临时用户词也算一次考察；不因此新建用户词。
            user.observe_user_word(
                &step.text,
                step.base.as_deref(),
                self.config.user_word_promotion_threshold,
                self.config.sentence_word_promotion_threshold,
            );
        }
        // 多步组合，或手动分词后一次选中的多段完整候选，都作为一个整体
        // 记录完整文本；单步普通候选不重复加一。手动完整候选的 step.text
        // 已经等于 record.text，因此只对真正的多步链额外累加一次。
        let manual_composite = record.selections.len() == 1
            && record
                .selections
                .first()
                .is_some_and(|step| step.segments.len() > 1);
        let composite = record.selections.len() > 1 || manual_composite;
        if record.selections.len() > 1 {
            user.bump(&record.text);
        }

        // 多步/手动多段组出来的词没有直接命中基础词表时，保存为用户自组词；
        // 它使用各步实际消费的基础码（去掉形码）拼接。
        if composite {
            let mut base = String::new();
            let mut all_have_base = true;
            for step in &record.selections {
                match &step.base {
                    Some(part) => base.push_str(part),
                    None => {
                        all_have_base = false;
                        break;
                    }
                }
            }
            if all_have_base
                && !base.is_empty()
                && !self
                    .lexicon
                    .words_for_base(&base)
                    .iter()
                    .any(|word| word.text == record.text)
            {
                // 多步组出的较长组合、或某一步本身已是多词，先视为疑似句子：
                // 先进入临时库，且晋升半永久库需要更多次考察。
                let suspected_sentence = record.text.chars().count() > 2
                    || record.selections.iter().any(|step| step.segments.len() > 1);
                user.record_user_word(
                    &record.text,
                    &base,
                    suspected_sentence,
                    self.config.user_word_promotion_threshold,
                    self.config.sentence_word_promotion_threshold,
                );
            }
        }

        if let Some(path) = &self.user_path {
            if let Err(e) = user.save(path) {
                eprintln!("保存用户记忆失败: {e}");
            }
        }

        if self.config.personal_lm_enabled {
            let mut words = Vec::new();
            for step in &record.selections {
                words.extend(
                    step.segments
                        .iter()
                        .filter(|word| !word.is_empty())
                        .cloned(),
                );
            }
            if words.is_empty() && !record.text.is_empty() {
                words.push(record.text.clone());
            }
            if !words.is_empty() {
                self.personal_lm.borrow_mut().observe(
                    &words,
                    now_seconds(),
                    self.config.personal_lm_half_life_days,
                    self.config.personal_lm_context_len,
                );
                if let Some(path) = &self.personal_lm_path {
                    let personal = self.personal_lm.borrow();
                    if let Err(e) = personal.save(path) {
                        eprintln!("保存个人语言模型失败: {e}");
                    }
                }
            }
        }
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
