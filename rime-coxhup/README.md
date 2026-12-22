# rime-coxhup：coxhup 的 Rime 桥接

这里包含两条桥接路线：

1. **当前 Windows/Weasel 实机接入：Lua 桥接**（已经编译、部署并验证）

```text
Rime/Weasel 内置 lua_translator
  └─ coxhup-rime/lua/coxhup.lua
       └─ coxhup-rime/lua/coxhup_bridge.dll（Lua C 模块）
            └─ coxhup-rime/lua/coxhup.dll（Rust C ABI）
```

这条路线不需要重编 Weasel 或 librime。Weasel 0.18.0 的 `rime.dll` 自带
Lua 5.4 和 `lua_translator`，已经通过 Rime 引擎探针验证了候选查询和上屏学习。

2. **C++ translator 路线**（保留给后续非 Windows、自定义 librime 构建或正式静态接入）

```text
Rust coxhup 核心
  └─ src/ffi.rs：C ABI
       ├─ coxhup_open(data_dir, user_memory_path)
       ├─ coxhup_query(session, input, caret) -> TSV
       ├─ coxhup_learn_commit(session, input, text, selections_tsv)
       ├─ coxhup_free_string
       └─ coxhup_close

rime-coxhup C++ translator
  └─ coxhup_translator.cc
       └─ Query(input, segment) -> FifoTranslation
            ├─ CoxhupCandidate::end = consumed
            ├─ comment = "(hint)"
            └─ commit notifier -> learn_commit
```

## 当前文件

- `include/coxhup.h`：Rust C ABI 头文件；
- `lua/coxhup_bridge.cc`：Lua C 模块，动态加载 Rust `coxhup.dll`；
- `src/coxhup_translator.cc`：C++ Rime `coxhup_translator` 组件；
- `schema/coxhup-plugin.schema.yaml`：未来使用 `coxhup_translator@coxhup` 的 schema 模板；
- `test/ffi_smoke.cc`：不依赖 Rime 的 Windows DLL 冒烟测试；
- `CMakeLists.txt`：C++ 插件构建入口；
- `../coxhup-rime/lua/coxhup.lua`：当前实际使用的 Lua translator 适配层；
- `../coxhup-rime/rime.lua`：把 `coxhup` 模块挂到 `coxhup_translator`。

## Rust 产物

在仓库根目录构建：

```powershell
cargo build --release
```

Windows 下会生成：

```text
target\release\coxhup.dll
target\release\coxhup.dll.lib
```

`coxhup.dll.lib` 是 C++ 链接所需的 import library；运行时需要 `coxhup.dll` 在插件或 Weasel 能搜索到的位置。

当前 `ffi_smoke.cc` 已经可以验证 C ABI：

```powershell
g++ -std=c++17 -I rime-coxhup/include rime-coxhup/test/ffi_smoke.cc -o target/ffi_smoke.exe
target\ffi_smoke.exe target\release\coxhup.dll data
```

它应该输出 `bi` 的候选 TSV，例如 `比\tb\t2\t\t比\tbi`。

## 构建 Rime 插件

插件依赖 librime 的**私有 C++ 头文件**。Windows 上必须使用 MSVC：
从「x64 Native Tools Command Prompt for VS 2022」启动，或先执行
`call vcvars64.bat`；普通 PowerShell 中找不到 `cl.exe` 是正常的，
因为 Visual Studio 不会把编译器加入全局 `PATH`。

CMake 需要三个变量：

```powershell
cmake -S rime-coxhup -B build-rime-coxhup `
  -DRIME_INCLUDE_DIR=D:/path/to/librime/src `
  -DRIME_LIBRARY=D:/path/to/rime.lib `
  -DCOXHUP_LIBRARY=D:/code/coxhup/target/release/coxhup.dll.lib
cmake --build build-rime-coxhup --config Release
```

`RIME_INCLUDE_DIR` 是包含 `rime/` 和 `rime_api.h` 的 `librime/src`；`RIME_LIBRARY` 是对应的 librime 链接库/import library。

### Windows/Weasel 的当前结论

C++ translator 的外部 DLL 动态加载在 Windows 上仍有 TODO；因此 C++ 路线仍然需要自定义 Weasel/librime 构建或静态接入。

但当前实际使用的 **Lua 桥接路线不需要重编 Weasel/librime**：它使用 Weasel 0.18.0 内置的 `lua_translator`，通过 `coxhup_bridge.dll` 调用 Rust 核心。`coxhup-rime/coxhup.schema.yaml` 已经切换到这条路线。

Lua 桥接的构建方式：

1. 准备 Lua 5.4 头文件（本次开发使用 `upstream/lua`，由 `lua/lua` v5.4.7 克隆）；
2. 从当前 `rime.dll` 生成 Lua import library（本次生成 `target/rime_lua.lib`）；
3. 用 MSVC x64 编译：

```powershell
cl /nologo /std:c++17 /EHsc /utf-8 /LD `
  /I upstream\lua /I rime-coxhup\include `
  rime-coxhup\lua\coxhup_bridge.cc `
  /Fe:coxhup-rime\lua\coxhup_bridge.dll `
  /link target\rime_lua.lib
