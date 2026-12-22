pub mod batch;
#[cfg(windows)]
pub mod console;

use crate::core::{CodeTable, Entry};

pub const PAGE_SIZE: usize = 10;
pub const MAX_CODE_LEN: usize = 4;
pub const PAGE_COLUMNS: usize = 5;

/// 虚拟输入法的状态：输入缓冲、已上屏文字、候选页码。
/// 只做单字：缓冲区最长 4 键，一次只解码一个字。
#[derive(Debug, Clone, Default)]
pub struct VirtualIme {
    buffer: String,
    page: usize,
    committed: String,
}

impl VirtualIme {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn buffer(&self) -> &str {
        &self.buffer
    }

    pub fn committed(&self) -> &str {
        &self.committed
    }

    pub fn page(&self) -> usize {
        self.page
    }

    /// 追加一个字母键；达到 4 键或非字母时返回 false 且不改变状态。
    pub fn push_letter(&mut self, c: char) -> bool {
        if !c.is_ascii_alphabetic() || self.buffer.len() >= MAX_CODE_LEN {
            return false;
        }
        self.buffer.push(c.to_ascii_lowercase());
        self.page = 0;
        true
    }

    pub fn backspace(&mut self) -> bool {
        if self.buffer.pop().is_some() {
            self.page = 0;
            true
        } else {
            false
        }
    }

    pub fn clear_buffer(&mut self) -> bool {
        let changed = !self.buffer.is_empty() || self.page != 0;
        self.buffer.clear();
        self.page = 0;
        changed
    }

    pub fn candidates(&self, table: &CodeTable) -> Vec<Entry> {
        if self.buffer.is_empty() {
            Vec::new()
        } else {
            table.query(&self.buffer)
        }
    }

