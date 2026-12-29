# coxhup 技术说明

本文面向需要维护、调试或重新构建项目的开发者。用户安装和使用说明见仓库根目录的
`README.md`。

## 1. 目标与边界

- Windows 小狼毫（Weasel）/ Rime 的前端与候选窗由 Rime 提供，项目不实现独立输入法前端。
- 输入法核心用 Rust 实现，只使用标准库，不依赖 crates.io 第三方 crate。
- 输入法主要面向完整双拼编码加可选形码；预测是克制的辅助能力，不做下一词预测。
- 主要性能约束是常驻内存和候选查询延迟。

## 2. 总体链路

```text
WeaselServer
  └─ Rime 内置 lua_translator@coxhup_translator
       └─ rime.lua
            └─ lua/coxhup.lua（适配层）
                 └─ lua/coxhup_bridge.dll（Lua C 模块）
                      └─ lua/coxhup.dll（Rust 核心，C ABI）

Rime 候选处理器：
  lua_processor@coxhup_forget
    └─ lua/coxhup.lua 中的 processor
         └─ coxhup_forget_candidate → Rust 用户记忆
```

Rust 核心以 `cdylib` 形式被 Lua bridge 用 `LoadLibraryA` 加载；bridge 通过
`GetProcAddress` 解析 C ABI 函数。Lua bridge 只需要 MSVC 和 Lua 5.4 头文件，不修改
Weasel 或 librime。

## 3. 目录结构

```text
src/
  core/
    mod.rs            模块声明和核心 re-export
    char_table.rs     字表类型、TSV 解析和字表测试
    backend.rs        Candidate / Backend trait
    decoder/
      mod.rs          Decoder 公开 API、输入解析、查询编排
      config.rs       DecoderConfig / ScoringWeights
      types.rs        内部 token/path 类型和分段辅助
      tokenize.rs     单字/词 token 生成与词表前缀查询
      dp.rs           完整候选 DP、beam、剪枝
      predict.rs      单字/半音预测
      partial.rs      部分选择与消歧义
      segment.rs      手动 `'` 硬边界分词
      score.rs        评分、LM、PersonalLm、候选转换
      learning.rs     提交学习、删除、持久化
      tests.rs        单元测试
    lexicon.rs        词表加载、紧凑二进制格式、查询索引
    user.rs           候选计数、临时/半永久用户词、衰减、手动删除
    personal_lm.rs    本地个性化上下文 bigram 残差模型
    lm.rs             octagram .gram 词序列模型读取和打分
  ffi.rs              C ABI 和会话生命周期
  bin/
    build_table.rs    从上游字表/字频/词表生成数据 TSV
    build_lexicon.rs  从 word_lexicon.tsv 生成 data/lexicon.bin
    user_memory.rs    用户记忆命令行管理工具
    lm_query.rs       LM 调试工具
    xtask.rs          Cargo 构建/打包任务（cargo xtask package）
  tablegen/           上游数据抓取和表生成逻辑
  ui/                 CLI 批处理界面

