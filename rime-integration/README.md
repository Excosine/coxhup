# rime-integration：coxhup 的 Rime 桥接

当前 Windows/Weasel 实际使用的是内置 `lua_translator` + Lua C 模块路线：

```text
Rime/Weasel
  └─ lua_translator@coxhup_translator
       └─ rime-user/rime.lua
            └─ rime-user/lua/coxhup.lua
                 └─ rime-user/lua/coxhup_bridge.dll
                      └─ rime-user/lua/coxhup.dll
```

不需要重编 Weasel 或 librime。之前的 C++ `coxhup_translator` 路线已经删除，避免维护一条未使用的
librime 内部接口构建路径。

## 当前文件

- `include/coxhup.h`：Rust C ABI 头文件；
- `lua/coxhup_bridge.cc`：Lua C 模块，动态加载 Rust `coxhup.dll`；
- `schema/coxhup-package.schema.yaml`：相对路径的发布 schema；
- `tools/rime_regression.cc`：真实 Rime 回归测试程序；
- `test/ffi_smoke.cc`：不依赖 Rime 的 Windows DLL 冒烟测试；
- `../rime-user/lua/coxhup.lua`：实际使用的 Lua translator 适配层；
- `../rime-user/rime.lua`：把 `coxhup` 挂到 `coxhup_translator`；
- `../scripts/run-rime-regression.ps1`：真实 Rime 回归入口；
- `../scripts/package.ps1`：生成便携 Rime 用户目录包。

## Rust 与 Lua 桥构建

```powershell
cargo build --release
```

Windows 下生成：

```text
target\release\coxhup.dll
target\release\coxhup.dll.lib
```

发布词表需要用构建工具打包成紧凑格式：

```powershell
cargo run --release --bin build_lexicon
```

会生成：

```text
data\lexicon.bin
```

Rime FFI 优先加载 `lexicon.bin`；缺少 `lexicon.bin` 时回退加载
`word_lexicon.tsv`。查询使用精确基础码哈希索引、按长度分组索引和有序基础码
前缀查找，长输入延迟与旧树路径基本相当。精简后的 Rust 核心常驻内存约 55MB。
发布包只带 `lexicon.bin`，不带 TSV。

Lua C 模块需要 Lua 5.4 头文件和从当前 `rime.dll` 导出的 Lua import library。
当前开发环境使用：

```text
Lua 头文件：upstream/lua（lua/lua v5.4.7）
Lua import library：target/rime_lua.lib（由 rime.dll 的 lua* 导出生成）
```

构建命令：

```powershell
call "D:\Application\visual_studio\VC\Auxiliary\Build\vcvars64.bat"
cl /nologo /std:c++17 /EHsc /utf-8 /LD `
  /I upstream\lua /I rime-integration\include `
  rime-integration\lua\coxhup_bridge.cc `
  /Fe:target\coxhup_bridge.dll `
  /link target\rime_lua.lib
```

然后复制：

```text
target\release\coxhup.dll -> rime-user\lua\coxhup.dll
target\coxhup_bridge.dll  -> rime-user\lua\coxhup_bridge.dll
```

## C ABI

`src/ffi.rs` 暴露：

```c
CoxhupSession* coxhup_open(const char* data_dir, const char* user_memory_path);
char* coxhup_query(CoxhupSession* session, const char* input, size_t caret);
void coxhup_learn_commit(CoxhupSession* session, const char* input,
                         const char* text, const char* selections_tsv);
void coxhup_learn_rejection(CoxhupSession* session, const char* texts_tsv);
int coxhup_forget_candidate(CoxhupSession* session, const char* text);
void coxhup_free_string(char* value);
void coxhup_close(CoxhupSession* session);
```

查询记录格式：

```text
text <TAB> hint <TAB> consumed <TAB> predicted <TAB> segments <TAB> base
```

## 候选映射

- Rust `candidate.text` -> Rime candidate text；
- Rust `candidate.consumed` -> `Candidate.end`（用于前缀/partial selection）；
- Rust `candidate.hint` -> Rime candidate comment，包装为 `(hint)`；
- Rust `candidate.segments` 和 `candidate.base` 保存在 Lua 状态中，供上屏学习；
- 光标位置从 Rime context 的 `caret_pos()` 转成当前 segment 内的位置；
- 预测候选的 `consumed == input.len()`，按整段提交。

