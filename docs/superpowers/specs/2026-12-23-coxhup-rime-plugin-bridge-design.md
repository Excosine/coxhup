# coxhup Rime 插件桥接设计（最小版本）

## 目标

把 coxhup 的 Rust 候选核心作为 Rime/Weasel 的 custom translator 接入，先只做“查询候选”的最小闭环，不迁移现有音形语义到 Lua/YAML。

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

## 已知限制

- 上屏回写已通过 C++ commit notifier 接到 `coxhup_learn_commit`，但尚未在真实 Weasel 中验证；
- Windows 上 upstream librime 的 DLL 外部插件加载仍有 TODO，需要自定义 Weasel 构建或后续静态接入；
- 还没有在真实 Weasel 中加载该插件；
- 占位 `coxhup-rime/coxhup.schema.yaml` 保留 `table_translator`，插件 schema 只作为模板。
