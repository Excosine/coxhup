use std::collections::HashMap;
use std::path::Path;

use crate::core::{PrefixTree, TableError};

const COMPACT_MAGIC: &[u8; 4] = b"CXLB";
const COMPACT_VERSION: u32 = 1;

/// 词表条目的借用视图。文本来自词表的紧凑文本池，不复制。
#[derive(Debug, Clone, Copy)]
pub struct WordView<'a> {
    pub text: &'a str,
    pub weight: f64,
}

#[derive(Debug, Clone, Copy)]
struct CompactWord {
    text_offset: u32,
    text_len: u32,
    weight: f64,
}

struct TempWord {
    text: String,
    weight: f64,
}

/// 词表：按基础双拼码（所有字的 2 键双拼拼接）索引的桶。
///
/// 词文本、基础码、桶边界、词范围和词频都使用紧凑数组保存；
/// 前缀树的 terminal 下标直接作为 `word_ranges` 的下标。
#[derive(Debug, Clone)]
pub struct Lexicon {
    base_blob: Vec<u8>,
    base_offsets: Vec<u32>,
    word_ranges: Vec<(u32, u32)>,
    words: Vec<CompactWord>,
    text_blob: Vec<u8>,
    /// 按基础码字节长度分组的下标，替代前缀树的“指定长度终点”查询。
    base_by_length: Vec<Vec<u32>>,
    /// 精确基础码 -> 下标的小型开放寻址表（值为下标 + 1，0 为空）。
    exact_index: Vec<u32>,
    /// 发布加载时可以为空；查询会回退到有序基础码的二分查找。
    tree: Option<PrefixTree>,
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

