use std::path::PathBuf;

use coxhup::{ui, Decoder};

const DEFAULT_LIMIT: usize = 20;
const DEFAULT_TABLE: &str = "data/base_table.tsv";
const DEFAULT_CHAR_FREQ: &str = "data/char_freq.tsv";
const DEFAULT_LEXICON: &str = "data/word_lexicon.tsv";
const DEFAULT_COMPACT: &str = "data/lexicon.bin";
const DEFAULT_TREE: &str = "data/prefix_tree.bin";
const DEFAULT_USER: &str = "data/user_memory.tsv";

const USAGE: &str = "用法: coxhup [选项]\n\
选项:\n\
  --table <路径>      字表 TSV，默认 data/base_table.tsv\n\
  --char-freq <路径>  字频 TSV，默认 data/char_freq.tsv\n\
  --lexicon <路径>    词表 TSV，默认 data/word_lexicon.tsv\n\
  --tree <路径>       发布构建的前缀树，默认 data/prefix_tree.bin；不存在时回退内存构建\n\
  --user <路径>       用户记忆/自组词文件，默认 data/user_memory.tsv\n\
  --limit <N>         批处理模式最多显示 N 个候选，默认 20\n\
  -h, --help          显示本帮助\n\
第二版核心（后端）: 1-8 字词/短语候选；每字基础 2 键，每个字都可带 0-2 键形码；最多 32 键；支持完整候选、部分选择候选、半音码预测和半音节单字预测。\n\
前缀树发布构建: cargo run --release --bin build_tree\n\
本程序是后端/测试 CLI；产品输入法前端由 Rime/Weasel 提供。\n\
批处理模式: 每行输入原样发给后端，逐行输出候选；读到 EOF 结束。";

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
    char_freq: PathBuf,
    lexicon: PathBuf,
    tree: PathBuf,
    tree_explicit: bool,
    user: PathBuf,
    limit: usize,
    help: bool,
}

fn parse_args<I: Iterator<Item = String>>(mut it: I) -> Result<Options, String> {
    let mut table = PathBuf::from(DEFAULT_TABLE);
    let mut char_freq = PathBuf::from(DEFAULT_CHAR_FREQ);
    let mut lexicon = PathBuf::from(DEFAULT_LEXICON);
    let mut tree = PathBuf::from(DEFAULT_TREE);
    let mut tree_explicit = false;
    let mut user = PathBuf::from(DEFAULT_USER);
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
            "--char-freq" => {
                let v = it
                    .next()
                    .ok_or_else(|| "--char-freq 需要路径参数".to_string())?;
                char_freq = PathBuf::from(v);
            }
            "--lexicon" => {
                let v = it
                    .next()
                    .ok_or_else(|| "--lexicon 需要路径参数".to_string())?;
                lexicon = PathBuf::from(v);
            }
            "--tree" => {
                let v = it.next().ok_or_else(|| "--tree 需要路径参数".to_string())?;
                tree = PathBuf::from(v);
                tree_explicit = true;
            }
            "--user" => {
                let v = it.next().ok_or_else(|| "--user 需要路径参数".to_string())?;
                user = PathBuf::from(v);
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

    Ok(Options {
        table,
        char_freq,
        lexicon,
        tree,
        tree_explicit,
        user,
        limit,
        help,
    })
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

    let tree_path = if opts.tree.exists() {
        Some(opts.tree.as_path())
    } else if opts.tree_explicit {
        eprintln!("前缀树文件不存在: {}", opts.tree.display());
        std::process::exit(1);
    } else {
        None
    };
    let compact_path = std::path::PathBuf::from(DEFAULT_COMPACT);
    let loaded =
        if opts.lexicon == std::path::PathBuf::from(DEFAULT_LEXICON) && compact_path.exists() {
            Decoder::load_with_compact(
                &opts.table,
                &opts.char_freq,
                &compact_path,
                tree_path,
                Some(opts.user.as_path()),
                coxhup::DecoderConfig::default(),
            )
        } else {
            Decoder::load_with_index(
                &opts.table,
                &opts.char_freq,
                &opts.lexicon,
                tree_path,
                Some(opts.user.as_path()),
                coxhup::DecoderConfig::default(),
            )
        };
    let decoder = match loaded {
        Ok(d) => d,
        Err(e) => {
            eprintln!(
                "无法加载核心数据（字表 {}、字频 {}、词表 {}、树 {:?}）: {e}",
                opts.table.display(),
                opts.char_freq.display(),
                opts.lexicon.display(),
                tree_path
            );
            std::process::exit(1);
        }
    };

    ui::batch::run(&decoder, opts.limit);
}