```

4. 把 `cargo build --release` 生成的 `coxhup.dll` 放到 `coxhup-rime/lua/`；
5. 部署 `WeaselDeployer.exe /deploy`。

`rime.lua` 中通过 `coxhup_translator = require("coxhup")` 导入，
`coxhup.schema.yaml` 使用 `lua_translator@coxhup_translator`，并将 `coxhup/bridge`、
`coxhup/rust_dll`、`coxhup/data_dir`、`coxhup/user_memory` 指向实际路径。

## 插件配置

schema 中应这样引用 translator：

```yaml
engine:
  translators:
    - punct_translator
    - coxhup_translator@coxhup

coxhup:
  data_dir: D:/code/coxhup/data
  user_memory: D:/code/coxhup/data/user_memory.tsv
```

`data_dir` 是 Rust 核心的数据目录；`user_memory` 是可选路径，留空时使用 `data_dir/user_memory.tsv`。也可以用环境变量：

```text
COXHUP_DATA_DIR
COXHUP_USER_MEMORY
```

## 候选映射

- Rust `candidate.text` -> Rime candidate text；
- Rust `candidate.consumed` -> `Candidate.end`（用于前缀/partial selection）；
- Rust `candidate.hint` -> Rime candidate comment，当前包装为 `(hint)`；
- Rust `candidate.segments` 和 `candidate.base` 保存在 C++ candidate 子类中，供上屏学习；
- 光标位置从 Rime context 的 `caret_pos()` 转成当前 segment 内的位置；
- 预测候选的 `consumed == input.len()`，因此会按整段提交。

C ABI 的查询记录格式为：

```text
text <TAB> hint <TAB> consumed <TAB> predicted <TAB> segments <TAB> base
```

## 上屏学习

C++ translator 在 context 的 commit notifier 中读取所有选中候选，拼出
`LearningRecord`，调用新的 C ABI：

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

Lua 路线已经通过 `select_notifier` + `commit_notifier` 和 commit history
完成同样的上屏学习，并且已经在真实 Rime/Weasel 0.18.0 环境验证；C++ 路线的
等价逻辑保留给未来直接接入。

## 真实 Rime 回归测试

`rime-coxhup/tools/rime_regression.cc` 通过动态加载 `rime.dll` 调用 Rime C API，
验证真实 Rime/Lua/Rust 链路。运行：

```powershell
.\scripts\run-rime-regression.ps1
```

脚本会：

- 用 MSVC 构建回归程序；
- 在 `target/rime-regression-user` 建立临时用户目录，避免污染 `coxhup-rime`；
- 使用当前 Weasel `rime.dll` 和用户目录中的 Lua 桥；
- 验证候选、提示、前缀选择、半音节预测和临时用户词落盘。

当前测试覆盖：

```text
ni        -> 你，comment 为 (r)
qrli      -> 权利
ksge      -> 空格，comment 为 (m)
uzvuddtu  -> 守株待兔
qrml      -> 权利，预测候选 comment 为 (i)
nihc      -> 选择“你”+“好”上屏“你好”
nihc      -> 选择“你”+“号”上屏“你号”，并写入临时用户词
```

## 语言模型

Rust 核心现在带有 `OctagramLm`，读取 Rime 的 octagram `.gram` 词级模型：

```text
data/lm.gram  （可选；来自 rimeinn/octagram-data 的 essay 词级模型）
  → OctagramLm::query(context, word, is_rear)
  → 多词候选序列打分
```

- `coxhup_open` 会自动加载 `data_dir/lm.gram`；
- 有多词候选（`segments.len() > 1`）时，Rust 会对相邻词调用 octagram 的 collocation 打分；
- 默认 `sentence_lm_threshold = -8.0`，低于阈值的多词候选仍会被软剪枝；
- 高用户权重的组合仍可通过 `sentence_user_count_threshold` 放回；
- 没有 `lm.gram` 时保持旧行为，所有多词候选默认软剪枝。

当前手工验证：

```text
一起 + 努力   LM 分数约 -0.13，允许出现“一起努力”
仪器 + 努力   LM 分数 -12，不出现“仪器努力”
江泽民 + 同志 LM 分数约 -1.04
江泽民 + 童稚 LM 分数 -12
```

`data/lm.gram` 不入库；模型来源为
`rimeinn/octagram-data`（essay 词级模型，LGPL），可手动下载后放到 `data/lm.gram`。

## 负反馈与打包

Lua 适配层在提交时检查同一个输入段内排名高于最终选择的候选，通过
`coxhup_learn_rejection` 对这些“被跳过”的候选做小幅负反馈。用户计数不会降到零以下。

打包脚本：

```powershell
.\scripts\package.ps1
```

输出 `target\coxhup-rime-package\coxhup-rime`，其中 schema 使用相对于用户目录的路径，
包含 Lua 适配层、两个 DLL、数据和可选 LM 模型。

## 尚未接入

- C++ translator 还没有在 Windows Weasel 中动态加载或静态编入验证；当前产品路径是 Lua 路线；
- 负反馈目前是“选择排名更低的候选”推断，还没有显式翻页/删除候选事件；
- 当前发布包还未压缩成 zip 或生成安装器，也还没有自动写入注册表。
