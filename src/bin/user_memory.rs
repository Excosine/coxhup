use std::env;
use std::path::Path;

use coxhup::UserMemory;

const USAGE: &str = "用法: user_memory <memory.tsv> <list|remove-count|remove-word|reset> [text]";

fn main() {
    let mut args = env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let Some(command) = args.next() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let path = Path::new(&path);
    let mut memory = match UserMemory::load(path) {
        Ok(memory) => memory,
        Err(error) => {
            eprintln!("读取用户记忆失败: {error}");
            std::process::exit(1);
        }
    };

    let changed = match command.as_str() {
        "list" => {
            println!("counts:");
            for (text, count) in memory.count_entries() {
                println!("C\t{count}\t{text}");
            }
            println!("words:");
            for word in memory.words() {
                print_word("W", word);
            }
            for word in memory.provisional_words() {
                print_word("P", word);
            }
            false
        }
        "remove-count" => {
            let text = args.next().unwrap_or_else(|| {
                eprintln!("remove-count 需要文本参数");
                std::process::exit(2);
            });
            if memory.remove_count(&text) {
                println!("removed count: {text}");
                true
            } else {
                eprintln!("未找到候选计数: {text}");
                false
            }
        }
        "remove-word" => {
            let text = args.next().unwrap_or_else(|| {
                eprintln!("remove-word 需要文本参数");
                std::process::exit(2);
            });
            if memory.remove_word(&text) {
                println!("removed word: {text}");
                true
            } else {
                eprintln!("未找到用户词: {text}");
                false
            }
        }
        "reset" => {
            memory.clear();
            println!("user memory cleared");
            true
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };

    if changed {
        if let Err(error) = memory.save(path) {
            eprintln!("保存用户记忆失败: {error}");
            std::process::exit(1);
        }
    }
}

fn print_word(kind: &str, word: &coxhup::UserWord) {
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        kind,
        word.weight,
        word.base,
        word.text,
        word.observations,
        if word.suspected_sentence { 1 } else { 0 }
    );
}
