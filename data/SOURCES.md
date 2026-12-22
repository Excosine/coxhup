# 上游数据来源

M1 基础码表由以下上游数据生成（`upstream/` 不入库，按 commit 固定）：

| 仓库 | commit | 使用的文件 | 用途 | 许可证情况 |
|---|---|---|---|---|
| <https://github.com/jqtmviyu/flypy> | `09d5cb168110135810e20b2b5abf22a472380803` | `flypy/flypy.primary.dict.yaml`、`flypy/flypy.secondary.dict.yaml`、`flypy/flypy.full.char.dict.yaml` | 单字条目取前 2 键作音码；`full.char` 用于形码交叉核对 | 当前 commit 无 LICENSE 文件；README 称基于官方 10.9c 提取 |
| <https://github.com/atfiu/rime-lua-aux-code> | `a2f0423aafb133987385351afd21710561b37f89` | `aux_code/flypy_full.txt` | 小鹤形码全码（辅助码） | MIT |
| <https://github.com/iDvel/The-Table-of-General-Standard-Chinese-Characters> | `76c8512624d566ce0c6180948c9a02a4d9b1e0cf` | `1-8105纯汉字（按顺序排列）.txt` | 8105 字表与一/二/三级分级 | 当前 commit 无 LICENSE 文件 |

## 重新获取

```powershell
mkdir upstream
git clone --depth 1 https://github.com/jqtmviyu/flypy.git upstream/flypy
git clone --depth 1 https://github.com/atfiu/rime-lua-aux-code.git upstream/rime-lua-aux-code
git clone --depth 1 https://github.com/iDvel/The-Table-of-General-Standard-Chinese-Characters.git upstream/tgscc
cargo run --bin build_table
```

## 许可提示

- `rime-lua-aux-code` 为 MIT。
- `flypy` 与字表仓库在当前 commit 下未见 LICENSE 文件；官方小鹤音形码表的再分发授权需确认。
- 当前仓库仅用于自用/小圈子验证；对外分发前须重新核对各上游许可证与官方授权。
- 若上游更新，请重新核对 commit 并更新 `src/bin/build_table.rs` 中的 commit 常量与本文件。
