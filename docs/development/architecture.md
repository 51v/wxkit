# 架构与数据格式

[文档目录](../README.md)

面向贡献者的技术文档：模块职责、数据流、持久化格式与安全边界。
命令用法见[命令示例与结果解读](../reference/commands.md)。

## 模块图

```text
src/
├─ main.rs              # 入口：CLI 解析 → 退出码
├─ cli.rs               # clap 命令定义与分发；输出格式（表格/JSON）
├─ http_api.rs          # 本地 HTTP 查询、令牌认证、CORS 和 SSE
├─ mcp.rs               # stdio JSON-RPC、工具定义和 CLI 参数映射
├─ core/                # 与业务无关的底层能力
│  ├─ mod.rs            # 核心模块声明
│  ├─ tests.rs          # 快照、密钥、账号与 WAL 测试
│  ├─ keyscan.rs        # 扫描数据库密钥候选
│  ├─ msg_index.rs      # SQLite 消息索引与分片增量同步
│  ├─ accounts.rs       # 账号发现（db_storage 目录扫描）、Scope 过滤、库元数据
│  ├─ keystore.rs       # 密钥库（keys.json 0600）、密钥状态机（missing/valid/stale/plaintext）
│  ├─ sqlcipher.rs      # 纯 Rust SQLCipher 4 页解密（HMAC 校验 + AES-256-CBC）
│  ├─ wal.rs            # 事务级 WAL 合并（解密快照包含已提交事务）
│  ├─ cache.rs          # 明文快照缓存：源库/WAL 指纹比对，增量重建，进程锁
│  └─ paths.rs          # 路径围栏（逐段 resolve）、私有目录、锁文件
├─ domain/              # 业务层
│  ├─ mod.rs            # 业务模块与导出辅助函数
│  ├─ image_dat.rs      # 本地图片解密与 V2 密钥管理
│  ├─ sns.rs            # 朋友圈动态、互动与画廊导出
│  ├─ sns_media.rs      # 微信 CDN 下载、实况视频与媒体解密
│  ├─ export_html.rs    # 聊天导出、媒体资源和增量检查点
│  ├─ export_commit.rs  # 聊天导出的目标锁、批次追加与异常恢复
│  ├─ chat_style.html   # 聊天 HTML 内嵌样式与检索脚本
│  ├─ state.rs          # 私有状态文件、加锁和原子写入
│  ├─ watch.rs          # 本地消息轮询、事件与进度
│  ├─ voice.rs          # 语音提取、解码和转写缓存
│  ├─ report.rs         # 消息统计、分桶与排行
│  ├─ extras.rs         # 转账红包、文件和小程序汇总
│  ├─ relations.rs      # 末条消息与互动量对比
│  ├─ contact.rs        # 通讯录（含 protobuf 解析标签/成员）
│  ├─ message.rs        # 消息分片读取（Msg_<md5> 表）、WCDB 文本解码（zstd）
│  ├─ message_attachment.rs # 按消息定位附件、复核身份和复制本地文件
│  ├─ session.rs        # 会话/未读/增量
│  ├─ stats.rs          # 统计与排行
│  ├─ favorite.rs       # 收藏夹
│  ├─ emoji.rs          # 表情地址与下载
│  ├─ articles.rs       # 本机公众号推送查询、分片覆盖和增量回执
│  ├─ article_fetch.rs  # 受限的 HTTPS 页面和图片请求
│  ├─ article_page.rs   # 正文解析、清理与渲染
│  ├─ article_saved.rs  # 另存网页和本地资源导入
│  ├─ article_workflow.rs # 公众号文章归档流程
│  ├─ article_xml.rs    # 本地推送消息 XML 解析
│  ├─ article_archive.rs # 归档修订、搜索、补图和导出
│  ├─ storage.rs        # 磁盘盘点：walk/classify/归因/去重/汇总
│  ├─ resource.rs       # 资源索引：message_resource.db → md5/文件名 → 会话
│  ├─ storage_snapshot.rs # 盘点快照的保存/列举/差分
│  ├─ clean.rs          # 隔离式清理：选择器/执行/恢复/对账/回收
│  └─ clean_plan.rs     # 清理计划：保存/复核（plan 即合同）
└─ platform/            # 三平台差异
   ├─ mod.rs            # 平台选择与公共接口
   ├─ macos.rs          # 数据根、密钥抓取（临时副本 + DYLD 注入）、进程检测
   ├─ windows.rs        # 数据根、Toolhelp 进程扫描
   ├─ linux.rs          # XDG 数据根、/proc 扫描
   └─ volume.rs         # 卷可用空间（df -Pk / GetDiskFreeSpaceExW）
```

