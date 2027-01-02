# gtd

[English](README.md) · 简体中文

**交接工作，无需搬运整段对话。**

**Compaction 会遗忘，`HANDOFF.md` 会腐烂，任务才能留下来。**

gtd 是一个供人和 AI Agent 使用的本地任务管理工具。每件没做完的事对应一条任务，记下目标、试过什么、为什么没成、下一步验证什么。换个会话，打开同一项目就能接着做。跨项目时，发出请求，等结果回到自己的队列。

**任务和进展都是 Markdown。** 无需 SQL 数据库。任务列表在 `TASKS.md`，每条任务的历史在 `progress/<id>.md`。用 gtd 改清单、打补丁，旧版本仍可查。项目注册和权限配置用 TOML。

## Agent 缺的不是更长的记忆

各家 Agent 框架都在比谁记得更多。我们认为方向错了。

**Compaction 是一份由「不知道下一个问题是什么的人」写的摘要。** 它在上下文快满时触发，而不是在工作告一段落时。所有内容被压进同一段摘要，做完的和没做完的混在一起，而且它只存在于产生它的那个会话里。

**`HANDOFF.md` 是日记，不是工作队列。** 三次会话分别处理了编译器 bug、布局问题和一个插件。编译器修好了，布局还差一次验证，插件还没动，却埋在好几天的笔记里。下一个读者只能猜哪些条目还有效。

**没做完的工作本来就有形状：任务。** 它有负责人、状态、历史和完成标准。gtd 只存这些，放在仓库外，一次读一条。下一个 Agent 只读它需要的那 3 KB，而不是你碰巧写下的 25 KB。

## 数据

![LongMemEval-S 基准对比：准确率持平，成本不到四成](docs/assets/benchmark-zh.png)

**在五组都完成的 48 题中，gtd 的总费用最低。** 我们从 LongMemEval-S 分层抽取了 50 题（每题 39–61 次会话），其中 2 题触发服务商 `content_filter` 未完成，其余 48 题各组使用相同对话和 `deepseek-flash`（盲评打分），外部记忆组收到对等检索提示。费用按 2027-01-01/02 同档费率计算，不含判分。

| | `gtd` | `HANDOFF.md`（按需选 `edit`/`write`） | `HANDOFF.md`（禁用 `write`） | `compact`（40k 策略窗口） | `HANDOFF.md`（默认） |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 盲评 LLM-judge 准确率 | **79.2%**（38/48） | **79.2%**（38/48） | **81.3%**（39/48） | 62.5%（30/48） | 29.2%（14/48） |
| 总成本（48 题） | **¥15.01** | ¥39.31（**2.62×**） | ¥44.96（**3.00×**） | ¥20.77（1.38×） | ¥22.91（1.53×） |
| 每答对 1 题成本 | **¥0.395** | ¥1.034 | ¥1.153 | ¥0.692 | ¥1.637 |

- 在所有两两配对的题目中，`gtd` 每一题费用都更低（对三种单文件各 49/49 题，对 `compact` 48/48 题），相比按需选 `edit`/`write` 节省 **61.8%**，相比禁用 `write` 节省 **66.6%**。
- 默认 `HANDOFF.md` 在 49 题中发起了 442 次 `write` 调用，准确率跌至 **29.2%**；保留全部工具并提醒按需选 `edit`/`write` 后准确率回到 **79.2%**（成本 **2.62×**），禁用 `write` 达到 **81.3%**（成本 **3.00×**）。
- 相比 40k 窗口的 `compact`，`gtd` 准确率 **79.2% vs 62.5%**，且总费用更低（¥15.01 vs ¥20.77）。

完整方法、统计检验、失败分析、分题型明细与汇总数据见 [docs/BENCHMARKS.md](docs/BENCHMARKS.md)、[bench/longmem-s-50-summary.json](bench/longmem-s-50-summary.json)、[bench/longmem-s-50-handoff-write-hint-summary.json](bench/longmem-s-50-handoff-write-hint-summary.json) 和 [bench/longmem-s-50-handoff-nowrite-summary.json](bench/longmem-s-50-handoff-nowrite-summary.json)。

**离线复核**（Node.js 24+，无需 API Key）

```sh
node bench/compare.mjs                  # 从三份已发布的 JSON 生成五组对比表
./bench/reproduce_longmem_s.sh --dry    # 必要时下载并校验数据，检查抽样
```

[复现指南](bench/README.md) 包含计费预检、两次付费实验和离线评分步骤。欢迎复核数据或提出更公平的基线。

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

