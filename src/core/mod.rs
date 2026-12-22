use std::collections::HashSet;
use std::fmt;
use std::path::Path;

/// 基础码表里的一条记录：单字 + 一个读音 + 一个形码 + 分级。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub ch: char,
    pub yin: String,
    pub xing: String,
    pub tier: u8,
}

impl Entry {
    /// 全码 = 音码 + 形码。
    pub fn full_code(&self) -> String {
        let mut s = String::with_capacity(self.yin.len() + self.xing.len());
        s.push_str(&self.yin);
        s.push_str(&self.xing);
        s
    }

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
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TableError::Io(msg) => write!(f, "读取码表失败: {msg}"),
            TableError::Parse { line, message } => {
                write!(f, "码表第 {line} 行格式错误: {message}")
            }
            TableError::Invalid { line, message } => {
                write!(f, "码表第 {line} 行不合法: {message}")
            }
            TableError::Duplicate { line, key } => {
                write!(f, "码表第 {line} 行与前面重复: {key}")
            }
            TableError::Empty => write!(f, "码表为空"),
        }
    }
}

impl std::error::Error for TableError {}

/// M1 核心：只做「单字 + 前缀查询」，不做多字切分。
#[derive(Debug, Clone, Default)]
pub struct CodeTable {
    entries: Vec<Entry>,
}

impl CodeTable {
    pub fn load(path: &Path) -> Result<Self, TableError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        Self::parse_str(&text)
    }

    pub fn parse_str(text: &str) -> Result<Self, TableError> {
        let mut entries: Vec<Entry> = Vec::new();
        let mut seen: HashSet<(char, String)> = HashSet::new();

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
            if !seen.insert(key) {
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
        Ok(Self { entries })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 单字前缀查询：返回所有全码以 `prefix` 开头的候选。
    ///
    /// 排序：分级升序 → 全码升序 → 字码点升序；同一字在同一前缀下只保留一条。
    /// 核心只做单字，不分析多字或编码切分；空输入返回空列表，不匹配的输入同样返回空。
    pub fn query(&self, prefix: &str) -> Vec<Entry> {
        if prefix.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| e.full_code().starts_with(prefix))
            .collect();
        hits.sort_by(|a, b| {
            a.tier
                .cmp(&b.tier)
                .then_with(|| a.full_code().cmp(&b.full_code()))
                .then_with(|| a.ch.cmp(&b.ch))
        });

        let mut seen: HashSet<char> = HashSet::new();
        let mut out: Vec<Entry> = Vec::with_capacity(hits.len());
        for e in hits {
            if seen.insert(e.ch) {
                out.push(e.clone());
            }
        }
        out
    }
}

/// 前端从后端拿到的候选视图：只含显示所需的文本和可选提示。
/// M1 后端返回的是单字；前端不假设候选一定是一个字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub hint: Option<String>,
}

/// 前端到后端的唯一接口：把当前输入原样交给后端，拿回候选。
///
/// 输入是否为空、过长、含非预期字符、是否多字，全部由后端自行处理；
/// 前端不做校验、截断或改写。空输入返回空列表。
pub trait Backend {
    fn candidates(&self, input: &str) -> Vec<Candidate>;
}

impl Backend for CodeTable {
    fn candidates(&self, input: &str) -> Vec<Candidate> {
        let normalized = input.to_ascii_lowercase();
        self.query(&normalized)
            .into_iter()
            .map(|entry| Candidate {
                text: entry.ch.to_string(),
                hint: if entry.xing.is_empty() {
                    None
                } else {
                    Some(entry.xing)
                },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# 字\t音码\t形码\t分级\n\
比\tbi\tbb\t1\n\
俾\tbi\tru\t2\n\
毙\tbi\tbb\t1\n\
笔\tbi\tvm\t1\n\
长\tih\tpn\t1\n\
长\tvh\tpn\t1\n\
那\tna\tsl\t1\n\
那\tnw\tsl\t1\n";

    fn table() -> CodeTable {
        CodeTable::parse_str(SAMPLE).expect("sample table")
    }

    #[test]
    fn parse_and_count() {
        let t = table();
        assert_eq!(t.len(), 8);
        assert_eq!(t.entries()[0].ch, '比');
    }

    #[test]
    fn prefix_query_orders_by_tier_then_code_then_codepoint() {
        let t = table();
        let got: Vec<char> = t.query("bi").iter().map(|e| e.ch).collect();
        // tier 1: 比(bibb), 毙(bibb), 笔(bivm); tier 2: 俾(biru)
        assert_eq!(got, vec!['比', '毙', '笔', '俾']);
    }

    #[test]
    fn three_and_four_key_prefix_filter() {
        let t = table();
        let got: Vec<char> = t.query("bib").iter().map(|e| e.ch).collect();
        assert_eq!(got, vec!['比', '毙']);
        let got: Vec<char> = t.query("bibb").iter().map(|e| e.ch).collect();
        assert_eq!(got, vec!['比', '毙']);
        let got: Vec<char> = t.query("biru").iter().map(|e| e.ch).collect();
        assert_eq!(got, vec!['俾']);
    }

    #[test]
    fn dedupe_same_char_with_multiple_readings() {
        let t = table();
        // 那 has readings na (nasl) and nw (nwsl); one-key prefix "n" matches both.
        let got: Vec<Entry> = t.query("n");
        assert_eq!(got.iter().filter(|e| e.ch == '那').count(), 1);
        assert_eq!(
            t.query("na").iter().map(|e| e.ch).collect::<Vec<_>>(),
            vec!['那']
        );
        assert_eq!(
            t.query("nw").iter().map(|e| e.ch).collect::<Vec<_>>(),
            vec!['那']
        );
    }

    #[test]
    fn backend_contract_is_permissive() {
        let t = table();
        assert!(t.query("").is_empty());
        // 空输入、超过 4 键、非法字符、空串组合都由后端决定：返回空候选而不是报错。
        for bad in ["", "bibib", "b1", "!", "  ", "b b"] {
            assert!(
                t.candidates(bad).is_empty(),
                "expected no candidates for {bad:?}"
            );
        }
        let got = t.candidates("BI");
        let texts: Vec<&str> = got.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["比", "毙", "笔", "俾"]);
        assert_eq!(got[0].hint.as_deref(), Some("bb"));
        assert_eq!(got[1].hint.as_deref(), Some("bb"));
        assert_eq!(got[2].hint.as_deref(), Some("vm"));
        assert_eq!(got[3].hint.as_deref(), Some("ru"));
    }

    #[test]
    fn invalid_rows_are_rejected() {
        assert!(matches!(
            CodeTable::parse_str("比\tb\tbb\t1\n"),
            Err(TableError::Invalid { .. })
        ));
        assert!(matches!(
            CodeTable::parse_str("比\tbi\tbb\n"),
            Err(TableError::Parse { .. })
        ));
        assert!(matches!(
            CodeTable::parse_str("比\tbi\tbb\t4\n"),
            Err(TableError::Invalid { .. })
        ));
        assert!(matches!(
            CodeTable::parse_str("比\tbi\tbb\t1\n比\tbi\tbb\t1\n"),
            Err(TableError::Duplicate { .. })
        ));
        assert!(matches!(
            CodeTable::parse_str("  \n"),
            Err(TableError::Empty)
        ));
    }
}
