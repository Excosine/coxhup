use super::*;
use std::collections::HashSet;

impl Decoder {
    pub(crate) fn max_word_chars(&self) -> usize {
        self.config
            .max_chars
            .min(self.lexicon.max_word_len())
            .max(1)
    }
    pub(crate) fn has_token_base_prefix(&self, prefix: &str, total_len: usize) -> bool {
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
    pub(crate) fn word_choices_for_base(&self, base: &str) -> Vec<(String, f64, bool)> {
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
    pub(crate) fn tokens_at(&self, s: &str, pos: usize) -> Vec<TokenOption> {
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
    pub(crate) fn push_word_tokens_for_patterns(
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
}
