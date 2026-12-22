use std::collections::HashMap;
use std::path::Path;

use crate::core::TableError;

/// 一次选择（或上屏后记录）的完整信息。第一版只用于用户记忆/组词；
/// 翻页、跳过等负反馈字段后续继续扩展。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearningSelection {
    pub text: String,
    pub segments: Vec<String>,
    pub consumed: usize,
    pub predicted: Option<String>,
    /// 选择时该候选在完整候选列表中的排名（0 基）；目前用排名做部分反馈。
    pub rank: Option<usize>,
    /// 该候选消费部分的基础双拼码（去掉形码）。
    pub base: Option<String>,
}

/// 一次完整上屏的记录，是用户记忆的原始输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearningRecord {
    pub input: String,
    pub text: String,
    pub selections: Vec<LearningSelection>,
}

/// 用户自组词条目。临时库和半永久库共用这个结构。
#[derive(Debug, Clone, PartialEq)]
pub struct UserWord {
    pub text: String,
    pub base: String,
    pub weight: f64,
    /// 考察期内的加权使用次数；达到阈值后从临时库晋升。
    pub observations: f64,
    /// 是否疑似句子（多步组成、且文本较长等）。疑似句子使用更严格阈值。
    pub suspected_sentence: bool,
}

/// 用户记忆：候选/词的选择计数 + 临时用户库 + 半永久用户库。
///
/// 基础静态词表不改；多步一次性组出来的句子先进入临时库，反复使用后
/// 才晋升半永久库，避免一次性句子污染长期用户词。
#[derive(Debug, Clone, Default)]
pub struct UserMemory {
    counts: HashMap<String, f64>,
    /// 半永久用户词。
    words: Vec<UserWord>,
    /// 考察期临时用户词。
    provisional: Vec<UserWord>,
}

impl UserMemory {
    /// 半永久用户词初始权重。与静态词表共用归一化。
    pub const DEFAULT_WORD_WEIGHT: f64 = 1_000_000.0;
    /// 临时用户词权重，低于半永久词，避免一次性组合过度抢占。
    pub const DEFAULT_PROVISIONAL_WEIGHT: f64 = 300_000.0;
    /// 候选选择计数的半衰期（天）。
    pub const COUNT_HALF_LIFE_DAYS: f64 = 90.0;
    const COUNT_DECAY_FLOOR: f64 = 0.01;

    pub fn count(&self, text: &str) -> f64 {
        self.counts.get(text).copied().unwrap_or(0.0)
    }

    /// 选择得分的对数增强：没有记录时为 0，越常选越大。
    pub fn boost(&self, text: &str) -> f64 {
        (1.0 + self.count(text)).ln()
    }

    pub fn bump(&mut self, text: &str) {
        self.bump_weighted(text, 1.0);
    }

    /// 带权重的选择计数。第一版用候选排名做部分反馈：越靠前权重越高；
    /// 翻页/跳过等负反馈暂未参与。
    pub fn bump_weighted(&mut self, text: &str, weight: f64) {
        *self.counts.entry(text.to_string()).or_insert(0.0) += weight;
    }

    /// 按经过天数衰减候选择计数；用户词本身不衰减。
    pub fn decay_counts(&mut self, days: f64) {
        if !days.is_finite() || days <= 0.0 {
            return;
        }
        let factor = 0.5f64.powf(days / Self::COUNT_HALF_LIFE_DAYS);
        let mut expired = Vec::new();
        for (text, count) in &mut self.counts {
            *count *= factor;
            if *count < Self::COUNT_DECAY_FLOOR {
                expired.push(text.clone());
            }
        }
        for text in expired {
            self.counts.remove(&text);
        }
    }

    /// 手动管理：按文本删除候选选择计数。
    pub fn remove_count(&mut self, text: &str) -> bool {
        self.counts.remove(text).is_some()
    }

    /// 手动管理：按文本删除临时库和半永久库中的用户词。
    pub fn remove_word(&mut self, text: &str) -> bool {
        let before = self.words.len() + self.provisional.len();
        self.words.retain(|word| word.text != text);
        self.provisional.retain(|word| word.text != text);
        self.words.len() + self.provisional.len() < before
    }

    pub fn clear(&mut self) {
        self.counts.clear();
        self.words.clear();
        self.provisional.clear();
    }

    /// 按计数从高到低列出候选选择计数，供手动管理命令使用。
    pub fn count_entries(&self) -> Vec<(String, f64)> {
        let mut entries: Vec<(String, f64)> = self
            .counts
            .iter()
            .map(|(text, count)| (text.clone(), *count))
            .collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries
    }

