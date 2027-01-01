# gtd

[English](README.md) · 简体中文

**交接工作，无需搬运整段对话。**

**Compaction 会遗忘，`HANDOFF.md` 会腐烂，任务才能留下来。**

gtd 是一个供人和 AI Agent 使用的本地任务管理工具。每件没做完的事对应一条任务，记下目标、试过什么、为什么没成、下一步验证什么。换个会话，打开同一项目就能接着做。跨项目时，发出请求，等结果回到自己的队列。

**任务和进展都是 Markdown。** 无需 SQL 数据库。任务列表在 `TASKS.md`，每条任务的历史在 `progress/<id>.md`。用 gtd 改清单、打补丁，旧版本仍可查。项目注册和权限配置用 TOML。

## Agent 缺的不是更长的记忆

各家 Agent 框架都在比谁记得更多。我们认为方向错了。

**Compaction 是一份由「不知道下一个问题是什么的人」写的摘要。** 它在上下文快满时触发，而不是在工作告一段落时。所有内容被压进同一段摘要，做完的和没做完的混在一起，而且它只存在于产生它的那个会话里。

**`HANDOFF.md` 是日记，不是工作队列。** 三次会话分别处理了编译器 bug、布局问题和一个插件。编译器修好了，布局还差一次验证，插件还没动，却埋在好几天的笔记里。下一个读者只能猜哪些条目还有效；更糟的是，历史一长，Agent 为了把单个可变文件写得「简洁」，会反复整文件重写并悄无声息地丢掉旧事实（在我们的 50 题 LongMemEval-S 测试中，49 份最终文件有 43 份不到 50 KB、累计发生了 442 次整文件重写，准确率却跌到 29.2%）。

**没做完的工作本来就有形状：任务。** 它有负责人、状态、历史和完成标准。gtd 只存这些，放在仓库外，一次读一条。下一个 Agent 只读它需要的那 3 KB，而不是你碰巧写下的 25 KB。

## 数据

在每工作区仅 8 个话题的小规模测试里（LongMemEval Oracle，160 组配对评测），`HANDOFF.md` 约 25 KB，准确率与 `gtd` 打平（84.4% vs 81.3%，`p = 0.50`），`gtd` 总成本低 **19.9%**（20 批中 18 批更便宜，`p = 0.0004`）。

但一旦进入真实长对话历史（**LongMemEval-S**，每题 39–61 轮会话，50 题独立分层抽样，**48 题四方案配对完成**；同一 `deepseek-flash` 模型、同一批对话，`gtd` 与 `HANDOFF.md` 使用对等检索提示），单文件立刻陷入两难：

| | `gtd` | `HANDOFF.md`（禁用 `write`） | `compact`（40k 策略窗口） | `HANDOFF.md`（默认） |
| :--- | ---: | ---: | ---: | ---: |
| 盲评 LLM-judge 准确率 | **79.2%**（38/48） | **81.3%**（39/48） | 62.5%（30/48） | 29.2%（14/48） |
| 总成本（48 题） | **¥15.01** | ¥44.96（**3.00×**） | ¥20.77（1.38×） | ¥22.91（1.53×） |
| 每答对 1 题成本 | **¥0.395** | ¥1.153 | ¥0.692 | ¥1.637 |

- 默认 `HANDOFF.md`（`read/edit/write/grep`）因盲写覆盖导致准确率跌到 **29.2%**（McNemar `p = 0.000019`）。
- 禁用 `write`（`HANDOFF.md no-write`）能救回准确率，与 `gtd` 打平（**81.3% vs 79.2%**，McNemar `p = 1.00`），但所有文件膨胀超过 50 KB（中位数 **110.5 KB**），成本暴涨至 **`gtd` 的 3.00 倍**（**49/49 题全部更贵**，`gtd` 省 **66.6%** 成本）。
- 相比 `compact`，`gtd` 准确率高 +16.7 pp 且花费更低（¥15.01 vs ¥20.77），但准确率差异在多重比较校正后不显著（配对 `p = 0.077`，Bonferroni `p = 0.23`）。同时 `gtd` 还提供单文件或会话摘要给不了的生命周期保证：原子的认领与释放、跨项目回复、Git 锚点和只追加的审计记录*（未由本基准直接度量）*。

完整方法、失败根因分析、排除说明、分题型明细与脚本生成的汇总数据见 [docs/BENCHMARKS.md](docs/BENCHMARKS.md)、[bench/longmem-s-50-summary.json](bench/longmem-s-50-summary.json) 和 [bench/longmem-s-50-handoff-nowrite-summary.json](bench/longmem-s-50-handoff-nowrite-summary.json)。

**一键复现与欢迎 Debug：**

```sh
./bench/reproduce_longmem_s.sh --dry                              # 校验数据集与 50 题样本（不发起 API 调用）
./bench/reproduce_longmem_s.sh bench/results/longmem-s-50-repro   # 运行完整 50 题三方案评测与盲评
```

