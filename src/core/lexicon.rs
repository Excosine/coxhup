use std::collections::HashMap;
use std::path::Path;

use crate::core::TableError;

/// 词条：词文本和词频权重。每个字的读音由词表的基础码（`Lexicon::by_base` 的键）决定，
/// 形码从字表按字查。
#[derive(Debug, Clone)]
pub struct WordEntry {
    pub text: String,
    pub weight: f64,
}

/// 词表：按基础双拼码（所有字的 2 键双拼拼接）索引的桶。
///
/// 数据文件已经由构建工具按 `(词, 音码)` 去重；这里不再做重复检测。
#[derive(Debug, Clone)]
pub struct Lexicon {
    by_base: HashMap<String, Vec<WordEntry>>,
    /// 所有基础码键排序后的副本，用于“部分基础码前缀”查询（预测早期剪枝）。
    sorted_bases: Vec<String>,
    total_weight: f64,
    len: usize,
}

impl Lexicon {
    pub fn load(path: &Path) -> Result<Self, TableError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, TableError> {
        let mut by_base: HashMap<String, Vec<WordEntry>> = HashMap::new();
        let mut total_weight = 0.0f64;
        let mut len = 0usize;

        for (idx, raw) in text.split('\n').enumerate() {
            let line_no = idx + 1;
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() != 3 {
                return Err(TableError::Parse {
                    line: line_no,
                    message: format!("词表需要 3 列（词、音码、频次），实际 {} 列", cols.len()),
                });
            }
            let text_col = cols[0];
            let char_len = text_col.chars().count();
            if !(2..=4).contains(&char_len) {
                return Err(TableError::Invalid {
                    line: line_no,
                    message: format!("词长必须在 2..=4: {text_col:?}"),
                });
            }
            let codes: Vec<&str> = cols[1].split_whitespace().collect();
            if codes.len() != char_len {
                return Err(TableError::Invalid {
                    line: line_no,
                    message: format!(
                        "音码数量 {} 与字数 {} 不一致: {text_col:?}",
                        codes.len(),
                        char_len
                    ),
                });
            }
            let mut base = String::with_capacity(char_len * 2);
            for code in &codes {
                if code.len() != 2 || !code.bytes().all(|b| b.is_ascii_lowercase()) {
                    return Err(TableError::Invalid {
                        line: line_no,
                        message: format!("音码必须是 2 个小写字母: {code:?}"),
                    });
                }
                base.push_str(code);
            }
            let weight: f64 = cols[2].trim().parse().map_err(|_| TableError::Parse {
                line: line_no,
                message: format!("词频必须是数字: {:?}", cols[2]),
            })?;
            if !(weight > 0.0) || !weight.is_finite() {
                return Err(TableError::Invalid {
                    line: line_no,
                    message: format!("词频必须为正数: {weight}"),
                });
            }
            total_weight += weight;
            len += 1;
            by_base.entry(base).or_default().push(WordEntry {
                text: text_col.to_string(),
                weight,
            });
        }

        if len == 0 {
            return Err(TableError::Empty);
        }
        for bucket in by_base.values_mut() {
            bucket.sort_by(|a, b| {
                b.weight
                    .total_cmp(&a.weight)
                    .then_with(|| a.text.cmp(&b.text))
            });
        }
        let mut sorted_bases: Vec<String> = by_base.keys().cloned().collect();
        sorted_bases.sort();
        Ok(Self {
            by_base,
            sorted_bases,
            total_weight,
            len,
        })
    }

    pub fn words_for_base(&self, base: &str) -> &[WordEntry] {
        self.by_base.get(base).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 返回所有以 `prefix` 开头的基础码键（排序序）。用于预测时只查看真实词表
    /// 中可能存在的前缀，而不是逐个补第二键后完整解码。
    pub fn bases_with_prefix(&self, prefix: &str) -> Vec<&str> {
        let start = self
            .sorted_bases
            .partition_point(|base| base.as_str() < prefix);
        self.sorted_bases[start..]
            .iter()
            .take_while(|base| base.starts_with(prefix))
            .map(String::as_str)
            .collect()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn total_weight(&self) -> f64 {
        self.total_weight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_words_and_index_by_base() {
        let text = "# 词\t音码\t频次\n比如\tbi ru\t500\n俾谁\tbi uw\t10\n比我\tbi wo\t20\n";
        let l = Lexicon::parse(text).unwrap();
        assert_eq!(l.len(), 3);
        let base = l.words_for_base("biru");
        assert_eq!(base.len(), 1);
        assert_eq!(base[0].text, "比如");
        assert_eq!(base[0].weight, 500.0);
        assert_eq!(l.words_for_base("biuw").len(), 1);
        assert!(l.words_for_base("xxxx").is_empty());
        assert_eq!(l.total_weight(), 530.0);
        assert_eq!(l.bases_with_prefix("bir"), vec!["biru"]);
        assert_eq!(l.bases_with_prefix("bi"), vec!["biru", "biuw", "biwo"]);
    }

    #[test]
    fn bucket_is_sorted_by_weight() {
        let text = "甲乙\tbi ru\t10\n丙丁\tbi ru\t100\n";
        let l = Lexicon::parse(text).unwrap();
        let bucket = l.words_for_base("biru");
        assert_eq!(bucket[0].text, "丙丁");
        assert_eq!(bucket[1].text, "甲乙");
    }

    #[test]
    fn rejects_bad_rows() {
        assert!(matches!(
            Lexicon::parse("比如\tbi\t100\n"),
            Err(TableError::Invalid { .. })
        ));
        assert!(matches!(
            Lexicon::parse("比如\tbi ru\n"),
            Err(TableError::Parse { .. })
        ));
        assert!(matches!(
            Lexicon::parse("比如\tb ru\t1\n"),
            Err(TableError::Invalid { .. })
        ));
        assert!(matches!(
            Lexicon::parse("比\tbi\t1\n"),
            Err(TableError::Invalid { .. })
        ));
        assert!(matches!(Lexicon::parse("  \n"), Err(TableError::Empty)));
    }
}
