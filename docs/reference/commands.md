# wxkit 命令示例与结果解读

[文档目录](../README.md) · [English](commands.en.md)

用 `wxkit --help` 查看已安装版本的命令，用 `wxkit messages export --help` 查看单个命令的参数。示例中的会话名、编号和路径请换成自己的值。导出目录应位于微信数据目录之外。

[账号与分片](#账号与分片) · [消息检索与索引](#消息检索与索引) · [聊天导出与核验](#聊天导出与核验) · [附件与语音](#附件与语音) · [图片与朋友圈](#图片与朋友圈) · [公众号文章](#公众号文章) · [统计与表情](#统计与表情) · [磁盘与清理](#磁盘与清理) · [MCP 与 HTTP](#mcp-与-http)

| 领域 | 能做什么 | 命令 |
| --- | --- | --- |
| **聊天记录** | 查询、搜索、导出 Markdown / JSONL / TXT / HTML，查看撤回通知及前后文 | `messages` |
| **本地分析** | 年度报告、转账红包、文件、小程序与互动趋势 | `report`、`extras`、`relations` |
| **会话与未读** | 查看会话、[未读消息与免打扰分组](unread-scopes.md)，汇总指定时段的新消息 | `sessions` / `unread` / `new-messages` |
| **联系人与群** | 联系人检索、标签、群成员、群公告 | `contacts` |
| **统计** | 发送者排行、时段分布、消息类型 | `stats` |
| **朋友圈** | 查询本地动态、搜索、查看互动通知、导出 HTML / Markdown / JSONL、下载媒体 | `sns` |
| **图片解密** | 单文件或递归解密 .dat 图片，支持旧版 XOR、V1、V2 | `media decrypt` |
| **收藏与表情** | 收藏搜索与导出、表情地址提取与批量下载 | `favorites` / `emoji` |
| **公众号文章** | 查本机推送、按链接联网归档正文、搜索与导出归档 | `articles` |
| **磁盘盘点** | 查看各聊天的占用和文件明细，比较两次盘点结果 | `storage` |
| **隔离清理** | 先预览清单，再将选定文件移入隔离区，永久删除前可还原 | `clean` |

查询命令可用 `--json` 获取结构化结果。参见 [Skill 命令参考](https://github.com/liusheng22/skills/blob/main/skills/wxkit/references/cli-reference.md)。

## 账号与分片

微信可能把聊天记录拆到多个数据库，每个消息库称为一个分片。先运行 `accounts`，如果有多个账号，选定后给后续命令加上 `--wxid <账号目录名>`。

```sh
wxkit accounts --json
wxkit status --json
wxkit keys status --json
wxkit messages status --deep --json
wxkit messages status --chat '项目群' --json
```

- `accounts` 列出各账号的消息分片数和最近数据库或 WAL 修改时间（Unix 秒），便于选择 `--wxid`。文件时间不代表最后聊天时间。分片诊断也支持 HTTP `GET /api/v1/messages/status?deep=true`，可传 `chat`。
- `wxkit status --json` 返回 `key_state` 和 `next_step`。首次使用或所有密钥失效时，可用 `wxkit keys sync --from <文件>` 导入有效密钥。
- `ready` 表示所选数据库通过首页检查，无法据此判断聊天记录是否完整。`no_databases` 表示所选范围内没有数据库，请核对账号和范围。
- 有数据库不足一页时，`key_state` 为 `incomplete_header`。这些库单独计入 `coverage.incomplete_header`，其余库仍按 `readable` 和 `missing_or_stale` 统计。
- 解密和索引的 `missing_key` 表示缺少密钥，`stale_key` 表示盐或密钥校验不匹配。采集结果为零不能单独用于判断登录状态或版本兼容性。
- 缓存只读时，源库与 WAL 的文件信息、快照大小和加密库密钥均通过校验才复用快照。过期时需恢复缓存写权限。
- `messages status` 只检查分片首页。`--deep` 或 `--chat` 读取快照，返回分片状态、原始行数和时间范围，跨分片可能重复。MCP 对应 `messages_status`。视频号卡片用 `--type video-channel`，`meta` 包含可解析的作者、标题和作品标识。
- `messages status --deep` 逐条解析消息，`decode_errors` 统计无法正常解码的正文。分片不足一页时报告 `incomplete_header`，禁止以不完整结果覆盖已有文件。
- 账号 `status` 统计数据库。要了解有多少消息库可读，请查看 `messages status --deep` 返回的 `readable/total`。查询、报告和全量导出部分成功时，`shard_errors` 给出发生错误的分片、阶段、原因和 `retryable`。遇到 `source_changed` 可稍后按原条件重试，缺密钥时先检查哪些库缺少可用密钥。全部失败时用 `messages status --deep --json` 排查。

## 消息检索与索引

```sh
wxkit messages search '会议资料' --chat '项目群' --chat '交付群' --type file --limit 50 --json
wxkit messages search --chat '项目群' --chat '交付群' --type file --json
wxkit messages search '我会' --chat '项目群' --sender '小李' --since 2026-12-08 --until 2026-12-08 --tz +08:00 --json
wxkit messages context --chat '项目群' --server-id 123456 --before 3 --after 3 --json
wxkit contacts detail '联系人名称或微信 ID' --json
wxkit messages list --chat '项目群' --type video-channel --json
wxkit index build
wxkit index status --json
wxkit messages revoked --limit 20 --json
```

搜索可以重复指定 `--chat`、`--sender` 和 `--type`。指定发言人或消息类型时可省略关键词，`--sender @me` 查询自己的发言。`--tz` 为没有偏移的日期或时间指定固定偏移，默认使用本机当前偏移，获取失败时使用 UTC。翻页时保留筛选条件并传入 `next_cursor`。上下文也接受 `--local-id`，本地编号发生冲突时优先使用服务器消息 ID。查询同时报告 `skipped_shards`。

- `index build --with-fts` 启用全文索引。关键词搜索先召回候选，再核对原消息。`--no-index` 强制直扫。`search_engine`、`matched_field` 和 `matched_snippet` 标明检索路径、命中字段和脱敏片段。`--content-only` 排除 XML 属性和链接地址。
- 列表和搜索默认预览前三条转发内容，`--expand-forwarded` 或 `messages context` 返回完整子消息。可用群名片筛选指定群的发送人。本地编号冲突时加 `--source-shard message/message_0.db`。撤回前后文按会话跨分片合并。
- `new-messages` 支持 `--until` 和会话 `--offset`。匹配总量与本页返回数分列。`has_more` 指还有下一页会话，单会话 `truncated` 指该会话仍有未展示消息。统计以可读分片为限。发送人未知单列，正文解码失败用 `decode_error` 标记，查询计数覆盖返回消息。
- `--until` 包含指定日期当天。`clean --before` 严格排除边界，日期按当日零点计算。时间结果返回实际偏移和 Unix 秒。朋友圈 `--raw` 会遮盖媒体密钥和鉴权参数。
- `messages revoked` 默认只复用已有索引并同步变化的分片。10000 仅匹配撤回 XML 或标准提示语。没有索引时在直扫完整成功后提示 `wxkit index build`。可用 `--use-index` 显式建库，全文索引需 `index build --with-fts`。用 `--no-index` 直扫，`index build --rebuild` 重建，`index clear` 只删除本账号的消息索引。撤回通知无法还原原文。

`messages search`、`unread` 和 `new-messages` 的 JSON 默认上限为 256 KiB。若 `truncated_by_bytes` 为真，请缩小范围或调整 `--max-bytes`。

## 聊天导出与核验

下列命令是不同的导出方式，按需选一条。使用续传和媒体重试前，用 `wxkit messages export --help` 确认当前版本支持 `--resume` 和 `--retry-media`。加 `--json` 可获取导出结果（回执），便于核对消息数和媒体缺失情况。

```sh
wxkit messages export --chat '项目群' --format txt --out chat.txt --json
wxkit messages export --chat '项目群' --format jsonl --with-media --out ./export/chat.jsonl --json
wxkit messages export --chat '项目群' --format html --with-media --out ./export/chat.html
wxkit messages export --chat '项目群' --format jsonl --incremental --append --resume --with-media --out ./export/history.jsonl --json
```

### 核对导出结果

- `messages_complete=true` 仅表示本次导出未因条数上限截断（`truncated`）且未跳过分片。正文解码异常另计，`decode_error_count` 为本次写入的异常条数，`decode_error_total` 为整个文件的异常条数。旧检查点无法确认历史总数时返回 `null`。
- JSONL 加 `--with-media` 后按行查看 `media.status`，成功时 `relative_path` 相对于导出文件所在目录。
- 导出回执的 `file_sha256` 对应整个输出文件，媒体另行核验。首次增量查询没有消息也会生成文件和检查点。续写核对时间窗、已有文件大小和 SHA-256，新检查点还会核对 `--raw` 和 `--with-media`。
- 聊天导出的 `--with-media` 支持 HTML、Markdown 和 JSONL。HTML 只支持全量导出。`messages export --no-overwrite` 拒绝写入已有目标，MCP 导出强制启用此保护。

### 增量、续传与媒体重试

- 增量导出默认在全部成功后替换目标。加 `--progress` 在标准错误显示进度。加 `--incremental --append --resume` 后每 8,192 条保存一次文件和检查点，同次运行从第二批起仅追加新增内容。中断后按原账号、时区和参数重跑，程序会核对文件并清理或恢复本次导出的临时文件。不要在导出期间编辑目标文件。
- 增量导出核对完整时间窗内的消息标识，可追加后来补入的低编号历史消息。旧 JSONL 可恢复标识，旧 Markdown、TXT 检查点需换路径或重建。追加保留旧内容，不同步编辑和删除，读取和检查点成本随记录数增长。
- 增量 JSONL 首次导出时加 `--with-media`，之后在相同的追加命令上加 `--retry-media` 重查本地缺失的图片、语音和视频。回执中的 `media_retried`、`media_recovered`、`media_still_missing` 分别统计重试、补回和仍缺失的旧记录，`media_missing` 统计本次新增记录中的缺失。已成功的媒体不重新下载或校验。

## 附件与语音

```sh
wxkit messages attachments --chat '项目群' --server-id 123456 --json
wxkit messages attachments --chat '项目群' --server-id 123456 --file 'msg/file/2026-12/预算.pdf' --out './交付/预算.pdf' --json
wxkit clean export-files --chat '项目群' --out './交付' --preview --json
wxkit voice export --chat '项目群' --out ./export/voice
```

先用 `messages attachments` 定位附件。普通文件只匹配到名称和大小时会返回 `candidate`，核对后可把返回的 `relative_path` 传给 `--file`。导出只复制选定文件，目标已存在时会报错。语音保存在数据库时，报告给出所在分片和载荷大小。按群批量导出时，`--preview` 报告路径归属、文件名候选及归属冲突。指定会话的批量复制只采纳路径能确认归属的文件。

选中的图片可在 `messages attachments --file … --out …` 后加 `--decrypt`。独立解密无需账号数据库密钥。V2 使用 16 字节 ASCII 或 32 位十六进制图片密钥。通常无需配置。若自动派生失败，可通过环境变量 `WXKIT_IMAGE_AES_KEY` 提供，再用 `wxkit media key set --sample <V2_DAT>` 离线校验。成功后按账号保存，失败保留旧密钥。`wxkit media key status` 查看校验状态和更新时间，`wxkit media key clear` 清除本账号记录。多账号请加 `--wxid`。

- 微信 SILK v3 需安装 `silk_v3_decoder` 或通过 `--decoder-cmd '程序 {input} {output}'` 输出 WAV。标准 ffmpeg 默认不支持 SILK。
- 语音转写用 `voice transcribe`，需本地解码器和转写后端。

聊天图片优先导出原图，其次是高清图和缩略图。批量语音请核对 `failed` 与 `skipped`。

## 图片与朋友圈

`media decrypt`、附件解密与 `messages export --with-media` 依次使用 `--aes-key`、环境变量、账号记录和本地 `kvcomm` 离线派生的候选密钥。自动派生逐图校验，不保存密钥。`media key derive` 通过 V2 样本校验后保存，可加 `--sample <V2_DAT>`。独立解密只在指定账号或可唯一定位时读取记录。单图上限 256 MiB。WebP、BMP、TIFF 的 XOR 尾段和 GIF 的单字节 XOR 尾段需指定 `--xor-key`（两位十六进制）。

```sh
wxkit media decrypt --in ./images --out ./decoded --json
wxkit media key derive --json
wxkit sns list --with-comments --limit 10 --json
wxkit sns search "旅行" --since 2026-01-01 --tz +08:00 --json
wxkit sns notifications --kind comment --json
wxkit sns export --format jsonl --out ./export/moments.jsonl
# 把 123456 换成 sns list 返回的 feed_id
wxkit sns media --feed-id 123456 --out ./export/images --json
wxkit sns export --format html --media --out ./export/moments.html --json
```

`sns media` 与 `sns export --format html --media`、`--format md --media` 会访问微信 CDN，支持 LivePhoto 实况视频。`sns media` 逐项标注 `live_video` 和 `skipped_external`。画廊导出用 `media_skipped_external` 单列被跳过的外链。导出文档通过相对路径引用同名 `_media` 目录。检查 `media_failed` 和逐项回执，链接可能失效。空列表时查看标准错误中的本机缓存范围。

从 `items` 读取动态，查看 `cache_status` 判断本机缓存覆盖。

## 公众号文章

`mp` 是 `articles` 的别名。默认导出全部匹配记录。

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

## 统计与表情

```sh
wxkit report --year 2026 --tz +08:00 --json
wxkit emoji extract --md5 0123456789abcdef0123456789abcdef --out-dir ./stickers --json
wxkit report --chat '项目群' --since 2026-01-01 --top 15 --json
wxkit extras money --chat '项目群' --json
wxkit extras files --top 20 --json
wxkit extras mini --limit 50 --json
wxkit relations awaiting --days 30 --json
wxkit relations bonds --recent-days 30 --baseline-days 90 --min-messages 3 --sort change-asc --json
```

- 回复统计只计同一会话四小时内的换边。页面和终端优先展示私聊本人回复。JSON 中 `self_reply_*`、`other_reply_*`、`direct_self_reply_*` 各含中位数、均值和样本数。`median_reply_minutes` 和 `avg_reply_minutes` 仍为双向换边。
- `report` 的 `--year` 与 `--since`、`--until` 互斥。默认按本机当前时区偏移，`--tz` 同时决定日期边界和统计分桶。默认显示终端摘要，`--json` 输出纯 JSON，包括高峰时段、发出比例、消息类型和文本中的方括号表情/标签（`[...]`）排行，`emoji_basis` 为 `bracket_tokens`。用[配套 Skill 模板](https://github.com/liusheng22/skills/tree/main/skills/wxkit/assets/templates)生成离线 HTML 年报或单会话报告。
- 报告还提供收发字数、逐日消息量、本人凌晨发言记录和四档回复耗时。全局报告分别列出私聊、群聊、本人发言最多的群和收到至少 50 条消息后本人发出占比最低的群。指定 `--chat` 时保留发言人排行。详见[报告字段与统计口径](../development/architecture.md#报告字段与统计口径)。
- `extras money` 按交易号归并，按窗口内最后事件状态分列发起、已收、退回、未知金额（分）。缺交易号的事件各算一次，可能重复，详见 `accounting_note`。红包方向未知单列。文件仅合计已知大小，小程序无名称归入 `unknown`。
- `relations awaiting` 仅列出末条有效消息来自对方的会话，优先展示等待最久的会话。默认排除群聊和已知免打扰会话。是否需要回复由读者判断。`relations bonds` 输出两期样本量、收发分布、日均和变化率，基线为零时变化率为 `null`。

### 表情包提取

- `report` 离线统计本人发出的、含有效 MD5 的自定义表情。`sent_sticker_total` 为条数，`sent_sticker_unique` 为种数。`top_sent_stickers` 只含 `md5` 和 `count`，按次数降序、同次数按小写 MD5 升序，最多取 `--top` 与 10 的较小值。设为 0 仍保留总数和种数。
- 将示例 MD5 换成排行中的值。`emoji extract` 支持逗号分隔或多次传入 `--md5`，按首次出现顺序去重。默认只查本账号缓存，可解密支持的 XOR/V1/V2 文件，按文件头识别 GIF、PNG、WebP、JPG，写到微信数据目录外的 `<md5>.<ext>`。单张上限 `--max-bytes` 默认 5 MiB。
- 加 `--download` 会优先保留动图。本机有可用原图就直接保存，否则从普通表情表、商店表和消息里找地址，向微信官方图床请求原图。原图不可用或超限时，先用本机缩略图，再试官方缩略图。年报默认加 `--download --max-bytes 3145728`，每张最多 3 MiB。聊天记录留在本机。
- `items` 逐项返回 `ok`、`missing` 或 `failed`。成功时 `quality` 标明原图（`original`）或缩略图（`thumbnail`）。没有可用来源记为 `missing`，因解码、超限或下载失败而未能保存图片记为 `failed`。

## 磁盘与清理

```sh
wxkit storage summary --json
wxkit storage chats --top 20 --json
wxkit clean plan --json
```

`clean plan` 只预览清单。`--before` 不含边界，`--details-limit` 默认 200。缺少原件的高清图单列保护。执行前请阅读[清理的可回滚保证](../../SECURITY.md#清理的可回滚保证)。

## MCP 与 HTTP

按[首页配置](../../README.md#安装与-agent-接入)接入 `wxkit mcp`。

多账号时显式指定：`"args": ["mcp", "--wxid", "wxid_xxx"]`。

为加快首次查询，MCP 服务启动时会在本机生成会话、消息和联系人数据库的明文副本。`WXKIT_MCP_WARMUP=0` 可关闭，`WXKIT_MCP_TIMEOUT_SECS` 调整单次调用超时。

当前源码提供 39 个工具，已安装版本以 `tools/list` 返回的列表为准。先用 `accounts` 选择账号，再用 `status` 检查数据库。除 `accounts` 外均可传 `wxid` 覆盖默认账号。最多同时处理 4 个请求，按 ID 匹配响应。注意 `warnings`、`skipped_shards` 和分页标记。

| 用途 | MCP 工具 |
| --- | --- |
| 账号 / 会话 / 未读 | `accounts`、`status`、`sessions_list`、`unread`、`new_messages` |
| 聊天记录与读取状态 | `messages_status`、`messages_list`、`messages_search`、`messages_context`、`messages_revoked`、`messages_export`、`messages_attachments` |
| 朋友圈 | `sns_list`、`sns_search`、`sns_notifications` |
| 联系人 | `contacts_list`、`contacts_search`、`contacts_detail`、`contacts_members`、`contacts_announcements`、`contacts_labels` |
| 收藏、公众号与语音 | `favorites_list`、`favorites_search`、`mp_list`、`mp_search`、`voice_status` |
| 统计与报告 | `stats`、`stats_report` |
| 转账红包、文件、小程序 | `extras_money`、`extras_files`、`extras_mini` |
| 末条消息与互动量对比 | `relations_awaiting`、`relations_bonds` |
| 索引与磁盘 | `index_status`、`storage_summary`、`storage_chats`、`storage_files`、`storage_diff` |
| 清理预览 | `clean_plan` |

其中 `stats_report`、`extras_money`、`extras_files`、`extras_mini`、`relations_awaiting`、`relations_bonds` 和 `index_status` 对应 HTTP GET 路径 `/api/v1/report`、`/api/v1/extras/{money,files,mini}`、`/api/v1/relations/{awaiting,bonds}` 和 `/api/v1/index/status`。报告接口只返回 JSON，索引管理和清理执行仅在 CLI 提供。

wxkit 已收录在 [Glama MCP 目录](https://glama.ai/mcp/servers/liusheng22/wxkit)。安装前可以在该页面浏览服务器提供的 MCP 工具、查看质量评分，也可以用 [MCP Inspector](https://glama.ai/mcp/inspector) 在线测试。

### 消息监听与 HTTP 服务

```sh
wxkit watch --chat '项目群' --once
wxkit serve --bind 127.0.0.1:8765
```

- `watch` 首次运行默认建立基线。标准输出按至少一次语义处理，检查点写入前中断可能重复。仅显式传 `--webhook <URL>` 时才 POST 事件，最多尝试 3 次，仍失败时停止，重跑从失败消息继续。接收端应去重。
- `serve` 默认仅监听回环地址。端口被占用或想让系统自动分配端口时，可传 `--bind 127.0.0.1:0`。启用 `--allow-remote` 或 `--allow-cors` 必须配置 `--token` 或 `WXKIT_HTTP_TOKEN`，可用 `--cors-origin` 限定来源。在 `GET /api/v1` 查看路由和参数。