基准测试很容易藏着细微的偏差或漏洞。所有评测脚本、提示词、样本清单和逐题汇总数据都公开在 [`bench/`](bench/) 目录中——**非常欢迎大家来 debug、审阅实验设计、挑刺或提 Issue / PR**。

## 三十秒上手

```sh
# 会话结束：留下工作，而不是对话记录
gtd ask "修复侧边栏溢出" --body "320px 下复现。固定宽度会破坏 768px 布局。下一步：给网格项加 min-width: 0，两个尺寸都验证。"

# 第二天，新会话
gtd                      # 当前项目的活跃任务
gtd show <id>            # 原始请求、尝试记录，以及上次记录之后的提交
gtd update <id> --start
gtd update <id> "min-width: 0 修好了 320px，768px 正常"
gtd close <id> --result "给 .grid-item 加 min-width: 0 解决。320px 和 768px 均已验证。"
```

实际使用时你不用手敲这些命令。对 Agent 说一句「把侧边栏问题记到 gtd，下次接着做」，剩下的它会处理。

## 任务能做到、笔记做不到的事

- **识别过时信息。** 在 Git 项目中，每次更新都会记录提交、分支和工作区状态。`show` 会列出之后变化的提交和文件，让下一个 Agent 重新核实旧结论，而不是直接相信。
- **修订而不失忆。** 重写清单后，最新版本排在最前；`show --all` 仍保留原始请求、每次修订和背后的证据。
- **搜索所有关闭过的任务。** `gtd search "登录超时" --all --history` 用 BM25 按相关性排序，支持中英文；`--grep` 可精确匹配 `ERR_TIMEOUT`。`--all` 包含已关闭任务，`--history` 包含旧版本内容。1,000 条任务约 85 ms。
- **每轮请求都有终点。** 前端向 API 项目请求修复并要求回复。API 可以提交结果，也可以把问题退回给直接发送方，两种操作都会结束原请求。回复不能继续追问，下一轮需要显式发起新请求。
- **Admin 可以分派任务，无需打开正文。** 非交互模式下，协调者能看跨项目摘要、转发请求，不能直接读取、修改或关闭其他项目的任务。CLI 按角色显示可用操作，引导 Agent 在职责范围内工作。这些规则不提供操作系统级的文件隔离。

## 安装

**推荐安装方式，适用于 macOS（Apple 芯片）和 Linux（x86_64 或 ARM64）**

```sh
curl -fsSL https://raw.githubusercontent.com/uuirs/gtd/main/install.sh | sh
```

脚本下载最新发布版，核对 SHA-256 校验值，然后检查安装脚本所在的 Shell 以及已安装的非交互式 Bash、Zsh 能否找到刚安装的 `gtd`。Agent 的 `PATH` 可能不同。

脚本优先使用可写的 `/usr/local/bin`，其次依次检查 `~/.local/bin`、`~/bin`、`~/.cargo/bin`，选择第一个在 `PATH` 中且可写的目录。如果都不满足，就使用或创建 `~/.local/bin`。脚本不会调用 `sudo` 或修改 Shell 配置。要指定安装目录，把命令末尾的 `| sh` 换成 `| GTD_INSTALL_DIR="$HOME/bin" sh`。

使用代理时，请在运行整条命令前用 `export` 设置 `https_proxy` 或 `ALL_PROXY`。下载脚本、发布包和校验文件都使用 curl，并遵循 `NO_PROXY`。如果在 `~/.curlrc` 中指定了代理，它可能覆盖代理环境变量。

**通过 Cargo 安装**

```sh
cargo install gtd --version 0.1.0 --locked
```

也可从 [GitHub Releases](https://github.com/uuirs/gtd/releases/tag/v0.1.0) 下载 macOS（Apple 芯片）、Linux x86_64（musl）或 Linux ARM64（GNU）预编译包。用 `SHA256SUMS.txt` 核对后解压，把 `gtd` 放进 `PATH`。

单个二进制，仅依赖 Rust 标准库。无需账号、后台服务或云同步。任务保存在 `~/.gtd`（或 `GTD_ROOT` 指定的位置），永远不进你的仓库。

## 让 Agent 使用 gtd

确保 Agent 能在项目目录中运行 `gtd`，然后把下面这段加入 `AGENTS.md` 或 `CLAUDE.md`：

> 用 gtd 记录需要跨会话接续或交给其他项目的工作。接手前先查看当前项目的活跃任务，核实最近的记录和代码变化。沿用已有任务 ID，记录尝试、证据和下一步。只有明确交回队列时才释放任务，验证完成后再关闭。所有任务读写都通过 gtd CLI 完成。

Git 项目自动识别，关联工作树共用任务队列；普通目录可用 `gtd init --dir` 注册。任何命令加 `--json` 即可供自动化使用。

[设计](docs/DESIGN.md) · [基准测试](docs/BENCHMARKS.md) · [Agent 使用指引](AGENTS.md) · [MIT 许可证](LICENSE)
