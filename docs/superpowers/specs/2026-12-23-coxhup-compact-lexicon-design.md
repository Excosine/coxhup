# coxhup 紧凑词表设计

## 目标

降低 Rust 核心加载词表后的常驻内存，同时保持发布加载速度和现有候选语义。

当前 `Lexicon` 使用：

```rust
HashMap<String, Vec<WordEntry>>
```

并且保留一份 `sorted_bases` 字符串副本。868,602 个词条和 774,359 个基础码
会产生大量独立 `String`、`Vec` 和 HashMap 分配。

## 新结构

词表改成紧凑数组：

```rust
struct CompactWord {
    text_offset: u32,
    text_len: u32,
    weight: f64,
}

struct Lexicon {
    base_blob: Vec<u8>,        // 排序后的基础码拼在一起
    base_offsets: Vec<u32>,    // base_blob 的词边界
    word_ranges: Vec<(u32, u32)>,
    words: Vec<CompactWord>,
    text_blob: Vec<u8>,        // 全部词文本拼在一起
    base_by_length: Vec<Vec<u32>>,
    exact_index: Vec<u32>,
    ...
}
```

- 不再保存 `HashMap<String, ...>`；
- 不再保存 `sorted_bases` 字符串副本；
- 词文本和基础码各只保留一个字节块；
- 词条通过 `word_ranges[terminal_index]` 访问；
- 精确基础码查询使用开放寻址哈希索引；
- 指定长度基础码查询使用按长度分组的索引；
- 前缀查询在有序基础码上做下界二分后扫描；
- 不再包含 `PrefixTree` 模块、文件或运行时树索引。

查询 API 调整：

```rust
pub struct WordView<'a> {
    pub text: &'a str,
    pub weight: f64,
}
```

`words_for_base` 返回 `Vec<WordView<'_>>`，不复制词文本。

## 发布文件

构建产物：

```text
data/lexicon.bin
```

`build_lexicon` 从 `word_lexicon.tsv` 生成 `lexicon.bin`，不再生成前缀树。

产品加载顺序：

1. 优先加载 `lexicon.bin`；
2. 没有 `lexicon.bin` 时回退加载 `word_lexicon.tsv`，直接在内存构造同样紧凑结构，保持兼容。

Rust 核心、FFI 和测试仍可通过 TSV 加载小夹具。

## 兼容性

- 词表加载结果、排序和候选行为保持不变；
- 继续校验紧凑文件的 `base_hash`；
- 用户记忆、LM、Lua/Rime 接口不变；
- 发布包只包含 `lexicon.bin`，不包含 `word_lexicon.tsv`；
- 开发目录保留 TSV 用于构建、测试和回退。

## 验证

- 紧凑词表和 TSV 加载结果等价；
- 单元测试覆盖基础码查询、前缀查询和词频排序；
- 现有 Rust 测试、真实 Rime 回归通过；
- 实测加载后的 Rust 核心内存明显下降；
- 重新部署并重新生成包。

实测 Rust 核心常驻内存从约 270MB 降到约 78MB，移除运行时前缀树后进一步降到约
43MB；为了恢复长输入性能，又加入精确哈希索引和按长度分组索引，最终约 55MB。
`uzvuddtu` 等长输入查询延迟与 TSV+前缀树路径基本相当。
