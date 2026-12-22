use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;

pub mod decoder;
pub mod lexicon;
pub mod lm;
pub mod prefix_tree;
pub mod user;

pub use decoder::{Decoder, DecoderConfig, ScoringWeights};
pub use lexicon::Lexicon;
pub use lm::OctagramLm;
pub use prefix_tree::PrefixTree;
pub use user::{LearningRecord, LearningSelection, UserMemory, UserWord};

/// 码表输入行（字, 音码, 形码, 分级）。也是构建工具与字表加载之间的公共行格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub ch: char,
    pub yin: String,
    pub xing: String,
    pub tier: u8,
}

impl Entry {
    pub fn is_valid(&self) -> bool {
        self.yin.len() == 2
            && self.yin.bytes().all(|b| b.is_ascii_lowercase())
            && self.xing.len() <= 2
            && self.xing.bytes().all(|b| b.is_ascii_lowercase())
            && (1..=3).contains(&self.tier)
    }
}

#[derive(Debug)]
pub enum TableError {
    Io(String),
    Parse { line: usize, message: String },
    Invalid { line: usize, message: String },
    Duplicate { line: usize, key: String },
    Empty,
    Format(String),
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TableError::Io(msg) => write!(f, "读取文件失败: {msg}"),
            TableError::Parse { line, message } => write!(f, "第 {line} 行格式错误: {message}"),
            TableError::Invalid { line, message } => write!(f, "第 {line} 行不合法: {message}"),
            TableError::Duplicate { line, key } => {
                write!(f, "第 {line} 行与前面重复: {key}")
            }
            TableError::Empty => write!(f, "数据为空"),
            TableError::Format(msg) => write!(f, "数据错误: {msg}"),
        }
    }
}

impl std::error::Error for TableError {}

/// 单个字在字表里的信息：读音、形码、分级、字频。
#[derive(Debug, Clone)]
pub struct CharInfo {
    pub ch: char,
    pub shape: String,
    pub readings: Vec<String>,
    pub tier: u8,
    pub freq: f64,
}

/// 字表：按字聚合的读音/形码/字频，以及按双拼音码查字的索引。
#[derive(Debug, Clone)]
pub struct CharTable {
    chars: Vec<CharInfo>,
    by_char: HashMap<char, usize>,
    by_code: HashMap<String, Vec<usize>>,
    total_freq: f64,
}

fn parse_entries(text: &str) -> Result<Vec<Entry>, TableError> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen: HashMap<(char, String), ()> = HashMap::new();
    for (idx, raw) in text.split('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 4 {
            return Err(TableError::Parse {
                line: line_no,
                message: format!("需要 4 列（字、音码、形码、分级），实际 {} 列", cols.len()),
            });
        }
        let mut chars = cols[0].chars();
        let ch = match (chars.next(), chars.next()) {
            (Some(c), None) => c,
            _ => {
                return Err(TableError::Parse {
                    line: line_no,
                    message: format!("第一列必须是单个字符: {:?}", cols[0]),
                })
            }
        };
        let tier: u8 = cols[3].parse().map_err(|_| TableError::Parse {
            line: line_no,
            message: format!("分级必须是 1..3 的整数: {:?}", cols[3]),
        })?;
        let entry = Entry {
            ch,
            yin: cols[1].to_string(),
            xing: cols[2].to_string(),
            tier,
        };
        if !entry.is_valid() {
            return Err(TableError::Invalid {
                line: line_no,
                message: format!(
                    "字={} 音码={:?} 形码={:?} 分级={}",
                    entry.ch, entry.yin, entry.xing, entry.tier
                ),
            });
        }
        let key = (entry.ch, entry.yin.clone());
        if seen.insert(key, ()).is_some() {
            return Err(TableError::Duplicate {
                line: line_no,
                key: format!("字={} 音码={}", entry.ch, entry.yin),
            });
        }
        entries.push(entry);
    }
    if entries.is_empty() {
        return Err(TableError::Empty);
    }
    Ok(entries)
}

