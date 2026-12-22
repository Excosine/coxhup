//! 从 rime-ice 词库导入字频、词表和词频，并生成二版核心需要的数据文件。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

pub const COMMIT_RIME_ICE: &str = "a324536f15d62f0f46315c4ee93f58d01d294342";

const WORD_FILES: [&str; 3] = ["base.dict.yaml", "ext.dict.yaml", "others.dict.yaml"];

#[derive(Debug, Default)]
pub struct FreqStats {
    pub char_freq_chars: usize,
    pub char_freq_missing: Vec<char>,
    pub word_entries: usize,
    pub word_len_dist: BTreeMap<usize, usize>,
    pub unknown_syllables: Vec<(String, usize)>,
    pub skipped_chars: usize,
    pub skipped_len: usize,
    pub skipped_syllable_mismatch: usize,
    pub skipped_unknown_syllable: usize,
    pub syllable_map_size: usize,
}

fn read_text(path: &Path) -> Result<String, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

fn fmt_num(w: f64) -> String {
    if w.fract() == 0.0 {
        format!("{w:.0}")
    } else {
        format!("{w}")
    }
}

/// 去掉拼音声调并把 ü 统一成 v。
fn normalize_pinyin(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            'ā' | 'á' | 'ǎ' | 'à' => out.push('a'),
            'ē' | 'é' | 'ě' | 'è' => out.push('e'),
            'ī' | 'í' | 'ǐ' | 'ì' => out.push('i'),
            'ō' | 'ó' | 'ǒ' | 'ò' => out.push('o'),
            'ū' | 'ú' | 'ǔ' | 'ù' => out.push('u'),
            'ü' | 'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' => out.push('v'),
            'ń' | 'ň' | 'ǹ' => out.push('n'),
            'ḿ' => out.push('m'),
            'ê' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => out.push('e'),
            c if ('\u{0300}'..='\u{036f}').contains(&c) => {}
            c => out.push(c.to_ascii_lowercase()),
        }
    }
    out
}

/// 读取 tgscc 的 3-file：字 -> 注音集合（去声调）。
fn load_tgscc_pinyin(path: &Path) -> Result<BTreeMap<char, BTreeSet<String>>, String> {
    let text = read_text(path)?;
    let mut map: BTreeMap<char, BTreeSet<String>> = BTreeMap::new();
    for line in text.lines() {
        let Some((ch_text, rest)) = line.split_once('\t') else {
            continue;
        };
        let mut it = ch_text.chars();
        let Some(ch) = it.next() else { continue };
        if it.next().is_some() {
            continue;
        }
        for p in rest.split_whitespace() {
            map.entry(ch).or_default().insert(normalize_pinyin(p));
        }
    }
    Ok(map)
}

/// 用“单读音单音码”的字投票得出全拼音节 -> 小鹤双拼两键的映射。
fn build_syllable_map(
    chars: &[char],
    readings: &BTreeMap<char, BTreeSet<String>>,
    tgscc_pinyin: &BTreeMap<char, BTreeSet<String>>,
) -> BTreeMap<String, String> {
    let mut votes: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for &ch in chars {
        let Some(ps) = tgscc_pinyin.get(&ch) else {
            continue;
        };
        let Some(codes) = readings.get(&ch) else {
            continue;
        };
        if ps.len() == 1 && codes.len() == 1 {
            let p = ps.iter().next().unwrap().clone();
            let c = codes.iter().next().unwrap().clone();
            *votes.entry(p).or_default().entry(c).or_default() += 1;
        }
    }
    let mut map: BTreeMap<String, String> = votes
        .into_iter()
        .map(|(p, counter)| {
            let (best, _) = counter
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
                .unwrap();
            (p, best)
        })
        .collect();
    // 少数在 tgscc 里无法唯一配对的音节。
    let manual: [(&str, &str); 12] = [
        ("neng", "ng"),
        ("me", "me"),
        ("gei", "gw"),
        ("fo", "fo"),
        ("dei", "dw"),
        ("shei", "uw"),
        ("tei", "tw"),
        ("lia", "lx"),
        ("lo", "lo"),
        ("chua", "ix"),
        ("ei", "ei"),
        ("zhei", "vw"),
    ];
    for (p, c) in manual {
        map.entry(p.to_string()).or_insert_with(|| c.to_string());
    }
    map
}

