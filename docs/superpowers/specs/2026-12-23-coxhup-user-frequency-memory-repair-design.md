# coxhup 用户高频候选与记忆修复设计

## 目标

在现有 Rust 核心、Lua/Rime 接入和两级用户库之上增加个人化能力：

- 当前输入下，用户经常选中的候选获得更高排序优先级；
- 用户记忆可以自动修复：预测降权、跳过负反馈、零计数清理、时间衰减；
- 用户记忆可以手动管理：查看、删除计数、删除用户词、重置；
- 不增加下一词预测，不改变 Rime 前端结构。

## 1. 用户高频候选优先

不新增候选来源，只调整已有候选的排序分。适用对象包括：

- 完整单字/单词候选；
- 多词候选；
- 用户自组词；
- 部分选择候选；
- 预测候选。

新增配置：

```rust
user_high_frequency_threshold: 2.0
user_high_frequency_boost: 0.8
```

用户选择计数达到阈值后，原有用户增益之外再加：

```text
ln(1 + count) * user_high_frequency_boost
```

现有 `user_boost` 仍参与计算。高频计数使用衰减后的值，避免历史久远的记录永久压制当前输入。

不生成下一词预测，也不改变候选分组结构。

## 2. 自动修复

保留现有：

- 跳过候选负反馈；
- 预测候选选择权重乘 `0.5`；
- 计数为零时从 map 移除；
- 临时/半永久用户词晋升阈值不变。

新增时间衰减：

- 候选计数半衰期：90 天；
- 按用户记忆文件最后修改时间计算经过天数；
- 不足 1 天不衰减，避免刚保存的文件被轻微改写；
- 只衰减候选计数，不删除半永久用户词；
- 衰减后计数低于 `0.01` 时移除；
- 衰减在 `UserMemory::load` 时应用，下一次学习保存时写回。

## 3. 手动管理

新增 `user_memory` 二进制：

```text
user_memory list <memory.tsv>
user_memory remove-count <memory.tsv> <text>
user_memory remove-word <memory.tsv> <text>
user_memory reset <memory.tsv>
```

- `list` 输出用户计数和两级用户词；
- `remove-count` 删除候选选择计数；
- `remove-word` 删除临时和半永久用户词；
- `reset` 清空用户记忆；
- 修改前需关闭 WeaselServer，避免运行中的 Rust 会话覆盖文件；
- 打包时把 `user_memory.exe` 放入发布包。

## 4. 测试

- 高频阈值前后排序分变化；
- 90 天衰减和低计数清理；
- remove-count / remove-word / reset；
- 手动 CLI 的基本命令输出；
- 现有 Rust 测试和真实 Rime 回归；
- 重新部署 Weasel、重新生成 zip 包。