    /// 负反馈：被跳过的候选降低选择计数，但不低于零。
    pub fn penalize(&mut self, text: &str, weight: f64) {
        if weight <= 0.0 {
            return;
        }
        if let Some(count) = self.counts.get_mut(text) {
            *count = (*count - weight).max(0.0);
        }
        if self.counts.get(text).is_some_and(|count| *count <= 0.0) {
            self.counts.remove(text);
        }
    }

    /// 半永久用户词。
    pub fn words(&self) -> &[UserWord] {
        &self.words
    }

    /// 临时（考察期）用户词。
    pub fn provisional_words(&self) -> &[UserWord] {
        &self.provisional
    }

    /// 查询时临时库和半永久库都参与，半永久词优先。
    pub fn all_words(&self) -> impl Iterator<Item = &UserWord> {
        self.words.iter().chain(self.provisional.iter())
    }

    pub fn words_for_base(&self, base: &str) -> Vec<&UserWord> {
        self.all_words().filter(|word| word.base == base).collect()
    }

    pub fn has_word(&self, text: &str, base: &str) -> bool {
        self.all_words()
            .any(|word| word.text == text && word.base == base)
    }

    pub fn has_permanent_word(&self, text: &str, base: &str) -> bool {
        self.words
            .iter()
            .any(|word| word.text == text && word.base == base)
    }

    pub fn has_provisional_word(&self, text: &str, base: &str) -> bool {
        self.provisional
            .iter()
            .any(|word| word.text == text && word.base == base)
    }

    /// 显式添加半永久用户词；同一文本和基础码已存在时提升权重。
    pub fn add_word(&mut self, text: &str, base: &str) {
        if text.is_empty() || base.is_empty() {
            return;
        }
        if let Some(word) = self
            .words
            .iter_mut()
            .find(|word| word.text == text && word.base == base)
        {
            word.weight += 1.0;
            return;
        }
        self.words.push(UserWord {
            text: text.to_string(),
            base: base.to_string(),
            weight: Self::DEFAULT_WORD_WEIGHT,
            observations: 0.0,
            suspected_sentence: false,
        });
    }

    /// 多步组词：第一次进入临时库；之后每次使用累计考察次数，达标才晋升。
    pub fn record_user_word(
        &mut self,
        text: &str,
        base: &str,
        suspected_sentence: bool,
        normal_threshold: f64,
        sentence_threshold: f64,
    ) {
        if text.is_empty() || base.is_empty() {
            return;
        }
        if self
            .words
            .iter()
            .any(|word| word.text == text && word.base == base)
        {
            return;
        }
        if let Some(pos) = self
            .provisional
            .iter()
            .position(|word| word.text == text && word.base == base)
        {
            self.provisional[pos].observations += 1.0;
            self.provisional[pos].suspected_sentence |= suspected_sentence;
            self.maybe_promote(pos, normal_threshold, sentence_threshold);
            return;
        }
        self.provisional.push(UserWord {
            text: text.to_string(),
            base: base.to_string(),
            weight: Self::DEFAULT_PROVISIONAL_WEIGHT,
            observations: 1.0,
            suspected_sentence,
        });
        let pos = self.provisional.len() - 1;
        self.maybe_promote(pos, normal_threshold, sentence_threshold);
    }

    /// 单步选中了临时用户词时也累计考察次数，不新建用户词。
    pub fn observe_user_word(
        &mut self,
        text: &str,
        base: Option<&str>,
        normal_threshold: f64,
        sentence_threshold: f64,
    ) {
        if text.is_empty() {
            return;
        }
        if let Some(pos) = self
            .provisional
            .iter()
            .position(|word| word.text == text && base.map_or(true, |b| word.base == b))
        {
            self.provisional[pos].observations += 1.0;
            self.maybe_promote(pos, normal_threshold, sentence_threshold);
        }
    }

    fn maybe_promote(&mut self, pos: usize, normal_threshold: f64, sentence_threshold: f64) {
        let threshold = if self.provisional[pos].suspected_sentence {
            sentence_threshold
        } else {
            normal_threshold
        };
        if self.provisional[pos].observations + f64::EPSILON < threshold {
            return;
        }
        let mut word = self.provisional.remove(pos);
        word.weight = word.weight.max(Self::DEFAULT_WORD_WEIGHT);
        if !self
            .words
            .iter()
            .any(|existing| existing.text == word.text && existing.base == word.base)
        {
            self.words.push(word);
        }
    }

