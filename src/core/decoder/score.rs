use super::*;
use std::collections::HashSet;

impl Decoder {
    pub(crate) fn candidates_from_paths(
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
    pub(crate) fn candidates_from_predictions(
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
    pub(crate) fn hint_for_path_at(&self, path: &CandidatePath, caret: usize) -> Option<String> {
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
    pub(crate) fn char_score(&self, info: &CharInfo) -> f64 {
        info.freq.ln() - self.char_log_total
    }
    pub(crate) fn word_score(&self, weight: f64) -> f64 {
        weight.ln() - self.word_log_total
    }
    pub(crate) fn lm_sequence_score(&self, segments: &[String]) -> Option<f64> {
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
    pub(crate) fn multiword_is_hidden(&self, segments: &[String]) -> bool {
        if segments.len() <= 1 {
            return false;
        }
        match self.lm_sequence_score(segments) {
            Some(score) => score < self.config.sentence_lm_threshold,
            None => !self.config.allow_multiword_without_lm,
        }
    }
    pub(crate) fn marker_prior(&self, p: u8, is_last: bool) -> f64 {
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
    pub(crate) fn personal_lm_bonus(&self, segments: &[String]) -> f64 {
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
    pub(crate) fn user_boost(&self, text: &str) -> f64 {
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
    pub(crate) fn dynamic_char_score(&self, info: &CharInfo) -> f64 {
        self.char_score(info) + self.user_boost(&info.ch.to_string())
    }
}