## 关键数据流

### 读取（严格只读）

```text
微信库(加密) --快照+指纹--> wxkit缓存/decrypted/<wxid>/*.db(明文) --rusqlite 只读--> 查询结果
```

- 源库零写入；快照按 `size+mtime(+wal)` 指纹增量重建，重建时三重校验（期间变化则重试）。
- 明文快照与密钥均保存在 wxkit 自身数据/缓存目录（0600/0700）。

消息搜索的游标绑定账号、筛选条件、上页边界和分片可用情况。分页时筛选先于限额，跨分片的服务器消息副本参与去重。分片可用情况改变后需从第一页查询。缺少联系人映射的会话可用查询返回的表标识定位消息。

### 聊天导出恢复

`--resume` 以 8,192 条为一批。首批用同目录临时文件替换输出，后续批次只写增量。每个目标有独立的写锁，`export-writes` 记录本次创建的临时文件名。进程退出后再次导出同一路径时，程序只回收登记的临时文件。

追加中断时，程序先计算已有内容与未写完部分拼接后的 SHA-256。结果与待提交摘要一致才补齐文件，并核对最终摘要。检查点绑定账号、源目录、会话、目标路径、格式、时间窗、时区、原文和媒体选项。旧检查点在首次成功续写后补齐缺失的时区字段。

### 业务查询与对外接口

缓存目录只读或创建锁遭拒时，`cache::snapshot` 检查普通文件与 `.meta.json` 中的大小和戳，校验加密库密钥并复读源库及 WAL 戳。无最新快照和密钥失效分别报错。数据库连接仅允许只读查询。

`sns media` 和 `sns export --media`（HTML、Markdown、JSONL） 通过 `sns_media.rs` 请求白名单 CDN，按需解密。允许 `mmsns.hk.wechat.com`、`mmsns.c2c.wechat.com`、`snsvideo.c2c.wechat.com` 及 `qpic.cn`、`video.qq.com`、`tc.qq.com`、`qlogo.cn` 的子域。请求统一使用 HTTPS，不跟随重定向。LivePhoto 的实况视频单独保存并标记 `live_video`。跳过外链时逐项标记 `skipped_external`，导出回执用 `media_skipped_external` 汇总，不计入 `media_failed`。导出按内容摘要命名，以相对路径引用同名媒体目录，并返回逐项回执。空列表诊断包含库修改时间、总数和最新发布时间。

`media decrypt` 离线处理 XOR、V1、V2 图片，`sns` 读取朋友圈快照。`messages export --format html` 把消息文本转义后输出，`--with-media` 支持 HTML、Markdown 和 JSONL，可另存图片、视频与语音。HTML 仅支持全量导出。`messages export --no-overwrite` 在目标已存在时拒绝写入，MCP `messages_export` 强制开启该选项。MD、JSONL 和 TXT 的增量检查点绑定数据源、会话、格式、输出路径、时间窗（`--since`、`--until`）、字节数和 SHA-256。时间窗变化时需改用新输出和检查点，或用 `--reset-checkpoint` 重建。增量导出对整个时间窗按非零服务器 ID 或零 ID 所在分片及本地编号核对，补录追加到末尾。`watch` 按会话、分片记录 `local_id`，每个会话保留最近 256 个非零服务器编号去重。`watch` 新增会话时建立基线，已保存进度时更改 `--since` 需换用新 `--state`。`voice` 读取本地语音并可调用本地转写后端。 微信 SILK v3 使用 `silk_v3_decoder` 或 `--decoder-cmd`，缺少解码器时给出安装提示。WAV 直通，AMR、MP3、Ogg 可调用 ffmpeg。

图片读取先检查文件元数据，再限量读取，单张最多 256 MiB。目录解密分文件暂存，检查整批目标冲突后才发布。`media key set` 用本地 V2 样本验证解密结果，再通过 `State` 的账号锁和私有原子写入保存 `<data>/accounts/<wxid>/image_key.json`。记录含密钥、样本 SHA-256、更新时间和完整性摘要。解密按 `--aes-key`、`WXKIT_IMAGE_AES_KEY`、账号记录、本机 `kvcomm` 离线派生候选的顺序取值。自动派生仅在内存中校验，`media key derive` 则复用样本校验和原子保存流程。JPEG 允许结束标记后的附加数据。`status` 检查记录摘要，`clear` 仅删除密钥记录。

