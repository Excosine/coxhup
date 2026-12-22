# coxhup-rime：Weasel 开发用户目录

这个目录是当前 **Weasel/Rime 实机接入目录**，不再是占位 table_translator 方案。

当前链路：

```text
Weasel
  └─ Rime 内置 lua_translator@coxhup_translator
       └─ rime.lua: coxhup_translator = require("coxhup")
            └─ lua/coxhup.lua（Lua 适配层）
                 └─ lua/coxhup_bridge.dll（Lua C 模块）
                      └─ lua/coxhup.dll（Rust 核心）
```

因此当前 Windows/Weasel 使用不需要重新编译 Weasel 或 librime。

## 当前文件

- `default.custom.yaml`：启用 `coxhup` schema，默认每页 5 个候选；
- `coxhup.schema.yaml`：使用 `lua_translator@coxhup_translator`；
- `rime.lua`：导入 `coxhup` Lua 模块；
- `lua/coxhup.lua`：Rime candidate / 光标 / 选择学习的 Lua 适配层；
- `lua/coxhup_bridge.dll`：需要构建，不入库；
- `lua/coxhup.dll`：Rust 核心 cdylib，需要构建，不入库；
- `user_memory.tsv`：Rust 用户记忆，运行时生成，不入库。

## 构建和部署

在仓库根目录：

```powershell
cargo build --release
```

然后按 [rime-coxhup README](../rime-coxhup/README.md) 的 Lua 桥接步骤构建
`coxhup_bridge.dll`，并复制：

```text
target\release\coxhup.dll      -> coxhup-rime\lua\coxhup.dll
target\coxhup_bridge.dll       -> coxhup-rime\lua\coxhup_bridge.dll
```

当前 `coxhup.schema.yaml` 使用开发机绝对路径：

```text
D:/code/coxhup/coxhup-rime/lua/coxhup_bridge.dll
D:/code/coxhup/coxhup-rime/lua/coxhup.dll
D:/code/coxhup/data
D:/code/coxhup/coxhup-rime/user_memory.tsv
```

移动仓库或发布 recipe 时必须同步修改这些路径。

部署：

```powershell
WeaselDeployer.exe /deploy
```

## 真实 Rime 回归

仓库根目录执行：

```powershell
.\scripts\run-rime-regression.ps1
```

它会构建 `rime_regression.exe`，并使用一个临时用户目录调用真实的 Weasel
`rime.dll`，覆盖候选、提示、前缀选择、用户词落盘和跳过候选的负反馈。

回归测试需要 `data/lm.gram`，可先执行：

```powershell
.\scripts\fetch-lm.ps1
```

该模型来自 `rimeinn/octagram-data` 的 essay 词级模型（LGPL），仅本地使用，不入库。

## 负反馈

Lua 适配层会在选择时比较同一输入段内被跳过的候选：如果选中的候选排名更低，
排名更高的候选会收到 Rust `coxhup_learn_rejection` 负反馈，降低其用户计数。
用户记忆仍由 Rust 两级库保存。

## 打包

```powershell
.\scripts\package.ps1
```

会生成 `target\coxhup-rime-package\coxhup-rime`：包含相对路径 schema、Lua 适配层、
两个 DLL、数据和可选 LM 模型。目标目录可整体作为 Rime 用户目录使用。

## 开发用户目录

Weasel 可通过注册表指向本目录：

```text
HKCU\Software\Rime\Weasel
  RimeUserDir = D:\code\coxhup\coxhup-rime
```

可直接导入 [set-weasel-dev-userdir.reg](set-weasel-dev-userdir.reg)，恢复默认使用
[clear-weasel-dev-userdir.reg](clear-weasel-dev-userdir.reg)。

## 验证样例

```text
ni      -> 你 / 尼 / 呢 ...
nihc    -> 你好 / 拟好 / 你 ...
qrli    -> 权利 / 权力 ...
ksge    -> 空格 / 空 ...
uzvuddtu -> 守株待兔 / 守住 ...
qrml    -> 权利 / 权力 ...（半音节预测）
yiqinuli -> 一起努力 / 一起 / 仪器 ...（LM 允许的高搭配多词候选）
```

`data/lm.gram` 存在时，Lua 桥打开的 Rust 核心会自动加载词级 octagram 模型；
`一起努力` 这类高搭配多词候选项不再被固定句子规则全部隐藏。

括号中的形码提示来自 Rust 核心；前缀候选的 `consumed` 会映射到 Rime 的
`Candidate.end`。上屏事件通过 Lua 选择/提交回调写回 `user_memory.tsv`。

开发日志在 `%TEMP%\rime.weasel`；`HKCU\Software\Rime\Weasel\LogLevel` 非零启用。