fn parse_char_freq(text: &str) -> Result<HashMap<char, f64>, TableError> {
    let mut map: HashMap<char, f64> = HashMap::new();
    for (idx, raw) in text.split('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            return Err(TableError::Parse {
                line: line_no,
                message: format!("字频行需要 2 列（字、频次），实际 {} 列", cols.len()),
            });
        }
        let mut chars = cols[0].chars();
        let ch = match (chars.next(), chars.next()) {
            (Some(c), None) => c,
            _ => {
                return Err(TableError::Parse {
                    line: line_no,
                    message: format!("字频第一列必须是单个字符: {:?}", cols[0]),
                })
            }
        };
        let freq: f64 = cols[1].trim().parse().map_err(|_| TableError::Parse {
            line: line_no,
            message: format!("字频必须是数字: {:?}", cols[1]),
        })?;
        if !(freq > 0.0) || !freq.is_finite() {
            return Err(TableError::Invalid {
                line: line_no,
                message: format!("字频必须为正数: {freq}"),
            });
        }
        if map.insert(ch, freq).is_some() {
            return Err(TableError::Duplicate {
                line: line_no,
                key: format!("字={ch}"),
            });
        }
    }
    Ok(map)
}

impl CharTable {
    pub fn load(base_table: &Path, char_freq: &Path) -> Result<Self, TableError> {
        let base_text = std::fs::read_to_string(base_table)
            .map_err(|e| TableError::Io(format!("{}: {e}", base_table.display())))?;
        let freq_text = std::fs::read_to_string(char_freq)
            .map_err(|e| TableError::Io(format!("{}: {e}", char_freq.display())))?;
        Self::from_tsv(&base_text, &freq_text)
    }

    pub fn from_tsv(base_text: &str, char_freq_text: &str) -> Result<Self, TableError> {
        let entries = parse_entries(base_text)?;
        let freqs = parse_char_freq(char_freq_text)?;

        let mut grouped: BTreeMap<char, (String, u8, Vec<String>)> = BTreeMap::new();
        for entry in entries {
            match grouped.get_mut(&entry.ch) {
                Some((shape, tier, readings)) => {
                    if *shape != entry.xing || *tier != entry.tier {
                        return Err(TableError::Format(format!(
                            "字 {} 的形码或分级在不同读音行中不一致",
                            entry.ch
                        )));
                    }
                    if !readings.contains(&entry.yin) {
                        readings.push(entry.yin.clone());
                    }
                }
                None => {
                    grouped.insert(entry.ch, (entry.xing, entry.tier, vec![entry.yin]));
                }
            }
        }

        let chars: Vec<CharInfo> = grouped
            .into_iter()
            .map(|(ch, (shape, tier, readings))| {
                let freq = freqs.get(&ch).copied().unwrap_or(1.0);
                CharInfo {
                    ch,
                    shape,
                    readings,
                    tier,
                    freq,
                }
            })
            .collect();

        let mut by_char: HashMap<char, usize> = HashMap::with_capacity(chars.len());
        let mut by_code: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, info) in chars.iter().enumerate() {
            by_char.insert(info.ch, idx);
            for code in &info.readings {
                by_code.entry(code.clone()).or_default().push(idx);
            }
        }
        for bucket in by_code.values_mut() {
            bucket.sort_by(|&a, &b| {
                chars[b]
                    .freq
                    .total_cmp(&chars[a].freq)
                    .then_with(|| chars[a].ch.cmp(&chars[b].ch))
            });
        }
        let total_freq: f64 = chars.iter().map(|c| c.freq).sum();
        if chars.is_empty() {
            return Err(TableError::Empty);
        }
        Ok(Self {
            chars,
            by_char,
            by_code,
            total_freq,
        })
    }

    pub fn get(&self, ch: char) -> Option<&CharInfo> {
        self.by_char.get(&ch).map(|&idx| &self.chars[idx])
    }

    pub fn by_code(&self, code: &str) -> &[usize] {
        self.by_code.get(code).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn char_at(&self, idx: usize) -> &CharInfo {
        &self.chars[idx]
    }

    pub fn chars(&self) -> &[CharInfo] {
        &self.chars
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn total_freq(&self) -> f64 {
        self.total_freq
    }
}

/// 前端从后端拿到的候选视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub hint: Option<String>,
    /// 该候选消费了当前输入缓冲的多少个键。等于缓冲长度表示完整消费；
    /// 小于缓冲长度表示前端要把已选文本暂存、保留剩余输入继续组合。
    pub consumed: usize,
    /// 预测候选补出的音码键（例如 `qrml` 预测 `权力` 时补出 `i`）。
    /// 普通完整候选和前缀候选为 `None`。
    pub predicted: Option<String>,
    /// 该候选的分词（词 token 的文本序列），供用户记忆/后续评分使用。
    pub segments: Vec<String>,
    /// 该候选的基础双拼码（去掉形码），供用户自组词保存。
    pub base: Option<String>,
}

