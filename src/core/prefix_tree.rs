use std::path::Path;

use crate::core::TableError;

const MAGIC: &[u8; 4] = b"CXPT";
const VERSION: u32 = 1;
const NONE: u32 = u32::MAX;

/// 基础双拼前缀树的一个节点。节点数组用 first-child / next-sibling 紧凑存储，
/// 不保存词频，也不把形码组合展开进节点。
#[derive(Debug, Clone, Copy)]
struct TrieNode {
    first_child: u32,
    next_sibling: u32,
    edge: u8,
    terminal: u32,
}

/// 所有唯一基础双拼码构成的前缀树。
///
/// 叶子 `terminal` 是排序基础码数组中的下标；`base_hash` 用来校验树和词表
/// 是否配套，防止加载了过期的构建产物。
#[derive(Debug, Clone)]
pub struct PrefixTree {
    nodes: Vec<TrieNode>,
    base_count: u32,
    base_hash: u64,
}

impl PrefixTree {
    pub fn bases_hash(bases: &[String]) -> u64 {
        Self::bases_hash_iter(bases.iter().map(String::as_str))
    }

    pub fn bases_hash_iter<'a, I>(bases: I) -> u64
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut hash = 0xcbf29ce484222325u64;
        for base in bases {
            for &b in base.as_bytes() {
                hash ^= b as u64;
                hash = hash.wrapping_mul(0x100000001b3);
            }
            // 分隔符，避免不同长度/拼接产生同样的哈希输入。
            hash ^= 0xff;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }

    pub fn build(bases: &[String]) -> Self {
        let mut nodes = vec![TrieNode {
            first_child: NONE,
            next_sibling: NONE,
            edge: 0,
            terminal: NONE,
        }];
        for (idx, base) in bases.iter().enumerate() {
            let mut node = 0u32;
            for &b in base.as_bytes() {
                let next = find_child(&nodes, node, b);
                node = match next {
                    Some(child) => child,
                    None => {
                        let new = nodes.len() as u32;
                        let old_first = nodes[node as usize].first_child;
                        nodes.push(TrieNode {
                            first_child: NONE,
                            next_sibling: old_first,
                            edge: b,
                            terminal: NONE,
                        });
                        nodes[node as usize].first_child = new;
                        new
                    }
                };
            }
            nodes[node as usize].terminal = idx as u32;
        }
        Self {
            nodes,
            base_count: bases.len() as u32,
            base_hash: Self::bases_hash(bases),
        }
    }

    pub fn base_count(&self) -> usize {
        self.base_count as usize
    }

    /// 调试/构建报告使用：树节点总数。
    pub fn node_count_for_debug(&self) -> usize {
        self.nodes.len()
    }

    pub fn base_hash(&self) -> u64 {
        self.base_hash
    }

    fn walk(&self, prefix: &str) -> Option<u32> {
        let mut node = 0u32;
        for &b in prefix.as_bytes() {
            node = find_child(&self.nodes, node, b)?;
        }
        Some(node)
    }

    pub fn has_prefix(&self, prefix: &str) -> bool {
        self.walk(prefix).is_some()
    }

    pub fn terminal_for_base(&self, base: &str) -> Option<u32> {
        let node = self.walk(base)?;
        let terminal = self.nodes[node as usize].terminal;
        if terminal == NONE {
            None
        } else {
            Some(terminal)
        }
    }

    /// 是否存在恰好长度为 `total_len` 的终结点位于 `prefix` 之下。
    /// 用于长词 token 枚举时提前剪掉不可能的基础码前缀。
    pub fn has_terminal_at_depth(&self, prefix: &str, total_len: usize) -> bool {
        if total_len < prefix.len() {
            return false;
        }
        let Some(node) = self.walk(prefix) else {
            return false;
        };
        self.has_terminal_depth(node, prefix.len(), total_len)
    }

    fn has_terminal_depth(&self, node: u32, depth: usize, target: usize) -> bool {
        if depth == target {
            return self.nodes[node as usize].terminal != NONE;
        }
        let mut child = self.nodes[node as usize].first_child;
        while child != NONE {
            if self.has_terminal_depth(child, depth + 1, target) {
                return true;
            }
            child = self.nodes[child as usize].next_sibling;
        }
        false
    }