语音按会话和非零服务器 ID 合并副本。部分分片失败时 JSON 返回 `voices` 与 `skipped_databases`，其余成功查询仍返回数组。转写缓存 `<data>/voice-asr-cache/<wxid>.json` 使用音频摘要、后端、语言、命令及模型规范路径、大小、纳秒修改时间构造键。读写分别短时持锁，写入前重读合并。解码与转写子进程各自默认限时 120 秒，可用 `WXKIT_VOICE_CMD_TIMEOUT_SECS` 调整。

`watch` 先输出再提交进度，按至少一次语义处理重复事件。仅显式传 `--webhook` 时向指定地址 POST，失败退避重试，最多投递 3 次，仍失败则安全中止，检查点仅记录已成功投递的消息。

MCP 让 Agent 直接查询本机数据、导出聊天记录和预览清理计划。`initialize.instructions` 说明数据范围、哪些操作需要 CLI 以及如何安装 [wxkit Agent Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit)。Skill 根据任务选择工具、核对结果，再整理成简报、报告或待办清单。

`report` 默认打印终端摘要，`--json`、MCP 和 HTTP 返回统计对象。`top_emojis` 只统计 `text` 消息中方括号标签的出现次数，合并分片后排序。标签内限 1 至 6 个字符，排除空白、正斜杠和反斜杠。去掉前导空白后以 `<` 开头且含 `>` 的消息整段跳过，其余消息逐行跳过同时含 `<` 和 `>` 的行。`peak_hour`、`peak_weekday`、`peak_month` 复用已有分桶，并列取最早，无消息时为 `null`。`send_ratio` 为发出数除以总数，空区间为 0。

`mcp.rs` 的 `initialize` 返回服务端支持的 `2024-11-05`，客户端请求其他版本时也返回该版本。MCP 提供 39 个工具，按 schema 和 CLI 解析器验证参数。位置参数在所有选项与 `--` 之后。JSON-RPC 解析、方法、参数、内部错误分别以顶层 `error` 返回 -32700、-32601、-32602、-32603。工具执行失败通过 MCP `isError` 报告。`serve` 通过 `http_api.rs` 的 GET 白名单复用 CLI，在 `/api/v1/events` 输出 SSE。参数解析或业务参数校验失败返回 HTTP `400`。找不到会话或联系人返回 404，内部错误返回 500，错误包含 `error.code/message/hint`。开流后轮询失败则发送 `event: error`（包含结构化错误）并关闭连接。普通查询和 SSE 上限分别为 24 和 8，请求头总时限 5 秒。HTTP `offset` 不得超过 10,000，清理预览的候选和跳过明细合计最多 1,000 条，`details_truncated` 表示是否截断。以下路径相对于 `/api/v1`，多个会话通过 HTTP 重复传 `chat`，MCP 用 `chats` 数组。

MCP 的 4 个工作线程共享 32 个排队位置，按请求 ID 取消子进程，响应按整帧锁定写入。成功时警告追加到对象的 `warnings` 或独立文本块。除 `accounts` 外均接受 `wxid`。完整工具清单如下。

`accounts`、`clean_plan`、`contacts_announcements`、`contacts_detail`、`contacts_labels`、`contacts_list`、`contacts_members`、`contacts_search`、`extras_files`、`extras_mini`、`extras_money`、`favorites_list`、`favorites_search`、`index_status`、`messages_attachments`、`messages_context`、`messages_export`、`messages_list`、`messages_revoked`、`messages_search`、`messages_status`、`mp_list`、`mp_search`、`new_messages`、`relations_awaiting`、`relations_bonds`、`sessions_list`、`sns_list`、`sns_notifications`、`sns_search`、`stats`、`stats_report`、`status`、`storage_chats`、`storage_diff`、`storage_files`、`storage_summary`、`unread`、`voice_status`。

| CLI | MCP | GET |
| --- | --- | --- |
| `report` | `stats_report` | `/report` |
| `extras money/files/mini` | `extras_money`、`extras_files`、`extras_mini` | `/extras/money`、`/extras/files`、`/extras/mini` |
| `relations awaiting/bonds` | `relations_awaiting`、`relations_bonds` | `/relations/awaiting`、`/relations/bonds` |
| `index status` | `index_status` | `/index/status` |

