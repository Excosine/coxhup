use super::*;
use std::collections::HashMap;

impl Decoder {
    pub(crate) fn decode_cached<'a>(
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
    pub(crate) fn prune(vec: &mut Vec<PartialPath>, k: usize) {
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
    pub(crate) fn has_complete_decode(&self, s: &str) -> bool {
        !s.is_empty() && !self.decode_complete(s).is_empty()
    }
    pub(crate) fn has_legal_prefix(&self, s: &str) -> bool {
        if s.is_empty() {
            return false;
        }
        if self.has_complete_decode(s) {
            return true;
        }
        self.tokens_at(s, 0).iter().any(|token| token.end < s.len())
    }
    pub(crate) fn decode_complete(&self, s: &str) -> Vec<CandidatePath> {
        self.decode_complete_internal(s, true)
    }
    pub(crate) fn decode_complete_internal(
        &self,
        s: &str,
        apply_personal: bool,
    ) -> Vec<CandidatePath> {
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
    pub(crate) fn effective_k(&self, input_len: usize) -> usize {
        if input_len <= self.config.long_input_threshold {
            self.config.k_per_state
        } else if input_len <= self.config.long_input_threshold * 2 {
            (self.config.k_per_state / 2).max(self.config.long_input_k)
        } else {
            self.config.long_input_k.min(self.config.k_per_state)
        }
    }
}
