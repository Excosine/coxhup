use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::core::Entry;

mod freq;

const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");

const COMMIT_FLYPY: &str = "09d5cb168110135810e20b2b5abf22a472380803";
const COMMIT_AUX: &str = "a2f0423aafb133987385351afd21710561b37f89";
const COMMIT_TGSCC: &str = "76c8512624d566ce0c6180948c9a02a4d9b1e0cf";

fn read_text(path: &Path) -> Result<String, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// 解析 Rime 码表：跳过 YAML 头部（以 `...` 结束），之后每行取前两列（文字、编码）。
fn parse_rime_dict(path: &Path) -> Result<Vec<(String, String)>, String> {
    let text = read_text(path)?;
    let mut started = false;
    let mut rows = Vec::new();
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
        let mut parts = line.split('\t');
        let text_col = parts.next().unwrap_or("");
        let Some(code) = parts.next() else { continue };
        if text_col.is_empty() || code.is_empty() {
            continue;
        }
        rows.push((text_col.to_string(), code.to_string()));
    }
    if !started {
        return Err(format!("{} 中未找到 `...` 表头结束标记", path.display()));
    }
    Ok(rows)
}

/// 读取《通用规范汉字表》8105 字（按顺序排列），每行一个字。
fn load_8105(path: &Path) -> Result<Vec<char>, String> {
    let text = read_text(path)?;
    let mut chars = Vec::new();
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let mut it = t.chars();
        let Some(ch) = it.next() else { continue };
        if it.next().is_some() {
            return Err(format!("字表行不是单个字符: {t:?}"));
        }
        if !seen.insert(ch) {
            return Err(format!("字表出现重复字符: {ch}"));
        }
        chars.push(ch);
    }
    if chars.len() != 8105 {
        return Err(format!("字表应有 8105 字，实际 {}", chars.len()));
    }
    Ok(chars)
}

/// 读取形码表：每行 `字=形码`，同一字多行时保留出现顺序。
fn load_aux(path: &Path) -> Result<BTreeMap<char, Vec<String>>, String> {
    let text = read_text(path)?;
    let mut map: BTreeMap<char, Vec<String>> = BTreeMap::new();
    for line in text.lines() {
        let Some((ch_text, code)) = line.split_once('=') else {
            continue;
        };
        let mut it = ch_text.chars();
        let Some(ch) = it.next() else { continue };
        if it.next().is_some() {
            return Err(format!(
                "{} 中的左侧不是单个字符: {:?}",
                path.display(),
                ch_text
            ));
        }
        map.entry(ch).or_default().push(code.trim().to_string());
    }
    Ok(map)
}

fn tier_for_index(idx: usize) -> u8 {
    if idx < 3500 {
        1
    } else if idx < 6500 {
        2
    } else {
        3
    }
}

