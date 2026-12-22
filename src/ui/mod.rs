//! Test harness only. The product frontend is Rime/Weasel; this module must
//! not grow editor/paging/caret features that belong to Rime.

pub mod batch;

use crate::core::{Backend, Candidate, LearningRecord, LearningSelection};

pub const PAGE_SIZE: usize = 10;
pub const PAGE_COLUMNS: usize = 5;

/// 一次选择步骤。前端按 `consumed` 丢弃已消费的输入键，`predicted` 只用于记录/
/// 以后记忆，不参与前端的合法性判断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionStep {
    pub text: String,
    /// 该次选择的词/字分词。
    pub segments: Vec<String>,
    pub consumed: usize,
    pub predicted: Option<String>,
    /// 选择时该候选在完整候选列表中的排名（0 基）。
    pub rank: Option<usize>,
    /// 该次选择实际消费的基础双拼码（去掉形码）。
    pub base: Option<String>,
}

/// 一次完整组合的记录：原始输入、按次选择、最终上屏文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionRecord {
    pub input: String,
    pub selections: Vec<SelectionStep>,
    pub text: String,
}

/// 模拟前端的状态：输入缓冲、组合中的暂存文本、已上屏文字、候选页码。
///
/// 语义对齐 Rime 的 `express_editor`：选中只消费部分输入的候选时，先暂存到组合区，
/// 保留剩余输入继续选；输入全部消费后才整体上屏。
/// 前端不限制输入：不校验字符、不限制长度、不做大小写转换；
/// 它只保存输入和光标、把缓冲与光标原样交给 `Backend`、展示后端返回的候选，
/// 并按后端给出的 `consumed` 扣除缓冲。
#[derive(Debug, Clone, Default)]
pub struct VirtualIme {
    buffer: String,
    /// 输入缓冲内的字节偏移，落在字符边界上；候选项提示以它为准。
    caret: usize,
    page: usize,
    committed: String,
    /// 已选但尚未上屏的组合文本（Rime preedit 中已转换的部分）。
    composing: String,
    /// 本次组合开始时的原始输入。
    input_origin: String,
    /// 本次组合的选择步骤。
    selections: Vec<SelectionStep>,
    /// 已完成组合的记录；供后续词汇记忆使用。
    records: Vec<CompositionRecord>,
}

impl VirtualIme {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn buffer(&self) -> &str {
        &self.buffer
    }

    /// 当前光标位置（输入缓冲内的字节偏移）。
    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn committed(&self) -> &str {
        &self.committed
    }

    pub fn page(&self) -> usize {
        self.page
    }

    /// 当前组合区已选、尚未上屏的文本。
    pub fn composition(&self) -> &str {
        &self.composing
    }

    /// 已完成组合的历史记录。
    pub fn compositions(&self) -> &[CompositionRecord] {
        &self.records
    }

    /// 在光标处插入字符（原样保存，不做校验或截断）。
    pub fn push_char(&mut self, c: char) {
        self.buffer.insert(self.caret, c);
        self.caret += c.len_utf8();
        self.page = 0;
    }

    /// 光标左移一个字符。
    pub fn move_left(&mut self) -> bool {
        if self.caret == 0 {
            return false;
        }
        let prev = self.buffer[..self.caret]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.caret = prev;
        true
    }

