use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::core::personal_lm::{now_seconds, PersonalLm};

mod config;
mod dp;
mod learning;
mod partial;
mod predict;
mod score;
mod segment;
#[cfg(test)]
mod tests;
mod tokenize;
mod types;

use crate::core::{
    Backend, Candidate, CharInfo, CharTable, LearningRecord, Lexicon, OctagramLm, TableError,
    UserMemory,
};
pub use config::{DecoderConfig, ScoringWeights};
use types::*;

/// 第二版核心：词/字候选 + 码串分词。
///
/// 输入串 S 的候选是若干词的拼写：
///   - 每个字都是 2 键双拼 + 可选的 0/1/2 键形码前缀，任意字都可以带形码；
///   - 单字 token 候选长度 1；词 token 的词表长度由词表决定（当前支持 2–8）；
/// 由 DP 在输入串上切分词 token；单字 token 只能单独成为候选，
/// 词句由若干词 token 组成。多字候选的总字数上限为 `max_chars`。
#[derive(Debug, Clone)]
pub struct Decoder {
    chars: CharTable,
    lexicon: Lexicon,
    config: DecoderConfig,
    char_log_total: f64,
    word_log_total: f64,
    /// 用户记忆独立于静态词表；`RefCell` 让 `Backend::learn_commit(&self)` 能更新它。
    user: RefCell<UserMemory>,
    user_path: Option<PathBuf>,
    personal_lm: RefCell<PersonalLm>,
    personal_lm_path: Option<PathBuf>,
    lm: Option<OctagramLm>,
}

impl Decoder {
    pub fn load(base_table: &Path, char_freq: &Path, lexicon: &Path) -> Result<Self, TableError> {
        Self::load_with_index(
            base_table,
            char_freq,
            lexicon,
            None,
            DecoderConfig::default(),
        )
    }

    pub fn load_with_config(
        base_table: &Path,
        char_freq: &Path,
        lexicon: &Path,
        config: DecoderConfig,
    ) -> Result<Self, TableError> {
        Self::load_with_index(base_table, char_freq, lexicon, None, config)
    }

    /// TSV 回退加载入口：用户记忆可选，词表/字表为 TSV。
    pub fn load_with_index(
        base_table: &Path,
        char_freq: &Path,
        lexicon: &Path,
        user_path: Option<&Path>,
        config: DecoderConfig,
    ) -> Result<Self, TableError> {
        let chars = CharTable::load(base_table, char_freq)?;
        let lexicon = Lexicon::load(lexicon)?;
        let user = match user_path {
            Some(path) => UserMemory::load(path)?,
            None => UserMemory::default(),
        };
        Ok(Self::from_parts_with_user(
            chars,
            lexicon,
            config,
            user,
            user_path.map(Path::to_path_buf),
        ))
    }

    /// 发布加载入口：使用紧凑词表 `lexicon.bin`。
    pub fn load_with_compact(
        base_table: &Path,
        char_freq: &Path,
        lexicon_bin: &Path,
        user_path: Option<&Path>,
        config: DecoderConfig,
    ) -> Result<Self, TableError> {
        let chars = CharTable::load(base_table, char_freq)?;
        let lexicon = Lexicon::load_compact(lexicon_bin)?;
        let user = match user_path {
            Some(path) => UserMemory::load(path)?,
            None => UserMemory::default(),
        };
        Ok(Self::from_parts_with_user(
            chars,
            lexicon,
            config,
            user,
            user_path.map(Path::to_path_buf),
        ))
    }

    pub fn from_parts(chars: CharTable, lexicon: Lexicon, config: DecoderConfig) -> Self {
        Self::from_parts_with_user(chars, lexicon, config, UserMemory::default(), None)
    }

    fn from_parts_with_user(
        chars: CharTable,
        lexicon: Lexicon,
        config: DecoderConfig,
        user: UserMemory,
        user_path: Option<PathBuf>,
    ) -> Self {
        let char_log_total = chars.total_freq().ln();
        let word_log_total = lexicon.total_weight().ln();
        let lm = config
            .language_model
            .as_deref()
            .and_then(|path| OctagramLm::load(path).ok());
        let personal_lm_path = user_path.as_deref().map(personal_lm_sidecar);
        let personal_lm = personal_lm_path
            .as_deref()
            .map(|path| PersonalLm::load(path, now_seconds(), config.personal_lm_half_life_days))
            .unwrap_or_default();
        Self {
            chars,
            lexicon,
            config,
            char_log_total,
            word_log_total,
            user: RefCell::new(user),
            user_path,
            personal_lm: RefCell::new(personal_lm),
            personal_lm_path,
            lm,
        }
    }

    pub fn user_memory(&self) -> std::cell::Ref<'_, UserMemory> {
        self.user.borrow()
    }

    pub fn query(&self, input: &str) -> Vec<Candidate> {
        self.query_at(input, usize::MAX)
    }

    pub fn query_at(&self, input: &str, caret: usize) -> Vec<Candidate> {
        let normalized = input.to_ascii_lowercase();
        if normalized.is_empty()
            || normalized.len() > self.config.max_input_len
            || !normalized
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'\'')
        {
            return Vec::new();
        }
        let caret = caret.min(normalized.len());
        if normalized.contains('\'') {
            self.query_segmented(&normalized, caret)
        } else {
            self.query_normalized(&normalized, caret)
        }
    }

    /// Manual segmentation with `'` is a hard DP boundary: tokens may not cross
    /// a segment, but complete candidates can be formed by concatenating the
    /// complete candidates of each segment.

    fn query_normalized(&self, s: &str, caret: usize) -> Vec<Candidate> {
        let mut cache: HashMap<String, Vec<CandidatePath>> = HashMap::new();
        let full = self.decode_complete(s);
        cache.insert(s.to_string(), full.clone());

        // 预测不再只在完整候选为空时启动：最后一个键始终可以尝试当作
        // “下一字半音”，前面的输入 + 这个半音能对上一个词条就给出预测。
        // 单独一个首键走另一套上下文无关的单字预测。
        let predictions = if s.len() == 1 {
            self.half_syllable_single_char_predictions(s)
        } else {
            self.half_syllable_word_predictions(s, &mut cache)
        };
        let partial = self.partial_selection_candidates(s, caret);

        let mut out: Vec<Candidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        if !full.is_empty() {
            for candidate in self.candidates_from_paths(&full, s.len(), None, caret) {
                push_unique(&mut out, &mut seen, candidate);
            }
        }
        for candidate in self.candidates_from_predictions(&predictions, s.len(), caret) {
            push_unique(&mut out, &mut seen, candidate);
        }
        // 部分选择服务于生僻字、专名和句子，放在最后，不抢占常用完整候选。
        // 同一文本允许出现不同消费长度的歧义变体；只按 (text, consumed, hint)
        // 去重，不能用全局文本去重把变体吃掉。
        let mut partial_seen: HashSet<(String, usize, Option<String>)> = HashSet::new();
        for candidate in partial {
            if seen.contains(&candidate.text) {
                continue;
            }
            let key = (
                candidate.text.clone(),
                candidate.consumed,
                candidate.hint.clone(),
            );
            if partial_seen.insert(key) {
                out.push(candidate);
            }
        }

        // 不截断最后的部分选择组：首字候选可以排到后面的页。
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

    fn learn_commit(&self, record: &LearningRecord) {
        self.learn_commit_record(record);
    }
}

fn push_unique(out: &mut Vec<Candidate>, seen: &mut HashSet<String>, candidate: Candidate) {
    if seen.insert(candidate.text.clone()) {
        out.push(candidate);
    }
}