- **原子认领与文件锁。** 同一项目或关联 worktree 下的并发 Agent 通过操作系统文件锁和原子写入串行更新。多个会话同时对同一条任务执行 `gtd update <id> --start --if-open`，只有一个能成功认领，其余会收到冲突错误；进程意外退出时锁会自动释放，不会写花队列。
- **识别过时信息。** 在 Git 项目中，每次更新都会记录提交、分支和工作区状态。`show` 会列出之后变化的提交和文件，让下一个 Agent 重新核实旧结论，而不是直接相信。
- **修订而不失忆。** 重写清单后，最新版本排在最前；`show --all` 仍保留原始请求、每次修订和背后的证据。
- **搜索所有关闭过的任务。** `gtd search "登录超时" --all --history` 用 BM25 按相关性排序，支持中英文；`--grep` 可精确匹配 `ERR_TIMEOUT`。`--all` 包含已关闭任务，`--history` 包含旧版本内容。1,000 条任务约 85 ms。
- **每轮请求都有终点。** 前端向 API 项目请求修复并要求回复。API 可以提交结果，也可以把问题退回给直接发送方，两种操作都会结束原请求。回复不能继续追问，下一轮需要显式发起新请求。
- **终端和脚本使用相同的项目权限。** 项目默认为 Worker，只能查看本项目的任务详情，任务列表隐藏发送方和线程 ID。Admin 可查看跨项目摘要并转发请求。任务详情、更新和关闭仍由所属项目管理。

用户明确授权后，两个角色都可以执行 `gtd repos --grant-admin <alias>` 和 `gtd repos --revoke-admin <alias>`。授权要求写在 `gtd repos --help` 中，命令执行时不会弹出确认。`gtd --help` 会显示当前角色，并按角色展示对应的命令和选项。这些约定用于协作，不提供操作系统级的隔离。

## 安装

**推荐安装方式，适用于 macOS（Apple 芯片）和 Linux（x86_64 或 ARM64）**

```sh
curl -fsSL https://raw.githubusercontent.com/uuirs/gtd/main/install.sh | sh
```

脚本下载最新发布版，核对 SHA-256 校验值，然后检查安装脚本所在的 Shell 以及已安装的非交互式 Bash、Zsh 能否找到刚安装的 `gtd`。Agent 的 `PATH` 可能不同。

脚本默认安装到 `~/.local/bin`，不会调用 `sudo` 或修改 Shell 配置。如果 `~/.local/bin` 不在 `PATH` 中（或非交互式 Bash/Zsh 找不到），请将其加入 `PATH`（Zsh 可写入 `~/.zshenv`），或用 `sudo` 安装到 `/usr/local/bin`：把命令末尾的 `| sh` 换成 `| sudo GTD_INSTALL_DIR=/usr/local/bin sh`（也可以通过 `GTD_INSTALL_DIR` 指定其他目录）。

使用代理时，请在运行整条命令前用 `export` 设置 `https_proxy` 或 `ALL_PROXY`。下载脚本、发布包和校验文件都使用 curl，并遵循 `NO_PROXY`。如果在 `~/.curlrc` 中指定了代理，它可能覆盖代理环境变量。

**通过 Cargo 安装**

```sh
cargo install gtd --version 0.2.1 --locked
```

也可从 [GitHub Releases](https://github.com/uuirs/gtd/releases/tag/v0.2.1) 下载 macOS（Apple 芯片）、Linux x86_64（musl）或 Linux ARM64（GNU）预编译包。用 `SHA256SUMS.txt` 核对后解压，把 `gtd` 放进 `PATH`。

单个二进制，仅依赖 Rust 标准库。无需账号、后台服务或云同步。任务保存在 `~/.gtd`（或 `GTD_ROOT` 指定的位置），永远不进你的仓库。

## 让 Agent 使用 gtd

确保 Agent 能在项目目录中运行 `gtd`，然后把下面这段加入 `AGENTS.md` 或 `CLAUDE.md`：

> 用 gtd 记录需要跨会话接续或交给其他项目的工作。接手前先查看当前项目的活跃任务，核实最近的记录和代码变化。沿用已有任务 ID，记录尝试、证据和下一步。只有明确交回队列时才释放任务，验证完成后再关闭。所有任务读写都通过 gtd CLI 完成。

Git 项目用 `gtd init` 注册一次即可（关联工作树自动共用任务队列；独立 clone 视为单独项目）；普通目录可用 `gtd init --dir` 注册。任何命令加 `--json` 即可供自动化使用。

[设计](docs/DESIGN.md) · [基准测试](docs/BENCHMARKS.md) · [Agent 使用指引](AGENTS.md) · [MIT 许可证](LICENSE)