rime-user/            开发用 Rime 用户目录的源文件
rime-integration/     Lua bridge、C 头文件、schema 模板、打包安装和真实 Rime 回归工具
scripts/              LM 获取和回归测试脚本
data/                 字表、字频、词表源数据
```

## 4. 数据管线

### 4.1 源数据

`data/` 中保留的词表源文件：

```text
base_table.tsv     字、音码、形码、分级
char_freq.tsv      字频
word_lexicon.tsv   词、各字音码、频次
```

上游来源和许可证说明见 `data/SOURCES.md`。`data/lm.gram` 是本地可选语言模型，
不进入 Git；没有它时 Rust 会输出警告并隐藏多词候选。

### 4.2 构建命令

```powershell
cargo build --release
cargo run --release --bin build_lexicon
cargo test --release
```

`build_table` 用于重新生成基础表；`build_lexicon` 从 `word_lexicon.tsv` 生成
`data/lexicon.bin`。当前仓库已清理 `upstream/` 和 `target/`，重新构建 Lua bridge
需要重新取得 Lua 5.4 头文件和 `target/rime_lua.lib`；Rust 核心和词表构建不依赖
`upstream/`。

### 4.3 lexicon.bin

旧实现使用 `HashMap<String, Vec<WordEntry>>` 和前缀树，内存占用较大。当前
`lexicon.bin` 使用紧凑数组，文件头为 `CXLB`（magic `b"CXLB"`，version 1），
包含：

```text
base_count / word_count / max_word_len / total_weight / base_hash
base_blob_len / text_blob_len
base_offsets[base_count + 1]      基础码在 base_blob 中的边界
word_ranges[base_count]           每个基础码的词条范围（start, end）
words[word_count]                 每个词：text_offset u32, text_len u32, weight f64
base_blob                         按字典序排列的基础码文本
text_blob                         所有词文本拼接
```

基础码是每个字的双拼码拼接，词长支持 2–8 字。词条在各自基础码桶内按词频降序、
文本升序排列。

`base_hash` 使用逐字节 FNV-1a，并对每个基础码追加 0xff 分隔。

加载后额外建立内存索引：

- `exact_index`：开放寻址哈希表，精确基础码查询，容量取基础码数量的下一个 2 的幂
  且约为两倍；
- `base_by_length`：按基础码字节长度分组的下标列表，用于
  `has_base_of_length_with_prefix` 和指定长度前缀查询；
- 前缀查询在有序基础码上做下界二分，再扫描匹配项；
- 所有内部比较直接使用字节切片，避免反复 UTF-8 解码。

旧前缀树已经移除，当前不存在 `prefix_tree.bin` 或 `PrefixTree` 模块。

## 5. Decoder 查询流程

入口是 `Decoder::query_at`，依次执行：

1. 转小写；拒绝空输入、超过 `max_input_len`（默认 32 键）或非 ASCII 字母；
2. `decode_complete`：动态规划切分输入，生成完整候选路径；
3. 生成预测候选；
4. 生成部分选择候选；
5. 依次合并完整、预测、部分选择，按文本去重；
6. 返回候选列表，不截断最后的部分选择组。

### 5.1 完整候选

每个 token 是：

```text
2 键双拼 + 0..2 键可选形码
```

兼容小鹤形码的取码方式；形码只用于消歧、分词和提示。完整候选由 DP 将多个词 token
拼接，支持单字、词和多词组合。默认：

```text
max_chars = 8
max_words_per_base = 64
max_multiword_candidates = 20
```

基础分使用归一化 log 概率：

```text
word_score = ln(weight / total_weight)
char_score = ln(freq / total_freq)
```

形码标记有先验：第三个形码键有惩罚，非末字标记有惩罚，分词边界有惩罚（默认
`segmentation_penalty = -0.8`）。

多词候选需要 LM：

- `sentence_lm_threshold = -8.0`；
- 低于阈值视为低质量句子隐藏；
- 没有 LM 时默认隐藏多词候选，完整单词和部分选择仍可用；
- `allow_multiword_without_lm` 仅用于测试。

### 5.2 预测候选

预测只用当前输入，不做下一词预测。两条路径：

- 输入只有一个键：`half_syllable_single_char_predictions`，预测以该键开头的常用单字；
- 多键：`half_syllable_word_predictions`，把最后一键当作下一个字的半音，补出可能
  的第二键，再复用完整解码，限定为单词候选（不生成多词句子）。

预测候选的排序仍然受候选分、用户计数影响；预测候选被选中时学习权重是 0.5。

### 5.3 部分选择

输入长度至少 3 时生成。首个 token 只消费输入前缀，剩余输入交给下一段：

- 首词候选在前，最多 5 组；
- 首字候选在后，不限数量；
- 先用启发式过滤：同一候选文本的多个 token 变体中，优先保留能作为合法
  输入继续的变体。判断标准不是“剩余输入现在能否组成完整词”，而是它是否
  仍是合法输入前缀：可以完整解码，或仍能解析出可继续的 token 前缀。
  例如 `anbo` 中“安”的 `anb` 变体留下 `o`，没有任何可继续的 token 前缀，
  因此只保留 `an` 变体，剩余 `bo` 才能继续选择“柏”；而 `wodyaniua` 中
  “沃”的 `wod` 变体留下 `yaniua`，后者可解析为“亚妮”+ 未完成的 `ua`，
  是合法前缀，不能因为暂时没有完整候选就删掉；
- 过滤后如果仍有两个以上可行变体，全部保留，按文字分组；组内消费多的在前，
  消费少的在后；只有这种情况下才显示 `-b` 这类歧义标记；
- 部分选择的组分数在原有分数上加入输入覆盖精确分：
  `partial_precision_weight * consumed / input_len`，默认权重较小；该分只影响
  部分选择排序，不改变完整候选和预测候选的排序；
- 歧义标记和普通提示分开：普通提示直接显示形码键（不再包括号），
  歧义标记显示为 `-b`，若同时有普通提示则显示为 `-b n`；
- 这种变体保留只用于部分选择；完整候选和预测候选不做消歧义扩展；
- 部分选择整体排在完整和预测之后；
- 不做最后组截断，保证生僻字兜底能翻到后面的页。

### 5.4 手动分词

输入中的 `'` 是 DP 划词的硬边界，而不是只供部分选择使用的提示：

