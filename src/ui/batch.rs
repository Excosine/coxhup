use std::io::{self, BufRead, Write};

use crate::core::Backend;

/// 批处理前端：每行（去掉行尾换行）原样发给后端，输出后端返回的候选。
/// 不在前端做字符、长度或内容校验。
pub fn run(backend: &dyn Backend, limit: usize) {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut reader = stdin.lock();
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("读取输入失败: {e}");
                std::process::exit(1);
            }
        }

        let input = line.strip_suffix('\n').unwrap_or(&line);
        let input = input.strip_suffix('\r').unwrap_or(input);

        let candidates = backend.candidates(input);
        let total = candidates.len();
        for (i, candidate) in candidates.iter().take(limit).enumerate() {
            match candidate.hint.as_deref() {
                Some(hint) if !hint.is_empty() => {
                    let _ = writeln!(out, "{:>2}. {}  ({})", i + 1, candidate.text, hint);
                }
                _ => {
                    let _ = writeln!(out, "{:>2}. {}", i + 1, candidate.text);
                }
            }
        }
        if total > limit {
            let _ = writeln!(out, "共 {} 个候选（显示前 {} 个）", total, limit);
        } else {
            let _ = writeln!(out, "共 {} 个候选", total);
        }
        let _ = out.flush();
    }
}