    fn page_count(&self, total: usize) -> usize {
        ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1)
    }

    pub fn next_page(&mut self, table: &CodeTable) -> bool {
        let total = self.candidates(table).len();
        if self.page + 1 < self.page_count(total) {
            self.page += 1;
            true
        } else {
            false
        }
    }

    pub fn prev_page(&mut self) -> bool {
        if self.page > 0 {
            self.page -= 1;
            true
        } else {
            false
        }
    }

    /// 在当前页选择第 `index_in_page` 个候选并上屏（0 基）。
    pub fn select(&mut self, table: &CodeTable, index_in_page: usize) -> Option<char> {
        if index_in_page >= PAGE_SIZE {
            return None;
        }
        let candidates = self.candidates(table);
        let idx = self.page * PAGE_SIZE + index_in_page;
        let entry = candidates.get(idx)?.clone();
        self.committed.push(entry.ch);
        self.buffer.clear();
        self.page = 0;
        Some(entry.ch)
    }

    /// 渲染虚拟输入法界面（纯文本，行间用 `\n`）。
    pub fn render(&self, table: &CodeTable) -> String {
        let mut s = String::new();
        s.push_str("coxhup 虚拟输入法（M1 · 单字 · 未绑定系统）\n");
        s.push_str(
            "字母 1-4 键 | 空格/回车 首选 | 1-9 选择 | 0 第10个 | [ ] 翻页 | 退格 删键 | Esc 清空 | Ctrl+C 退出\n",
        );
        s.push('\n');
        s.push_str(&format!("已上屏: {}\n", self.committed));
        s.push_str(&format!(">{}\n", self.buffer));

        if !self.buffer.is_empty() {
            let candidates = self.candidates(table);
            let total = candidates.len();
            if total == 0 {
                s.push_str("（无匹配候选）\n");
            } else {
                let pages = self.page_count(total);
                let page = self.page.min(pages - 1);
                let start = page * PAGE_SIZE;
                let end = (start + PAGE_SIZE).min(total);
                let page_candidates = &candidates[start..end];

                for (row, chunk) in page_candidates.chunks(PAGE_COLUMNS).enumerate() {
                    let mut cells: Vec<String> = Vec::with_capacity(chunk.len());
                    for (col, entry) in chunk.iter().enumerate() {
                        let absolute = start + row * PAGE_COLUMNS + col;
                        let number = absolute - start + 1;
                        let cell = if entry.xing.is_empty() {
                            format!("{number}. {}", entry.ch)
                        } else {
                            format!("{number}. {}({})", entry.ch, entry.xing)
                        };
                        cells.push(cell);
                    }
                    s.push_str(&cells.join("  "));
                    s.push('\n');
                }

                if pages > 1 {
                    s.push_str(&format!(
                        "共 {total} 个候选 · 第 {}/{} 页\n",
                        page + 1,
                        pages
                    ));
                } else {
                    s.push_str(&format!("共 {total} 个候选\n"));
                }
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn real_table() -> CodeTable {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/base_table.tsv");
        CodeTable::load(&path).expect("load data/base_table.tsv")
    }

    #[test]
    fn buffer_limits_and_editing() {
        let mut ime = VirtualIme::new();
        assert!(ime.push_letter('B'));
        assert!(ime.push_letter('i'));
        assert!(ime.push_letter('b'));
        assert!(ime.push_letter('b'));
        assert_eq!(ime.buffer(), "bibb");
        // 第 5 键被忽略
        assert!(!ime.push_letter('x'));
        assert_eq!(ime.buffer(), "bibb");
        assert!(ime.backspace());
        assert_eq!(ime.buffer(), "bib");
        assert!(ime.clear_buffer());
        assert_eq!(ime.buffer(), "");
        assert!(!ime.clear_buffer());
    }

    #[test]
    fn select_commits_single_char_and_resets_buffer() {
        let table = real_table();
        let mut ime = VirtualIme::new();
        for c in "bi".chars() {
            ime.push_letter(c);
        }
        assert_eq!(ime.select(&table, 0), Some('比'));
        assert_eq!(ime.committed(), "比");
        assert_eq!(ime.buffer(), "");
        assert_eq!(ime.page(), 0);

        for c in "biru".chars() {
            ime.push_letter(c);
        }
        assert_eq!(ime.select(&table, 0), Some('俾'));
        assert_eq!(ime.committed(), "比俾");
        assert_eq!(ime.select(&table, 0), None);
    }

    #[test]
    fn paging_updates_page_and_render() {
        let table = real_table();
        let mut ime = VirtualIme::new();
        for c in "bi".chars() {
            ime.push_letter(c);
        }
        assert_eq!(ime.candidates(&table).len(), 69);
        let first = ime.render(&table);
        assert!(first.contains(">bi\n"), "render:\n{first}");
        assert!(first.contains("1. 比(bb)  2. 毙(bb)"), "render:\n{first}");
        assert!(
            first.contains("共 69 个候选 · 第 1/7 页"),
            "render:\n{first}"
        );

        assert!(ime.next_page(&table));
        assert_eq!(ime.page(), 1);
        let second = ime.render(&table);
        assert!(second.contains("1. 彼(iy)"), "render:\n{second}");
        assert!(
            second.contains("共 69 个候选 · 第 2/7 页"),
            "render:\n{second}"
        );

        assert!(ime.prev_page());
        assert_eq!(ime.page(), 0);
        assert!(!ime.prev_page());
    }

    #[test]
    fn render_narrowing_and_empty_candidate_state() {
        let table = real_table();
        let mut ime = VirtualIme::new();
        for c in "bib".chars() {
            ime.push_letter(c);
        }
        let out = ime.render(&table);
        assert!(out.contains("共 8 个候选\n"), "render:\n{out}");
        assert!(out.contains("1. 比(bb)"), "render:\n{out}");
        assert!(out.contains("5. 毖(bb)"), "render:\n{out}");
        assert!(out.contains("6. 皕(bb)"), "render:\n{out}");
        assert!(!out.contains("俾"), "render:\n{out}");

        // 不存在的组合应显示无候选
        for c in "zzzz".chars() {
            ime.push_letter(c);
        }
        let none = ime.render(&table);
        assert!(none.contains("（无匹配候选）"), "render:\n{none}");
    }
}
