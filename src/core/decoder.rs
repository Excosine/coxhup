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
///   - 单字 token：2 键双拼 + 0/1/2 键形码，候选长度 1；
///   - 词 token（词表长度 2–4）：每个字 2 键双拼，唯一一个特殊字后插入 0/1/2 键形码，
///     位置可在词内任意字。
/// 由 DP 在输入串上切分词 token；单字 token 只能单独成为候选，
/// 词句由若干词 token 组成。多字候选的总字数上限为 `max_chars`。
#[derive(Debug, Clone)]
pub struct Decoder {
    chars: CharTable,
    lexicon: Lexicon,
    config: DecoderConfig,
    char_log_total: f64,
    word_log_total: f64,
    /// `pinyin_second[first][second]` 表示字表里是否存在这个双拼音码。
    /// 预测最后半个音码时只枚举真实存在的第二键，避免无谓的完整解码。
    pinyin_second: [[bool; 26]; 26],
}

#[derive(Debug, Clone)]
struct TokenOption {
    end: usize,
    text: String,
    char_len: usize,
    score: f64,
    last_char: char,
    last_marker_p: u8,
    marker_elsewhere: bool,
}

#[derive(Debug, Clone)]
struct PartialPath {
    score: f64,
    text: String,
    last_char: Option<char>,
    last_marker_p: u8,
    marker_elsewhere: bool,
}

