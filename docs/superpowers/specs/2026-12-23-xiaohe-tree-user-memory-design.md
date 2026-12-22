# 小鹤音形改进：基础前缀树、动态权重、用户记忆与用户组词

- 日期：2026-12-23
- 状态：已实现于 `coxhup`
- 前置：`2026-12-23-xiaohe-prefix-prediction-design.md`

## 1. 范围

本轮按“先用户记忆和评分，再分词策略，再树，最后用户组词”的顺序完成：

1. 最小用户记忆模型和统一评分接口；
2. 候选层分词惩罚、多词候选配额和动态权重；
3. 基础双拼前缀树及发布构建产物；
4. 用户组词 overlay，与基础词表分开保存。

基础树只负责结构；权重、用户记忆、用户词都不写进树节点。

## 2. 基础双拼前缀树

树由所有唯一基础双拼码构建，不展开 `3^m` 种形码组合。

### 节点

```rust
struct TrieNode {
    first_child: u32,
    next_sibling: u32,
    edge: u8,
    terminal: u32, // 排序基础码数组下标；u32::MAX 表示非词尾
}
```

- 根节点为 0；
- `edge` 是进入该节点的字母；
- `first_child` / `next_sibling` 构成紧凑的子节点链表；
- `terminal` 指向排序基础码数组中的下标。

当前数据约 60 万基础码、146 万节点；树文件约 18.9 MB（`save` 使用固定 13 字节/节点）。

### 查询

- `has_prefix(prefix)`：前缀是否存在；
- `terminal_for_base(base)`：完整基础码查词桶下标；
- `terminal_indexes_with_prefix(prefix)`：前缀下的所有终结点，按基础码排序序；
- 树的 `base_hash` 与基础码列表配套校验，防止加载过期构建产物。

### 构建与加载

- `build_tree` 是独立的发布构建工具：
  `cargo run --release --bin build_tree -- --lexicon data/word_lexicon.tsv --out data/prefix_tree.bin`
- 构建产物带 magic、版本、节点数、基础码数、基础码 hash。
- 运行时不构建树；`coxhup` 默认读取 `data/prefix_tree.bin`，不存在时回退到内存构建（开发/测试路径）。
- 词表/字表仍是 TSV；树文件只缓存基础前缀结构。发布时由构建流水线先运行 `build_tree`。

### 树与形码的分工

树只保证基础双拼前缀合法；查到一个词的桶后，由字表逐字校验 0/1/2 键形码前缀。形码不展开进树，避免完整拼写 trie 的千万级节点。

## 3. 评分接口和候选策略

### 统一评分

`Decoder` 中：

- 字的得分：`log(字频) + 用户记忆增益`；
- 词/用户词的基础得分：`log(词权重 / 基础词权重总和) + 用户记忆增益`；
- 用户自组词额外有 `user_word_boost`；
- 多词候选在词边界处加 `segmentation_penalty`（默认 -0.8）；
- 用户反复选择的完整组合在最终候选层再加 `user_boost * ln(1 + count)`。

`DecoderConfig` 新增：

```rust
pub max_multiword_candidates: usize,
pub user_boost: f64,
pub user_word_boost: f64,
```

`ScoringWeights` 新增：

```rust
pub segmentation_penalty: f64,
```

### 2+2 控制

- 给多词分词加软惩罚，不硬删除常见 2+2；
- `max_multiword_candidates`（默认 20）限制完整候选中多词组合的数量；
- 单字/单词候选不占这个配额；
- 用户记忆会提升常选的 2+2，高频组合可以压过分词惩罚和静态词频差距。

## 4. 用户记忆与用户组词

### 最小用户记忆模型

保存文本选择计数和用户词：

```rust
struct UserWord {
    text: String,
    base: String, // 用户实际使用的基础双拼码（去掉形码）
    weight: f64,
}

struct UserMemory {
    counts: HashMap<String, f64>,
    words: Vec<UserWord>,
}
```

`CompositionRecord` 的选择步骤新增：

- `segments`：该次选择的词/字分词；
- `base`：该次选择实际消费的基础码；
- 已有 `consumed`、`predicted`、`text`。

`Backend::learn_commit` 在上屏后接收整理后的 `LearningRecord`；`Decoder` 默认实现：

1. 记录每次选择文本；
2. 多步组合额外记录完整文本，用于组合加权；
3. 多步组合拼出的基础码在基础词表中不存在时，加入用户词；
4. 若配置了用户记忆路径，立即保存。

### 持久化

`data/user_memory.tsv`（忽略进 git）格式：

```text
# coxhup user memory v1
V	1
C	<count>	<text>
W	<weight>	<base>	<text>
```

用户词的基础码来自各步选择的基础码拼接；未来如果加入候选排名/翻页/跳过，可继续扩展该文件。

### 基础层和动态层

- 基础词表、基础树只读；
- 用户词 overlay 在查询时并入词桶和预测前缀；
- 基础词动态频率以用户选择计数增量表达，不修改 TSV；
- 多步自组词成为用户词后，进入后续完整候选和预测候选。

## 5. 后续

- 当前树只覆盖基础双拼前缀；完整形码前缀的 NFA/DAWG 展开尚未实现；
- 当前用户记忆按文本计数；后续可增加候选排名、翻页/跳过负反馈和衰减；
- 发布构建目前只生成前缀树；字表/词表仍按 TSV 加载，后续可继续压缩进二进制快照；
- 长输入自适应 beam/A* 尚未实现。

## 6. 测试

- 前缀树节点遍历、前缀查询、二进制 round-trip；
- 词表加载与树 hash/基础码配套校验；
- 多词候选配额、segments/base 元数据、用户词 overlay；
- 用户记忆组合加权改变排名；
- `CompositionRecord` 传递文本、分词、消费长度、预测键、基础码；
- 真实数据的两步组词生成用户词 `神里`（基础码 `ufli`），并可被后续查询命中。