/// 前端到后端的接口：把当前输入和光标位置交给后端，拿回候选。
pub trait Backend {
    fn candidates(&self, input: &str) -> Vec<Candidate>;

    /// 带光标位置的候选查询。`caret` 是输入中的字节偏移，且应落在字符边界。
    /// 简单后端可以不关心光标；需要裁剪提示的后端覆盖这个方法。
    fn candidates_at(&self, input: &str, caret: usize) -> Vec<Candidate> {
        let _ = caret;
        self.candidates(input)
    }

    /// 一次完整组合上屏后，把选择信息交给后端学习。默认不记录。
    fn learn_commit(&self, _record: &LearningRecord) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "# 字\t音码\t形码\t分级\n\
比\tbi\tbb\t1\n\
俾\tbi\tru\t2\n\
毙\tbi\tbb\t1\n\
笔\tbi\tvm\t1\n\
长\tih\tpn\t1\n\
长\tvh\tpn\t1\n";

    const FREQ: &str = "# 字\t频次\n\
比\t100\n\
俾\t5\n\
毙\t20\n\
笔\t30\n\
长\t50\n";

    #[test]
    fn char_table_aggregates_readings_and_freqs() {
        let t = CharTable::from_tsv(BASE, FREQ).expect("table");
        assert_eq!(t.len(), 5);
        let bi = t.get('比').unwrap();
        assert_eq!(bi.shape, "bb");
        assert_eq!(bi.readings, vec!["bi".to_string()]);
        assert_eq!(bi.freq, 100.0);
        let chang = t.get('长').unwrap();
        assert_eq!(chang.readings.len(), 2);
        let by_bi = t.by_code("bi");
        assert_eq!(by_bi.len(), 4);
        assert_eq!(t.char_at(by_bi[0]).ch, '比');
        // 比 100, 笔 30, 毙 20, 俾 5 → 按字频降序
        let order: Vec<char> = by_bi.iter().map(|&i| t.char_at(i).ch).collect();
        assert_eq!(order, vec!['比', '笔', '毙', '俾']);
        assert_eq!(t.total_freq(), 205.0);
    }

    #[test]
    fn missing_char_freq_falls_back_to_one() {
        let t = CharTable::from_tsv(BASE, "# 字\t频次\n比\t100\n").unwrap();
        assert_eq!(t.get('俾').unwrap().freq, 1.0);
        assert_eq!(t.len(), 5);
    }

    #[test]
    fn invalid_rows_are_rejected() {
        assert!(matches!(
            CharTable::from_tsv("比\tb\tbb\t1\n", FREQ),
            Err(TableError::Invalid { .. })
        ));
        assert!(matches!(
            CharTable::from_tsv("比\tbi\tbb\n", FREQ),
            Err(TableError::Parse { .. })
        ));
        assert!(matches!(
            CharTable::from_tsv("比\tbi\tbb\t4\n", FREQ),
            Err(TableError::Invalid { .. })
        ));
        assert!(matches!(
            CharTable::from_tsv("比\tbi\tbb\t1\n比\tbi\tbb\t1\n", FREQ),
            Err(TableError::Duplicate { .. })
        ));
        assert!(matches!(
            CharTable::from_tsv("  \n", FREQ),
            Err(TableError::Empty)
        ));
        assert!(matches!(
            CharTable::from_tsv(BASE, "# freq\n比\t0\n"),
            Err(TableError::Invalid { .. })
        ));
    }

    #[test]
    fn inconsistent_shape_across_readings_is_rejected() {
        let text = "长\tih\tpn\t1\n长\tvh\txx\t1\n";
        assert!(matches!(
            CharTable::from_tsv(text, FREQ),
            Err(TableError::Format(_))
        ));
    }
}