分析按会话去重非零 `server_id`，零值按会话、分片和本地编号区分。报告的星期从周一开始，夜间为当地 23 时至次日 5 时前。回复间隔取同一会话中相邻有效消息在自己与他人之间换向的时间差。报告和关系趋势只计入不超过 14,400 秒的间隔，`reply_sample_count` 为计入的次数，`reply_excluded_gap_count` 为超过该窗口的次数。

`median_reply_minutes` 和 `avg_reply_minutes` 为双向换边。按后一条消息的发送方向拆为 `self_reply_*`、`other_reply_*`，另取个人会话中的 `direct_self_reply_*`。各组输出 `median_minutes`、`avg_minutes` 和 `sample_count`，无样本时前两项为 null。

### 报告字段与统计口径

- `sent_chars`、`received_chars` 按 Unicode 标量分别统计本人和他人的 `text` 正文。首字符为 `<` 且含 `>` 的正文、未知发送人的消息均不计入字数。设置 `--top 0` 仍会统计字数。
- `daily` 按报告时区的自然日升序列出有消息的日期，包含 `date`、`total`、`sent`、`received`。未知发送人的消息计入总量，有此类消息时另列 `unknown_sender`。`peak_sent_day` 取本人发出最多的一天，`quietest_day` 取活跃日中总量最少的一天，两者均返回 `date` 和 `count`。
- `late_night_sent_days` 统计本人在 00:00 至 04:59 发过消息的自然日数。`latest_sent_night` 取这些消息中时分最晚的一条，只返回 `date`、`time`（HH:MM）、`hour`、`minute`。日期极值和最晚时分并列时取较早日期，无对应消息时为 `null`。原有 `night_owl_ratio` 仍包含 23 时及所有发送人的消息。
- `reply_buckets.direct_self` 和 `reply_buckets.other` 分别复用私聊本人回复和所有会话中他人回复的样本。`under_1m`、`m1_to_5`、`m5_to_30`、`m30_to_4h` 的秒数范围依次为 `[0,60)`、`[60,300)`、`[300,1800)`、`[1800,14400]`。每组之和等于对应的 `*_reply_sample_count`。

全局报告各榜独立取前 `--top` 项，排序条件相同时按会话标识升序。每项含 `chat_username`、`chat_name`、`count`、`sent`、`received`。指定 `--chat` 时仅保留原有的发言人榜 `top_senders` 和表情榜 `top_emojis`。

| 会话榜 | 范围与排序 |
| --- | --- |
| `top_chats` | 全部会话按总量降序，另列 `unknown_sender` 和 `is_group`（标识以 `@chatroom` 结尾） |
| `top_direct_chats` | 仅个人私聊，按总量降序，排除群聊、公众号及系统会话 |
| `top_group_chats` | 群聊按总量降序。三个群聊榜均含 `send_ratio`，分母为包含未知发送人消息的总量 |
| `top_sent_groups` | 本人发过消息的群按 `sent` 降序，最多 5 项 |
| `top_lurked_groups` | `received >= 50` 的群按 `sent / count` 升序，并列按收到条数降序，最多 5 项 |

### 其他分析指标

`red_packet_amount_unknown_ratio` 只以红包为分母，无红包时为 0。小程序无名记录归入 `unknown`。`relations awaiting` 按等待时间降序，跳过末条有效消息发送人未知的会话。`bonds` 按两期总量应用 `min_messages`（默认 3）。

转账按 `transferid` 归并，由发起事件确定方向，缺失时计入 `direction_unknown_count`，保留事件列表及原始子类型。红包缺少金额时记为未知。待回复跳过系统及撤回消息。两期以日均消息数计算变化率，分界时刻归近期。基线为零时变化率为 `null`。

### 消息索引

10000 仅匹配 `<revokemsg`、`type="revokemsg"`、`撤回了一条消息`、`recalled a message` 或 `已拦截`。分片签名包含识别规则版本，旧索引在下一次同步时重建。

`<cache>/index/<wxid>/messages.index.db` 保存明文消息摘要和发送者，Unix 文件权限 0600、目录 0700。同步持有账号索引锁，比较主库与 WAL 的大小、修改时间和完整快照戳。未变化的分片跳过，新增、变化和消失的分片在事务中更新 `shards`、`messages` 和通过 `index build --with-fts` 启用的 FTS5 无内容表 `messages_fts`。按 Unicode 标量编码短语以支持单字和中文子串，候选按分片、会话、本地编号回表精确校验。索引包含可推断原文的词项，应按敏感缓存保护。

