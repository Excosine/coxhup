use std::path::{Path, PathBuf};

/// 候选拼写中一个字结束的位置。`pinyin_end..char_end` 是这个字已经输入的
/// 形码前缀区间；光标落在 `pinyin_end..=char_end` 时可以继续补该字的形码。
#[derive(Debug, Clone)]
pub(crate) struct HintSpan {
    pub(crate) pinyin_end: usize,
    pub(crate) char_end: usize,
    pub(crate) ch: char,
}

#[derive(Debug, Clone)]
pub(crate) struct TokenOption {
    pub(crate) end: usize,
    pub(crate) text: String,
    pub(crate) char_len: usize,
    pub(crate) score: f64,
    pub(crate) spans: Vec<HintSpan>,
    pub(crate) base: String,
    pub(crate) segments: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PartialTokenGroup {
    pub(crate) text: String,
    pub(crate) char_len: usize,
    pub(crate) score: f64,
    pub(crate) variants: Vec<TokenOption>,
}

pub(crate) fn token_shape_marker(s: &str, token: &TokenOption) -> String {
    let mut marker = String::new();
    for span in &token.spans {
        if span.char_end > span.pinyin_end {
            if let Some(part) = s.get(span.pinyin_end..span.char_end) {
                marker.push_str(part);
            }
        }
    }
    marker
}

#[derive(Debug, Clone)]
pub(crate) struct PartialPath {
    pub(crate) score: f64,
    pub(crate) text: String,
    pub(crate) spans: Vec<HintSpan>,
    pub(crate) base: String,
    pub(crate) segments: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct CandidatePath {
    pub(crate) text: String,
    pub(crate) score: f64,
    pub(crate) spans: Vec<HintSpan>,
    pub(crate) base: String,
    pub(crate) segments: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct InputSegment {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// Raw end position after any delimiters following this segment. Selecting a
    /// partial candidate for this segment should consume these delimiters too.
    pub(crate) next_start: usize,
}

pub(crate) fn split_input_segments(s: &str) -> Vec<InputSegment> {
    let bytes = s.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0usize;
    for i in 0..=bytes.len() {
        if i == bytes.len() || bytes[i] == b'\'' {
            if i > start {
                segments.push(InputSegment {
                    start,
                    end: i,
                    next_start: 0,
                });
            }
            start = i + 1;
        }
    }
    for idx in 0..segments.len() {
        segments[idx].next_start = segments
            .get(idx + 1)
            .map(|next| next.start)
            .unwrap_or(bytes.len());
    }
    segments
}

pub(crate) fn personal_lm_sidecar(user_path: &Path) -> PathBuf {
    let stem = user_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("user_memory");
    user_path.with_file_name(format!("{stem}.lm.tsv"))
}

pub(crate) fn combine_paths(
    left: &CandidatePath,
    right: &CandidatePath,
    right_offset: usize,
) -> CandidatePath {
    let mut text = String::with_capacity(left.text.len() + right.text.len());
    text.push_str(&left.text);
    text.push_str(&right.text);
    let mut base = String::with_capacity(left.base.len() + right.base.len());
    base.push_str(&left.base);
    base.push_str(&right.base);
    let mut spans = left.spans.clone();
    spans.extend(right.spans.iter().map(|span| HintSpan {
        pinyin_end: span.pinyin_end + right_offset,
        char_end: span.char_end + right_offset,
        ch: span.ch,
    }));
    let mut segments = left.segments.clone();
    segments.extend(right.segments.iter().cloned());
    CandidatePath {
        text,
        score: left.score + right.score,
        spans,
        base,
        segments,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PredictionPath {
    pub(crate) text: String,
    pub(crate) key: String,
    pub(crate) path: CandidatePath,
}
