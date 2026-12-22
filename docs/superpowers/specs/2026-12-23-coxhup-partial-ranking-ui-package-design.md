# coxhup 部分选择、排序、Weasel 界面与打包设计

## 目标

在功能与候选结构上做一次收束：

- 把现有前缀候选和逐字部分选择合并为同一种部分选择候选；
- 去掉旧的固定句子判定，多词候选完全由通用分数和数量预算控制；
- 缺少 LM 时继续可用完整候选，但输出警告；
- 优化用户记忆对预测选择的学习权重；
- 增加 Weasel Fluent 横向皮肤，输入显示在目标程序文本框，候选框只显示候选；
- 改进打包，包含主题、压缩包和安装辅助脚本。

LM 不用于预测，不扩大预测范围。

## 1. 统一部分选择

当前有两套语义相近的机制：

- `choose_prefix`：只在剩余输入可解析时返回一个前缀候选；
- 计划中的逐字部分选择：无完整候选时补首字/首词。

两者都表示“当前候选只消费输入前缀，剩余输入继续处理”，因此完全合并。

新的部分选择候选：

- 从当前输入段第一个位置调用 token 生成；
- 只包含 `consumed < 当前输入长度` 的 token；
- 同时包含单字和词 token；
- 同一文本的多个解析长度取最长 `consumed`；
- 按单字和词分组；单字全部保留，作为最后兜底，首词限制为 5 个：

```rust
max_partial_words = 5
```

- 选择后由 Rime 消费对应键数，剩余输入成为下一段；
- 删除 `choose_prefix`，不再维护单独的前缀候选组。

### 候选顺序

```text
完整候选
预测候选
部分选择候选（最后）
```

部分选择服务于生僻字、专名和句子，排在最后，不抢占常用完整候选。

## 2. 句子判定与 LM

删除旧的固定句子判定：

- 删除 `soft_prune_sentences`；
- 删除 `sentence_user_count_threshold`；
- 删除基于这些字段的 `sentence_is_soft_pruned*`；
- 多词候选仍受 `max_multiword_candidates` 数量预算限制；
- 保留 `sentence_lm_threshold` 作为 LM 质量门槛，不再使用用户选择计数判断句子。

有 LM 时，LM 分数继续加入多词候选的排序分；低于 `sentence_lm_threshold` 的
多词候选不展示。没有 LM 时：

- 完整候选、部分候选和预测候选仍可用；
- 多词候选默认隐藏；
- 在 Rust FFI 打开会话和 Lua translator 初始化时输出警告，提示缺少
  `data/lm.gram`；
- 不自动下载模型；
- `allow_multiword_without_lm` 仅作为测试内部开关，默认关闭。

预测候选只保留单词级预测，不生成多词预测句子。

## 3. 候选排序与用户记忆

### 排序

候选组顺序固定为：

```text
完整候选 > 预测候选 > 部分选择候选
```

完整候选内部继续使用现有的字频、词频、用户权重、分词惩罚和 LM 多词分数。
同分按文本稳定排序。完整候选优先于其他组，去重时保留先出现的完整候选。

### 用户记忆

- 预测候选被选中时，选择计数权重乘以 `prediction_user_weight`，默认 `0.5`；
- 负反馈继续使用跳过候选扣减，最低为 0；
- 计数降到 0 时从 map 中移除，保存时只写正计数；
- 用户词临时库/半永久库的晋升阈值不变；
- 本轮不引入时间衰减。

## 4. Weasel Fluent 横向界面

新增并纳入版本控制的 `rime-user/weasel.custom.yaml`：

- `menu/page_size: 7`；
- `style/horizontal: true`；
- `style/inline_preedit: true`；
- `style/preedit_type: composition`；
- 自定义 `coxhup_fluent` 浅色配色：Fluent 轻背景、强调色高亮、细边框、圆角、轻阴影；
- 配色显式使用 `color_format: argb`，避免 Weasel 默认 ABGR 造成的透明/偏色问题；
- 使用 `Microsoft YaHei UI` 和 Segoe UI 字体层级；
- `inline_preedit` 让输入拼音显示在目标程序文本框内；候选窗口只绘制候选和注释；
- 目标程序不支持 inline preedit 时，输入显示行为由 Weasel 决定。

## 5. 打包

`scripts/package.ps1` 增强：

- 打包 `weasel.custom.yaml`；
- 生成 zip；
- 生成 `Install.ps1`，支持复制到指定 Rime 用户目录并备份已有主题/默认配置；
- 打包前检查 Rust DLL、Lua bridge、schema、数据文件是否齐全；
- 保持相对路径，不写入开发机绝对路径。

## 验证

- Rust 单元测试：部分选择候选项、LM 缺失警告路径、预测学习降权、计数清理；
- Rust 集成测试：`annasitaxx` 逐字选择“安娜丝塔夏”；
- 真实 Rime 回归：候选、部分选择、学习、负反馈、LM 多词候选；
- Weasel 部署后检查生成配置和横向/inline preedit 配置生效；
- 打包脚本生成目录和 zip，包内包含主题；安装脚本做 dry-run 检查。
