use std::collections::HashMap;
use std::path::Path;

use crate::core::{PrefixTree, TableError};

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
    /// 所有基础码键排序后的副本，也是前缀树 terminal 下标对应的基表。
    sorted_bases: Vec<String>,
    /// 只读基础双拼前缀树；不存词频，不展开形码组合。
    tree: PrefixTree,
    max_word_len: usize,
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
        Self::parse_internal(text, true)
    }

    /// 加载词表但不构建前缀树（由外部发布构建的前缀树文件稍后挂载）。
    pub fn load_with_tree(path: &Path, tree_path: &Path) -> Result<Self, TableError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        let mut lex = Self::parse_internal(&text, false)?;
        let tree = PrefixTree::load(tree_path)?;
        let expected_hash = PrefixTree::bases_hash(&lex.sorted_bases);
        if tree.base_count() != lex.sorted_bases.len() || tree.base_hash() != expected_hash {
            return Err(TableError::Format(format!(
                "前缀树与词表不配套: 树 base_count={} hash={:016x}，词表 base_count={} hash={:016x}",
                tree.base_count(),
                tree.base_hash(),
                lex.sorted_bases.len(),
                expected_hash
            )));
        }
        lex.tree = tree;
        Ok(lex)
    }

    fn parse_internal(text: &str, build_tree: bool) -> Result<Self, TableError> {
        let mut by_base: HashMap<String, Vec<WordEntry>> = HashMap::new();
        let mut total_weight = 0.0f64;
        let mut len = 0usize;
        let mut max_word_len = 0usize;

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
            if !(2..=8).contains(&char_len) {
                return Err(TableError::Invalid {
                    line: line_no,
                    message: format!("词长必须在 2..=8: {text_col:?}"),
                });
            }
            max_word_len = max_word_len.max(char_len);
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
        let tree = if build_tree {
            PrefixTree::build(&sorted_bases)
        } else {
            // 占位；load_with_tree 会立即用文件中的树替换。
            PrefixTree::build(&[])
        };
        Ok(Self {
            by_base,
            sorted_bases,
            tree,
            max_word_len,
            total_weight,
            len,
        })
    }

    pub fn words_for_base(&self, base: &str) -> &[WordEntry] {
        // 基础树是完整基础码的结构权威；它通过 terminal 给出排序基础码下标，
        // 再映射到词桶。树不合法时不会凭 HashMap 凭空虚造词条。
        let Some(idx) = self.tree.terminal_for_base(base) else {
            return &[];
        };
        let Some(key) = self.sorted_bases.get(idx as usize) else {
            return &[];
        };
        self.by_base.get(key).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 返回所有以 `prefix` 开头的基础码键（排序序）。由前缀树遍历得到终结点。
    /// 用于预测时只查看真实词表中可能存在的前缀，而不是逐个补第二键后完整解码。
    pub fn bases_with_prefix(&self, prefix: &str) -> Vec<&str> {
        self.tree
            .terminal_indexes_with_prefix(prefix)
            .into_iter()
            .filter_map(|idx| self.sorted_bases.get(idx as usize).map(String::as_str))
            .collect()
    }

    pub fn has_base_prefix(&self, prefix: &str) -> bool {
        self.tree.has_prefix(prefix)
    }

    /// 是否存在某个完整基础码以 `prefix` 开头且总长度为 `total_len`。
    pub fn has_base_of_length_with_prefix(&self, prefix: &str, total_len: usize) -> bool {
        self.tree.has_terminal_at_depth(prefix, total_len)
    }

    pub fn max_word_len(&self) -> usize {
        self.max_word_len
    }

    pub fn tree(&self) -> &PrefixTree {
        &self.tree
    }

    pub fn save_tree(&self, path: &Path) -> Result<(), TableError> {
        self.tree.save(path)
    }

    /// 所有基础码（排序序）。用于构建/校验。
    pub fn bases(&self) -> &[String] {
        &self.sorted_bases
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
    fn prefix_tree_artifact_round_trip() {
        let text = "比如\tbi ru\t500\n俾谁\tbi uw\t10\n比我\tbi wo\t20\n";
        let lex = Lexicon::parse(text).unwrap();
        let dir = std::env::temp_dir();
        let stem = format!("coxhup-lex-tree-{}", std::process::id());
        let tsv = dir.join(format!("{stem}.tsv"));
        let tree = dir.join(format!("{stem}.bin"));
        std::fs::write(&tsv, text).unwrap();
        lex.save_tree(&tree).unwrap();
        let loaded = Lexicon::load_with_tree(&tsv, &tree).unwrap();
        assert_eq!(loaded.bases(), lex.bases());
        assert_eq!(loaded.words_for_base("biru")[0].text, "比如");
        assert_eq!(loaded.bases_with_prefix("bir"), vec!["biru"]);
        let _ = std::fs::remove_file(tsv);
        let _ = std::fs::remove_file(tree);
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
