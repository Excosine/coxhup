//! 本地个性化上下文语言模型。
//!
//! 这不是一个独立 unigram 词频模型：unigram 只作为 EM 式残差的基线，
//! 真正加分的只有 `log P(next | context) - log P(next)`。这样不会和
//! `UserMemory` 的用户词计数重复计分。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: u32 = 1;
const SMOOTHING: f64 = 0.1;

#[derive(Debug, Clone, Default)]
pub struct PersonalLm {
    unigram: HashMap<String, f64>,
    bigrams: HashMap<(String, String), f64>,
    outgoing: HashMap<String, f64>,
    total: f64,
    /// 最近一次提交流程的词序列，只保留最后几个词。
    context: Vec<String>,
    last_update: f64,
}

pub fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

impl PersonalLm {
    pub fn load(path: &Path, now: f64, half_life_days: f64) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut lm = Self::default();
        let mut version_seen = false;
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.first().copied() {
                Some("V") => {
                    if fields.get(1).and_then(|value| value.parse::<u32>().ok()) != Some(VERSION) {
                        return Self::default();
                    }
                    version_seen = true;
                }
                Some("T") => {
                    if let Some(value) = fields.get(1).and_then(|value| value.parse().ok()) {
                        lm.last_update = value;
                    }
                }
                Some("C") => {
                    lm.context = fields
                        .iter()
                        .skip(1)
                        .filter(|word| !word.is_empty())
                        .map(|word| (*word).to_string())
                        .collect();
                }
                Some("U") => {
                    let Some(count) = fields.get(1).and_then(|value| value.parse().ok()) else {
                        continue;
                    };
                    let Some(word) = fields.get(2) else {
                        continue;
                    };
                    if !word.is_empty() && count > 0.0 {
                        lm.unigram.insert((*word).to_string(), count);
                    }
                }
                Some("B") => {
                    let Some(count) = fields.get(1).and_then(|value| value.parse().ok()) else {
                        continue;
                    };
                    let (Some(prev), Some(next)) = (fields.get(2), fields.get(3)) else {
                        continue;
                    };
                    if !prev.is_empty() && !next.is_empty() && count > 0.0 {
                        lm.bigrams
                            .insert(((*prev).to_string(), (*next).to_string()), count);
                    }
                }
                _ => {}
            }
        }
        if !version_seen {
            return Self::default();
        }
        lm.rebuild();
        if lm.last_update > 0.0 {
            lm.decay(now, half_life_days);
        } else {
            lm.last_update = now;
        }
        lm
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut out = String::new();
        out.push_str("# coxhup personal lm v1\n");
        out.push_str(&format!("V\t{VERSION}\n"));
        out.push_str(&format!("T\t{:.0}\n", self.last_update));
        if !self.context.is_empty() {
            out.push_str("C");
            for word in &self.context {
                out.push('\t');
                out.push_str(word);
            }
            out.push('\n');
        }

        let mut unigram: Vec<_> = self.unigram.iter().collect();
        unigram.sort_by(|a, b| a.0.cmp(b.0));
        for (word, count) in unigram {
            let _ = writeln!(out, "U\t{count}\t{word}");
        }

        let mut bigrams: Vec<_> = self.bigrams.iter().collect();
        bigrams.sort_by(|a, b| a.0.cmp(b.0));
        for ((prev, next), count) in bigrams {
            let _ = writeln!(out, "B\t{count}\t{prev}\t{next}");
        }
        fs::write(path, out)
    }

    /// 从一次最终提交的词序列更新上下文统计。
    pub fn observe(&mut self, words: &[String], now: f64, half_life_days: f64, context_len: usize) {
        if words.is_empty() {
            return;
        }
        self.decay(now, half_life_days);

        let mut previous = self.context.last().cloned();
        for word in words {
            if word.is_empty() {
                continue;
            }
            *self.unigram.entry(word.clone()).or_insert(0.0) += 1.0;
            if let Some(prev) = &previous {
                *self
                    .bigrams
                    .entry((prev.clone(), word.clone()))
                    .or_insert(0.0) += 1.0;
            }
            previous = Some(word.clone());
        }
        self.context = if context_len == 0 {
            Vec::new()
        } else {
            words[words.len().saturating_sub(context_len)..].to_vec()
        };
        self.rebuild();
        self.last_update = now;
    }

    /// 返回候选相对 unigram 基线的正向上下文残差，单位为 log 比。
    pub fn score(&self, segments: &[String], min_pair_count: f64, cap: f64) -> f64 {
        if segments.is_empty() || self.context.is_empty() || self.total <= 0.0 {
            return 0.0;
        }
        let mut previous = self.context.last().map(String::as_str);
        let mut score = 0.0;
        for segment in segments {
            if segment.is_empty() {
                continue;
            }
            if let Some(prev) = previous {
                score += self.lift(prev, segment, min_pair_count);
            }
            previous = Some(segment.as_str());
        }
        score.max(0.0).min(cap)
    }

    /// 用户明确删除一个词后，相关上下文统计也不再保留。
    pub fn forget(&mut self, word: &str) {
        self.unigram.remove(word);
        self.bigrams
            .retain(|(prev, next), _| prev != word && next != word);
        self.context.retain(|item| item != word);
        self.rebuild();
    }

    fn decay(&mut self, now: f64, half_life_days: f64) {
        if now <= 0.0 {
            return;
        }
        if self.last_update <= 0.0 {
            self.last_update = now;
            return;
        }
        if half_life_days > 0.0 && now > self.last_update {
            let elapsed_days = (now - self.last_update) / 86_400.0;
            let factor = 0.5_f64.powf(elapsed_days / half_life_days);
            if factor < 0.999_999 {
                for value in self.unigram.values_mut() {
                    *value *= factor;
                }
                for value in self.bigrams.values_mut() {
                    *value *= factor;
                }
                self.unigram.retain(|_, value| *value > 1.0e-6);
                self.bigrams.retain(|_, value| *value > 1.0e-6);
                self.rebuild();
            }
        }
        self.last_update = now;
    }

    fn rebuild(&mut self) {
        self.outgoing.clear();
        for ((prev, _), count) in &self.bigrams {
            *self.outgoing.entry(prev.clone()).or_insert(0.0) += count;
        }
        self.total = self.unigram.values().sum();
    }

    fn lift(&self, prev: &str, next: &str, min_pair_count: f64) -> f64 {
        let count = self
            .bigrams
            .get(&(prev.to_string(), next.to_string()))
            .copied()
            .unwrap_or(0.0);
        if count < min_pair_count {
            return 0.0;
        }
        let out = self.outgoing.get(prev).copied().unwrap_or(0.0);
        if out <= 0.0 {
            return 0.0;
        }
        let vocabulary = self.unigram.len().max(1) as f64;
        let conditional = (count + SMOOTHING) / (out + SMOOTHING * vocabulary);
        let next_unigram = self.unigram.get(next).copied().unwrap_or(0.0);
        let baseline = (next_unigram + SMOOTHING) / (self.total + SMOOTHING * vocabulary);
        (conditional / baseline).ln()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "coxhup-personal-lm-{}-{}-{}.tsv",
            name,
            std::process::id(),
            now_seconds() as u64
        ))
    }

    #[test]
    fn learns_context_residual_without_global_bias() {
        let mut lm = PersonalLm::default();
        lm.observe(&["我".to_string()], 1000.0, 90.0, 2);
        lm.observe(&["喜欢".to_string()], 1000.0, 90.0, 2);
        lm.observe(&["我".to_string()], 1000.0, 90.0, 2);

        // 当前上下文是“我”，训练中见过“我 -> 喜欢”。
        assert!(lm.score(&["喜欢".to_string()], 1.0, 2.0) > 0.0);
        // “我”自身没有该上下文的强搭配，不应因为 unigram 高而获得上下文加分。
        let self_score = lm.score(&["我".to_string()], 1.0, 2.0);
        assert!((self_score - 0.0).abs() < 1e-9, "self_score={self_score}");
    }

    #[test]
    fn round_trips_context_and_counts() {
        let path = temp_path("roundtrip");
        let mut lm = PersonalLm::default();
        lm.observe(&["我".to_string()], 1000.0, 90.0, 2);
        lm.observe(&["喜欢".to_string()], 1000.0, 90.0, 2);
        lm.save(&path).unwrap();
        let loaded = PersonalLm::load(&path, 1000.0, 90.0);
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.context, vec!["喜欢".to_string()]);
        assert!((loaded.score(&["我".to_string()], 1.0, 2.0) - 0.0).abs() < 1e-9);
        assert!(loaded.unigram.contains_key("我"));
        assert!(loaded.unigram.contains_key("喜欢"));
    }
}