pub fn run() -> Result<(), String> {
    let root = PathBuf::from(MANIFEST_DIR);
    let flypy_dir = root.join("upstream/flypy/flypy");
    let aux_path = root.join("upstream/rime-lua-aux-code/aux_code/flypy_full.txt");
    let tgscc_path = root.join("upstream/tgscc/1-8105纯汉字（按顺序排列）.txt");

    let chars = load_8105(&tgscc_path)?;
    let set8105: BTreeSet<char> = chars.iter().copied().collect();

    let primary = parse_rime_dict(&flypy_dir.join("flypy.primary.dict.yaml"))?;
    let secondary = parse_rime_dict(&flypy_dir.join("flypy.secondary.dict.yaml"))?;
    let full_char = parse_rime_dict(&flypy_dir.join("flypy.full.char.dict.yaml"))?;
    let aux = load_aux(&aux_path)?;

    // 音码：flypy 三个词库中单字条目（编码长度 >= 2）的前两键。
    let mut readings: BTreeMap<char, BTreeSet<String>> = BTreeMap::new();
    for rows in [&primary, &secondary, &full_char] {
        for (text, code) in rows {
            if text.chars().count() != 1 {
                continue;
            }
            if code.len() < 2 {
                continue;
            }
            let prefix_ok = code.is_char_boundary(2)
                && code.as_bytes()[..2].iter().all(|b| b.is_ascii_lowercase());
            if !prefix_ok {
                continue;
            }
            let ch = text.chars().next().unwrap();
            readings
                .entry(ch)
                .or_default()
                .insert(code[..2].to_string());
        }
    }

    // 组装条目
    let mut entries: Vec<Entry> = Vec::new();
    let mut missing_shape: Vec<char> = Vec::new();
    let mut missing_yin: Vec<char> = Vec::new();
    let mut shape_len_dist: BTreeMap<usize, usize> = BTreeMap::new();
    let mut multi_shape: Vec<(char, Vec<String>)> = Vec::new();
    let mut tier_chars: BTreeMap<u8, usize> = BTreeMap::new();
    let mut tier_rows: BTreeMap<u8, usize> = BTreeMap::new();
    let mut reading_dist: BTreeMap<usize, usize> = BTreeMap::new();

    for (idx, &ch) in chars.iter().enumerate() {
        let tier = tier_for_index(idx);
        *tier_chars.entry(tier).or_default() += 1;

        let shapes = aux.get(&ch).cloned().unwrap_or_default();
        if shapes.is_empty() {
            missing_shape.push(ch);
            continue;
        }
        let shape = shapes[0].clone();
        *shape_len_dist.entry(shape.len()).or_default() += 1;
        if shapes.len() > 1 {
            multi_shape.push((ch, shapes));
        }

        let Some(rs) = readings.get(&ch) else {
            missing_yin.push(ch);
            continue;
        };
        *reading_dist.entry(rs.len()).or_default() += 1;

        for yin in rs {
            let entry = Entry {
                ch,
                yin: yin.clone(),
                xing: shape.clone(),
                tier,
            };
            if !entry.is_valid() {
                return Err(format!("生成的条目不合法: {entry:?}"));
            }
            *tier_rows.entry(tier).or_default() += 1;
            entries.push(entry);
        }
    }

    if !missing_shape.is_empty() {
        return Err(format!(
            "形码缺失 {} 字: {}",
            missing_shape.len(),
            missing_shape.iter().collect::<String>()
        ));
    }
    if !missing_yin.is_empty() {
        return Err(format!(
            "音码缺失 {} 字: {}",
            missing_yin.len(),
            missing_yin.iter().collect::<String>()
        ));
    }

    // (字, 音码) 必须唯一
    {
        let mut keys: BTreeSet<(char, String)> = BTreeSet::new();
        for e in &entries {
            if !keys.insert((e.ch, e.yin.clone())) {
                return Err(format!("重复记录: 字={} 音码={}", e.ch, e.yin));
            }
        }
    }

    // 从 rime-ice 导入字频、词表、词频（输出 data/char_freq.tsv 与 data/word_lexicon.tsv）。
    let freq_stats = freq::build(&root, &chars, &readings)?;

    // 交叉核对 1：full.char 的 4 码条目形码是否等于主形码
    let mut fullchar_rows = 0usize;
    let mut fullchar_agree_rows = 0usize;
    let mut fullchar_chars: BTreeSet<char> = BTreeSet::new();
    let mut fullchar_agree_chars: BTreeSet<char> = BTreeSet::new();
    for (text, code) in &full_char {
        if text.chars().count() != 1 || code.len() != 4 || !code.is_char_boundary(2) {
            continue;
        }
        let ch = text.chars().next().unwrap();
        if !set8105.contains(&ch) {
            continue;
        }
        let Some(shapes) = aux.get(&ch) else { continue };
        fullchar_rows += 1;
        fullchar_chars.insert(ch);
        let suffix = &code[2..];
        if shapes.iter().any(|a| a == suffix) {
            fullchar_agree_rows += 1;
            fullchar_agree_chars.insert(ch);
        }
    }

    // 统计非主形码变体（3/4 码条目的后缀不是主形码的前缀）
    let mut alt_variant_rows = 0usize;
    let mut alt_variant_4code_rows = 0usize;
    let mut alt_variant_chars: BTreeSet<char> = BTreeSet::new();
    for rows in [&primary, &secondary, &full_char] {
        for (text, code) in rows {
            if text.chars().count() != 1 || code.len() < 3 || !code.is_char_boundary(2) {
                continue;
            }
            let ch = text.chars().next().unwrap();
            if !set8105.contains(&ch) {
                continue;
            }
            let Some(shapes) = aux.get(&ch) else { continue };
            let suffix = &code[2..];
            if !shapes.iter().any(|a| a.starts_with(suffix)) {
                alt_variant_rows += 1;
                if code.len() == 4 {
                    alt_variant_4code_rows += 1;
                }
                alt_variant_chars.insert(ch);
            }
        }
    }

    // 写 data/
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).map_err(|e| format!("创建 {} 失败: {e}", data_dir.display()))?;

    let table_path = data_dir.join("base_table.tsv");
    let report_path = data_dir.join("build_report.md");

    let mut tsv = String::from("# 字\t音码\t形码\t分级\n");
    for e in &entries {
        writeln!(tsv, "{}\t{}\t{}\t{}", e.ch, e.yin, e.xing, e.tier)
            .map_err(|err| err.to_string())?;
    }
    fs::write(&table_path, tsv).map_err(|e| format!("写入 {} 失败: {e}", table_path.display()))?;

    // 报告
    let mut report = String::new();
    writeln!(report, "# 基础码表与词库构建报告").unwrap();
    writeln!(report).unwrap();
    writeln!(report, "生成命令：`cargo run --bin build_table`").unwrap();
    writeln!(report).unwrap();

    writeln!(report, "## 上游来源（commit 固定）").unwrap();
    writeln!(report).unwrap();
    writeln!(
        report,
        "- `jqtmviyu/flypy` @ `{COMMIT_FLYPY}`：`flypy/flypy.primary.dict.yaml`、`flypy/flypy.secondary.dict.yaml`、`flypy/flypy.full.char.dict.yaml`（音码；full.char 交叉核对形码）"
    )
    .unwrap();
    writeln!(
        report,
        "- `atfiu/rime-lua-aux-code` @ `{COMMIT_AUX}`：`aux_code/flypy_full.txt`（形码，MIT）"
    )
    .unwrap();
    writeln!(
        report,
        "- `iDvel/The-Table-of-General-Standard-Chinese-Characters` @ `{COMMIT_TGSCC}`：`1-8105纯汉字（按顺序排列）.txt`（8105 字表与分级）"
    )
    .unwrap();
    writeln!(
        report,
        "- `iDvel/rime-ice` @ `{}`：`cn_dicts/8105.dict.yaml`（字频）、`cn_dicts/base.dict.yaml`、`cn_dicts/ext.dict.yaml`、`cn_dicts/others.dict.yaml`（词表/词频/词注音）；`tencent.dict.yaml` 无注音、`41448.dict.yaml` 为无权重字表，暂不使用。许可证 GPL-3.0。",
        freq::COMMIT_RIME_ICE
    )
    .unwrap();
    writeln!(
        report,
        "- flypy 与字表仓库当前 commit 下没有 LICENSE 文件；仅自用/小圈子验证，对外分发前需核对官方授权。"
    )
    .unwrap();
    writeln!(report).unwrap();

    writeln!(report, "## 结果概览").unwrap();
    writeln!(report).unwrap();
    writeln!(report, "- 字表字符数：{}", chars.len()).unwrap();
    writeln!(report, "- 记录数（字, 音码）：{}", entries.len()).unwrap();
    writeln!(
        report,
        "- 形码长度分布：{}",
        shape_len_dist
            .iter()
            .map(|(k, v)| format!("{k} 键 {v} 字"))
            .collect::<Vec<_>>()
            .join("，")
    )
    .unwrap();
    writeln!(
        report,
        "- 分级字数：{}",
        tier_chars
            .iter()
            .map(|(k, v)| format!("{k} 级 {v} 字"))
            .collect::<Vec<_>>()
            .join("，")
    )
    .unwrap();
    writeln!(
        report,
        "- 分级记录数：{}",
        tier_rows
            .iter()
            .map(|(k, v)| format!("{k} 级 {v} 条"))
            .collect::<Vec<_>>()
            .join("，")
    )
    .unwrap();
    writeln!(
        report,
        "- 每字读音数分布：{}",
        reading_dist
            .iter()
            .map(|(k, v)| format!("{k} 读 {v} 字"))
            .collect::<Vec<_>>()
            .join("，")
    )
    .unwrap();
    writeln!(report, "- (字, 音码) 唯一：是").unwrap();
    writeln!(report, "- 缺失形码：0；缺失音码：0").unwrap();
    writeln!(report).unwrap();

    writeln!(report, "## 字频与词库（rime-ice）").unwrap();
    writeln!(report).unwrap();
    writeln!(
        report,
        "- 字频覆盖：{}/{} 字；缺失字用 1.0 回退：{}",
        freq_stats.char_freq_chars,
        chars.len(),
        if freq_stats.char_freq_missing.is_empty() {
            "无".to_string()
        } else {
            freq_stats
                .char_freq_missing
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        }
    )
    .unwrap();
    writeln!(
        report,
        "- 词条（词, 音码）去重后：{}",
        freq_stats.word_entries
    )
    .unwrap();
    writeln!(
        report,
        "- 词长分布：{}",
        freq_stats
            .word_len_dist
            .iter()
            .map(|(k, v)| format!("{k} 字 {v} 条"))
            .collect::<Vec<_>>()
            .join("，")
    )
    .unwrap();
    writeln!(
        report,
        "- 全拼音节到小鹤双拼的映射：{} 个；词条过滤统计：字符不在 8105 跳过 {}，词长不在 2–4 跳过 {}，音节数与字数不符跳过 {}，含未知音节跳过 {}",
        freq_stats.syllable_map_size,
        freq_stats.skipped_chars,
        freq_stats.skipped_len,
        freq_stats.skipped_syllable_mismatch,
        freq_stats.skipped_unknown_syllable
    )
    .unwrap();
    writeln!(
        report,
        "- 未知音节（前 20）：{}",
        if freq_stats.unknown_syllables.is_empty() {
            "无".to_string()
        } else {
            freq_stats
                .unknown_syllables
                .iter()
                .take(20)
                .map(|(s, n)| format!("{s}×{n}"))
                .collect::<Vec<_>>()
                .join("，")
        }
    )
    .unwrap();
    writeln!(report).unwrap();

    writeln!(report, "## 交叉核对").unwrap();
    writeln!(report).unwrap();
    writeln!(
        report,
        "- `full.char` 4 码条目：{} 条，涉及 {} 字；形码与主形码一致：{} 条（{} 字），不一致 {} 条",
        fullchar_rows,
        fullchar_chars.len(),
        fullchar_agree_rows,
        fullchar_agree_chars.len(),
        fullchar_rows - fullchar_agree_rows
    )
    .unwrap();
    writeln!(
        report,
        "- 非主形码变体（3/4 码后缀不是主形码前缀）：{} 条（其中 4 码 {} 条），涉及 {} 字；M1 不收录这些变体",
        alt_variant_rows,
        alt_variant_4code_rows,
        alt_variant_chars.len()
    )
    .unwrap();
    writeln!(
        report,
        "- 多形码字（取首码）：{}",
        if multi_shape.is_empty() {
            "无".to_string()
        } else {
            multi_shape
                .iter()
                .map(|(ch, codes)| format!("{ch}（{}，取 {}）", codes.join("、"), codes[0]))
                .collect::<Vec<_>>()
                .join("；")
        }
    )
    .unwrap();
    writeln!(report).unwrap();

    writeln!(report, "## 样例").unwrap();
    writeln!(report).unwrap();
    writeln!(report, "| 字 | 音码 | 形码 | 分级 |").unwrap();
    writeln!(report, "|---|---|---|---|").unwrap();
    for ch in ['比', '俾', '笔'] {
        if let Some(shapes) = aux.get(&ch) {
            if let Some(rs) = readings.get(&ch) {
                for yin in rs {
                    writeln!(
                        report,
                        "| {ch} | {yin} | {} | {} |",
                        shapes[0],
                        chars
                            .iter()
                            .position(|c| *c == ch)
                            .map(tier_for_index)
                            .unwrap_or(0)
                    )
                    .unwrap();
                }
            }
        }
    }
    writeln!(report).unwrap();

    writeln!(report, "## 说明").unwrap();
    writeln!(report).unwrap();
    writeln!(
        report,
        "- 音码取 flypy 三个词库中单字条目（编码长度 ≥ 2）的前 2 键，按字去重；不使用 `secondary.short.code` 与 `extra`。"
    )
    .unwrap();
    writeln!(
        report,
        "- 形码取 `flypy_full.txt` 中该字的第一条形码；8105 字全部覆盖。"
    )
    .unwrap();
    writeln!(
        report,
        "- 分级按 8105 字表行序：第 1～3500 字为一级，3501～6500 为二级，6501～8105 为三级。"
    )
    .unwrap();
    writeln!(
        report,
        "- 不裁剪：保留全部 8105 字与全部读音，码表过大时只分级不删条目。"
    )
    .unwrap();

    fs::write(&report_path, report)
        .map_err(|e| format!("写入 {} 失败: {e}", report_path.display()))?;

    println!("已生成 {}", table_path.display());
    println!("已生成 {}", report_path.display());
    println!(
        "记录数 {}，字符数 {}；缺失形码 {}，缺失音码 {}",
        entries.len(),
        chars.len(),
        missing_shape.len(),
        missing_yin.len()
    );
    Ok(())
}
