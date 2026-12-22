# rime-user：Weasel 开发用户目录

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

- `default.custom.yaml`：启用 `coxhup` schema，默认每页 7 个候选；
- `weasel.custom.yaml`：Fluent 浅色横向候选栏、圆角和轻阴影，启用 `inline_preedit`；
- `coxhup.schema.yaml`：使用 `lua_translator@coxhup_translator` 和
  `lua_processor@coxhup_forget`；
- `rime.lua`：导入 `coxhup` translator 和候选窗删除处理器；
- `lua/coxhup.lua`：Rime candidate / 光标 / 选择学习 / 删除记忆的 Lua 适配层；
- `lua/coxhup_bridge.dll`：需要构建，不入库；
- `lua/coxhup.dll`：Rust 核心 cdylib，需要构建，不入库；
- `user_memory.tsv`：Rust 用户记忆，运行时生成，不入库。

## 构建和部署

在仓库根目录：

```powershell
cargo build --release
```

然后按 [rime-integration README](../rime-integration/README.md) 的 Lua 桥接步骤构建
`coxhup_bridge.dll`，并复制：

```text
target\release\coxhup.dll      -> rime-user\lua\coxhup.dll
target\coxhup_bridge.dll       -> rime-user\lua\coxhup_bridge.dll
```

当前 `coxhup.schema.yaml` 使用开发机绝对路径：

```text
D:/code/coxhup/rime-user/lua/coxhup_bridge.dll
D:/code/coxhup/rime-user/lua/coxhup.dll
D:/code/coxhup/data
D:/code/coxhup/rime-user/user_memory.tsv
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

## 负反馈与用户记忆修复

Lua 适配层会在选择时比较同一输入段内被跳过的候选：如果选中的候选排名更低，
排名更高的候选会收到 Rust `coxhup_learn_rejection` 负反馈，降低其用户计数。
用户记忆仍由 Rust 两级库保存。

- 选择计数达到 2 次后进入高频候选优先，排序额外增益；
- 预测候选被选中时学习权重为 0.5；
- 候选计数按 90 天半衰期衰减，低于 0.01 时清理；
- 计数为 0 的条目不再写入文件；
- 用户词本身不随时间自动删除。

手动管理（修改前先关闭 WeaselServer）：

```powershell
target\release\user_memory.exe rime-user\user_memory.tsv list
target\release\user_memory.exe rime-user\user_memory.tsv remove-count 权利
target\release\user_memory.exe rime-user\user_memory.tsv remove-word 神里
target\release\user_memory.exe rime-user\user_memory.tsv reset
```

发布包中也包含 `user_memory.exe`。

候选窗内可以直接删除当前高亮候选的记忆：

```text
Ctrl+Shift+Delete
```

它会删除该文本的临时/半永久用户词和选择计数，并刷新候选列表。`Ctrl+Alt+Delete`
是 Windows 保留的安全注意序列，不能使用。

## 打包

```powershell
.\scripts\package.ps1
```

会生成 `target\rime-user-package\rime-user` 和同名 zip：
包含相对路径 schema、Fluent 主题、Lua 适配层、两个 DLL、数据、可选 LM 模型和
`Install-RimePackage.ps1`。目标目录可整体作为 Rime 用户目录使用。

界面相关：

- `style/horizontal: true`：横向候选；
- `style/inline_preedit: true`：输入显示在目标程序文本框；
- 候选窗口只显示候选和注释；
- 字体 `11`，序号/注释字体 `10`；
- 配色使用 Rime 主题工坊的 `custom_light` / `custom_dark`。

## 开发用户目录

Weasel 可通过注册表指向本目录：

```text
HKCU\Software\Rime\Weasel
  RimeUserDir = D:\code\coxhup\rime-user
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

`data/lm.gram` 存在时，Lua 桥打开的 Rust 核心会自动加载词级 octagram 模型，
并用 LM 分数作为多词候选的质量门槛。缺少 `data/lm.gram` 时会输出警告，此时
多词候选默认隐藏，但完整单字/单词候选和部分选择候选仍可用。

部分选择候选放在完整候选和预测候选之后；输入 `annasitaxx` 时可以逐个选择
`安`、`娜`、`丝`、`塔`、`夏`。

括号中的形码提示来自 Rust 核心；前缀候选的 `consumed` 会映射到 Rime 的
`Candidate.end`。上屏事件通过 Lua 选择/提交回调写回 `user_memory.tsv`。

开发日志在 `%TEMP%\rime.weasel`；`HKCU\Software\Rime\Weasel\LogLevel` 非零启用。
