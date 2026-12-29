use super::*;
use std::collections::HashSet;

impl Decoder {
    pub(crate) fn partial_selection_candidates(&self, s: &str, caret: usize) -> Vec<Candidate> {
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
}