    /// 光标右移一个字符。
    pub fn move_right(&mut self) -> bool {
        if self.caret >= self.buffer.len() {
            return false;
        }
        let len = self.buffer[self.caret..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(0);
        self.caret += len;
        true
    }

    /// 删除光标前的一个字符。
    pub fn backspace(&mut self) -> bool {
        if self.caret == 0 {
            return false;
        }
        let prev = self.buffer[..self.caret]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.buffer.drain(prev..self.caret);
        self.caret = prev;
        self.page = 0;
        true
    }

    pub fn clear_buffer(&mut self) -> bool {
        let changed = !self.buffer.is_empty()
            || self.caret != 0
            || self.page != 0
            || !self.composing.is_empty()
            || !self.selections.is_empty()
            || !self.input_origin.is_empty();
        self.buffer.clear();
        self.caret = 0;
        self.composing.clear();
        self.selections.clear();
        self.input_origin.clear();
        self.page = 0;
        changed
    }

    /// 把当前缓冲和光标位置原样发送给后端，拿回候选。
    pub fn candidates(&self, backend: &dyn Backend) -> Vec<Candidate> {
        backend.candidates_at(&self.buffer, self.caret)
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

    /// 在当前页选择第 `index_in_page` 个候选（0 基）。
    ///
    /// - 候选消费部分输入：文本暂存到组合区，扣除已消费键，保留剩余输入继续组合；
    /// - 候选消费完整输入：把组合区和当前候选一起整体上屏，并记下组合会话。
    pub fn select(&mut self, backend: &dyn Backend, index_in_page: usize) -> Option<String> {
        let candidates = self.candidates(backend);
        let idx = self.page * PAGE_SIZE + index_in_page;
        let candidate = candidates.get(idx)?.clone();
        if self.selections.is_empty() {
            self.input_origin = self.buffer.clone();
        }
        let consumed = candidate.consumed.min(self.buffer.len());
        self.selections.push(SelectionStep {
            text: candidate.text.clone(),
            segments: candidate.segments.clone(),
            consumed,
            predicted: candidate.predicted.clone(),
            rank: Some(idx),
            base: candidate.base.clone(),
        });
        self.composing.push_str(&candidate.text);
        self.buffer.drain(..consumed);
        self.caret = self.caret.saturating_sub(consumed);
        self.page = 0;

        if self.buffer.is_empty() {
            let text = std::mem::take(&mut self.composing);
            self.committed.push_str(&text);
            let record = CompositionRecord {
                input: std::mem::take(&mut self.input_origin),
                selections: std::mem::take(&mut self.selections),
                text: text.clone(),
            };
            let learning = LearningRecord {
                input: record.input.clone(),
                text: record.text.clone(),
                selections: record
                    .selections
                    .iter()
                    .map(|step| LearningSelection {
                        text: step.text.clone(),
                        segments: step.segments.clone(),
                        consumed: step.consumed,
                        predicted: step.predicted.clone(),
                        rank: step.rank,
                        base: step.base.clone(),
                    })
                    .collect(),
            };
            backend.learn_commit(&learning);
            self.records.push(record);
        }
        Some(candidate.text)
    }

    /// 渲染虚拟输入法界面（纯文本，行间用 `\n`）。
    pub fn render(&self, backend: &dyn Backend) -> String {
        let mut s = String::new();
        s.push_str("coxhup 虚拟输入法（未绑定系统）\n");
        s.push_str(
            "字符输入 | ←/→ 移动光标 | 空格/回车 首选 | 1-9 选择 | 0 第10个 | [ ] 翻页 | 退格 删键 | Esc 清空 | Ctrl+C 退出\n",
        );
        s.push('\n');
        s.push_str(&format!("已上屏: {}\n", self.committed));
        let mut preedit = format!("{}{}", self.composing, self.buffer);
        if self.caret < self.buffer.len() {
            // 光标不在末尾时用软光标标出位置（对齐 Rime 的 non-inline preedit 提示）。
            let offset = self.composing.len() + self.caret;
            preedit.insert_str(offset, "‸");
        }
        s.push_str(&format!(">{preedit}\n"));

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

    struct FakeBackend {
        items: Vec<Candidate>,
        only_for: &'static str,
    }

    impl FakeBackend {
        fn new(only_for: &'static str, items: Vec<Candidate>) -> Self {
            Self { items, only_for }
        }
    }

    impl Backend for FakeBackend {
        fn candidates(&self, input: &str) -> Vec<Candidate> {
            if input == self.only_for {
                self.items.clone()
            } else {
                Vec::new()
            }
        }
    }

    fn items(n: usize) -> Vec<Candidate> {
        (1..=n)
            .map(|i| Candidate {
                text: format!("候选{i}"),
                hint: Some(format!("h{i}")),
                consumed: 1,
                predicted: None,
                segments: Vec::new(),
                base: None,
            })
            .collect()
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
    fn cursor_moves_and_marks_preedit() {
        let backend = FakeBackend::new("", Vec::new());
        let mut ime = VirtualIme::new();
        for c in "hxru".chars() {
            ime.push_char(c);
        }
        assert_eq!(ime.caret(), 4);
        assert!(ime.move_left());
        assert!(ime.move_left());
        assert_eq!(ime.caret(), 2);
        let out = ime.render(&backend);
        assert!(out.contains(">hx‸ru\n"), "render:\n{out}");

        ime.push_char('y');
        assert_eq!(ime.buffer(), "hxyru");
        assert_eq!(ime.caret(), 3);
        assert!(ime.backspace());
        assert_eq!(ime.buffer(), "hxru");
        assert_eq!(ime.caret(), 2);
        assert!(ime.clear_buffer());
        assert_eq!(ime.caret(), 0);
    }

    #[test]
    fn backend_decides_candidates_and_frontend_renders_them() {
        let backend = FakeBackend::new("x", items(2));
        let mut ime = VirtualIme::new();
        ime.push_char('B');
        ime.push_char('I');
        assert_eq!(ime.buffer(), "BI");
        assert!(ime.candidates(&backend).is_empty());
        let out = ime.render(&backend);
        assert!(out.contains(">BI\n"), "render:\n{out}");
        assert!(out.contains("（无匹配候选）"), "render:\n{out}");

        ime.clear_buffer();
        ime.push_char('x');
        let out = ime.render(&backend);
        assert!(out.contains("1. 候选1(h1)  2. 候选2(h2)"), "render:\n{out}");
        assert!(out.contains("共 2 个候选"), "render:\n{out}");
    }

    #[test]
    fn select_commits_candidate_and_resets_buffer() {
        let backend = FakeBackend::new("x", items(2));
        let mut ime = VirtualIme::new();
        ime.push_char('x');
        assert_eq!(ime.select(&backend, 0).as_deref(), Some("候选1"));
        assert_eq!(ime.committed(), "候选1");
        assert_eq!(ime.buffer(), "");
        assert_eq!(ime.page(), 0);

        ime.push_char('x');
        assert_eq!(ime.select(&backend, 1).as_deref(), Some("候选2"));
        assert_eq!(ime.committed(), "候选1候选2");
        assert_eq!(ime.select(&backend, 0), None);
    }

    #[test]
    fn paging_updates_page_and_render() {
        let backend = FakeBackend::new("x", items(25));
        let mut ime = VirtualIme::new();
        ime.push_char('x');
        assert_eq!(ime.candidates(&backend).len(), 25);
        let first = ime.render(&backend);
        assert!(first.contains(">x\n"), "render:\n{first}");
        assert!(
            first.contains("1. 候选1(h1)  2. 候选2(h2)"),
            "render:\n{first}"
        );
        assert!(
            first.contains("共 25 个候选 · 第 1/3 页"),
            "render:\n{first}"
        );

        assert!(ime.next_page(&backend));
        assert_eq!(ime.page(), 1);
        let second = ime.render(&backend);
        assert!(second.contains("1. 候选11(h11)"), "render:\n{second}");
        assert!(
            second.contains("共 25 个候选 · 第 2/3 页"),
            "render:\n{second}"
        );

        assert!(ime.prev_page());
        assert_eq!(ime.page(), 0);
        assert!(!ime.prev_page());
    }

    #[test]
    fn empty_state_and_candidate_text_without_hint() {
        let backend = FakeBackend::new(
            "x",
            vec![
                Candidate {
                    text: "连绵".to_string(),
                    hint: Some("s".to_string()),
                    consumed: 1,
                    predicted: None,
                    segments: Vec::new(),
                    base: None,
                },
                Candidate {
                    text: "多字候选".to_string(),
                    hint: None,
                    consumed: 1,
                    predicted: None,
                    segments: Vec::new(),
                    base: None,
                },
            ],
        );
        let mut ime = VirtualIme::new();
        ime.push_char('y');
        let none = ime.render(&backend);
        assert!(none.contains("（无匹配候选）"), "render:\n{none}");

        ime.clear_buffer();
        ime.push_char('x');
        let out = ime.render(&backend);
        assert!(out.contains("1. 连绵(s)  2. 多字候选"), "render:\n{out}");
        assert!(out.contains("共 2 个候选"), "render:\n{out}");
        assert_eq!(ime.select(&backend, 1).as_deref(), Some("多字候选"));
        assert_eq!(ime.committed(), "多字候选");
    }

    struct MapBackend {
        map: std::collections::HashMap<&'static str, Vec<Candidate>>,
    }

    impl Backend for MapBackend {
        fn candidates(&self, input: &str) -> Vec<Candidate> {
            self.map.get(input).cloned().unwrap_or_default()
        }
    }

    fn map_candidate(text: &str, consumed: usize, predicted: Option<&str>) -> Candidate {
        Candidate {
            text: text.to_string(),
            hint: None,
            consumed,
            predicted: predicted.map(str::to_string),
            segments: Vec::new(),
            base: None,
        }
    }

    #[test]
    fn partial_selection_holds_composition_until_input_is_consumed() {
        let mut map = std::collections::HashMap::new();
        map.insert(
            "ufpli",
            vec![
                map_candidate("神力", 5, None),
                map_candidate("身历", 5, None),
                map_candidate("神", 3, None),
                map_candidate("身", 3, None),
            ],
        );
        map.insert(
            "li",
            vec![map_candidate("里", 2, None), map_candidate("力", 2, None)],
        );
        let backend = MapBackend { map };

        let mut ime = VirtualIme::new();
        for c in "ufpli".chars() {
            ime.push_char(c);
        }
        assert_eq!(ime.buffer(), "ufpli");

        // 选中"神"只消费 ufp，剩余 li；此时还不能提交。
        assert_eq!(ime.select(&backend, 2).as_deref(), Some("神"));
        assert_eq!(ime.composition(), "神");
        assert_eq!(ime.buffer(), "li");
        assert_eq!(ime.committed(), "");
        assert!(ime.compositions().is_empty());
        let out = ime.render(&backend);
        assert!(out.contains(">神li\n"), "render:\n{out}");
        assert!(out.contains("1. 里"), "render:\n{out}");

        // 选中"里"消费完 li，组合区整体上屏为"神里"。
        assert_eq!(ime.select(&backend, 0).as_deref(), Some("里"));
        assert_eq!(ime.composition(), "");
        assert_eq!(ime.buffer(), "");
        assert_eq!(ime.committed(), "神里");
        let records = ime.compositions();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].input, "ufpli");
        assert_eq!(records[0].text, "神里");
        assert_eq!(
            records[0].selections,
            vec![
                SelectionStep {
                    text: "神".to_string(),
                    segments: Vec::new(),
                    consumed: 3,
                    predicted: None,
                    rank: Some(2),
                    base: None,
                },
                SelectionStep {
                    text: "里".to_string(),
                    segments: Vec::new(),
                    consumed: 2,
                    predicted: None,
                    rank: Some(0),
                    base: None,
                },
            ]
        );
    }

    #[test]
    fn full_and_prediction_selections_commit_and_record() {
        let mut map = std::collections::HashMap::new();
        map.insert("ufpli", vec![map_candidate("神力", 5, None)]);
        map.insert("qrml", vec![map_candidate("权力", 4, Some("i"))]);
        let backend = MapBackend { map };

        let mut ime = VirtualIme::new();
        for c in "ufpli".chars() {
            ime.push_char(c);
        }
        assert_eq!(ime.select(&backend, 0).as_deref(), Some("神力"));
        assert_eq!(ime.committed(), "神力");
        assert_eq!(ime.buffer(), "");
        assert_eq!(ime.compositions().len(), 1);

        for c in "qrml".chars() {
            ime.push_char(c);
        }
        assert_eq!(ime.select(&backend, 0).as_deref(), Some("权力"));
        assert_eq!(ime.committed(), "神力权力");
        let records = ime.compositions();
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].input, "qrml");
        assert_eq!(records[1].text, "权力");
        assert_eq!(records[1].selections.len(), 1);
        assert_eq!(records[1].selections[0].consumed, 4);
        assert_eq!(records[1].selections[0].predicted.as_deref(), Some("i"));
    }
}
