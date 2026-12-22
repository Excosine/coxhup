use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;

use coxhup::CodeTable;

#[cfg(windows)]
mod win_tui;

const DEFAULT_LIMIT: usize = 20;
const DEFAULT_TABLE: &str = "data/base_table.tsv";

const USAGE: &str = "用法: coxhup [选项]\n\
选项:\n\
  --table <路径>   码表 TSV 路径，默认 data/base_table.tsv\n\
  --limit <N>      批处理模式最多显示 N 个候选，默认 20\n\
  -h, --help       显示本帮助\n\
交互模式（Windows 控制台）: 逐键输入 1-4 个小写字母，实时显示候选与辅助码。\n\
  空格/回车=首选，1-9=选择，0=第 10 个，[ ]=翻页，退格=删键，Esc=清空，Ctrl+C=退出。\n\
批处理模式（标准输入非终端）: 每行一个码串，逐行输出候选；读到 EOF 结束。";

#[cfg(windows)]
fn init_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleOutputCP(w_code_page_id: u32) -> i32;
    }
    unsafe {
        // 让交互终端按 UTF-8 显示汉字；对重定向输出无影响。
        SetConsoleOutputCP(65001);
    }
}

#[cfg(not(windows))]
fn init_console() {}

struct Options {
    table: PathBuf,
    limit: usize,
    help: bool,
}

fn parse_args<I: Iterator<Item = String>>(mut it: I) -> Result<Options, String> {
    let mut table = PathBuf::from(DEFAULT_TABLE);
    let mut limit = DEFAULT_LIMIT;
    let mut help = false;

    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                help = true;
                break;
            }
            "--table" => {
                let v = it
                    .next()
                    .ok_or_else(|| "--table 需要路径参数".to_string())?;
                table = PathBuf::from(v);
            }
            "--limit" => {
                let v = it
                    .next()
                    .ok_or_else(|| "--limit 需要正整数参数".to_string())?;
                let n: usize = v
                    .parse()
                    .map_err(|_| format!("--limit 必须是正整数: {v}"))?;
                if n == 0 {
                    return Err("--limit 必须 >= 1".to_string());
                }
                limit = n;
            }
            other => return Err(format!("未知参数: {other}")),
        }
    }

    Ok(Options { table, limit, help })
}

fn main() {
    init_console();

    let opts = match parse_args(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("参数错误: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if opts.help {
        println!("{USAGE}");
        return;
    }

    let table = match CodeTable::load(&opts.table) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("无法加载码表 {}: {e}", opts.table.display());
            std::process::exit(1);
        }
    };

    if io::stdin().is_terminal() {
        run_interactive(&table);
    } else {
        run_batch(&table, opts.limit);
    }
}

#[cfg(windows)]
fn run_interactive(table: &CodeTable) {
    if let Err(e) = win_tui::run(table) {
        eprintln!("交互模式失败: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn run_interactive(_table: &CodeTable) {
    eprintln!("当前平台暂不支持交互模式；请通过标准输入管道进入批处理模式。");
    std::process::exit(1);
}

fn run_batch(table: &CodeTable, limit: usize) {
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