## 上屏学习与负反馈

Lua 适配层通过 `select_notifier` + `commit_notifier` 收集选中候选和
`commit_history`，调用：

```c
void coxhup_learn_commit(CoxhupSession* session,
                         const char* input,
                         const char* text,
                         const char* selections_tsv);
```

`selections_tsv` 每行六个字段：

```text
text <TAB> segments <TAB> consumed <TAB> predicted <TAB> rank <TAB> base
```

Rust 侧会：

- 按候选排名累加选择权重；
- 多步组合累积完整文本；
- 新用户词进入临时库；
- 达到阈值后晋升半永久库；
- 如果配置了用户记忆路径，立即保存。

同一输入段内如果选择排名更低的候选，排名更高但被跳过的候选通过
`coxhup_learn_rejection` 降低用户计数（每次 0.2，最低 0）。

候选窗中高亮某个 coxhup 候选后按 `Ctrl+Shift+Delete`，Lua 处理器通过
`coxhup_forget_candidate` 删除该文本的临时/半永久用户词和选择计数，
保存用户记忆后刷新当前候选。桥接层对应方法为 `bridge.forget(session, text)`。

用户计数达到 2 次后进入高频候选优先，额外获得 `ln(1 + count) * 0.8`
的排序增益；预测候选被选中时计数权重为 0.5。计数每 90 天衰减一半，
低于 0.01 时清理。手动管理由 `src/bin/user_memory.rs` 提供：

```powershell
cargo run --release --bin user_memory -- rime-user\user_memory.tsv list
cargo run --release --bin user_memory -- rime-user\user_memory.tsv remove-count 权利
cargo run --release --bin user_memory -- rime-user\user_memory.tsv remove-word 神里
cargo run --release --bin user_memory -- rime-user\user_memory.tsv reset
```

修改用户记忆前应关闭 WeaselServer。

## 真实 Rime 回归测试

```powershell
.\scripts\run-rime-regression.ps1
```

脚本会构建 `target\rime_regression.exe`，使用临时用户目录调用当前 Weasel
`rime.dll`，覆盖候选、提示、前缀选择、临时用户词、负反馈和 LM 多词候选。

## 语言模型

Rust 核心使用 `OctagramLm` 直接读取 Rime octagram 的 `.gram` 文件，不依赖
librime 内部 `Grammar` 对象。当前模型：

```text
data/lm.gram
来自 rimeinn/octagram-data 的 essay 词级模型（LGPL，不入库）
```

- `coxhup_open` 自动加载 `data_dir/lm.gram`；
- 多词候选对相邻词做 collocation 打分；
- 有 LM 时按 `sentence_lm_threshold` 判断多词候选质量；旧的用户计数句子判定已移除；
- 没有 LM 时输出警告，并默认隐藏多词候选，完整单字/单词和部分选择候选仍可用；
- 预测候选只保留单词补全，不展示多词预测。

模型下载：

```powershell
.\scripts\fetch-lm.ps1
```

## 打包

```powershell
.\scripts\package.ps1
```

输出：

```text
target\rime-user-package\rime-user
target\rime-user-package\rime-user.zip
```

包含相对路径 schema、Fluent `weasel.custom.yaml`、Lua 适配层、两个 DLL、数据、
可选 `lm.gram` 和 `Install-RimePackage.ps1`。

### Weasel Fluent 界面

`rime-user/weasel.custom.yaml` 已纳入版本控制：

- 横向候选栏；
- `inline_preedit: true`：输入显示在目标程序文本框；
- 候选窗口只显示候选和注释；
- 圆角、轻阴影、Fluent 浅色配色。

### 部分选择与学习

- 当前输入的首字/首词 token 作为部分选择候选，排在完整候选和预测候选之后；
- 选择后按 `consumed` 消费对应键数，剩余输入继续；
- 预测候选被选中时，用户计数权重降低为 `0.5`；
- 用户计数降到 0 时清理，不写入用户记忆文件。