    /// 读取用户记忆文件；文件不存在时返回空记忆。
    pub fn load(path: &Path) -> Result<Self, TableError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(TableError::Io(format!("{}: {e}", path.display()))),
        };
        let mut memory = Self::parse(&text)?;
        if let Ok(modified) = std::fs::metadata(path).and_then(|meta| meta.modified()) {
            if let Ok(elapsed) = modified.elapsed() {
                let days = elapsed.as_secs_f64() / 86_400.0;
                if days >= 1.0 {
                    memory.decay_counts(days);
                }
            }
        }
        Ok(memory)
    }

    pub fn parse(text: &str) -> Result<Self, TableError> {
        let mut memory = Self::default();
        for (idx, raw) in text.split('\n').enumerate() {
            let line_no = idx + 1;
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            match cols.first().copied() {
                Some("C") if cols.len() == 3 => {
                    let count: f64 = cols[1].parse().map_err(|_| TableError::Parse {
                        line: line_no,
                        message: format!("用户记忆计数不是数字: {:?}", cols[1]),
                    })?;
                    if count.is_finite() && count >= 0.0 {
                        memory.counts.insert(cols[2].to_string(), count);
                    }
                }
                Some("P") if cols.len() == 6 => {
                    memory.provisional.push(parse_word(&cols, line_no, false)?);
                }
                Some("W") if cols.len() == 6 => {
                    memory.words.push(parse_word(&cols, line_no, true)?);
                }
                // 兼容第一版用户记忆：W 只有 weight/base/text。
                Some("W") if cols.len() == 4 => {
                    let weight: f64 = cols[1].parse().map_err(|_| TableError::Parse {
                        line: line_no,
                        message: format!("用户词权重不是数字: {:?}", cols[1]),
                    })?;
                    if weight.is_finite() && weight > 0.0 {
                        memory.words.push(UserWord {
                            text: cols[3].to_string(),
                            base: cols[2].to_string(),
                            weight,
                            observations: 0.0,
                            suspected_sentence: false,
                        });
                    }
                }
                Some("V") if cols.len() == 2 => {}
                _ => {
                    return Err(TableError::Parse {
                        line: line_no,
                        message: format!("无法识别的用户记忆行: {line:?}"),
                    })
                }
            }
        }
        Ok(memory)
    }

    pub fn save(&self, path: &Path) -> Result<(), TableError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| TableError::Io(format!("{}: {e}", parent.display())))?;
            }
        }
        let mut out = String::from("# coxhup user memory v2\nV\t2\n");
        let mut counts: Vec<(&String, &f64)> = self
            .counts
            .iter()
            .filter(|(_, count)| **count > 0.0)
            .collect();
        counts.sort_by(|a, b| a.0.cmp(b.0));
        for (text, count) in counts {
            out.push_str(&format!("C\t{count}\t{text}\n"));
        }
        // 临时库
        let mut provisional: Vec<&UserWord> = self.provisional.iter().collect();
        provisional.sort_by(|a, b| a.text.cmp(&b.text).then_with(|| a.base.cmp(&b.base)));
        for word in provisional {
            out.push_str(&format_word("P", word));
        }
        // 半永久库
        let mut words: Vec<&UserWord> = self.words.iter().collect();
        words.sort_by(|a, b| a.text.cmp(&b.text).then_with(|| a.base.cmp(&b.base)));
        for word in words {
            out.push_str(&format_word("W", word));
        }
        std::fs::write(path, out)
            .map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        Ok(())
    }
}

fn parse_word(cols: &[&str], line_no: usize, permanent: bool) -> Result<UserWord, TableError> {
    let weight: f64 = cols[1].parse().map_err(|_| TableError::Parse {
        line: line_no,
        message: format!("用户词权重不是数字: {:?}", cols[1]),
    })?;
    let observations: f64 = cols[4].parse().map_err(|_| TableError::Parse {
        line: line_no,
        message: format!("用户词考察次数不是数字: {:?}", cols[4]),
    })?;
    let suspected = match cols[5] {
        "1" | "true" => true,
        "0" | "false" => false,
        other => {
            return Err(TableError::Parse {
                line: line_no,
                message: format!("用户词句子标记必须是 0/1: {other:?}"),
            })
        }
    };
    if !(weight.is_finite() && weight > 0.0 && observations.is_finite() && observations >= 0.0) {
        return Err(TableError::Invalid {
            line: line_no,
            message: "用户词权重/考察次数不合法".to_string(),
        });
    }
    if !permanent && cols[0] != "P" {
        return Err(TableError::Parse {
            line: line_no,
            message: "临时用户词行标记错误".to_string(),
        });
    }
    Ok(UserWord {
        text: cols[3].to_string(),
        base: cols[2].to_string(),
        weight,
        observations,
        suspected_sentence: suspected,
    })
}

