pub mod batch;
#[cfg(windows)]
pub mod console;

use crate::core::{Backend, Candidate};

pub const PAGE_SIZE: usize = 10;
pub const PAGE_COLUMNS: usize = 5;

/// 模拟前端的状态：输入缓冲、已上屏文字、候选页码。
///
/// 前端不限制输入：不校验字符、不限制长度、不做大小写转换；
/// 它只保存输入、把缓冲原样交给 `Backend`、展示后端返回的候选。
/// 候选文本不做单字假设，后端返回什么就显示什么。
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

    /// 追加一个字符到缓冲（原样保存，不做校验或截断）。
    pub fn push_char(&mut self, c: char) {
        self.buffer.push(c);
        self.page = 0;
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

    /// 把当前缓冲原样发送给后端，拿回候选。
    pub fn candidates(&self, backend: &dyn Backend) -> Vec<Candidate> {
        backend.candidates(&self.buffer)
    }

    fn page_count(&self, total: usize) -> usize {
        ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1)
    }

    pub fn next_page(&mut self, backend: &dyn Backend) -> bool {
        let total = self.candidates(backend).len();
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
    /// 候选文本原样追加到「已上屏」，不假定它是一个字。
    pub fn select(&mut self, backend: &dyn Backend, index_in_page: usize) -> Option<String> {
        let candidates = self.candidates(backend);
        let idx = self.page * PAGE_SIZE + index_in_page;
        let candidate = candidates.get(idx)?.clone();
        self.committed.push_str(&candidate.text);
        self.buffer.clear();
        self.page = 0;
        Some(candidate.text)
    }

    /// 渲染虚拟输入法界面（纯文本，行间用 `\n`）。
    pub fn render(&self, backend: &dyn Backend) -> String {
        let mut s = String::new();
        s.push_str("coxhup 虚拟输入法（未绑定系统）\n");
        s.push_str(
            "字符输入 | 空格/回车 首选 | 1-9 选择 | 0 第10个 | [ ] 翻页 | 退格 删键 | Esc 清空 | Ctrl+C 退出\n",
        );
        s.push('\n');
        s.push_str(&format!("已上屏: {}\n", self.committed));
        s.push_str(&format!(">{}\n", self.buffer));

        let candidates = self.candidates(backend);
        let total = candidates.len();
        if total == 0 {
            if !self.buffer.is_empty() {
                s.push_str("（无匹配候选）\n");
            }
        } else {
            let pages = self.page_count(total);
            let page = self.page.min(pages - 1);
            let start = page * PAGE_SIZE;
            let end = (start + PAGE_SIZE).min(total);
            let page_candidates = &candidates[start..end];

            for (row, chunk) in page_candidates.chunks(PAGE_COLUMNS).enumerate() {
                let mut cells: Vec<String> = Vec::with_capacity(chunk.len());
                for (col, candidate) in chunk.iter().enumerate() {
                    let absolute = start + row * PAGE_COLUMNS + col;
                    let number = absolute - start + 1;
                    let cell = match candidate.hint.as_deref() {
                        Some(hint) if !hint.is_empty() => {
                            format!("{number}. {}({})", candidate.text, hint)
                        }
                        _ => format!("{number}. {}", candidate.text),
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
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::CodeTable;
    use std::path::PathBuf;

    fn real_table() -> CodeTable {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/base_table.tsv");
        CodeTable::load(&path).expect("load data/base_table.tsv")
    }

    struct FakeBackend {
        items: Vec<Candidate>,
    }

    impl Backend for FakeBackend {
        fn candidates(&self, input: &str) -> Vec<Candidate> {
            if input == "x" {
                self.items.clone()
            } else {
                Vec::new()
            }
        }
    }

    #[test]
    fn frontend_does_not_restrict_or_rewrite_input() {
        let mut ime = VirtualIme::new();
        for c in "B1!长bibb".chars() {
            ime.push_char(c);
        }
        assert_eq!(ime.buffer(), "B1!长bibb");
        assert!(ime.backspace());
        assert_eq!(ime.buffer(), "B1!长bib");
        assert!(ime.clear_buffer());
        assert_eq!(ime.buffer(), "");
        assert!(!ime.clear_buffer());
    }

    #[test]
    fn backend_normalizes_and_decides_candidates() {
        let table = real_table();
        let mut ime = VirtualIme::new();
        ime.push_char('B');
        ime.push_char('I');
        assert_eq!(ime.buffer(), "BI");
        assert_eq!(ime.candidates(&table).len(), 69);
        let out = ime.render(&table);
        assert!(out.contains(">BI\n"), "render:\n{out}");
        assert!(out.contains("1. 比(bb)"), "render:\n{out}");

        // 超过 4 键、前面的内容都由后端决定：返回空候选即可，前端不报错。
        ime.clear_buffer();
        for c in "bibib".chars() {
            ime.push_char(c);
        }
        let out = ime.render(&table);
        assert!(out.contains("（无匹配候选）"), "render:\n{out}");
        assert!(!out.contains("M2"), "render:\n{out}");
    }

    #[test]
    fn select_commits_candidate_and_resets_buffer() {
        let table = real_table();
        let mut ime = VirtualIme::new();
        for c in "bi".chars() {
            ime.push_char(c);
        }
        assert_eq!(ime.select(&table, 0).as_deref(), Some("比"));
        assert_eq!(ime.committed(), "比");
        assert_eq!(ime.buffer(), "");
        assert_eq!(ime.page(), 0);

        for c in "biru".chars() {
            ime.push_char(c);
        }
        assert_eq!(ime.select(&table, 0).as_deref(), Some("俾"));
        assert_eq!(ime.committed(), "比俾");
        assert_eq!(ime.select(&table, 0), None);
    }

    #[test]
    fn paging_updates_page_and_render() {
        let table = real_table();
        let mut ime = VirtualIme::new();
        for c in "bi".chars() {
            ime.push_char(c);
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
            ime.push_char(c);
        }
        let out = ime.render(&table);
        assert!(out.contains("共 8 个候选\n"), "render:\n{out}");
        assert!(out.contains("1. 比(bb)"), "render:\n{out}");
        assert!(out.contains("5. 毖(bb)"), "render:\n{out}");
        assert!(out.contains("6. 皕(bb)"), "render:\n{out}");
        assert!(!out.contains("俾"), "render:\n{out}");

        for c in "zzzz".chars() {
            ime.push_char(c);
        }
        let none = ime.render(&table);
        assert!(none.contains("（无匹配候选）"), "render:\n{none}");
    }

    #[test]
    fn frontend_is_testable_with_a_fake_backend_and_any_candidate_text() {
        let backend = FakeBackend {
            items: vec![
                Candidate {
                    text: "你".to_string(),
                    hint: Some("aa".to_string()),
                },
                Candidate {
                    text: "你好".to_string(),
                    hint: None,
                },
            ],
        };
        let mut ime = VirtualIme::new();
        ime.push_char('x');
        let out = ime.render(&backend);
        assert!(out.contains("1. 你(aa)  2. 你好"), "render:\n{out}");
        assert!(out.contains("共 2 个候选"), "render:\n{out}");
        assert_eq!(ime.select(&backend, 1).as_deref(), Some("你好"));
        assert_eq!(ime.committed(), "你好");
        assert_eq!(ime.buffer(), "");
    }
}
