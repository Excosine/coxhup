# coxhup 候选窗删除记忆快捷键与界面缩小设计

## 目标

1. 在 Rime/Weasel 候选窗内直接删除当前高亮候选的用户记忆，不需要退出输入法或运行
   `user_memory.exe`。
2. 将候选窗字体整体缩小一号。

## 交互

候选窗打开时，先用 `Tab`、`Shift+Tab` 或方向键高亮目标候选，再按：

```text
Ctrl+Shift+Delete
```

`Ctrl+Alt+Delete` 是 Windows 保留的安全注意序列，Rime 无法接收，因此不使用。

### 删除范围

- 删除临时库中的同名用户词；
- 删除半永久库中的同名用户词；
- 删除该文本的选择计数；
- 保存用户记忆；
- 刷新当前候选列表。

若高亮项只是普通候选而不是用户词，则只删除它的选择计数。

删除后：

- 只有用户词提供的候选可能消失；
- 同时存在于静态词表的候选仍会出现，但不再带用户记忆加分；
- 高亮位置可以回到第一项，不保证停在原位置。

没有确认弹窗；删除立即生效。

### 边界

快捷键只在以下条件同时满足时生效：

- 当前有候选菜单；
- 有高亮候选；
- 该候选由 coxhup 生成（依据 Lua 适配层的 `state.meta` 判断）；
- 按键不是释放事件，且 `Ctrl`、`Shift` 按下、`Alt` 未按下。

不满足条件时返回 `kNoop`，交给其他处理器。候选不存在用户词或计数时不修改文件。

## 实现结构

### Rust 核心

`Decoder` 增加：

```rust
pub fn forget_candidate(&self, text: &str) -> bool
```

行为：

1. `UserMemory::remove_word(text)`；
2. `UserMemory::remove_count(text)`；
3. 任一发生变化时写入 `user_path`；
4. 返回是否发生变化。

### C ABI 与 Lua 桥

`src/ffi.rs` 增加：

```c
int coxhup_forget_candidate(CoxhupSession* session, const char* text);
```

返回 1 表示有变化，0 表示无变化或参数无效。

`rime-integration/lua/coxhup_bridge.cc` 动态加载该导出并提供：

```lua
bridge.forget(session, text)
```

### Lua 适配层

`rime-user/lua/coxhup.lua` 增加一个 processor 表并导出：

```lua
processor.init = ...
processor.func = ...
```

`rime.lua` 注册：

```lua
coxhup_translator = require("coxhup")
coxhup_forget = require("coxhup").processor
```

`schema` 的 `engine/processors` 在 `navigator` 之后、`express_editor` 之前加入：

```yaml
- lua_processor@coxhup_forget
```

processor 使用 `context:get_selected_candidate()` 获取高亮候选，通过现有
`candidate_key` 查找对应的 `state.meta`；确认是 coxhup 候选后调用
`state.bridge.forget(state.session, selected.text)`。

删除成功后调用：

```lua
ctx:refresh_non_confirmed_composition()
```

让 Rime 重新查询当前输入并刷新候选。

### 界面

`rime-user/weasel.custom.yaml`：

```yaml
font_point: 11
label_font_point: 10
comment_font_point: 10
```

不再加载前缀树；候选查询继续使用紧凑词表内存索引。

## 错误处理

- Rust 保存用户记忆失败时打印错误，但不崩溃；
- Lua 桥未加载、session 不存在或候选不是 coxhup 时返回无操作；
- 删除无变化时仍不修改文件；
- 刷新失败不影响已经保存的记忆。

## 测试

- Rust 单元测试：删除用户词和计数、只删计数、无记录时无变化、保存后重新加载验证；
- Rust FFI 测试：调用 `coxhup_forget_candidate` 后查询结果不再带用户记忆；
- Rime 真实回归：候选窗打开时 `Ctrl+Shift+Delete` 不破坏输入与候选生成；
- 手动验证：在候选窗高亮用户词后按快捷键，确认候选列表刷新且 `user_memory.tsv`
  中对应词和计数消失；
- 主题验证：部署后字体缩小一号，布局不溢出。

## 非目标

- 不增加确认弹窗；
- 不增加仅删除计数/仅删除用户词的第二套快捷键；
- 不改变候选生成、预测和用户高频排序规则；
- 不增加提前预测。
