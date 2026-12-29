use super::*;
use std::collections::HashMap;

impl Decoder {
    pub(crate) fn prediction_second_keys(&self, s: &str) -> Vec<u8> {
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
    pub(crate) fn collect_prediction_keys(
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
    pub(crate) fn half_syllable_single_char_predictions(&self, s: &str) -> Vec<PredictionPath> {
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
    pub(crate) fn half_syllable_word_predictions(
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
}
