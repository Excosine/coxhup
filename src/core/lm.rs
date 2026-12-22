//! Minimal reader for Rime's octagram `.gram` word-sequence model.
//!
//! The format is:
//!   - 32-byte "Rime::Grammar/1.0" format string
//!   - u32 db checksum
//!   - u32 double-array unit count
//!   - i32 offset of the double-array relative to the OffsetPtr field
//!   - Darts-clone double-array units (u32, little-endian)
//!
//! This is intentionally self-contained: no C++/Rime runtime is required.

use std::path::Path;

const FORMAT_PREFIX: &[u8] = b"Rime::Grammar/";
const COLLOCATION_MAX_LENGTH: usize = 4;
const COLLOCATION_MIN_LENGTH: usize = 3;
const COLLOCATION_PENALTY: f64 = -12.0;
const NON_COLLOCATION_PENALTY: f64 = -12.0;
const WEAK_COLLOCATION_PENALTY: f64 = -24.0;
const REAR_PENALTY: f64 = -18.0;
const MAX_RESULTS: usize = 8;
const VALUE_SCALE: f64 = 10000.0;

#[derive(Debug, Clone)]
pub struct OctagramLm {
    bytes: Vec<u8>,
    array_start: usize,
    array_size: usize,
}

#[derive(Debug, Clone, Copy)]
struct Match {
    value: i32,
    length: usize,
}

impl OctagramLm {
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if bytes.len() < 44 {
            return Err("grammar file too short".into());
        }
        if !bytes.starts_with(FORMAT_PREFIX) {
            return Err("not a Rime grammar file".into());
        }
        let array_size = u32::from_le_bytes(bytes[36..40].try_into().unwrap()) as usize;
        let offset = i32::from_le_bytes(bytes[40..44].try_into().unwrap()) as isize;
        let array_start = 40isize + offset;
        if array_start < 0 {
            return Err("negative grammar array offset".into());
        }
        let array_start = array_start as usize;
        let array_end = array_start
            .checked_add(array_size.checked_mul(4).ok_or("grammar array too large")?)
            .ok_or("grammar array overflow")?;
        if array_end > bytes.len() {
            return Err("grammar array outside file".into());
        }
        Ok(Self {
            bytes,
            array_start,
            array_size,
        })
    }

    /// Score a word after `context` using Rime's octagram collocation rules.
    pub fn query(&self, context: &str, word: &str, is_rear: bool) -> f64 {
        if context.is_empty() {
            return NON_COLLOCATION_PENALTY;
        }
        let context_chars: Vec<char> = context.chars().collect();
        let context_chars: Vec<char> = context_chars
            .into_iter()
            .rev()
            .take(COLLOCATION_MAX_LENGTH - 1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let word_chars: Vec<char> = word.chars().take(COLLOCATION_MAX_LENGTH - 1).collect();
        let word_query = encode_chars(&word_chars);
        let word_len = word.chars().count();
        let mut result = NON_COLLOCATION_PENALTY;
        for start in 0..context_chars.len() {
            let context_len = context_chars.len() - start;
            let context_query = encode_chars(&context_chars[start..]);
            for item in self.lookup(&context_query, &word_query) {
                let match_len = encoded_char_count(&word_query, item.length);
                let collocation_len = context_len + match_len;
                let whole = start == 0 && item.length == word_query.len();
                let penalty = if collocation_len >= COLLOCATION_MIN_LENGTH || whole {
                    COLLOCATION_PENALTY
                } else {
                    WEAK_COLLOCATION_PENALTY
                };
                result = result.max(scale_value(item.value) + penalty);
            }
        }
        if is_rear && word_chars.len() == word_len {
            let rear = self.lookup(&word_query, b"$");
            if let Some(item) = rear.first() {
                result = result.max(scale_value(item.value) + REAR_PENALTY);
            }
        }
        result
    }

    fn lookup(&self, context: &[u8], word: &[u8]) -> Vec<Match> {
        let Some(node) = self.traverse(context) else {
            return Vec::new();
        };
        self.common_prefix_search(node, word)
    }

    fn traverse(&self, key: &[u8]) -> Option<usize> {
        let mut node = 0usize;
        let mut unit = self.unit(node)?;
        for &byte in key {
            node ^= unit.offset() as usize ^ byte as usize;
            unit = self.unit(node)?;
            if unit.label() != byte as u32 {
                return None;
            }
        }
        Some(node)
    }

    fn common_prefix_search(&self, start: usize, word: &[u8]) -> Vec<Match> {
        let mut results = Vec::with_capacity(MAX_RESULTS);
        let Some(mut unit) = self.unit(start) else {
            return results;
        };
        let mut node = start ^ unit.offset() as usize;
        for (i, &byte) in word.iter().enumerate() {
            node ^= byte as usize;
            let Some(next) = self.unit(node) else {
                break;
            };
            unit = next;
            if unit.label() != byte as u32 {
                break;
            }
            node ^= unit.offset() as usize;
            if unit.has_leaf() {
                if results.len() < MAX_RESULTS {
                    if let Some(leaf) = self.unit(node) {
                        results.push(Match {
                            value: leaf.value(),
                            length: i + 1,
                        });
                    }
                }
            }
        }
        results
    }

    fn unit(&self, index: usize) -> Option<Unit> {
        if index >= self.array_size {
            return None;
        }
        let pos = self.array_start + index * 4;
        let raw = u32::from_le_bytes(self.bytes[pos..pos + 4].try_into().ok()?);
        Some(Unit(raw))
    }
}