#[derive(Debug, Clone)]
struct CandidatePath {
    text: String,
    score: f64,
    last_char: char,
    last_marker_p: u8,
    marker_elsewhere: bool,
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
        let mut pinyin_second = [[false; 26]; 26];
        for info in chars.chars() {
            for code in &info.readings {
                let bytes = code.as_bytes();
                if bytes.len() == 2
                    && bytes[0].is_ascii_lowercase()
                    && bytes[1].is_ascii_lowercase()
                {
                    pinyin_second[(bytes[0] - b'a') as usize][(bytes[1] - b'a') as usize] = true;
                }
            }
        }
        Self {
            chars,
            lexicon,
            config,
            char_log_total,
            word_log_total,
            pinyin_second,
        }
    }

    pub fn query(&self, input: &str) -> Vec<Candidate> {
        let normalized = input.to_ascii_lowercase();
        if normalized.is_empty()
            || normalized.len() > self.config.max_input_len
            || !normalized.bytes().all(|b| b.is_ascii_lowercase())
        {
            return Vec::new();
        }
        self.query_normalized(&normalized)
    }

    fn query_normalized(&self, s: &str) -> Vec<Candidate> {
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
            for candidate in self.candidates_from_paths(&full, s.len(), None) {
                push_unique(&mut out, &mut seen, candidate);
            }
        } else {
            for prediction in predictions {
                let candidate = Candidate {
                    text: prediction.text,
                    hint: None,
                    consumed: s.len(),
                    predicted: Some(prediction.key),
                };
                push_unique(&mut out, &mut seen, candidate);
            }
        }

        if let Some((len, paths)) = prefix {
            for candidate in self.candidates_from_paths(&paths, len, None) {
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

    fn possible_second_keys(&self, first: u8) -> Vec<u8> {
        if !first.is_ascii_lowercase() {
            return Vec::new();
        }
        let row = &self.pinyin_second[(first - b'a') as usize];
        (0..26)
            .filter_map(|i| if row[i] { Some(b'a' + i as u8) } else { None })
            .collect()
    }

    /// 补完最后半个音码：只枚举字表中真实存在的第二键，补一码后复用完整解码。
    /// 只保留至少两个字的结果，避免一进入首键就出现大量单字预测。
    fn predictions_for(
        &self,
        s: &str,
        cache: &mut HashMap<String, Vec<CandidatePath>>,
    ) -> Vec<PredictionPath> {
        let Some(&last) = s.as_bytes().last() else {
            return Vec::new();
        };
        let mut best: HashMap<String, PredictionPath> = HashMap::new();
        for second in self.possible_second_keys(last) {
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
    ) -> Vec<Candidate> {
        let hints = self.hints_for(paths);
        paths
            .iter()
            .zip(hints)
            .map(|(path, hint)| Candidate {
                text: path.text.clone(),
                hint,
                consumed,
                predicted: predicted.map(str::to_string),
            })
            .collect()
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

        // 单字 token：2 键双拼 + p 键形码。
        if pos + 2 <= l {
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
                        last_char: info.ch,
                        last_marker_p: if p > 0 { p } else { 0 },
                        marker_elsewhere: false,
                    });
                }
            }
        }

        // 词 token：m 字词，每个字 2 键，唯一标记字 j 后可有 p 键形码。
        for m in 2..=self.config.max_chars {
            // 无标记的拼写。
            if pos + 2 * m <= l {
                let base = &s[pos..pos + 2 * m];
                self.push_word_tokens(&mut out, base, m, pos + 2 * m, 0, m, true, None);
            }
            // 带标记的拼写。
            for p in 1u8..=2 {
                let span = 2 * m + p as usize;
                if pos + span > l {
                    continue;
                }
                for j in 1..=m {
                    let marker_start = pos + 2 * j;
                    let marker_end = marker_start + p as usize;
                    if marker_end > pos + span {
                        continue;
                    }
                    let marker = &bytes[marker_start..marker_end];
                    let mut base = String::with_capacity(2 * m);
                    base.push_str(&s[pos..marker_start]);
                    base.push_str(&s[marker_end..pos + span]);

                    self.push_word_tokens(
                        &mut out,
                        &base,
                        m,
                        pos + span,
                        p,
                        j,
                        j == m,
                        Some(marker),
                    );
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_word_tokens(
        &self,
        out: &mut Vec<TokenOption>,
        base: &str,
        m: usize,
        end: usize,
        p: u8,
        j: usize,
        marker_on_last: bool,
        marker: Option<&[u8]>,
    ) {
        let words = self.lexicon.words_for_base(base);
        let take = words.len().min(self.config.max_words_per_base);
        for word in &words[..take] {
            if word.text.chars().count() != m {
                continue;
            }
            if let Some(marker) = marker {
                let Some(marked_ch) = word.text.chars().nth(j - 1) else {
                    continue;
                };
                let Some(marked_info) = self.chars.get(marked_ch) else {
                    continue;
                };
                if !marked_info.shape.as_bytes().starts_with(marker) {
                    continue;
                }
            }
            let Some(last_ch) = word.text.chars().last() else {
                continue;
            };
            if self.chars.get(last_ch).is_none() {
                continue;
            }
            out.push(TokenOption {
                end,
                text: word.text.clone(),
                char_len: m,
                score: self.word_score(word.weight) + self.marker_prior(p, marker_on_last),
                last_char: last_ch,
                last_marker_p: if p > 0 && marker_on_last { p } else { 0 },
                marker_elsewhere: p > 0 && !marker_on_last,
            });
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
            last_char: None,
            last_marker_p: 0,
            marker_elsewhere: false,
        });

        for pos in 0..l {
            for c in 0..=max_chars {
                Self::prune(&mut dp[pos][c], self.config.k_per_state);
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
                        dest.push(PartialPath {
                            score: path.score + tok.score,
                            text,
                            last_char: Some(tok.last_char),
                            last_marker_p: tok.last_marker_p,
                            marker_elsewhere: tok.marker_elsewhere,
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
            let Some(last_char) = path.last_char else {
                continue;
            };
            out.push(CandidatePath {
                text: path.text,
                score: path.score,
                last_char,
                last_marker_p: path.last_marker_p,
                marker_elsewhere: path.marker_elsewhere,
            });
            if out.len() >= self.config.max_candidates {
                break;
            }
        }
        out
    }

    fn hints_for(&self, cands: &[CandidatePath]) -> Vec<Option<String>> {
        if cands.len() <= 1 {
            return vec![None; cands.len()];
        }

        let rems: Vec<Option<String>> = cands
            .iter()
            .map(|c| {
                if c.marker_elsewhere {
                    return None;
                }
                let info = self.chars.get(c.last_char)?;
                let start = c.last_marker_p as usize;
                if start >= info.shape.len() {
                    None
                } else {
                    Some(info.shape[start..].to_string())
                }
            })
            .collect();

        cands
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let r = rems[i].as_ref()?;
                let bytes = r.as_bytes();
                for k in 1..=bytes.len() {
                    let prefix = &bytes[..k];
                    let count = rems
                        .iter()
                        .filter(|other| {
                            other
                                .as_ref()
                                .is_some_and(|s| s.as_bytes().starts_with(prefix))
                        })
                        .count();
                    if count == 1 {
                        return Some(r[..k].to_string());
                    }
                }
                // 追加完整个剩余形码也不能唯一时，仍然展示剩余形码。
                Some(r.clone())
            })
            .collect()
    }
}

impl Backend for Decoder {
    fn candidates(&self, input: &str) -> Vec<Candidate> {
        self.query(input)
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
        assert_eq!(c[0].hint.as_deref(), Some("bb"));
        assert_eq!(c[2].hint.as_deref(), Some("ru"));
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

        // 中间标记（首字 z）也接受，只是不给末尾提示。
        let c = d.candidates("lmzmm");
        assert_eq!(c[0].text, "连绵");
        assert_eq!(c[0].consumed, 5);
        assert_eq!(c[0].hint, None);

        let c = d.candidates("lmmms");
        assert_eq!(c[0].text, "连绵");
        assert_eq!(c[0].consumed, 5);

        // 但错误标记无法匹配。
        assert!(d.candidates("lmxmm").is_empty());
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
        assert_eq!(lianmian.hint, None);
        let lianmian2 = find(&c, "脸面");
        assert_eq!(lianmian2.consumed, 3);
        assert_eq!(lianmian2.predicted.as_deref(), Some("m"));
        // 同时保留前缀候选。
        let lian = find(&c, "连");
        assert_eq!(lian.consumed, 2);
        assert_eq!(lian.predicted, None);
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
