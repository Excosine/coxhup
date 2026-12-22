use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::core::{Backend, Candidate, CharInfo, CharTable, Lexicon, TableError};

/// 打分的额外先验。词/字的基础分使用归一化后的 log 概率：
/// 词：ln(weight / 词频总和)，字：ln(字频 / 字频总和)。
#[derive(Debug, Clone, Copy)]
pub struct ScoringWeights {
    /// p = 0,1,2 个形码去重键的先验。
    pub marker_len: [f64; 3],
    /// 去重标记不在最后一个字时的额外惩罚。
    pub marker_not_last: f64,
}

impl Default for ScoringWeights {
    fn default() -> Self {
        Self {
            marker_len: [0.0, 0.0, -0.3],
            marker_not_last: -0.5,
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
    pub scoring: ScoringWeights,
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            max_chars: 4,
            max_input_len: 12,
            max_candidates: 100,
            k_per_state: 128,
            max_words_per_base: 64,
            scoring: ScoringWeights::default(),
        }
    }
}

/// 第二版核心：词/字候选 + 码串分词。
///
/// 输入串 S 的候选是若干词的拼写：
///   - 每个字都是 2 键双拼 + 可选的 0/1/2 键形码前缀，任意字都可以带形码；
///   - 单字 token 候选长度 1；词 token 的词表长度 2–4；
/// 由 DP 在输入串上切分词 token；单字 token 只能单独成为候选，
/// 词句由若干词 token 组成。多字候选的总字数上限为 `max_chars`。
#[derive(Debug, Clone)]
pub struct Decoder {
    chars: CharTable,
    lexicon: Lexicon,
    config: DecoderConfig,
    char_log_total: f64,
    word_log_total: f64,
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
}

#[derive(Debug, Clone)]
struct PartialPath {
    score: f64,
    text: String,
    spans: Vec<HintSpan>,
}

#[derive(Debug, Clone)]
struct CandidatePath {
    text: String,
    score: f64,
    spans: Vec<HintSpan>,
}

#[derive(Debug, Clone)]
struct PredictionPath {
    text: String,
    key: String,
    path: CandidatePath,
}

impl Decoder {
    pub fn load(base_table: &Path, char_freq: &Path, lexicon: &Path) -> Result<Self, TableError> {
        let chars = CharTable::load(base_table, char_freq)?;
        let lexicon = Lexicon::load(lexicon)?;
        Ok(Self::from_parts(chars, lexicon, DecoderConfig::default()))
    }

    pub fn load_with_config(
        base_table: &Path,
        char_freq: &Path,
        lexicon: &Path,
        config: DecoderConfig,
    ) -> Result<Self, TableError> {
        let chars = CharTable::load(base_table, char_freq)?;
        let lexicon = Lexicon::load(lexicon)?;
        Ok(Self::from_parts(chars, lexicon, config))
    }

    pub fn from_parts(chars: CharTable, lexicon: Lexicon, config: DecoderConfig) -> Self {
        let char_log_total = chars.total_freq().ln();
        let word_log_total = lexicon.total_weight().ln();
        Self {
            chars,
            lexicon,
            config,
            char_log_total,
            word_log_total,
        }
    }

    pub fn query(&self, input: &str) -> Vec<Candidate> {
        self.query_at(input, usize::MAX)
    }

    pub fn query_at(&self, input: &str, caret: usize) -> Vec<Candidate> {
        let normalized = input.to_ascii_lowercase();
        if normalized.is_empty()
            || normalized.len() > self.config.max_input_len
            || !normalized.bytes().all(|b| b.is_ascii_lowercase())
        {
            return Vec::new();
        }
        let caret = caret.min(normalized.len());
        self.query_normalized(&normalized, caret)
    }

