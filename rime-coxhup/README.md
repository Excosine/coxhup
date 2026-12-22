# rime-coxhup：coxhup 的 Rime translator 桥接骨架

这里是最小 Rime 插件桥接，不是完整 Rime 输入法。

当前已经打通的链路：

```text
Rust coxhup 核心
  └─ src/ffi.rs：C ABI
       ├─ coxhup_open(data_dir, user_memory_path)
       ├─ coxhup_query(session, input, caret) -> TSV
       ├─ coxhup_free_string
       └─ coxhup_close

rime-coxhup C++ translator
  └─ coxhup_translator.cc
       └─ Query(input, segment) -> FifoTranslation
            ├─ SimpleCandidate::end = consumed
            └─ comment = "(hint)"
```

## 当前文件

- `include/coxhup.h`：Rust C ABI 头文件；
- `src/coxhup_translator.cc`：Rime `coxhup_translator` 组件，模块名 `coxhup`；
- `schema/coxhup-plugin.schema.yaml`：未来使用 `coxhup_translator@coxhup` 的 schema 模板；
- `test/ffi_smoke.cc`：不依赖 Rime 的 Windows DLL 冒烟测试；
- `CMakeLists.txt`：插件构建入口。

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

它应该输出 `bi` 的候选 TSV，例如 `比\tb\t2\t`。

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

### Windows/Weasel 的重要限制

当前 upstream librime 的外部插件加载器在 Windows 上仍有 TODO，不能假设把 `rime-coxhup.dll` 丢进目录就会被 Weasel 自动加载。实际验证有两条路：

1. 做一个 **自定义 Weasel/librime 构建**，把 `coxhup_translator.cc` 和 Rust 库静态/直接编入；
2. 先把插件在 Linux/macOS 的 librime external plugin 环境验证，再处理 Windows 的静态接入。

所以在插件进入 Weasel 之前，`coxhup-rime/coxhup.schema.yaml` 仍保留占位的 `table_translator`，不自动切换到这个插件。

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

因此上屏学习已经接上，但还需要真实 Weasel 加载插件后才能验证实际事件。

## 尚未接入

- 还没有在 Windows Weasel 中动态加载或静态编入验证；
- 还没有替换占位 schema 的 `table_translator`；
- Rime 兼容的旧 `coxhup.dict.yaml` 仍保留用于部署占位方案。
