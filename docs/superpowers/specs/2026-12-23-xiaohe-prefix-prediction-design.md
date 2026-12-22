# 小鹤音形改进：前缀候选、两步组词与半音码预测

- 日期：2026-12-23
- 状态：已实现于 `coxhup` 第二版核心与虚拟前端
- 前置：`2026-12-22-xiaohe-m2-v2-core-design.md`

## 1. 目标

保持“辅助码属于每个字、可选、可省略”的语义，在当前 1–4 字候选范围内增加：

1. 完整候选之外的**前缀候选**，用于把词拆成多次选择来组成不在词表里的词；
2. 末尾字只输入了音码第一键时的**半音码预测**；
3. 虚拟前端对齐 Rime `express_editor` 的组合/提交语义；
4. 记录组合会话，为后续词汇记忆留下数据。

本轮不引入长输入自适应剪枝、整句解码、未开始字的预测或 Rime 插件。

## 2. 候选契约

`core::Candidate` 扩展为：

```rust
pub struct Candidate {
    pub text: String,
    pub hint: Option<String>,
    pub consumed: usize,          // 消费当前输入缓冲的键数
    pub predicted: Option<String>, // 预测补出的音码键
}
```

- `consumed == input.len()`：完整消费；
- `consumed < input.len()`：前缀候选，前端扣掉已消费键后继续处理剩余输入；
- `predicted.is_some()`：预测候选，`consumed` 仍然是**已经输入的键数**；
- 完整候选/前缀候选 `predicted = None`。

**提示语义统一为“下一个有效键”**：若输入该提示键，该候选仍会留在当前候选列表中。
- 普通候选：取最后一个字剩余形码的第一个键；
- 预测候选：取补出的音码键；
- 最后一个字形码已经完整时没有提示。
多字候选的任意字都可以带形码，因此未在末字标记的候选也可以提示末字剩余形码。

例如 `bi` 的 `比` 提示 `(b)`；`qrml` 的 `权力` 提示 `(i)`；`qrmli` 的 `权力/权利` 分别提示 `(v)/(h)`；`qrmliv` 的 `权力` 提示 `(p)`。

未来 Rime 插件里 `consumed` 对应 `Candidate.end - segment.start`；预测候选的 `end` 也是输入末尾，因此 Rime 的 `express_editor` 会在消费完输入时整体提交。Weasel 前端不需要感知这些字段。

## 3. 三层候选

### 3.1 完整候选 `decode_complete`

单字/词 token、DP 分词。每个字都可以独立带 0/1/2 键形码前缀（不再限制为词内唯一一个特殊字）。词 token 枚举每个字形码长度的组合后，从输入中取各部分双拼拼回基础码查词表，并逐字校验形码前缀。

例如 `qrmliv` 可解析为 `权(qr+m) + 力(li+v)` → `权力`；`qrmlih` 为 `权(qr+m) + 利(li+h)` → `权利`。

候选消费整个输入。

### 3.2 前缀候选 `choose_prefix`

只在下列情况附加：

- 完整候选为空；或
- 完整候选中存在至少 2 个字的词/短语候选。

整串已经只解析为单字时，不塞入更短前缀，避免干扰单字选择。

前缀选择规则：

1. 从长到短找第一个前缀长度 `len`，满足：
   - 该前缀自身有完整候选；
   - 剩余后缀也有完整候选。
2. 没有这种长度，但当前正在预测状态（预测候选非空）时，回退到“最长的有完整候选的前缀”。
3. 否则不附加前缀候选。

因此：

- `ufpli`：选 `ufp` 前缀，剩 `li`；完整候选为 `神力`、`身历`，前缀候选为 `神`、`身`；
- `lmmm`：选 `lm` 前缀，剩 `mm`；
- `lmzmm`：选 `lmz` 前缀，剩 `mm`；
- `qrml`：完整候选为空，预测存在；前缀回退到 `qrm`，剩 `l`；
- `ufp`：完整输入只是单字候选，不附加 `uf` 前缀。