fn format_word(kind: &str, word: &UserWord) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\n",
        kind,
        word.weight,
        word.base,
        word.text,
        word.observations,
        if word.suspected_sentence { 1 } else { 0 }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_user_words_round_trip() {
        let mut memory = UserMemory::default();
        memory.bump("比如");
        memory.bump("比如");
        memory.bump_weighted("高排名选择", 0.5);
        memory.add_word("神里", "ufli");
        assert_eq!(memory.count("比如"), 2.0);
        assert_eq!(memory.count("高排名选择"), 0.5);
        assert!(memory.boost("比如") > 0.0);
        assert_eq!(memory.words_for_base("ufli").len(), 1);

        let text = "# coxhup user memory v1\nV\t1\nC\t2\t比如\nW\t1000000\tufli\t神里\n";
        let parsed = UserMemory::parse(text).unwrap();
        assert_eq!(parsed.count("比如"), 2.0);
        assert!(parsed.has_word("神里", "ufli"));

        let path =
            std::env::temp_dir().join(format!("coxhup-user-memory-{}.tsv", std::process::id()));
        memory.save(&path).unwrap();
        let loaded = UserMemory::load(&path).unwrap();
        assert_eq!(loaded.count("比如"), 2.0);
        assert!(loaded.has_word("神里", "ufli"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn negative_feedback_decrements_without_going_negative() {
        let mut memory = UserMemory::default();
        memory.bump_weighted("甲", 1.0);
        memory.penalize("甲", 0.2);
        assert!((memory.count("甲") - 0.8).abs() < 1e-9);
        memory.penalize("甲", 2.0);
        assert_eq!(memory.count("甲"), 0.0);
        memory.penalize("不存在", 1.0);
        assert_eq!(memory.count("不存在"), 0.0);
    }

    #[test]
    fn counts_decay_with_a_ninety_day_half_life() {
        let mut memory = UserMemory::default();
        memory.bump_weighted("甲", 2.0);
        memory.decay_counts(90.0);
        assert!((memory.count("甲") - 1.0).abs() < 1e-9);
        memory.decay_counts(90.0);
        assert!((memory.count("甲") - 0.5).abs() < 1e-9);
        memory.decay_counts(90.0);
        assert!(memory.count("甲") > 0.0);
        memory.decay_counts(90.0 * 10.0);
        assert_eq!(memory.count("甲"), 0.0);
    }

    #[test]
    fn manual_memory_management_removes_counts_and_words() {
        let mut memory = UserMemory::default();
        memory.bump_weighted("比如", 2.0);
        memory.add_word("神里", "ufli");
        memory.record_user_word("连脸", "lmlm", false, 2.0, 8.0);
        assert_eq!(memory.count_entries(), vec![("比如".to_string(), 2.0)]);
        assert!(memory.remove_count("比如"));
        assert!(!memory.remove_count("比如"));
        assert!(memory.remove_word("神里"));
        assert!(memory.remove_word("连脸"));
        assert!(!memory.remove_word("不存在"));
        assert_eq!(memory.count_entries().len(), 0);
        memory.bump("残留");
        memory.clear();
        assert_eq!(memory.count_entries().len(), 0);
        assert!(memory.words().is_empty());
        assert!(memory.provisional_words().is_empty());
    }

    #[test]
    fn provisional_words_promote_with_stricter_sentence_threshold() {
        let mut memory = UserMemory::default();
        // 普通两字组合：一次进入临时库，第二次晋升。
        memory.record_user_word("神里", "ufli", false, 2.0, 8.0);
        assert!(memory.has_provisional_word("神里", "ufli"));
        assert!(!memory.has_permanent_word("神里", "ufli"));
        memory.record_user_word("神里", "ufli", false, 2.0, 8.0);
        assert!(memory.has_permanent_word("神里", "ufli"));
        assert!(!memory.has_provisional_word("神里", "ufli"));

        // 疑似句子：一次不够，需要 8 次考察。
        memory.record_user_word("守住歹徒", "uzvuddtu", true, 2.0, 8.0);
        for _ in 0..6 {
            memory.record_user_word("守住歹徒", "uzvuddtu", true, 2.0, 8.0);
        }
        assert!(memory.has_provisional_word("守住歹徒", "uzvuddtu"));
        assert!(!memory.has_permanent_word("守住歹徒", "uzvuddtu"));
        memory.record_user_word("守住歹徒", "uzvuddtu", true, 2.0, 8.0);
        assert!(memory.has_permanent_word("守住歹徒", "uzvuddtu"));
    }
}