- 先按 `'` 切分输入，并保留每段在原输入中的位置；
- token 不能跨段；每段独立做完整解码；
- 当前输入中的所有段都能完整解码时，把各段的完整候选按分数组合成完整候选
  （如 `an'bo` 能形成 `安柏`）；
- 仍有后续段时，第一段的完整候选还会作为整体输入的部分候选返回；
  其 `consumed` 包含段后的分隔符，使 Rime 选完后直接进入下一段；
- 用户词的基础码和候选文本不包含 `'`；
- 手动分词的完整候选一次选中时，也会按“多段整体”记入用户词；不必一定
  走部分选择链；
- 例如 `wod'yaniua` 的硬边界在第 3 键之后，因此“沃”只允许消费到 `wod`；
  `wo` 会留下段内无法继续的 `d`，`wody` 会跨过边界，二者都不会保留。

部分选择的学习链仍按实际候选位置重建。`find_chain` 不会让一个“已经消费整段
输入”的完整候选遮蔽用户真正点过的分段链；只有找不到分段链时才回退到完整候选。

### 5.5 个人上下文语言模型

默认关闭，配置文件（schema）中打开：

```yaml
coxhup:
  personal_lm: false
```

Lua init 会把这个布尔值写入 `data_dir/personal_lm.enabled`；Rust FFI 打开解码器时读取
该标记，不需要改动 Lua bridge 的函数签名。模型数据保存在用户记忆文件旁边的
`user_memory.lm.tsv`（实际文件名由记忆文件主名推导）。

第一版只做词级 bigram 上下文残差：

- 只使用提交文本的分词结果（`segments`），不使用 base、形码、spans；
- 只学习最终提交，不学习部分选择；不学习未选中的 rejected 候选；
- 上下文取最近提交的最后几个词；
- 评分使用：

```text
log P(next | context) - log P(next)
```

的正残差，只作为一个小权重加分，不重新做全局 unigram；
- 用户词、用户计数、P/W 晋升规则不受它修改；
- 统计有半衰期衰减和候选分数上限；
- 删除用户词时同时清理相关个人上下文统计；
- 完整、预测、部分选择和手动分词候选都可以使用该加分，但完整候选的
  `precision` 常数不会因形码数量改变。

### 5.6 输入长度硬限制

Rust 默认 `max_input_len = 32`，`Decoder::query_at` 对超过 32 键的输入直接返回空。
32 键对应 8 个字，每字 2 键双拼 + 2 键形码，是完整 8 字词的上限。