    fn query_normalized(&self, s: &str, caret: usize) -> Vec<Candidate> {
        let mut cache: HashMap<String, Vec<CandidatePath>> = HashMap::new();
        let full = self.decode_complete(s);
        cache.insert(s.to_string(), full.clone());

        // 整串已经只是单字时，不再塞入更短前缀候选，避免干扰单字选择。
        // 整串是词/短语，或整串没有完整候选时，才附上前缀候选，用于两步组词。
        let add_prefix = full.is_empty() || full.iter().any(|path| path.text.chars().count() >= 2);

        // 预测只在整串没有完整候选时启动：避免和“最后键是形码还是下一字音码”的
        // 完整解析混在一起。
        let predictions = if full.is_empty() {
            self.predictions_for(s, &mut cache)
        } else {
            Vec::new()
        };

        // 后半截已经无法解析的前缀回退只服务于预测状态；普通错码不靠前缀
        // 制造“看似可用”的部分候选。
        let prefix = if add_prefix {
            self.choose_prefix(s, &mut cache, !predictions.is_empty())
        } else {
            None
        };

        let mut out: Vec<Candidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        if !full.is_empty() {
            for candidate in self.candidates_from_paths(&full, s.len(), None, caret) {
                push_unique(&mut out, &mut seen, candidate);
            }
        } else {
            for prediction in predictions {
                let hint = if caret == s.len() {
                    Some(prediction.key.clone())
                } else {
                    None
                };
                let candidate = Candidate {
                    text: prediction.text,
                    hint,
                    consumed: s.len(),
                    predicted: Some(prediction.key),
                };
                push_unique(&mut out, &mut seen, candidate);
            }
        }

        if let Some((len, paths)) = prefix {
            for candidate in self.candidates_from_paths(&paths, len, None, caret) {
                push_unique(&mut out, &mut seen, candidate);
            }
        }

        out.truncate(self.config.max_candidates);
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

    /// 选择用于两步组词的前缀：
    /// - 优先取“最长且剩余输入本身也能完整解析”的前缀；
    /// - 找不到时回退为“最长的有候选的合法前缀”（用于后半截尚未完整的状态）。
    fn choose_prefix(
        &self,
        s: &str,
        cache: &mut HashMap<String, Vec<CandidatePath>>,
        allow_incomplete_suffix: bool,
    ) -> Option<(usize, Vec<CandidatePath>)> {
        if s.len() < 2 {
            return None;
        }
        let mut fallback: Option<usize> = None;
        for len in (1..s.len()).rev() {
            let prefix_s = &s[..len];
            if self.decode_cached(cache, prefix_s).is_empty() {
                continue;
            }
            let suffix_s = &s[len..];
            if !self.decode_cached(cache, suffix_s).is_empty() {
                let paths = self.decode_cached(cache, prefix_s).to_vec();
                return Some((len, paths));
            }
            if fallback.is_none() {
                fallback = Some(len);
            }
        }
        if allow_incomplete_suffix {
            if let Some(len) = fallback {
                let paths = self.decode_cached(cache, &s[..len]).to_vec();
                return Some((len, paths));
            }
        }
        None
    }

    /// 预测阶段的第一层早期剪枝：只用词表基础码前缀判断哪些第二键
    /// 有可能补成一个真实词的后缀，绝不把“权莉”这类非词组合当成预测候选。
    fn prediction_second_keys(&self, s: &str) -> Vec<u8> {
        let mut seen = [false; 26];
        if s.len() >= 3 {
            for m in 2..=self.config.max_chars {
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

            for base in self.lexicon.bases_with_prefix(&prefix) {
                if base.len() != 2 * m {
                    continue;
                }
                let words = self.lexicon.words_for_base(base);
                let take = words.len().min(self.config.max_words_per_base);
                for word in &words[..take] {
                    if word.text.chars().count() != m {
                        continue;
                    }
                    let mut valid = true;
                    for (i, &p) in marker_lens.iter().enumerate() {
                        if p == 0 {
                            continue;
                        }
                        let Some(ch) = word.text.chars().nth(i) else {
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

    /// 补完最后半个音码：先由词表前缀筛出可能的第二键，再补一码复用完整解码。
    /// 只保留至少两个字的结果，避免一进入首键就出现大量单字预测。
    fn predictions_for(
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
                let replace = best
                    .get(&path.text)
                    .map_or(true, |old| path.score > old.path.score);
                if replace {
                    best.insert(
                        path.text.clone(),
                        PredictionPath {
                            text: path.text.clone(),
                            key: (second as char).to_string(),
                            path: path.clone(),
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
                        score: self.char_score(info) + self.marker_prior(p, true),
                        spans: vec![HintSpan {
                            pinyin_end: pos + 2,
                            char_end: end,
                            ch: info.ch,
                        }],
                    });
                }
            }
        }

        // 词 token：m 字词，每个字 2 键，且每个字都可独立带 0/1/2 键形码。
        // 枚举每个字的形码长度组合（m<=4 时最多 3^4=81 种），从输入串中
        // 取出各字的双拼拼回基础码，再按每个字的形码前缀校验词条。
        for m in 2..=self.config.max_chars {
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

            let words = self.lexicon.words_for_base(&base);
            let take = words.len().min(self.config.max_words_per_base);
            for word in &words[..take] {
                if word.text.chars().count() != m {
                    continue;
                }
                let mut valid = true;
                let mut spans = Vec::with_capacity(m);
                for (i, &p) in marker_lens.iter().enumerate() {
                    let Some(ch) = word.text.chars().nth(i) else {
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
                let mut score = self.word_score(word.weight);
                for (i, &p) in marker_lens.iter().enumerate() {
                    score += self.marker_prior(p, i + 1 == m);
                }
                out.push(TokenOption {
                    end: pos + span,
                    text: word.text.clone(),
                    char_len: m,
                    score,
                    spans,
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

    fn decode_complete(&self, s: &str) -> Vec<CandidatePath> {
        let l = s.len();
        let max_chars = self.config.max_chars;
        let mut dp: Vec<Vec<Vec<PartialPath>>> = (0..=l)
            .map(|_| (0..=max_chars).map(|_| Vec::new()).collect())
            .collect();
        dp[0][0].push(PartialPath {
            score: 0.0,
            text: String::new(),
            spans: Vec::new(),
        });

        for pos in 0..l {
            for c in 0..=max_chars {
                Self::prune(&mut dp[pos][c], self.config.k_per_state);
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
                        dest.push(PartialPath {
                            score: path.score + tok.score,
                            text,
                            spans,
                        });
                    }
                }
            }
        }

        for c in 1..=max_chars {
            Self::prune(&mut dp[l][c], self.config.k_per_state);
        }

        let mut all: Vec<PartialPath> = Vec::new();
        for c in 1..=max_chars {
            all.extend(dp[l][c].iter().cloned());
        }
        all.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });

        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<CandidatePath> = Vec::new();
        for path in all {
            if !seen.insert(path.text.clone()) {
                continue;
            }
            if path.spans.is_empty() {
                continue;
            }
            out.push(CandidatePath {
                text: path.text,
                score: path.score,
                spans: path.spans,
            });
            if out.len() >= self.config.max_candidates {
                break;
            }
        }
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
}

fn push_unique(out: &mut Vec<Candidate>, seen: &mut HashSet<String>, candidate: Candidate) {
    if seen.insert(candidate.text.clone()) {
        out.push(candidate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let chars = CharTable::from_tsv(BASE, FREQ).unwrap();
        let lexicon = Lexicon::parse(WORDS).unwrap();
        Decoder::from_parts(chars, lexicon, DecoderConfig::default())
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

        // 但错误标记无法匹配。
        assert!(d.candidates("lmxmm").is_empty());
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
    fn prediction_needs_no_complete_candidate_and_two_characters() {
        let d = decoder();
        // bir 已经是完整的单字候选（俾/佖），不预测“比如”。
        let c = d.candidates("bir");
        assert_eq!(texts(&c), vec!["俾", "佖"]);
        assert!(c.iter().all(|x| x.predicted.is_none()));
        // 首键也不做单字预测。
        assert!(d.candidates("b").is_empty());
    }

    #[test]
    fn full_marker_and_normalization() {
        let d = decoder();
        let c = d.candidates("bibb");
        assert_eq!(texts(&c), vec!["比", "毙"]);
        assert!(c.iter().all(|x| x.hint.is_none()));
        let up = d.candidates("BI");
        assert!(texts(&up).contains(&"比"));
    }

    #[test]
    fn multi_word_segmentation() {
        let d = decoder();
        let c = d.candidates("birubiru");
        assert!(
            texts(&c).contains(&"比如比如"),
            "candidates: {:?}",
            texts(&c)
        );
    }

    #[test]
    fn permissive_on_bad_input() {
        let d = decoder();
        for bad in ["", "bi1", "bi ru", "lmxmm", "zzzz", "b".repeat(13).as_str()] {
            assert!(d.candidates(bad).is_empty(), "input {bad:?}");
        }
    }
}