    /// 返回所有以 `prefix` 开头的基础码在排序数组中的下标（升序）。
    pub fn terminal_indexes_with_prefix(&self, prefix: &str) -> Vec<u32> {
        let Some(root) = self.walk(prefix) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let trie_node = self.nodes[node as usize];
            if trie_node.terminal != NONE {
                out.push(trie_node.terminal);
            }
            let mut child = trie_node.first_child;
            while child != NONE {
                stack.push(child);
                child = self.nodes[child as usize].next_sibling;
            }
        }
        out.sort_unstable();
        out
    }

    pub fn save(&self, path: &Path) -> Result<(), TableError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| TableError::Io(format!("{}: {e}", parent.display())))?;
            }
        }
        let node_count = self.nodes.len() as u32;
        let mut out = Vec::with_capacity(24 + self.nodes.len() * 13);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&node_count.to_le_bytes());
        out.extend_from_slice(&self.base_count.to_le_bytes());
        out.extend_from_slice(&self.base_hash.to_le_bytes());
        for node in &self.nodes {
            out.extend_from_slice(&node.first_child.to_le_bytes());
            out.extend_from_slice(&node.next_sibling.to_le_bytes());
            out.push(node.edge);
            out.extend_from_slice(&node.terminal.to_le_bytes());
        }
        std::fs::write(path, out)
            .map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, TableError> {
        let data =
            std::fs::read(path).map_err(|e| TableError::Io(format!("{}: {e}", path.display())))?;
        Self::parse(&data)
    }

    pub fn parse(data: &[u8]) -> Result<Self, TableError> {
        if data.len() < 24 || &data[..4] != MAGIC {
            return Err(TableError::Format("前缀树文件头不匹配".to_string()));
        }
        let version = read_u32(data, 4)?;
        if version != VERSION {
            return Err(TableError::Format(format!(
                "前缀树版本不匹配: 文件 {version}，程序 {VERSION}"
            )));
        }
        let node_count = read_u32(data, 8)? as usize;
        let base_count = read_u32(data, 12)?;
        let base_hash = read_u64(data, 16)?;
        let expected = 24usize
            .checked_add(
                node_count
                    .checked_mul(13)
                    .ok_or_else(|| TableError::Format("前缀树节点数量溢出".to_string()))?,
            )
            .ok_or_else(|| TableError::Format("前缀树文件长度溢出".to_string()))?;
        if data.len() != expected || node_count == 0 {
            return Err(TableError::Format(format!(
                "前缀树文件长度异常: 期望 {expected}，实际 {}",
                data.len()
            )));
        }
        let mut nodes = Vec::with_capacity(node_count);
        let mut cursor = 24usize;
        for i in 0..node_count {
            let first_child = read_u32(data, cursor)?;
            let next_sibling = read_u32(data, cursor + 4)?;
            let edge = data[cursor + 8];
            let terminal = read_u32(data, cursor + 9)?;
            let node = TrieNode {
                first_child,
                next_sibling,
                edge,
                terminal,
            };
            // 只做基础边界校验，避免损坏文件导致越界遍历。
            for child in [first_child, next_sibling] {
                if child != NONE && child as usize >= node_count {
                    return Err(TableError::Format(format!(
                        "前缀树节点 {i} 引用了越界节点 {child}"
                    )));
                }
            }
            if terminal != NONE && terminal >= base_count {
                return Err(TableError::Format(format!(
                    "前缀树节点 {i} 的终结点 {terminal} 越界"
                )));
            }
            nodes.push(node);
            cursor += 13;
        }
        Ok(Self {
            nodes,
            base_count,
            base_hash,
        })
    }
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, TableError> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| TableError::Format("前缀树文件被截断".to_string()))?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn read_u64(data: &[u8], offset: usize) -> Result<u64, TableError> {
    let bytes = data
        .get(offset..offset + 8)
        .ok_or_else(|| TableError::Format("前缀树文件被截断".to_string()))?;
    Ok(u64::from_le_bytes(bytes.try_into().unwrap()))
}

fn find_child(nodes: &[TrieNode], parent: u32, byte: u8) -> Option<u32> {
    let mut child = nodes[parent as usize].first_child;
    while child != NONE {
        let node = nodes[child as usize];
        if node.edge == byte {
            return Some(child);
        }
        child = node.next_sibling;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_traversal_and_roundtrip() {
        let bases = vec![
            "biru".to_string(),
            "biuw".to_string(),
            "biwo".to_string(),
            "lmmm".to_string(),
        ];
        let tree = PrefixTree::build(&bases);
        assert_eq!(tree.terminal_for_base("biru"), Some(0));
        assert_eq!(tree.terminal_for_base("bi"), None);
        assert!(tree.has_prefix("bi"));
        assert!(!tree.has_prefix("zz"));
        assert_eq!(tree.terminal_indexes_with_prefix("bi"), vec![0, 1, 2]);
        assert_eq!(tree.terminal_indexes_with_prefix("bir"), vec![0]);
        let bytes = {
            let path = std::env::temp_dir().join(format!(
                "coxhup-prefix-tree-{}-{}.bin",
                std::process::id(),
                bases.len()
            ));
            tree.save(&path).unwrap();
            let data = std::fs::read(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            data
        };
        let loaded = PrefixTree::parse(&bytes).unwrap();
        assert_eq!(loaded.base_count(), bases.len());
        assert_eq!(loaded.base_hash(), PrefixTree::bases_hash(&bases));
        assert_eq!(loaded.terminal_indexes_with_prefix("bi"), vec![0, 1, 2]);
    }
}