实测（关闭格式输出后重复查询 40 次平均）：

```text
键数      ni       qrli      yiqinuli   uzvuddtu
 2        0.03ms    -         -          -
 4        0.04ms    0.04ms    -          -
 8        0.13ms    0.12ms    1.06ms     0.06ms
16        1.08ms    0.74ms    4.69ms     0.45ms
24        0.94ms    0.91ms    5.05ms     0.85ms
32        1.07ms    0.94ms    5.21ms     0.88ms
```

最长输入的最坏情况约 5ms，仍在前端可接受范围；把上限降到 24 不能降低最坏延迟，
却会失去“8 字 + 每字 2 键形码”的完整输入能力，因此选择 32 作为上限。

Rime 前端由 `lua_processor@coxhup_limit`（位于 `speller` 之前）执行硬限制：

- 当前输入长度已经达到 `coxhup/max_input_len` 时，再按拼写字母或分隔符会被消费，
  输入串不再增长；
- 空格、数字、方向键、BackSpace、Escape 等选择和编辑键继续放行；
- `coxhup/max_input_len` 在两个 schema 中都设置为 32；
- Rust 后端仍有同样的 32 键硬限制，作为第二道防线。

## 6. 用户记忆

`UserMemory` 保存三部分：

```text
counts       文本 -> 选择计数
words        半永久用户词
provisional  临时用户词
```

计数相关：

- 选择一个候选按候选排名给权重：rank 0 为 1.0，rank < 10 为 0.8，其余为 0.5；
- 预测候选权重再乘 `prediction_user_weight = 0.5`；
- 多步选择额外给完整文本一次计数；
- 被跳过的候选通过 `coxhup_learn_rejection` 每次减去
  `negative_feedback_weight = 0.2`，最低为 0；
- 计数按 90 天半衰期衰减，低于 0.01 删除；
- 文件年龄不足一天时不衰减，避免测试和短时间反复加载改变结果。

用户词：

- 新组出的多步词先进入临时库；
- 普通用户词考察 `user_word_promotion_threshold = 2.0` 后晋升；
- 疑似句子（较长或包含多词 step）考察
  `sentence_word_promotion_threshold = 8.0`；
- 初始权重：半永久 1,000,000，临时 300,000；
- 用户词不随计数衰减删除。

排序增益：

```text
user_boost = 0.6
count >= 2.0 时额外增加 user_high_frequency_boost = 0.8
再叠加 ln(1 + count) * 0.8
```

即高频候选只在已有候选中提高排序，不会凭空生成候选。

### 6.1 手动删除

`user_memory.exe` 支持：

```text
list
remove-count <text>
remove-word <text>
reset
```

候选窗内删除当前高亮候选：

```text
Ctrl+Shift+Delete
```

对应 `Decoder::forget_candidate`：

1. `remove_word(text)` 删除临时和半永久用户词；
2. `remove_count(text)` 删除计数；
3. 有变化时保存到 `user_path`；
4. Lua 调用 `context:refresh_non_confirmed_composition()` 刷新候选。

快捷键只在候选菜单打开、高亮候选存在且能在 Lua `state.meta` 中匹配到 coxhup
候选时生效。按键识别要求 `Ctrl`、`Shift` 按下、`Alt` 未按下且键名为 Delete；
Rime 的修饰键顺序可能不同，因此不直接比较完整字符串。

## 7. C ABI 和 Lua bridge

`src/ffi.rs` 导出：

```c
CoxhupSession* coxhup_open(const char* data_dir, const char* user_memory_path);
void coxhup_close(CoxhupSession* session);
char* coxhup_query(CoxhupSession* session, const char* input, size_t caret);
void coxhup_learn_commit(CoxhupSession* session, const char* input,
                         const char* text, const char* selections_tsv);
void coxhup_learn_rejection(CoxhupSession* session, const char* texts_tsv);
int coxhup_forget_candidate(CoxhupSession* session, const char* text);
void coxhup_free_string(char* value);
```

