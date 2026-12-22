# 基础码表与词库构建报告

生成命令：`cargo run --bin build_table`

## 上游来源（commit 固定）

- `jqtmviyu/flypy` @ `09d5cb168110135810e20b2b5abf22a472380803`：`flypy/flypy.primary.dict.yaml`、`flypy/flypy.secondary.dict.yaml`、`flypy/flypy.full.char.dict.yaml`（音码；full.char 交叉核对形码）
- `atfiu/rime-lua-aux-code` @ `a2f0423aafb133987385351afd21710561b37f89`：`aux_code/flypy_full.txt`（形码，MIT）
- `iDvel/The-Table-of-General-Standard-Chinese-Characters` @ `76c8512624d566ce0c6180948c9a02a4d9b1e0cf`：`1-8105纯汉字（按顺序排列）.txt`（8105 字表与分级）
- `iDvel/rime-ice` @ `a324536f15d62f0f46315c4ee93f58d01d294342`：`cn_dicts/8105.dict.yaml`（字频）、`cn_dicts/base.dict.yaml`、`cn_dicts/ext.dict.yaml`、`cn_dicts/others.dict.yaml`（词表/词频/词注音）；`tencent.dict.yaml` 无注音、`41448.dict.yaml` 为无权重字表，暂不使用。许可证 GPL-3.0。
- flypy 与字表仓库当前 commit 下没有 LICENSE 文件；仅自用/小圈子验证，对外分发前需核对官方授权。

## 结果概览

- 字表字符数：8105
- 记录数（字, 音码）：8637
- 形码长度分布：2 键 8105 字
- 分级字数：1 级 3500 字，2 级 3000 字，3 级 1605 字
- 分级记录数：1 级 3783 条，2 级 3187 条，3 级 1667 条
- 每字读音数分布：1 读 7604 字，2 读 470 字，3 读 31 字
- (字, 音码) 唯一：是
- 缺失形码：0；缺失音码：0

## 字频与词库（rime-ice）

- 字频覆盖：8104/8105 字；缺失字用 1.0 回退：呣
- 词条（词, 音码）去重后：868602
- 词长分布：2 字 139145 条，3 字 232668 条，4 字 323283 条，5 字 96208 条，6 字 45869 条，7 字 22820 条，8 字 8609 条
- 全拼音节到小鹤双拼的映射：409 个；词条过滤统计：字符不在 8105 跳过 8048，词长不在 2–8 跳过 6005，音节数与字数不符跳过 0，含未知音节跳过 0
- 未知音节（前 20）：无

## 交叉核对

- `full.char` 4 码条目：2025 条，涉及 1985 字；形码与主形码一致：2025 条（1985 字），不一致 0 条
- 非主形码变体（3/4 码后缀不是主形码前缀）：99 条（其中 4 码 71 条），涉及 64 字；M1 不收录这些变体
- 多形码字（取首码）：奘（pd、vd，取 pd）；艨（vn、vu，取 vn）；冔（ky、oy，取 ky）

## 样例

| 字 | 音码 | 形码 | 分级 |
|---|---|---|---|
| 比 | bi | bb | 1 |
| 俾 | bi | ru | 2 |
| 笔 | bi | vm | 1 |

## 说明

- 音码取 flypy 三个词库中单字条目（编码长度 ≥ 2）的前 2 键，按字去重；不使用 `secondary.short.code` 与 `extra`。
- 形码取 `flypy_full.txt` 中该字的第一条形码；8105 字全部覆盖。
- 分级按 8105 字表行序：第 1～3500 字为一级，3501～6500 为二级，6501～8105 为三级。
- 不裁剪：保留全部 8105 字与全部读音，码表过大时只分级不删条目。
