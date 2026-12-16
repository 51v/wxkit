<div align="center">

# wxkit

**微信 4.x 本地数据引擎 CLI · 单文件 · macOS / Windows / Linux**

默认在本机只读查询聊天、联系人、公众号、收藏和朋友圈，支持图片解密、语音导出、磁盘占用与统计报表。
联网下载、Webhook 推送、HTTP 服务和可回滚的隔离清理均需显式启用。

[![CI](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml/badge.svg)](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml)
[![Release](https://github.com/liusheng22/wxkit/actions/workflows/release.yml/badge.svg)](https://github.com/liusheng22/wxkit/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Glama MCP server](https://glama.ai/mcp/servers/liusheng22/wxkit/badges/score.svg)](https://glama.ai/mcp/servers/liusheng22/wxkit)

[简体中文](README.md) · [English](README.en.md)

</div>

## 安装

### 让你的 AI Agent 帮你装

复制给 Claude Code、Codex、OpenClaw 或 Cursor 等 AI Agent。

```text
请按 https://github.com/liusheng22/wxkit 的安装说明，帮我装好适合这台电脑的 wxkit CLI，
再运行 npx skills add liusheng22/skills --skill wxkit 装好配套技能。
装好后确认一下能正常运行，再告诉我接下来怎么开始使用。
```

### 手动安装

按系统选择一条命令安装 CLI。

**macOS / Linux**

```bash
curl -fsSL https://raw.githubusercontent.com/liusheng22/wxkit/main/scripts/install-wxkit.sh | bash
```

**Windows (cmd)**

```bat
curl -fsSL https://raw.githubusercontent.com/liusheng22/wxkit/main/scripts/install-wxkit.cmd -o "%TEMP%\install-wxkit.cmd" && "%TEMP%\install-wxkit.cmd"
```

安装脚本解压前会校验 Release 的 `SHA256SUMS`。缺少该清单的旧版本无法用新版脚本安装。

也可用 Homebrew 安装 `brew tap liusheng22/wxkit && brew install wxkit`，或在源码目录运行 `cargo build --release`（Rust 1.89+）。

**安装配套 Skill（需要 Node.js）**

```bash
npx skills add liusheng22/skills --skill wxkit
```

装好后检查版本，确认能否正常读取本机的微信数据。如果这台电脑登过多个微信号，用最后一条命令列出账号，再用 `--wxid` 指定账号复查。

```bash
wxkit --version
wxkit status --json
wxkit accounts --json
```

## 常见场景

| 想做什么 | 可以这样问 AI Agent |
| --- | --- |
| **做微信年度报告**（5 种风格，也可只看一个好友或群） | 帮我把今年的聊天做成离线也能看的网页，加上我最常发的 5 个表情包。 |
| 看每日简报 | 过去一天有哪些事需要我回复？开了免打扰的群里有人找我吗？ |
| 搜聊天、存图片 | 帮我在几个群里找上周的讨论，把我选的那段聊天连同图片存下来。 |
| 查磁盘占用 | 微信占了多少空间？哪些聊天最占地方？ |
| 对比两次盘点 | 和上次比，微信多占了多少空间？主要多了哪些文件？ |
| 清理前先看看 | 哪些文件可以先移走，需要时再放回来？先给我看清单，等我确认再动。 |
| 找朋友圈和收藏 | 帮我找找上个月看过的朋友圈里有哪些文章我也收藏了。 |
| 保存表情包 | 把我常发的表情包存下来，只用电脑上已有的图片。 |
| 查公众号推送 | 这台电脑最近收到了哪些公众号文章？ |
| 看群聊统计 | 群里谁发言最多？大家通常几点聊得最热闹？ |

打开 **[场景提示词手册（docs/prompts.md）](docs/prompts.md)**，选一个场景，复制中文提示词发给 AI Agent。

## 能力一览

| 领域 | 能做什么 | 命令 |
| --- | --- | --- |
| **聊天记录** | 查询、搜索、导出 Markdown / JSONL / TXT / HTML，查看撤回通知及前后文 | `messages` |
| **本地分析** | 年度报告、转账红包、文件、小程序与互动趋势 | `report`、`extras`、`relations` |
| **会话与未读** | 会话列表、未读汇总（免打扰/聚合入口口径，详见 [unread-scopes](docs/unread-scopes.md)）、新消息增量 | `sessions` / `unread` / `new-messages` |
| **联系人与群** | 联系人检索、标签、群成员、群公告 | `contacts` |
| **统计** | 发送者排行、时段分布、消息类型 | `stats` |
| **朋友圈** | 查询本地动态、搜索、查看互动通知、导出 HTML / Markdown / JSONL、下载媒体 | `sns` |
| **图片解密** | 单文件或递归解密 .dat 图片，支持旧版 XOR、V1、V2 | `media decrypt` |
| **收藏与表情** | 收藏搜索与导出、表情地址提取与批量下载 | `favorites` / `emoji` |
| **公众号文章** | 查本机推送、按链接联网归档正文、搜索与导出归档 | `articles` |
| **磁盘盘点** | 总量、会话排行、文件明细、快照差分（看增量） | `storage` |
| **隔离清理** | 计划 → 复核 → 执行 → 还原，物理删除前全部可逆 | `clean` |

查询命令可用 `--json` 输出结构化结果。参数与 JSON 契约见
[skill 仓库的命令参考](https://github.com/liusheng22/skills/tree/main/skills/wxkit)。

## 查找和归档公众号文章

```bash
wxkit articles status --json
wxkit articles accounts --json
wxkit articles list --account 某公众号 --keyword 关键词 --since 2026-12-01T00:00:00+08:00 --json
wxkit articles export --account 某公众号 --format md --out articles.md
wxkit articles new --limit 20 --peek --json
```

推送查询读取本机微信已保存的记录。`accounts` 按公众号汇总，`total_accounts` 是符合查询条件的公众号条目数，`accounts_with_pushes` 是其中有可读推送的公众号数。每个数据库分片可保存多个公众号的记录。`list` 和 `export` 返回标题、摘要、链接和收取时间，源记录包含发表时间时也会返回。仅日期参数默认按本机当前时区偏移解释。`new` 分页返回此前未被该命令确认的推送，首次从本机可读记录开始。`--peek` 可预览并保留本次结果供下次查询。

`articles status` 报告分片和收取时间覆盖，`keys status --scope articles` 检查分片密钥状态。仅当 `wxkit status --json` 返回 `partial_missing_keys` 时运行 `wxkit keys sync --scope articles --reuse-local`，用同账号已保存的有效密钥逐库离线校验，只保存校验通过的结果。已有 TSV 密钥文件时，也可通过 `wxkit keys sync --scope articles --from <文件>` 导入。可读分片里的文章构成本机查询结果。

```bash
wxkit articles fetch --url 'https://mp.weixin.qq.com/s/文章标识' --json
wxkit articles fetch --urls-file selected-urls.txt --json
wxkit articles search '正文关键词' --json
wxkit articles export-archive --id 归档ID --out archived-articles --json
wxkit articles usage --json
```

`fetch` 接受选中的公开原文链接，清单为一行一个 URL 的 UTF-8 文本。归档保存 Markdown、HTML、元数据和下载成功的图片。`--no-images` 只保存正文与元数据，视频保留原文入口。归档结果包含本地路径和媒体覆盖情况，重跑可以补齐缺失的图片。`search` 返回归档 ID，`export-archive` 接受一个或多个 `--id` 并将归档文件及相对路径引用的图片导出到新目录。

`fetch` 和 `import-html` 都支持按次调整限额。默认 HTML 8 MiB、每篇尝试 48 张图、单图 5 MiB、单篇单次图片总量 24 MiB。四项参数的上限依次为 32 MiB、256 张、20 MiB 和 96 MiB。新版创建的部分归档会保留补图信息，重跑 `fetch` 时可直接尝试缺失的图片链接。

```bash
wxkit articles fetch --url '原文链接' --max-html-mib 32 --max-images 100 --max-image-mib 10 --max-total-image-mib 80 --json
```

若 `fetch` 遇到微信访问验证，可以在普通浏览器打开原文。页面显示正文后，另存为「网页，完整」，保留 HTML 和旁边同名的 `_files` 文件夹，再导入本地文件。

```bash
wxkit articles import-html --file '文章.html' --url 'https://mp.weixin.qq.com/s/文章标识' --json
```

`import-html` 离线归档正文与随网页保存的 JPEG、PNG、GIF、WebP。只剩远程地址的正文图片会标为缺失。导入后仍用 `search`、`export-archive` 和 `usage`。

## 多会话检索与逐条核对

```bash
wxkit messages search '会议资料' --chat '项目群' --chat '交付群' --type file --limit 50 --json
wxkit messages search --chat '项目群' --chat '交付群' --type file --json
wxkit messages search '我会' --chat '项目群' --sender '小李' --since 2026-12-08 --until 2026-12-08 --tz +08:00 --json
wxkit messages context --chat '项目群' --server-id 123456 --before 3 --after 3 --json
wxkit messages attachments --chat '项目群' --server-id 123456 --json
wxkit messages attachments --chat '项目群' --server-id 123456 --file 'msg/file/2026-12/预算.pdf' --out './交付/预算.pdf' --json
wxkit clean export-files --chat '项目群' --out './交付' --preview --json
wxkit contacts detail '联系人名称或微信 ID' --json
wxkit messages export --chat '项目群' --format txt --out chat.txt --json
```

搜索可以重复指定 `--chat`、`--sender` 和 `--type`。指定发言人或消息类型时可省略关键词，`--sender @me` 查询自己的发言。`--tz` 为没有偏移的日期或时间指定固定偏移，默认使用本机当前偏移，获取失败时使用 UTC。翻页时保留筛选条件并传入 `next_cursor`。上下文也接受 `--local-id`，本地编号发生冲突时优先使用服务器消息 ID。查询同时报告 `skipped_shards`。

- `index build --with-fts` 启用全文索引。关键词搜索先召回候选，再核对原消息。`--no-index` 强制直扫。`search_engine`、`matched_field` 和 `matched_snippet` 标明检索路径、命中字段和脱敏片段。`--content-only` 排除 XML 属性和链接地址。
- 列表和搜索默认预览前三条转发内容，`--expand-forwarded` 或 `messages context` 返回完整子消息。可用群名片筛选指定群的发送人。本地编号冲突时加 `--source-shard message/message_0.db`。撤回前后文按会话跨分片合并。
- `new-messages` 支持 `--until` 和会话 `--offset`。匹配总量与本页返回数分列。`has_more` 指还有下一页会话，单会话 `truncated` 指该会话仍有未展示消息。统计以可读分片为限。发送人未知单列，正文解码失败用 `decode_error` 标记，查询计数覆盖返回消息。
- `--until` 包含指定日期当天。`clean --before` 严格排除边界，日期按当日零点计算。时间结果返回实际偏移和 Unix 秒。朋友圈 `--raw` 会遮盖媒体密钥和鉴权参数。
- `wxkit status --json` 返回 `key_state` 和 `next_step`。首次使用或所有密钥失效时，可用 `wxkit keys sync --from <文件>` 导入有效密钥。

先用 `messages attachments` 定位附件。普通文件只匹配到名称和大小时会返回 `candidate`，核对后可把返回的 `relative_path` 传给 `--file`。导出只复制选定文件，目标已存在时会报错。语音保存在数据库时，报告给出所在分片和载荷大小。按群批量导出时，`--preview` 报告路径归属、文件名候选及归属冲突。指定会话的批量复制只采纳路径能确认归属的文件。

选中的图片可在 `messages attachments --file … --out …` 后加 `--decrypt`。独立解密无需账号数据库密钥。V2 使用 16 字节 ASCII 或 32 位十六进制图片密钥。通常无需配置。若自动派生失败，可通过环境变量 `WXKIT_IMAGE_AES_KEY` 提供，再用 `wxkit media key set --sample <V2_DAT>` 离线校验。成功后按账号保存，失败保留旧密钥。`wxkit media key status` 查看校验状态和更新时间，`wxkit media key clear` 清除本账号记录。多账号请加 `--wxid`。

`media decrypt`、附件解密与 `messages export --with-media` 依次使用 `--aes-key`、环境变量、账号记录和本地 `kvcomm` 离线派生的候选密钥。自动派生逐图校验，不保存密钥。`media key derive` 通过 V2 样本校验后保存，可加 `--sample <V2_DAT>`。独立解密只在指定账号或可唯一定位时读取记录。单图上限 256 MiB。WebP、BMP、TIFF 的 XOR 尾段和 GIF 的单字节 XOR 尾段需指定 `--xor-key`（两位十六进制）。

```sh
wxkit media decrypt --in ./images --out ./decoded --json
wxkit media key derive --json
wxkit sns list --with-comments --limit 10 --json
wxkit sns search "旅行" --since 2026-01-01 --tz +08:00 --json
wxkit sns notifications --kind comment --json
wxkit sns export --format jsonl --out ./export/moments.jsonl
wxkit sns media --feed-id "$FEED_ID" --out ./export/images --json
wxkit sns export --format html --media --out ./export/moments.html --json
```

`sns media` 与 `sns export --format html --media`、`--format md --media` 会访问微信 CDN，支持 LivePhoto 实况视频。`sns media` 逐项标注 `live_video` 和 `skipped_external`。画廊导出用 `media_skipped_external` 单列被跳过的外链。导出文档通过相对路径引用同名 `_media` 目录。检查 `media_failed` 和逐项回执，链接可能失效。空列表时查看标准错误中的本机缓存范围。

## 离线分析与增量查询

```sh
wxkit messages export --chat '项目群' --format html --with-media --out ./export/chat.html
wxkit messages export --chat '项目群' --format jsonl --incremental --append --out ./export/chat.jsonl
wxkit watch --chat '项目群' --once
wxkit voice export --chat '项目群' --out ./export/voice
wxkit report --year 2026 --tz +08:00 --json
wxkit emoji extract --md5 0123456789abcdef0123456789abcdef --out-dir ./stickers --json
wxkit report --chat '项目群' --since 2026-01-01 --top 15 --json
wxkit extras money --chat '项目群' --json
wxkit extras files --top 20 --json
wxkit extras mini --limit 50 --json
wxkit relations awaiting --days 30 --json
wxkit relations bonds --recent-days 30 --baseline-days 90 --min-messages 3 --sort change-asc --json
wxkit index build
wxkit index status --json
wxkit messages revoked --limit 20 --json
wxkit serve --bind 127.0.0.1:8765
```

- 缓存只读时，源库与 WAL 戳、快照大小和加密库密钥均通过校验才复用快照。过期时需恢复缓存写权限。
- 微信 SILK v3 需安装 `silk_v3_decoder` 或通过 `--decoder-cmd '程序 {input} {output}'` 输出 WAV。标准 ffmpeg 默认不支持 SILK。
- 回复统计只计同一会话四小时内的换边。页面和终端优先展示私聊本人回复。JSON 中 `self_reply_*`、`other_reply_*`、`direct_self_reply_*` 各含中位数、均值和样本数。`median_reply_minutes` 和 `avg_reply_minutes` 仍为双向换边。
- `report` 的 `--year` 与 `--since`、`--until` 互斥。默认按本机当前时区偏移，`--tz` 同时决定日期边界和统计分桶。默认显示终端摘要，`--json` 输出纯 JSON，包括高峰时段、发出比例、消息类型和文本中的方括号表情/标签（`[...]`）排行，`emoji_basis` 为 `bracket_tokens`。用[配套 Skill 模板](https://github.com/liusheng22/skills/tree/main/skills/wxkit/assets/templates)生成离线 HTML 年报或单会话报告。
- `report` 离线统计本人发出的、含有效 MD5 的自定义表情。`sent_sticker_total` 为条数，`sent_sticker_unique` 为种数。`top_sent_stickers` 只含 `md5` 和 `count`，按次数降序、同次数按小写 MD5 升序，最多取 `--top` 与 10 的较小值。设为 0 仍保留总数和种数。
- 将示例 MD5 换成排行中的值。`emoji extract` 支持逗号分隔或多次传入 `--md5`，按首次出现顺序去重。默认只查本账号缓存，可解密支持的 XOR/V1/V2 文件，按文件头识别 GIF、PNG、WebP、JPG，写到微信数据目录外的 `<md5>.<ext>`。单张上限 `--max-bytes` 默认 5 MiB。
- 加 `--download` 会优先保留动图。本机有可用原图就直接保存，否则从普通表情表、商店表和消息里找地址，向微信官方图床请求原图。原图不可用或超限时，先用本机缩略图，再试官方缩略图。年报默认加 `--download --max-bytes 3145728`，每张最多 3 MiB。聊天记录留在本机。
- `items` 逐项返回 `ok`、`missing` 或 `failed`。成功时 `quality` 标明原图（`original`）或缩略图（`thumbnail`）。没有可用来源记为 `missing`，因解码、超限或下载失败而未能保存图片记为 `failed`。
- 报告还提供收发字数、逐日消息量、本人凌晨发言记录和四档回复耗时。全局报告分别列出私聊、群聊、本人发言最多的群和收到至少 50 条消息后本人发出占比最低的群。指定 `--chat` 时保留发言人排行。详见[报告字段与统计口径](docs/architecture.md#报告字段与统计口径)。
- 聊天导出的 `--with-media` 仅支持 HTML 和 Markdown。HTML 只支持全量导出，增量追加会核对时间窗（`--since`、`--until`）、已有文件大小和 SHA-256。`messages export --no-overwrite` 拒绝写入已有目标，MCP 导出强制启用此保护。
- `extras money` 按交易号归并，按窗口内最后事件状态分列发起、已收、退回、未知金额（分）。缺交易号的事件各算一次，可能重复，详见 `accounting_note`。红包方向未知单列。文件仅合计已知大小，小程序无名称归入 `unknown`。
- `relations awaiting` 仅列出末条有效消息来自对方的会话，优先展示等待最久的会话。默认排除群聊和已知免打扰会话。是否需要回复由读者判断。`relations bonds` 输出两期样本量、收发分布、日均和变化率，基线为零时变化率为 `null`。
- `messages revoked` 默认只复用已有索引并同步变化的分片。10000 仅匹配撤回 XML 或标准提示语。没有索引时在直扫完整成功后提示 `wxkit index build`。可用 `--use-index` 显式建库，全文索引需 `index build --with-fts`。用 `--no-index` 直扫，`index build --rebuild` 重建，`index clear` 只删除本账号的消息索引。撤回通知无法还原原文。
- `watch` 首次运行默认建立基线。标准输出按至少一次语义处理，检查点写入前中断可能重复。仅显式传 `--webhook <URL>` 时才 POST 事件，最多尝试 3 次，仍失败时停止，重跑从失败消息继续。接收端应去重。
- 语音转写用 `voice transcribe`，需本地解码器和转写后端。
- `serve` 默认仅监听回环地址。端口被占用或想让系统自动分配端口时，可传 `--bind 127.0.0.1:0`。启用 `--allow-remote` 或 `--allow-cors` 必须配置 `--token` 或 `WXKIT_HTTP_TOKEN`，可用 `--cors-origin` 限定来源。在 `GET /api/v1` 查看路由和参数。

## 版本兼容性与风险对比

| 系统 | 微信版本 | 实机通过 | 限制与未覆盖项 |
| --- | --- | --- | --- |
| macOS | 4.1.9（build 268599） | `sns`、`report`、`extras`、`relations`、`media decrypt`、V2 离线派生、朋友圈图片导出 | 部分媒体下载失败，11/11 MP4 完整解码（2 个在默认输出报重复时间戳），未验证语音转写 |

Windows 采集数据库密钥时会扫描运行中的微信，微信未运行时也可能启动临时实例。用 `wxkit keys status --json` 离线检查当前库的密钥状态。查阅[已验证微信版本矩阵与操作风险对比](docs/compatibility-and-risk.md)，了解三平台实测范围、进程取钥和隔离清理的区别。

## 三条承诺

1. **只读查询**：查和盘点绝不写微信数据目录，聊天记录一个字不会变。
2. **本机运行。** 查询、搜索和导出在本机完成。显式下载表情、朋友圈媒体或归档文章时，wxkit 请求选中的链接和媒体。`watch --webhook` 会发送消息事件，HTTP 客户端可读取查询结果，MCP 客户端可能将结果发给模型服务。数据库密钥只保存在本机（Unix 权限 0600）。
3. **清理可撤销**：同卷移动到隔离区不立即释放磁盘空间。可用 `clean restore` 移回文件，`clean gc --force` 物理删除后无法回滚。

完整威胁模型见 [SECURITY.md](SECURITY.md)。

查询时 `messages search`、`unread` 和 `new-messages` 的 JSON 默认预算为 256 KiB，出现 `truncated_by_bytes` 请缩小范围或调整 `--max-bytes`。朋友圈查询从 `items` 取结果，查看 `cache_status` 判断缓存覆盖。`mp` 是 `articles` 的别名，导出默认全量。聊天媒体导出优先原图、高清图，再用缩略图，也会保存可定位的本地视频和语音。批量语音请核对 `failed` 与 `skipped`。清理的 `--before` 不含边界，`--details-limit` 默认 200，缺少原件的高清图单列保护。

## Agent 接入（推荐 MCP + Agent Skill）

推荐同时配置 MCP 和 [wxkit Agent Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit)。MCP 让 Agent 免开 shell 直接做本地只读快查。Skill 提供每日简报、跨群检索与分析、磁盘清理前确认和离线报告等工作流。

在 Claude、Cursor 或 OpenCode 的 MCP 配置里添加 `wxkit mcp`。

```json
{
  "mcpServers": {
    "wxkit": { "command": "wxkit", "args": ["mcp"] }
  }
}
```

多账号时显式指定：`"args": ["mcp", "--wxid", "wxid_xxx"]`。

MCP 服务器启动后会在后台自动预热消息库的明文快照，预热完成后可缩短首次查询的等待时间；`WXKIT_MCP_WARMUP=0` 可关闭，`WXKIT_MCP_TIMEOUT_SECS` 调整单次调用超时。

共 38 个 MCP 工具。先查 `status`，除 `accounts` 外均可传 `wxid` 覆盖默认账号。最多同时处理 4 个请求，按 ID 匹配响应。注意 `warnings`、`skipped_shards` 和分页标记。

`accounts`、`clean_plan`、`contacts_announcements`、`contacts_detail`、`contacts_labels`、`contacts_list`、`contacts_members`、`contacts_search`、`extras_files`、`extras_mini`、`extras_money`、`favorites_list`、`favorites_search`、`index_status`、`messages_attachments`、`messages_context`、`messages_export`、`messages_list`、`messages_revoked`、`messages_search`、`mp_list`、`mp_search`、`new_messages`、`relations_awaiting`、`relations_bonds`、`sessions_list`、`sns_list`、`sns_notifications`、`sns_search`、`stats`、`stats_report`、`status`、`storage_chats`、`storage_diff`、`storage_files`、`storage_summary`、`unread`、`voice_status`。

其中 `stats_report`、`extras_money`、`extras_files`、`extras_mini`、`relations_awaiting`、`relations_bonds` 和 `index_status` 对应 HTTP GET 路径 `/api/v1/report`、`/api/v1/extras/{money,files,mini}`、`/api/v1/relations/{awaiting,bonds}` 和 `/api/v1/index/status`。报告接口只返回 JSON，索引管理和清理执行仅在 CLI 提供。

CLI 和配套 Skill 的安装步骤见[安装](#安装)。接入后，可从[场景提示词手册（docs/prompts.md）](docs/prompts.md)复制中文提示词给 Agent。

## Glama MCP 目录

wxkit 已收录在 [Glama MCP 目录](https://glama.ai/mcp/servers/liusheng22/wxkit)。安装前可以在该页面浏览服务器提供的 MCP 工具、查看质量评分，也可以用 [MCP Inspector](https://glama.ai/mcp/inspector) 在线测试。

## 文档

| 内容 | 位置 |
| --- | --- |
| 文档目录 | [docs/README.md](docs/README.md) |
| 场景提示词手册（按场景复制给 AI Agent） | [docs/prompts.md](docs/prompts.md) |
| 命令完整参考（含 JSON 契约） | [liusheng22/skills · wxkit](https://github.com/liusheng22/skills/tree/main/skills/wxkit) |
| 版本历史 | [CHANGELOG.md](CHANGELOG.md) |
| 架构与数据格式、术语表 | [docs/architecture.md](docs/architecture.md) |
| 媒体资源映射 | [docs/media-mapping.md](docs/media-mapping.md) |
| 官网博客 | [实用教程与技术文章](https://liusheng22.github.io/wxkit/) |
| 发布流程 | [docs/release.md](docs/release.md) |
| 参与贡献 | [CONTRIBUTING.md](CONTRIBUTING.md) |
| 安全与隐私 | [SECURITY.md](SECURITY.md) |

## 社区

本项目认可 [LINUX DO](https://linux.do) 社区。

## License

[MIT](LICENSE)