    /// 加载 TSV 词表并挂载外部前缀树（兼容路径，用于测试和构建）。
    pub fn load_with_tree(path: &Path, tree_path: &Path) -> Result<Self, TableError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        let mut lex = Self::parse_internal(&text, false)?;
        let tree = PrefixTree::load(tree_path)?;
        lex.attach_tree(tree)?;
        Ok(lex)
    }

    /// 加载发布用的紧凑词表，并挂载前缀树。
    pub fn load_compact_with_tree(path: &Path, tree_path: &Path) -> Result<Self, TableError> {
        let bytes =
            std::fs::read(path).map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        let mut lex = Self::parse_compact(&bytes)?;
        let tree = PrefixTree::load(tree_path)?;
        lex.attach_tree(tree)?;
        Ok(lex)
    }

    /// 加载紧凑词表，不构建前缀树；查询使用有序基础码二分查找。
    pub fn load_compact(path: &Path) -> Result<Self, TableError> {
        let bytes =
            std::fs::read(path).map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        Self::parse_compact(&bytes)
    }

    fn parse_internal(text: &str, build_tree: bool) -> Result<Self, TableError> {
        let mut by_base: HashMap<String, Vec<TempWord>> = HashMap::new();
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
            by_base.entry(base).or_default().push(TempWord {
                text: text_col.to_string(),
                weight,
            });
        }

        if len == 0 {
            return Err(TableError::Empty);
        }
        let mut sorted_bases: Vec<String> = by_base.keys().cloned().collect();
        sorted_bases.sort();
        let mut base_blob = Vec::new();
        let mut base_offsets = Vec::with_capacity(sorted_bases.len() + 1);
        base_offsets.push(0);
        let mut word_ranges = Vec::with_capacity(sorted_bases.len());
        let mut words = Vec::with_capacity(len);
        let mut text_blob = Vec::new();

        for base in &sorted_bases {
            base_blob.extend_from_slice(base.as_bytes());
            base_offsets.push(compact_u32(base_blob.len(), "基础码文本过大")?);
            let mut bucket = by_base.remove(base).unwrap_or_default();
            bucket.sort_by(|a, b| {
                b.weight
                    .total_cmp(&a.weight)
                    .then_with(|| a.text.cmp(&b.text))
            });
            let start = compact_u32(words.len(), "词条数量过大")?;
            for entry in bucket {
                let text_offset = compact_u32(text_blob.len(), "词文本过大")?;
                text_blob.extend_from_slice(entry.text.as_bytes());
                let text_len = compact_u32(entry.text.len(), "单词文本过长")?;
                words.push(CompactWord {
                    text_offset,
                    text_len,
                    weight: entry.weight,
                });
            }
            word_ranges.push((start, compact_u32(words.len(), "词条数量过大")?));
        }

        let tree = if build_tree {
            Some(PrefixTree::build(&sorted_bases))
        } else {
            None
        };
        let mut lex = Self {
            base_blob,
            base_offsets,
            word_ranges,
            words,
            text_blob,
            base_by_length: Vec::new(),
            exact_index: Vec::new(),
            tree,
            max_word_len,
            total_weight,
            len,
        };
        lex.base_by_length = lex.build_base_by_length();
        lex.exact_index = lex.build_exact_index();
        Ok(lex)
    }

    fn parse_compact(bytes: &[u8]) -> Result<Self, TableError> {
        if bytes.len() < 44 || !bytes.starts_with(COMPACT_MAGIC) {
            return Err(TableError::Format("不是 coxhup 紧凑词表".to_string()));
        }
        let mut cursor = 4usize;
        let version = take_u32(bytes, &mut cursor)?;
        if version != COMPACT_VERSION {
            return Err(TableError::Format(format!("不支持紧凑词表版本: {version}")));
        }
        let base_count = take_u32(bytes, &mut cursor)? as usize;
        let word_count = take_u32(bytes, &mut cursor)? as usize;
        let max_word_len = take_u32(bytes, &mut cursor)? as usize;
        let total_weight = take_f64(bytes, &mut cursor)?;
        let stored_hash = take_u64(bytes, &mut cursor)?;
        let base_blob_len = take_u32(bytes, &mut cursor)? as usize;
        let text_blob_len = take_u32(bytes, &mut cursor)? as usize;

        let mut base_offsets = Vec::with_capacity(base_count.saturating_add(1));
        for _ in 0..=base_count {
            base_offsets.push(take_u32(bytes, &mut cursor)?);
        }
        let mut word_ranges = Vec::with_capacity(base_count);
        for _ in 0..base_count {
            let start = take_u32(bytes, &mut cursor)?;
            let end = take_u32(bytes, &mut cursor)?;
            word_ranges.push((start, end));
        }
        let mut words = Vec::with_capacity(word_count);
        for _ in 0..word_count {
            let text_offset = take_u32(bytes, &mut cursor)?;
            let text_len = take_u32(bytes, &mut cursor)?;
            let weight = take_f64(bytes, &mut cursor)?;
            words.push(CompactWord {
                text_offset,
                text_len,
                weight,
            });
        }
        let base_blob = take_bytes(bytes, &mut cursor, base_blob_len)?.to_vec();
        let text_blob = take_bytes(bytes, &mut cursor, text_blob_len)?.to_vec();
        if cursor != bytes.len() {
            return Err(TableError::Format("紧凑词表尾部有多余数据".to_string()));
        }
        if base_offsets.first().copied() != Some(0)
            || base_offsets.last().copied() != Some(base_blob.len() as u32)
        {
            return Err(TableError::Format("紧凑词表基础码边界错误".to_string()));
        }
        for window in base_offsets.windows(2) {
            if window[0] > window[1] || window[1] as usize > base_blob.len() {
                return Err(TableError::Format("紧凑词表基础码边界越界".to_string()));
            }
        }
        for (start, end) in &word_ranges {
            if start > end || *end as usize > words.len() {
                return Err(TableError::Format("紧凑词表词范围越界".to_string()));
            }
        }
        for word in &words {
            let start = word.text_offset as usize;
            let end = start
                .checked_add(word.text_len as usize)
                .ok_or_else(|| TableError::Format("紧凑词表文本偏移溢出".to_string()))?;
            if end > text_blob.len() {
                return Err(TableError::Format("紧凑词表文本越界".to_string()));
            }
        }
        let mut lex = Self {
            base_blob,
            base_offsets,
            word_ranges,
            words,
            text_blob,
            base_by_length: Vec::new(),
            exact_index: Vec::new(),
            tree: None,
            max_word_len,
            total_weight,
            len: word_count,
        };
        let hash = lex.base_hash();
        if hash != stored_hash {
            return Err(TableError::Format("紧凑词表基础码校验失败".to_string()));
        }
        lex.base_by_length = lex.build_base_by_length();
        lex.exact_index = lex.build_exact_index();
        Ok(lex)
    }

    fn attach_tree(&mut self, tree: PrefixTree) -> Result<(), TableError> {
        let expected_hash = self.base_hash();
        if tree.base_count() != self.base_offsets.len().saturating_sub(1)
            || tree.base_hash() != expected_hash
        {
            return Err(TableError::Format(format!(
                "前缀树与词表不配套: 树 base_count={} hash={:016x}，词表 base_count={} hash={:016x}",
                tree.base_count(),
                tree.base_hash(),
                self.base_offsets.len().saturating_sub(1),
                expected_hash
            )));
        }
        self.tree = Some(tree);
        Ok(())
    }

    fn base_bytes(&self, idx: usize) -> Option<&[u8]> {
        let start = *self.base_offsets.get(idx)? as usize;
        let end = *self.base_offsets.get(idx + 1)? as usize;
        self.base_blob.get(start..end)
    }

    fn base_at(&self, idx: usize) -> Option<&str> {
        std::str::from_utf8(self.base_bytes(idx)?).ok()
    }

    fn base_strings(&self) -> impl Iterator<Item = &str> + '_ {
        (0..self.base_offsets.len().saturating_sub(1)).filter_map(|idx| self.base_at(idx))
    }

    fn base_hash(&self) -> u64 {
        PrefixTree::bases_hash_iter(self.base_strings())
    }

    fn build_base_by_length(&self) -> Vec<Vec<u32>> {
        let max_len = self.max_word_len.saturating_mul(2);
        let mut out = vec![Vec::new(); max_len + 1];
        for idx in 0..self.base_offsets.len().saturating_sub(1) {
            let len = self
                .base_offsets
                .get(idx + 1)
                .copied()
                .unwrap_or(0)
                .saturating_sub(self.base_offsets[idx]) as usize;
            if len < out.len() {
                out[len].push(idx as u32);
            }
        }
        out
    }

    fn build_exact_index(&self) -> Vec<u32> {
        let count = self.base_offsets.len().saturating_sub(1);
        let capacity = count.saturating_mul(2).next_power_of_two().max(16);
        let mut table = vec![0u32; capacity];
        let mask = capacity - 1;
        for idx in 0..count {
            let Some(base) = self.base_bytes(idx) else {
                continue;
            };
            let mut slot = base_hash_bytes(base) as usize & mask;
            while table[slot] != 0 {
                slot = (slot + 1) & mask;
            }
            table[slot] = idx as u32 + 1;
        }
        table
    }

    fn base_index(&self, base: &str) -> Option<usize> {
        if self.exact_index.is_empty() {
            return None;
        }
        let mask = self.exact_index.len() - 1;
        let bytes = base.as_bytes();
        let mut slot = base_hash_bytes(bytes) as usize & mask;
        loop {
            let entry = self.exact_index[slot];
            if entry == 0 {
                return None;
            }
            let idx = (entry - 1) as usize;
            if self.base_bytes(idx) == Some(bytes) {
                return Some(idx);
            }
            slot = (slot + 1) & mask;
        }
    }

    fn lower_bound(&self, prefix: &str) -> usize {
        let count = self.base_offsets.len().saturating_sub(1);
        let (mut lo, mut hi) = (0usize, count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.base_bytes(mid).unwrap_or(b"") < prefix.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn prefix_range(&self, prefix: &str) -> (usize, usize) {
        let count = self.base_offsets.len().saturating_sub(1);
        let start = self.lower_bound(prefix);
        let mut end = start;
        while end < count
            && self
                .base_bytes(end)
                .is_some_and(|base| base.starts_with(prefix.as_bytes()))
        {
            end += 1;
        }
        (start, end)
    }

    fn text_at(&self, word: &CompactWord) -> Option<&str> {
        let start = word.text_offset as usize;
        let end = start.checked_add(word.text_len as usize)?;
        std::str::from_utf8(self.text_blob.get(start..end)?).ok()
    }

    pub fn words_for_base(&self, base: &str) -> Vec<WordView<'_>> {
        let idx = match &self.tree {
            Some(tree) => match tree.terminal_for_base(base) {
                Some(idx) => idx,
                None => return Vec::new(),
            },
            None => match self.base_index(base) {
                Some(idx) => idx as u32,
                None => return Vec::new(),
            },
        };
        let Some(&(start, end)) = self.word_ranges.get(idx as usize) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(end.saturating_sub(start) as usize);
        for word in &self.words[start as usize..end as usize] {
            if let Some(text) = self.text_at(word) {
                out.push(WordView {
                    text,
                    weight: word.weight,
                });
            }
        }
        out
    }

    /// 返回所有以 `prefix` 开头的基础码键（排序序）。由前缀树遍历得到终结点。
    pub fn bases_with_prefix(&self, prefix: &str) -> Vec<&str> {
        if let Some(tree) = &self.tree {
            return tree
                .terminal_indexes_with_prefix(prefix)
                .into_iter()
                .filter_map(|idx| self.base_at(idx as usize))
                .collect();
        }
        let (start, end) = self.prefix_range(prefix);
        (start..end).filter_map(|idx| self.base_at(idx)).collect()
    }

    /// 返回以 `prefix` 开头且长度恰为 `total_len` 的基础码。
    pub fn bases_with_prefix_and_length(&self, prefix: &str, total_len: usize) -> Vec<&str> {
        if let Some(tree) = &self.tree {
            return tree
                .terminal_indexes_with_prefix(prefix)
                .into_iter()
                .filter_map(|idx| self.base_at(idx as usize))
                .filter(|base| base.len() == total_len)
                .collect();
        }
        let Some(indexes) = self.base_by_length.get(total_len) else {
            return Vec::new();
        };
        let (mut lo, mut hi) = (0usize, indexes.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let base = self.base_bytes(indexes[mid] as usize).unwrap_or(b"");
            if base < prefix.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut out = Vec::new();
        for idx in &indexes[lo..] {
            let Some(base) = self.base_at(*idx as usize) else {
                break;
            };
            if !base.starts_with(prefix) {
                break;
            }
            out.push(base);
        }
        out
    }

    pub fn has_base_prefix(&self, prefix: &str) -> bool {
        if let Some(tree) = &self.tree {
            return tree.has_prefix(prefix);
        }
        let count = self.base_offsets.len().saturating_sub(1);
        let start = self.lower_bound(prefix);
        start < count
            && self
                .base_bytes(start)
                .is_some_and(|base| base.starts_with(prefix.as_bytes()))
    }

    /// 是否存在某个完整基础码以 `prefix` 开头且总长度为 `total_len`。
    pub fn has_base_of_length_with_prefix(&self, prefix: &str, total_len: usize) -> bool {
        if let Some(tree) = &self.tree {
            return tree.has_terminal_at_depth(prefix, total_len);
        }
        if total_len < prefix.len() {
            return false;
        }
        let Some(indexes) = self.base_by_length.get(total_len) else {
            return false;
        };
        let (mut lo, mut hi) = (0usize, indexes.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let base = self.base_bytes(indexes[mid] as usize).unwrap_or(b"");
            if base < prefix.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        indexes
            .get(lo)
            .and_then(|idx| self.base_bytes(*idx as usize))
            .is_some_and(|base| base.starts_with(prefix.as_bytes()))
    }

    pub fn max_word_len(&self) -> usize {
        self.max_word_len
    }

    pub fn tree(&self) -> Option<&PrefixTree> {
        self.tree.as_ref()
    }

    pub fn save_tree(&self, path: &Path) -> Result<(), TableError> {
        self.tree
            .as_ref()
            .ok_or_else(|| TableError::Format("当前词表未持有前缀树".to_string()))?
            .save(path)
    }

    /// 写入发布用的紧凑词表文件。
    pub fn save_compact(&self, path: &Path) -> Result<(), TableError> {
        let mut out = Vec::new();
        out.extend_from_slice(COMPACT_MAGIC);
        push_u32(&mut out, COMPACT_VERSION);
        push_u32(
            &mut out,
            compact_u32(self.base_offsets.len() - 1, "基础码数量过大")?,
        );
        push_u32(&mut out, compact_u32(self.words.len(), "词条数量过大")?);
        push_u32(&mut out, compact_u32(self.max_word_len, "词长过大")?);
        out.extend_from_slice(&self.total_weight.to_le_bytes());
        out.extend_from_slice(&self.base_hash().to_le_bytes());
        push_u32(
            &mut out,
            compact_u32(self.base_blob.len(), "基础码文本过大")?,
        );
        push_u32(&mut out, compact_u32(self.text_blob.len(), "词文本过大")?);
        for offset in &self.base_offsets {
            push_u32(&mut out, *offset);
        }
        for (start, end) in &self.word_ranges {
            push_u32(&mut out, *start);
            push_u32(&mut out, *end);
        }
        for word in &self.words {
            push_u32(&mut out, word.text_offset);
            push_u32(&mut out, word.text_len);
            out.extend_from_slice(&word.weight.to_le_bytes());
        }
        out.extend_from_slice(&self.base_blob);
        out.extend_from_slice(&self.text_blob);
        std::fs::write(path, out).map_err(|e| TableError::Io(format!("{}: {e}", path.display())))
    }

    pub fn bases(&self) -> Vec<&str> {
        self.base_strings().collect()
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

fn base_hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn compact_u32(value: usize, message: &str) -> Result<u32, TableError> {
    u32::try_from(value).map_err(|_| TableError::Format(message.to_string()))
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn take_bytes<'a>(bytes: &'a [u8], cursor: &mut usize, len: usize) -> Result<&'a [u8], TableError> {
    let end = cursor
        .checked_add(len)
        .ok_or_else(|| TableError::Format("紧凑词表越界".to_string()))?;
    let slice = bytes
        .get(*cursor..end)
        .ok_or_else(|| TableError::Format("紧凑词表截断".to_string()))?;
    *cursor = end;
    Ok(slice)
}

fn take_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, TableError> {
    let slice = take_bytes(bytes, cursor, 4)?;
    Ok(u32::from_le_bytes(slice.try_into().unwrap()))
}

fn take_u64(bytes: &[u8], cursor: &mut usize) -> Result<u64, TableError> {
    let slice = take_bytes(bytes, cursor, 8)?;
    Ok(u64::from_le_bytes(slice.try_into().unwrap()))
}

fn take_f64(bytes: &[u8], cursor: &mut usize) -> Result<f64, TableError> {
    let slice = take_bytes(bytes, cursor, 8)?;
    Ok(f64::from_le_bytes(slice.try_into().unwrap()))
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
    fn compact_artifact_round_trip() {
        let text = "比如\tbi ru\t500\n俾谁\tbi uw\t10\n比我\tbi wo\t20\n";
        let lex = Lexicon::parse(text).unwrap();
        let dir = std::env::temp_dir();
        let stem = format!("coxhup-lex-compact-{}", std::process::id());
        let compact = dir.join(format!("{stem}.cxlb"));
        let tree = dir.join(format!("{stem}.tree"));
        lex.save_compact(&compact).unwrap();
        lex.save_tree(&tree).unwrap();
        let loaded = Lexicon::load_compact_with_tree(&compact, &tree).unwrap();
        assert_eq!(loaded.bases(), lex.bases());
        assert_eq!(loaded.words_for_base("biru")[0].text, "比如");
        assert_eq!(loaded.words_for_base("biru")[0].weight, 500.0);
        assert_eq!(loaded.bases_with_prefix("bi"), vec!["biru", "biuw", "biwo"]);
        let no_tree = Lexicon::load_compact(&compact).unwrap();
        assert_eq!(no_tree.words_for_base("biru")[0].text, "比如");
        assert_eq!(
            no_tree.bases_with_prefix("bi"),
            vec!["biru", "biuw", "biwo"]
        );
        assert!(no_tree.has_base_prefix("bir"));
        assert!(!no_tree.has_base_prefix("zzz"));
        assert!(no_tree.has_base_of_length_with_prefix("bi", 4));
        assert!(!no_tree.has_base_of_length_with_prefix("bi", 6));
        let _ = std::fs::remove_file(compact);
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
