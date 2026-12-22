use std::io::{self, BufRead, Write};

use crate::core::CodeTable;

/// 批处理前端：逐行读取码串并输出候选，供管道与自动化测试使用。
pub fn run(table: &CodeTable, limit: usize) {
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

        let code = line.trim().to_ascii_lowercase();
        if code.is_empty() {
            continue;
        }
        if !code.bytes().all(|b| b.is_ascii_lowercase()) {
            let _ = writeln!(out, "请输入 a-z 的码串");
            let _ = out.flush();
            continue;
        }
        if code.len() > 4 {
            let _ = writeln!(out, "输入超过 4 键：多字解码将在 M2 支持");
            let _ = out.flush();
            continue;
        }

        let candidates = table.query(&code);
        let total = candidates.len();
        for (i, e) in candidates.iter().take(limit).enumerate() {
            if e.xing.is_empty() {
                let _ = writeln!(out, "{:>2}. {}", i + 1, e.ch);
            } else {
                let _ = writeln!(out, "{:>2}. {}  ({})", i + 1, e.ch, e.xing);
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