合并顺序：

- 有完整候选：完整候选组 → 前缀候选组；
- 无完整候选：预测候选组 → 前缀候选组；
- 同文本去重，优先保留消费更多的版本。

提示不再分组各自计算，而是对所有候选统一使用“下一个有效键”的规则（见第 2 节）。

### 3.3 半音码预测 `predictions_for`

只在整个输入没有任何完整候选时启动：

1. 取输入最后一个键作为已开始字的音码第一键；
2. 只枚举字表中真实存在的第二键（`pinyin_second` 矩阵，不盲试 26 个字母）；
3. 对每个第二键追加到输入末尾，复用 `decode_complete`；
4. 只保留候选文本字数 ≥ 2 的结果（排除首键就出单字的预测）；
5. 按文本去重，保留得分最高的补全键；
6. 预测候选 `consumed = input.len()`，`predicted = "补出的键"`；`hint` 也使用这个补出的键。

例子：

- `qrm`：已有完整单字候选，不预测；
- `qrml`：补 `i` → `qrmli` → 预测出 `权利`、`权力`、`权略`、`权量` 等，提示分别为补出的键；随后附 `qrm` 前缀候选 `权`、`棬`；
- `q`：补全后都是单字，过滤掉，不预测；
- `ufpli`：已有完整词候选，不预测。

为减少重复计算，一次查询内缓存 `decode_complete` 结果；前缀/后缀验证和预测都复用缓存。

## 4. 虚拟前端

语义对齐 Rime `express_editor`：

- 选中前缀候选（`consumed < buffer.len()`）时：把候选文本放入组合区，扣掉已消费输入，保留剩余缓冲继续查询；
- 选中完整候选或预测候选（`consumed == buffer.len()`）时：组合区文本 + 候选文本整体上屏；
- 组合文本显示在 `>组合文本剩余缓冲`；
- Esc 取消组合区并清空缓冲；BackSpace 仍只删缓冲最后一个字符（本轮不实现 Rime 的“重开上一段”）。

每次上屏记录一次 `CompositionRecord`：

```rust
pub struct SelectionStep {
    pub text: String,
    pub consumed: usize,
    pub predicted: Option<String>,
}
pub struct CompositionRecord {
    pub input: String,
    pub selections: Vec<SelectionStep>,
    pub text: String,
}
```

例如 `ufpli` 两次选择 `神`、`里` 的记录为：

- input: `ufpli`
- selections: `[(神, 3, None), (里, 2, None)]`
- text: `神里`

`qrml` 直接选预测的 `权力` 时记录 `selection.predicted = Some("i")`，供后续记忆推导完整音码。

## 5. Rime 调查结论

- librime `b15f0138...` 的 `Candidate` 带 `start/end`；`Segment::Close()` 在 `candidate.end < segment.end` 时切出部分段；`Engine::OnSelect()` 会继续处理剩余输入；
- `express_editor` 设置 `_auto_commit`，消费完输入时整体提交 `GetCommitText()`；
- Weasel 只负责把鼠标/键盘选择转成 Rime API 调用并显示 `preedit`/候选/comment；不需要知道消费长度；
- rime-ice `a324536f...` 的小鹤双拼方案使用 `express_editor`，候选数由 `menu/page_size` 由用户配置（默认 5），Weasel 最多显示 100 个；
- 未来插件让 Translator 候选的 `end` 等于消费位置即可，预测候选 `end` 仍在输入末尾。

## 6. 测试

- 核心单元：前缀候选、消费长度、半音码预测、无完整候选才预测、首键不预测、每个字独立带形码、统一提示；
- UI 单元：假后端模拟 `ufpli` 两步选择、组合区暂存、整体提交、会话记录；
- 集成：`ufpli`/`qrml`/`qrmli`/`qrmliv`/`qrmlih` 的真实数据行为、真实 `Decoder` + `VirtualIme` 两步选择；
- 批处理样例覆盖 `biru`、`lmmm`、`lmmms`、`birubiru` 的前缀候选和总数变化。
