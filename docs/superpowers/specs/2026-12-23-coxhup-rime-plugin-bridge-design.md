# coxhup Rime 插件桥接设计（最小版本）

## 目标

把 coxhup 的 Rust 候选核心作为 Rime/Weasel 的 translator 接入，先只做“查询候选”和“上屏学习”的最小闭环，不把音形语义迁移到 Lua/YAML。

## 实际 Windows 接入结果

当前 Weasel 0.18.0 / librime 1.18.0 上采用 **内置 lua_translator + Lua C 模块**：

```text
Rime lua_translator@coxhup_translator
  └─ coxhup-rime/lua/coxhup.lua
       └─ coxhup-rime/lua/coxhup_bridge.dll（MSVC 编译，加载 Rust DLL）
            └─ coxhup-rime/lua/coxhup.dll
```

- 不需要重编 Weasel 或 librime；
- 已通过 Rime 引擎探针验证候选查询、前缀选择、提示和上屏学习；
- Lua 侧缓存 Rust session，避免每次构造 translator 都加载大词表；
- 开发环境使用的 Lua 头文件来自 `lua/lua` v5.4.7；Lua import library 从当前 `rime.dll` 导出生成；
- C++ `coxhup_translator` 路线仍保留，用于未来非 Windows、静态构建或直接编入 librime。

## 分工

```text
Rime/Weasel
  引擎、按键、组合、光标、分页、候选 UI、上屏
        ↓ Query(input, segment)
C++ coxhup_translator
  读取 schema 配置；调用 C ABI；构造 FifoTranslation
        ↓
Rust coxhup 核心
  完整候选、预测候选、前缀候选、用户记忆读取
```

- Rime 不负责我们的逐字可选形码和用户库语义；
- 我们不在这一阶段接管 Rime 的组合/选择/分页；
- 语言模型和 Rime octagram 仍是后续独立层。

## C ABI

`src/ffi.rs` 暴露：

```c
CoxhupSession* coxhup_open(const char* data_dir, const char* user_memory_path);
char* coxhup_query(CoxhupSession* session, const char* input, size_t caret);
void coxhup_learn_commit(CoxhupSession* session, const char* input,
                         const char* text, const char* selections_tsv);
void coxhup_free_string(char* value);
void coxhup_close(CoxhupSession* session);
```

`coxhup_query` 返回 UTF-8 TSV：

```text
text <TAB> hint <TAB> consumed <TAB> predicted <TAB> segments <TAB> base <LF>
```

`data_dir` 固定使用 `base_table.tsv`、`char_freq.tsv`、`word_lexicon.tsv`，可选 `prefix_tree.bin`；`user_memory_path` 为空时使用 `data_dir/user_memory.tsv`。

## C++ translator

- 模块名：`coxhup`；
- 组件名：`coxhup_translator`；
- schema 使用 `coxhup_translator@coxhup`，配置段为 `coxhup`；
- 配置字段：`data_dir`、`user_memory`，也可用 `COXHUP_DATA_DIR`、`COXHUP_USER_MEMORY` 覆盖；
- 每条 TSV 记录构造 `CoxhupCandidate`（`SimpleCandidate` 子类）：
  - text = candidate.text；
  - end = segment.start + consumed；
  - comment = `(hint)`；
  - type = `coxhup`；
  - 子类保留 segments、base、predicted、consumed、rank，供上屏学习；
- 光标位置由 Rime context 的 `caret_pos()` 转成当前 segment 内位置；
- `consumed` 用于 Rime 的前缀/分段选择；
- 连接 context 的 `commit_notifier`，收集已选中的 coxhup candidate，调用
  `coxhup_learn_commit` 回写两级用户库。

## 测试

- Rust 单元测试验证 C ABI 打开、查询、释放和关闭；
- Windows 冒烟程序 `rime-coxhup/test/ffi_smoke.cc` 用 `LoadLibrary` 验证 DLL 导出；
- C++ translator 使用 librime 私有头文件做语法检查。

## 语言模型接入

当前 LM 采用 Rime octagram 的词级 `.gram` 模型，在 Rust 核心中直接读取 Darts
double-array，不依赖 Rime 的内部 Grammar 对象：

- 模型文件：`data/lm.gram`（可选，`rimeinn/octagram-data` 的 essay 词级模型，LGPL）；
- `OctagramLm::query(context, word, is_rear)` 复刻 Rime octagram 的 collocation 打分；
- 多词候选按相邻词序列累计分数，`is_rear=false` 只用搭配分数，避免把尾部一元奖励当作搭配；
- 有 LM 时，低分多词候选按 `sentence_lm_threshold` 软剪枝；高分组合允许出现并参与排序；
- 没有 LM 时退回原先的固定软剪枝；
- 用户权重仍优先于 LM：用户反复选中的组合可通过 `sentence_user_count_threshold` 放回。

样例：

```text
一起 + 努力   -0.13  -> 允许“一起努力”
仪器 + 努力   -12.0  -> 丢弃
江泽民 + 同志 -1.04  -> 允许
江泽民 + 童稚 -12.0  -> 丢弃
```

## 负反馈与打包

- Rime 的 Lua 选择回调会记录被选中候选及其排名；同一输入段内排名更低被选中时，
  排名更高的候选通过 `coxhup_learn_rejection` 降低用户计数（每次 0.2，最低 0）；
- `scripts/package.ps1` 生成相对路径的 Rime 用户目录包，包含 schema、Lua 脚本、
  Rust/Lua DLL、数据和可选 `lm.gram`；
- 相对路径由 Lua 的 `rime_api.get_user_data_dir()` 解析。

## 已知限制

- Lua 路线的查询和上屏学习已经验证；C++ 路线的 commit notifier 仍作为后续插件方案保留；
- Lua 路线依赖 Weasel 内置的 `lua_translator`/Lua 5.4，并需要随平台发布 `coxhup_bridge.dll`；
- Lua 首次打开 Rust 会话会加载词表和前缀树，当前约数百毫秒，之后复用 session；
- C++ translator 在 Windows 上的外部 DLL 动态加载仍有 TODO，需要自定义 Weasel 构建或后续静态接入；
- 占位 `table_translator` 方案已移除，当前 `coxhup-rime` 使用 Lua 路线；
- 当前 schema 使用开发机绝对路径，发布 recipe 前需要改为安装目录或相对路径。
