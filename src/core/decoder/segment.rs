use super::*;
use std::collections::HashSet;

impl Decoder {
    pub(crate) fn query_segmented(&self, s: &str, caret: usize) -> Vec<Candidate> {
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
}