`messages revoked` 在已有索引时同步后查询，缺少索引时完整直扫成功后提示 `wxkit index build`，`--use-index` 可显式建库。JSON 默认返回数组，指定 `--with-meta` 或存在不可读分片时返回含 `notices` 和 `skipped_shards` 的对象。上下文按会话跨分片合并，每条保留分片与本地、服务器编号。`--no-index` 直接查快照。两条路径都接受 10002，或 10000 中的撤回 XML、中文及英文提示。`index build --rebuild` 强制重建，`index clear` 仅移除索引及其 SQLite 日志。

### 清理（隔离式）

```text
walk+classify+归因 --> select(选择器/守卫) --> [plan --save] --> apply复核 --> create_batch(manifest v2)
    --> 逐文件: 身份复核 --> rename 到隔离区 --> journal
    --> restore(移回) / gc --force(物理删除) / resume(续跑)
```

安全边界（详见 [SECURITY.md](../../SECURITY.md)）：

- 候选白名单前缀：`msg/attach|video|file|migrate`、`cache`、`temp`、`business`；
  `db_storage/**`、`Backup/**`、config/MMKV/密钥永不在候选。
- 路径围栏：逐段 resolve，杜绝 symlink/`..`/重定向；隔离区强制与数据根同卷。
- `clean plan` 仅预览或保存计划。`run` 和 `apply` 需 `--execute` 才移动文件。执行前检查微信进程并使用账号级操作锁。非交互执行必须传 `--yes`，交互执行超过 20 GiB 或 20 万个文件时需二次确认。Windows 的清理身份复核不含可靠的硬链接计数和文件编号。

## 持久化格式

### 清理批次（quarantine/<wxid>/<batch>/，格式 v2）

| 文件 | 内容 |
| --- | --- |
| `batch.json` | 批次元数据：`batch/wxid/root/quarantine/status/planned*/hash/finished_at` |
| `manifest.jsonl` | 首行 meta + 每行 entry：`rel/kind/size/mtime/nlink/chat` + `identity{dev,ino,mtime_ns,ctime_ns}` + `replacement_rel` |
| `journal.jsonl` | 执行日志：entry（含 sha256，仅 `--hash` 模式逐条落盘）/ skip / dir |
| `restore.jsonl` | 还原记录 |

- 位置对账以 manifest 为准（执行日志可丢失）；`--hash` 的哈希必须先于移动落盘。
- v1 批次（无 identity）仍可 `verify`/`restore`。
- 状态机：`running → done / aborted`；恢复产生 `restored / restore-partial / restore-empty`。

### 清理计划（<data>/plans/<wxid>/plan-<名>.jsonl）

首行 header（版本/统计/账号目录/选择器）+ 每行 `(rel, 指纹)`。
`apply` 时重新扫描并逐项比对指纹，仅"仍存在且身份未变"的条目进入执行。

### 存储快照（<data>/storage-snapshots/<hash(source,wxid)>/<id>.json）

`info`（统计与归因可用性）+ `by_kind` + 每会话 `kinds`。
`diff` 输出总量/类型/会话的变化，并提示两次盘点归因可用性差异。

### 文章归档（`<data>/articles/<id>/`）

`current` 指向当前修订。修订目录保存 `metadata.json`、`article.md`、`article.html`、供本机查询的 `search.txt`，以及已保存的 `images/`。新修订准备完毕后才替换 `current`。

部分归档的修订还保存 `retry-body.json`，记录经过清理的图文结构。补图使用归档中的缺图地址，保留原正文和已存媒体。图片全部齐备的修订省去该文件。搬移导出包含正文、元数据和图片。

## 术语表

| 术语 | 含义 |
| --- | --- |
| **数据根** | `xwechat_files` 目录（含一个或多个账号子目录） |
| **账号目录** | `<数据根>/<wxid>`，wxkit 以目录名作为账号标识 |
| **明文快照** | 源库解密后的副本，缓存在 wxkit 缓存目录 |
| **建议集** | 低风险清理组：thumb / img-hd / cache / temp |
| **隔离区** | 清理文件的中转目录（与数据根同卷），`restore` 可移回 |
| **批次** | 一次清理的完整记录（manifest + journal + batch.json） |
| **计划** | `plan --save` 保存的候选清单，`apply` 复核后执行 |
| **归因** | 把磁盘文件映射到会话（attach 目录 md5 / 资源库 md5 / 文件名） |
| **共享内容** | 同一 md5/文件名被多会话引用（或硬链接 nlink>1）的文件 |
| **孤儿** | 磁盘存在但资源库不再引用的媒体（规划中） |