FFI 优先加载 `data_dir/lexicon.bin`；没有时回退到 `word_lexicon.tsv`。有
`data_dir/lm.gram` 时自动配置 `DecoderConfig::language_model`。

Lua bridge 暴露：

```lua
open(data_dir, user_memory, rust_dll)
query(session, input, caret)
learn(session, input, text, selections_tsv)
reject(session, texts_tsv)
forget(session, text)
close(session)
```

候选查询结果为 TSV：

```text
text <TAB> hint <TAB> consumed <TAB> predicted <TAB> segments <TAB> base
```

Lua 适配层把 Rust 候选转换为 Rime `Candidate`，并维护：

```lua
state.meta[key] = { input, start, end_pos, text, segments, consumed,
                    predicted, rank, base }
```

`key` 由完整输入、候选在输入中的起止位置和候选文本组成。选择/提交时，适配层用
`find_chain` 重建多步选择链，调用 `learn`；同段中排名更高但未被选中的候选调用
`reject`。

Rime 允许在部分选择后继续修改剩余输入。例如输入 `anbbo` 选“安”后再补一个形码
`m`，最终输入变成 `anbbom`，前面“安”的候选元数据仍保存着旧输入 `anbbo`。
`find_chain` 因此按候选的起止位置和文本匹配链，而不再要求链中每一步的 `input`
都等于最终完整输入，否则组合词会被误判为无法学习。

学习不能依赖 `commit_history.size` 单调递增。Rime 在切换焦点或开始新组合后，
历史大小可能回退；曾经用 `history.size > state.history_size` 判断“这是新提交”，
会在 `history=1`、已记录 `2` 时静默跳过该次学习。现在改为 `commit_notifier`
每次触发时直接取 `history:back()` 处理，历史大小只用于调试日志。

Rime 还可能对同一个 context 多次调用 Lua translator 的 `init`。每次 `init`
都必须重新连接 `select_notifier` 和 `commit_notifier`；旧代码只在 context
对象变化时重连，Rime 重建 translator 后旧连接失效，会表现为提交正常上屏
但学习全部静默停止。

`commit_notifier` 只代表一次完整组合的最终提交，部分选择本身不是提交；部分
选择状态体现为 `translate` 里的 `partial_state=true`（光标停在输入内部）。
`post_select` 是选择后 Rime 当前指向的候选，不一定是刚刚选中的那个。

排查时可在 schema 中打开：

```yaml
coxhup:
  debug_log: true
```

日志写入 `%TEMP%\coxhup-learn.log`，包含 `translate`（带 `partial_state`）、
`post_select`、`commit_notifier`、`commit_event`、`chain` 和逐步 `step`
记录。

## 8. Rime schema 与 UI

唯一 schema 模板：

```text
rime-integration/schema/coxhup.schema.yaml.in
```

开发 schema 由模板生成：

```text
rime-user/coxhup.schema.yaml
```

打包 schema 只存在于打包产物中：

```text
target/rime-user-package/rime-user/coxhup.schema.yaml
```

模板中的 `@BRIDGE@`、`@RUST_DLL@`、`@DATA_DIR@`、`@USER_MEMORY@`
由 `cargo xtask` 替换；不再维护两份独立的 schema 文件。

处理器顺序：

```text
ascii_composer
recognizer
key_binder
lua_processor@coxhup_limit
speller
punctuator
selector
navigator
lua_processor@coxhup_forget
express_editor
```

`lua_processor@coxhup_forget` 必须在 `express_editor` 前，才能先于编辑器处理
`Ctrl+Shift+Delete`。

主题在 `rime-user/weasel.custom.yaml`：

```text
horizontal: true
inline_preedit: true
font_point: 11
label_font_point: 10
comment_font_point: 10
```

输入显示在目标程序中，候选窗只显示候选和注释。每页 7 个候选由
`default.custom.yaml` 的 `menu/page_size: 7` 控制。