struct Unit(u32);

impl Unit {
    fn has_leaf(&self) -> bool {
        ((self.0 >> 8) & 1) == 1
    }

    fn value(&self) -> i32 {
        (self.0 & ((1u32 << 31) - 1)) as i32
    }

    fn label(&self) -> u32 {
        self.0 & ((1u32 << 31) | 0xFF)
    }

    fn offset(&self) -> u32 {
        (self.0 >> 10) << ((self.0 & (1u32 << 9)) >> 6)
    }
}

fn scale_value(value: i32) -> f64 {
    if value >= 0 {
        value as f64 / VALUE_SCALE
    } else {
        -1.0
    }
}

fn encode_chars(chars: &[char]) -> Vec<u8> {
    let mut out = Vec::with_capacity(chars.len() * 2);
    for &ch in chars {
        encode_char(ch as u32, &mut out);
    }
    out
}

fn encode_char(mut u: u32, out: &mut Vec<u8>) {
    if u < 0x80 {
        if u == 0 {
            out.push(0xE0);
        } else {
            out.push(u as u8);
        }
    } else if (0x4000..0xA000).contains(&u) {
        if (u & 0xFF) == 0 {
            out.push(0xE1);
            out.push(((u >> 8) + 0x40) as u8);
        } else {
            out.push(((u >> 8) + 0x40) as u8);
            out.push((u & 0xFF) as u8);
        }
    } else {
        let mut bits = 32u32;
        while bits > 0 && (u & 0xFE00_0000) == 0 {
            bits -= 7;
            u <<= 7;
        }
        let bytes_to_encode = (bits + 6) / 7;
        out.push((0xE0 | bytes_to_encode) as u8);
        for _ in 0..bytes_to_encode {
            out.push((((u >> 25) & 0x7F) | 0x80) as u8);
            u <<= 7;
        }
    }
}

fn encoded_char_count(encoded: &[u8], byte_length: usize) -> usize {
    let mut count = 0;
    let mut pos = 0usize;
    while pos < byte_length && pos < encoded.len() {
        let first = encoded[pos];
        let width = if first & 0x80 == 0 {
            1
        } else if first & 0xF0 == 0xE0 {
            (first & 0x0F) as usize + 1
        } else {
            2
        };
        pos = (pos + width).min(encoded.len());
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_common_cjk_codepoints() {
        // 你 = U+4F60, 好 = U+597D
        assert_eq!(encode_chars(&['你']), vec![0x8F, 0x60]);
        assert_eq!(encode_chars(&['好']), vec![0x99, 0x7D]);
        assert_eq!(encode_chars(&['A']), vec![b'A']);
    }
}