fn load_char_freq(path: &Path) -> Result<BTreeMap<char, f64>, String> {
    let text = read_text(path)?;
    let mut started = false;
    let mut map: BTreeMap<char, f64> = BTreeMap::new();
    for line in text.lines() {
        if !started {
            if line == "..." {
                started = true;
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let mut it = parts[0].chars();
        let Some(ch) = it.next() else { continue };
        if it.next().is_some() {
            continue;
        }
        let Ok(weight) = parts[2].trim().parse::<f64>() else {
            continue;
        };
        if weight > 0.0 {
            *map.entry(ch).or_insert(0.0) += weight;
        }
    }
    if !started {
        return Err(format!("{} 中未找到 `...`", path.display()));
    }
    Ok(map)
}

struct LexiconStats {
    entries: BTreeMap<(String, String), (String, Vec<String>, f64)>,
    unknown_syllables: HashMap<String, usize>,
    skipped_chars: usize,
    skipped_len: usize,
    skipped_syllable_mismatch: usize,
    skipped_unknown_syllable: usize,
}

fn load_words(
    root: &Path,
    char_set: &BTreeSet<char>,
    syllable_map: &BTreeMap<String, String>,
) -> Result<LexiconStats, String> {
    let mut stats = LexiconStats {
        entries: BTreeMap::new(),
        unknown_syllables: HashMap::new(),
        skipped_chars: 0,
        skipped_len: 0,
        skipped_syllable_mismatch: 0,
        skipped_unknown_syllable: 0,
    };
    for file in WORD_FILES {
        let path = root.join("upstream/rime-ice").join(file);
        let text = read_text(&path)?;
        let mut started = false;
        for line in text.lines() {
            if !started {
                if line == "..." {
                    started = true;
                }
                continue;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 3 {
                continue;
            }
            let text_col = parts[0];
            let pinyin_col = parts[1];
            let weight_col = parts[2];
            let char_len = text_col.chars().count();
            if !(2..=8).contains(&char_len) {
                stats.skipped_len += 1;
                continue;
            }
            if !text_col.chars().all(|ch| char_set.contains(&ch)) {
                stats.skipped_chars += 1;
                continue;
            }
            let syllables: Vec<&str> = pinyin_col.split_whitespace().collect();
            if syllables.len() != char_len {
                stats.skipped_syllable_mismatch += 1;
                continue;
            }
            let mut codes: Vec<String> = Vec::with_capacity(char_len);
            let mut unknown = false;
            for s in &syllables {
                if let Some(code) = syllable_map.get(*s) {
                    codes.push(code.clone());
                } else {
                    *stats.unknown_syllables.entry((*s).to_string()).or_insert(0) += 1;
                    unknown = true;
                    break;
                }
            }
            if unknown {
                stats.skipped_unknown_syllable += 1;
                continue;
            }
            let Ok(weight) = weight_col.trim().parse::<f64>() else {
                continue;
            };
            if weight <= 0.0 {
                continue;
            }
            let base: String = codes.concat();
            let key = (text_col.to_string(), base.clone());
            let replace = stats
                .entries
                .get(&key)
                .map_or(true, |(_, _, old)| weight > *old);
            if replace {
                stats
                    .entries
                    .insert(key, (text_col.to_string(), codes, weight));
            }
        }
        if !started {
            return Err(format!("{} 中未找到 `...`", path.display()));
        }
    }
    Ok(stats)
}

pub fn build(
    root: &Path,
    chars: &[char],
    readings: &BTreeMap<char, BTreeSet<String>>,
) -> Result<FreqStats, String> {
    let tgscc_pinyin_path = root.join("upstream/tgscc/3-单个汉字+发音（带声调）.txt");
    let tgscc_pinyin = load_tgscc_pinyin(&tgscc_pinyin_path)?;
    let syllable_map = build_syllable_map(chars, readings, &tgscc_pinyin);

    let char_freq_path = root.join("upstream/rime-ice/8105.dict.yaml");
    let char_freq = load_char_freq(&char_freq_path)?;
    let char_freq_missing: Vec<char> = chars
        .iter()
        .copied()
        .filter(|ch| !char_freq.contains_key(ch))
        .collect();

    let char_set: BTreeSet<char> = chars.iter().copied().collect();
    let word_stats = load_words(root, &char_set, &syllable_map)?;

    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).map_err(|e| format!("创建 {} 失败: {e}", data_dir.display()))?;

    let mut char_freq_tsv = String::from("# 字\t频次\n");
    for &ch in chars {
        let f = char_freq.get(&ch).copied().unwrap_or(1.0);
        writeln!(char_freq_tsv, "{}\t{}", ch, fmt_num(f)).unwrap();
    }
    let char_freq_out = data_dir.join("char_freq.tsv");
    fs::write(&char_freq_out, char_freq_tsv)
        .map_err(|e| format!("写入 {} 失败: {e}", char_freq_out.display()))?;

    let mut word_len_dist: BTreeMap<usize, usize> = BTreeMap::new();
    for (text, _, _) in word_stats.entries.values() {
        *word_len_dist.entry(text.chars().count()).or_default() += 1;
    }

    let mut word_tsv = String::from("# 词\t音码\t频次\n");
    for (text, codes, weight) in word_stats.entries.values() {
        writeln!(
            word_tsv,
            "{}\t{}\t{}",
            text,
            codes.join(" "),
            fmt_num(*weight)
        )
        .unwrap();
    }
    let word_out = data_dir.join("word_lexicon.tsv");
    fs::write(&word_out, word_tsv).map_err(|e| format!("写入 {} 失败: {e}", word_out.display()))?;

    let mut unknown: Vec<(String, usize)> = word_stats.unknown_syllables.into_iter().collect();
    unknown.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    Ok(FreqStats {
        char_freq_chars: chars.len() - char_freq_missing.len(),
        char_freq_missing,
        word_entries: word_stats.entries.len(),
        word_len_dist,
        unknown_syllables: unknown,
        skipped_chars: word_stats.skipped_chars,
        skipped_len: word_stats.skipped_len,
        skipped_syllable_mismatch: word_stats.skipped_syllable_mismatch,
        skipped_unknown_syllable: word_stats.skipped_unknown_syllable,
        syllable_map_size: syllable_map.len(),
    })
}