打包 schema 使用相对路径：

```yaml
coxhup:
  bridge: lua/coxhup_bridge.dll
  rust_dll: lua/coxhup.dll
  data_dir: data
  user_memory: user_memory.tsv
```

开发 schema 使用仓库绝对路径；打包 schema 使用相对路径。两者都由同一个模板生成。

## 9. 构建和打包

一键编译并打包：

```text
cargo xtask package
```

默认是 release 模式，不运行测试，也不编译测试工具。执行内容：

```text
cargo build --release --lib --bin user_memory
cargo run --release --bin build_lexicon
查找或构建 coxhup_bridge.dll
生成开发 schema
生成打包 schema
组装 package
生成 zip
```

输出：

```text
target/rime-user-package/rime-user
target/rime-user-package/rime-user.zip
```

调试模式：

```text
cargo xtask package --debug
```

`--debug` 会：

```text
cargo test
cargo build
cargo run --bin build_lexicon
```

即运行测试、编译所有开发/测试工具，并打包 debug 产物到：

```text
target/rime-user-package-debug/rime-user
target/rime-user-package-debug/rime-user.zip
```

默认 zip 由 Rust 直接写入，不依赖 PowerShell 或其他外部压缩工具；当前采用
store（不压缩）方式，因此 zip 体积会比压缩包大。

可用参数：

```text
--debug             使用 debug profile，运行测试并编译全部工具
--skip-lexicon      不重新生成 lexicon.bin
--bridge <path>     指定 Lua bridge 路径
--lm <path>         指定 lm.gram
--out-dir <path>    指定打包输出目录
```

只生成开发 schema：

```text
cargo xtask schema
cargo xtask schema --check
```

如果 `target/coxhup_bridge.dll` 不存在，`cargo xtask package` 会依次尝试常见的
已安装位置；都找不到且存在 `upstream/lua`、`target/rime_lua.lib` 时，会尝试调用
MSVC 构建。否则用 `--bridge` 指定已有 bridge。当前仓库不包含这些 C++ 构建依赖。
本仓库不包含 GitHub Actions。

发布环境把包安装到默认 Rime 用户目录 `%APPDATA%\Rime`，并运行
`WeaselDeployer.exe /deploy`。

## 10. 测试

```powershell
$env:TEMP = (Resolve-Path 'target\test-tmp').Path
$env:TMP = $env:TEMP
cargo test --release

.\scripts\run-rime-regression.ps1
```

Rust 测试覆盖词表解析、候选、预测、部分选择、学习、计数、删除和 FFI；
Rime 回归使用真实 `rime.dll`，覆盖候选、提示、前缀选择、用户词落盘和
`Ctrl+Shift+Delete`。真实回归需要 `upstream/rime-librime` 头文件、LM 数据和
Weasel 安装目录。

## 11. 已做的取舍

- 不增加下一词预测：常用词由完整编码、形码、LM 和用户记忆解决；生僻词由部分选择
  和用户记忆解决。
- 不使用自建前端：Rime/Weasel 负责输入显示、候选窗、翻页和上屏。
- 不把前缀树作为运行时依赖：紧凑词表加轻量索引在保持毫秒级查询的同时降低内存。
- 用户删除快捷键不弹确认框：候选窗内立即生效，且只匹配 coxhup 候选。
- 用户记忆独立于静态词表，手动删除不会修改 `word_lexicon.tsv`。

## 12. 当前已知限制

- `Ctrl+Alt+Delete` 被 Windows 占用，不能作为输入法快捷键。
- 删除记忆快捷键没有撤销。
- 没有 LM 时多词候选默认隐藏。
- 名字等未登录词第一次需要逐字选择，此后才能由用户记忆加速。
- 当前仓库已删除 `upstream/` 和 `target/`，重新构建 bridge/回归工具前需要恢复
  Lua 头文件、librime 头文件和 `rime_lua.lib`。
