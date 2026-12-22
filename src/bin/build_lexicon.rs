use std::path::PathBuf;

use coxhup::Lexicon;

fn main() {
    let mut lexicon_path = PathBuf::from("data/word_lexicon.tsv");
    let mut out_path = PathBuf::from("data/lexicon.bin");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--lexicon" => {
                let Some(v) = args.next() else {
                    eprintln!("--lexicon 需要路径");
                    std::process::exit(2);
                };
                lexicon_path = PathBuf::from(v);
            }
            "--out" => {
                let Some(v) = args.next() else {
                    eprintln!("--out 需要路径");
                    std::process::exit(2);
                };
                out_path = PathBuf::from(v);
            }
            "-h" | "--help" => {
                println!("用法: build_lexicon [--lexicon 词表TSV] [--out 紧凑词表文件]");
                return;
            }
            other => {
                eprintln!("未知参数: {other}");
                std::process::exit(2);
            }
        }
    }

    let lexicon = match Lexicon::load(&lexicon_path) {
        Ok(lexicon) => lexicon,
        Err(e) => {
            eprintln!("读取词表失败: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = lexicon.save_compact(&out_path) {
        eprintln!("写入紧凑词表失败: {e}");
        std::process::exit(1);
    }
    println!(
        "已生成 {}：{} 个词条，{} 个基础码",
        out_path.display(),
        lexicon.len(),
        lexicon.bases().len()
    );
}
