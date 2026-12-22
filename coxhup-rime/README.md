# coxhup-rime：Rime 开发用户目录骨架

这个目录是一个**隔离的 Rime 用户数据目录骨架**，不是 `rime-cli` 的 recipe 清单；
等 coxhup 的 Rime 插件跑通后，再把同一批文件组织成 recipe 即可。

当前用于尽早跑通：

- Rime 部署；
- Weasel 候选界面；
- schema、词表和插件加载链路；
- 后续 coxhup 自定义 translator/filter 的接入位置。

它不是最终的小鹤音形方案。当前为了能立即部署，`coxhup.schema.yaml` 使用 Rime
内置的 `table_translator`，词表只包含 [coxhup.dict.yaml](coxhup.dict.yaml) 里的少量
基础双拼码样例。

## 当前文件

- `default.custom.yaml`：启用 `coxhup` schema，默认每页 5 个候选；
- `coxhup.schema.yaml`：开发用 schema，使用 `express_editor`、`navigator` 等 Rime 组件；
- `coxhup.dict.yaml`：占位样例词表，使用小鹤双拼基础码，**不等于正式数据**。

## 临时验证

1. 关闭 Weasel。
2. 可直接双击导入 [set-weasel-dev-userdir.reg](set-weasel-dev-userdir.reg)，
   把用户目录指向 `D:\code\coxhup\coxhup-rime` 并启用 Weasel 日志；
   仓库路径变化时先编辑该文件中的 `RimeUserDir`。恢复默认使用
   [clear-weasel-dev-userdir.reg](clear-weasel-dev-userdir.reg)。
3. 也可以手工设置注册表（避免覆盖日常 `%AppData%\Rime`）：

   ```text
   HKCU\Software\Rime\Weasel
     RimeUserDir = D:\code\coxhup\coxhup-rime
   ```

   也可以把两个 YAML 和词表复制到 `%AppData%\Rime` 做一次性测试。

4. 部署：

   ```powershell
   WeaselDeployer.exe /deploy
   ```

5. 在 Weasel 中切换到 `coxhup` 方案，尝试输入：

   ```text
   qrli -> 权力 / 权利
   ksge -> 空格
   uzvuddtu -> 守株待兔
   ```

这些样例只验证 Rime 部署和候选界面；我们的可选形码、逐字提示、半音节预测、
两级用户库和句子软剪枝不会由这个临时 `table_translator` 提供。

## 后续替换点

真正的方案应把 `coxhup.schema.yaml` 的 `translators`/`filters` 换成 coxhup 自己的
Rime translator/filter（Rust 核心通过 C ABI 或 C++ 插件桥接），并移除占位词表。
届时 `default.custom.yaml`、用户目录隔离和部署/日志流程仍可复用。

插件桥接骨架已放在仓库的 [rime-coxhup](../rime-coxhup/README.md)，其中包含
Rust C ABI、`coxhup_translator` C++ 组件、schema 模板和 Windows 加载限制说明。

开发日志在 `%TEMP%\rime.weasel`；可在 `HKCU\Software\Rime\Weasel` 设置
`LogLevel`（DWORD，非零启用）。
