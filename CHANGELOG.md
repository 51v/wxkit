# Changelog

所有重要变更都会记录在本文件。

格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [语义化版本](https://semver.org/lang/zh-CN/)（0.x 阶段：新增能力升 minor，修复升 patch）。

## [0.10.1] - 2026-12-19

本版修复了部分 macOS 用户更新微信后无法同步数据库密钥的问题。检查账号状态时，即使某个消息库太小、读不出完整的第一页，也能看到其他库的检查结果。

### 问题修复

- macOS 上可以自动识别安装在“应用程序”目录中的 `微信.app`。如果同时存在 `WeChat.app`，仍优先使用后者。
- 同步未获取到密钥时，不再提示已保存密钥，也不会据此判断微信未登录或版本不兼容。数据库解密和索引报错会区分密钥缺失（`missing_key`）和密钥失效（`stale_key`）。
- 所选范围内没有数据库时，`status` 返回 `no_databases`，不再误报 `ready`。
- `status`、`keys status` 和 `db list` 会将不足一页的消息库标记为 `incomplete_header`。`status --json` 在 `coverage.incomplete_header` 中单独统计这些库，避免将其计入可读或密钥异常的数量。

### 兼容性说明

macOS 微信 4.2.1（构建号 270692）的单账号测试中，20 个数据库均成功导出。17 个通过整库完整性检查，另外 3 个全文索引库仅通过逐表检查。测试期间微信曾提示重新登录，原因尚未确认。构建号 270691 尚未验证。

## [0.10.0] - 2026-12-18

本版重点改进大批量聊天导出。中断后可以续传，缺失的媒体可以单独重试。导出结果会分别说明消息是否截断、正文是否解码成功、媒体是否找到。

### 新增功能

- `messages export` 新增 `--progress`。大批量导出使用 `--incremental --append --resume` 分批保存，意外中断后用原命令继续。
- JSONL 导出支持 `--with-media`。首次就带媒体的增量导出，可以在追加时用 `--retry-media` 重新查找本机缺失的图片、语音和视频。
- 导出结果新增 `file_sha256`、`truncated` 和 `messages_complete`。即使没有截断或跳过消息库，也请核对正文解码异常条数和媒体缺失数。正文异常按本次写入（`decode_error_count`）和整个文件（`decode_error_total`）分别统计。
- 用 `wxkit messages status --deep` 检查每个消息库的可读性、条数、时间范围和正文异常。MCP 新增 `messages_status`，HTTP 新增 `GET /api/v1/messages/status`。部分查询、报告和全量导出未读到的消息库及原因列在 `shard_errors` 中。
- 账号列表显示消息库数量和最近修改时间。消息查询支持筛选视频号卡片，并补充小程序信息。

### 问题修复与性能改进

- 修复 Windows 上部分预分配的微信数据库回放 WAL 时误报页数异常，导致整份消息库被跳过的问题（#2）。感谢 @RuiZhang-cn 的贡献。
- 检测到不足一页的消息库时阻止不完整结果覆盖已有导出。创建快照时缩短检查源文件变化的时间，减少不必要的重试。
- 修复增量导出遗漏后来补入的低编号历史消息的问题。首次导出没有消息也会保存文件和检查点。续传会核对目标文件、时区和导出选项。
- 搜索复用有效的全文索引，按时间范围缩小查询范围。增量导出分批写入以降低峰值内存，批量处理图片时减少重复查找密钥的次数。

### 升级提示

- 旧版 JSONL 增量文件可用于恢复消息标识。旧检查点缺少正文异常累计值时，`decode_error_total` 为 `null`，表示未知。
- 旧版 Markdown 和 TXT 增量导出需要重建检查点。建议保留原文件，换一个输出路径重新导出。
- 旧消息索引会在下次同步时自动重建，首次查询可能耗时更长。

## [0.9.0] - 2026-12-14

### Added

- `messages revoked` 和 `messages_revoked` 汇总撤回通知及同分片前后文，覆盖 10002 和含撤回信号的 10000 消息。通知无法恢复被撤原文。
- `index status/build/clear` 管理本地增量索引。撤回查询仅同步已有索引。缺少索引时直扫并提示 `wxkit index build`，可用 `--use-index` 显式建库或 `--no-index` 强制直扫。
- `report` 支持年度或自定义区间统计、单会话排行、文本表情排行、高峰时段和发出比例。默认输出终端摘要，`--json` 输出纯 JSON。`extras money/files/mini` 汇总转账红包、文件和小程序。`relations awaiting/bonds` 离线分析末条消息和两期互动量。
- `serve` 提供 HTTP 查询与 SSE。新增报告、三类汇总、两类关系分析和索引状态共 7 条 GET 路由及对应 MCP 工具，MCP 现共 38 个工具。
- 推荐将 MCP 的免 shell 只读查询与 [wxkit Agent Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit) 搭配使用。`initialize` 提供安装提示，Skill 提供工作流规范、CLI 编排和离线 HTML 年度报告模板。
- `messages export --format html` 支持 `--with-media`，增量导出可用 `--incremental`。`watch` 监听新消息，`voice` 导出或本地转写语音。
- `sns` 支持读取、搜索、导出本地朋友圈动态和查询互动通知，MCP 提供 `sns_list`、`sns_search`、`sns_notifications`。
- `media decrypt` 支持单文件、目录和 XOR、V1、V2 图片。`messages attachments --decrypt` 可解密选定附件。
- 新增[微信版本兼容性与操作风险对比](docs/guides/compatibility-and-risk.md)。
- `media key set/status/clear` 按账号离线校验和保存 V2 图片密钥。独立解密、附件解密和聊天导出共享密钥优先级。
- V2 图片自动从本机 `kvcomm` 离线派生并校验。`media key derive` 可保存通过验证的密钥。支持带尾随数据的 JPEG。
- `sns media` 下载指定动态的媒体。`sns export --format html --media` 和 Markdown 导出可引用本地媒体。空列表给出缓存诊断。
- 报告区分双向、本人、他人和私聊本人回复。红包新增未知金额占比，无名小程序计入未知分组。关系分析输出末条消息、免打扰状态和两期收发分布，CLI、MCP、HTTP 同步。

### Fixed

- 修复加密消息分片因文件末尾的全零预留页而无法读取的问题。仅忽略 SQLite 有效页数之外的全零尾部，保留数据页和 WAL 帧的完整性校验。
- `messages export --no-overwrite` 拒绝写入已有目标，MCP 导出强制启用。增量检查点校验 `--since` 和 `--until`。
- 朋友圈支持 LivePhoto 实况视频，扩展微信媒体 CDN 白名单，外链跳过与下载失败分开统计。
- Windows 消息索引拒绝硬链接和重解析点。磁盘盘点与清理的硬链接限制仍保留。
- `clean plan` 移除执行、确认、哈希和隔离目录选项。`clean apply --yes` 需要 `--execute`。
- HTTP 参数错误返回 400，SSE 开流后轮询失败发送 `event: error`。清理预览同步会话分组和近期文件、缩略图筛选参数。
- 发布前核对标签和包版本，三端构建测试通过后统一发布。安装脚本解压前验证 SHA-256，Windows 升级复制失败时尝试恢复旧版。
- 只读缓存可复用戳和密钥均通过校验的快照。SILK v3 缺少专用解码器时提示安装或指定命令。报告过滤常见中文虚词。
- 撤回直扫完整成功后才提示建索引。收紧 10000 的撤回判定，旧索引下次同步时更新。
- 消息索引跟踪主库及 WAL 变化，报告遗漏、过期及不可读分片。增量导出校验目标指纹，HTML 仅支持全量导出。HTTP 限制并发、分页和跨域访问。
- 修复对齐 AES 块的误截断，检查图片结构、256 MiB 上限与批次路径冲突。解密回执移除明文 XOR 值。朋友圈过滤无效坐标和空位置占位。
- 语音按会话及非零服务器 ID 去重，隔离不可读分片。外部命令默认 120 秒超时，执行期间释放缓存锁。转写缓存区分解码命令和模型指纹。
- MCP 工具统一校验输入并复用 CLI 解析，支持短横线开头的位置参数，JSON-RPC 错误置于顶层。
- 新增终端统计摘要和条数上限提示。聊天 HTML 缓存检索文本并防抖，报告分词保留内联链接前后的正文。

## [0.8.0] - 2026-12-10

### Added

- `mcp` 启动时自动后台预热 session/message/contact 库的明文快照：客户端拉起服务器后，第一次消息类查询不再等待全量解密（本机实测从约 15 分钟降到秒级）。预热只写 stderr 日志，失败不影响服务；`WXKIT_MCP_WARMUP=0` 可关闭。快照本身按源库大小、修改时间和 WAL 状态打戳，只有变化的库会重建。
- MCP 配置支持 `WXKIT_MCP_TIMEOUT_SECS` 环境变量调整单次工具调用超时（默认 900 秒）。

## [0.7.2] - 2026-12-09

### Fixed

- MCP 工具调用的子进程输出改写临时文件，不再使用管道。大体积 JSON（如 `new_messages` 的 16 万字符输出）此前会占满管道缓冲区，导致子进程卡死、调用只能等到超时。

## [0.7.1] - 2026-12-09

### Added

- README 加入 MCP Registry 所需的 `mcp-name` 归属标记（crates.io 校验用），并新增官方 MCP Registry 的 `server.json` 元数据。

## [0.7.0] - 2026-12-09

### Added

- 新增 `mcp` 子命令：内置 MCP 服务器（stdio JSON-RPC），Claude Desktop、Cursor、OpenCode 等客户端可通过 `wxkit mcp` 直接调用 wxkit 能力，无需任何外部服务。
- 暴露 15 个工具：账号、会话、未读、跨会话新消息、消息列表/搜索/上下文/导出、联系人列表/搜索/详情、统计、磁盘占用汇总与会话排行、清理预览。
- 清理类工具只暴露只读预览（`clean_plan`），不接受任何删除或移动操作；工具调用超时可用 `WXKIT_MCP_TIMEOUT_SECS` 调整（默认 900 秒）。
- crates.io 发布：`cargo install wxkit` 现已可用（0.6.0）。

## [0.6.0] - 2026-12-09

### Added

- `articles` 支持查询本机公众号推送、按链接归档正文、导入已保存的网页、搜索和导出归档，以及查看归档占用。正文与图片限额可按次调整。
- `messages search` 支持多会话、发言人、消息类型和游标续页。指定类型或发言人时可省略关键词。消息列表、搜索与导出、收藏列表与导出、聊天统计支持用 `--tz` 解释没有偏移的时间。
- `messages context` 可按消息 ID 查看前后文，`messages attachments` 可定位附件并复制明确选中的文件。`clean export-files --preview` 可查看归属证据和预计复制范围。
- `contacts detail` 可按联系人 ID 或名称查询详情，聊天导出支持 `txt`。`keys sync --reuse-local` 可离线校验并复用同账号已有密钥。

### Changed

- `messages search --json` 保留 `messages` 和 `skipped_shards`，增加 `has_more` 和 `next_cursor`。终端的消息列表和搜索结果显示 `server_id` 和 `local_id`。
- 附件定位仅能核对文件名与大小时，状态为 `candidate`。`clean export-files` 保留 `out`、`copied`、`copied_bytes` 和 `skipped`，增加预览、文件归属、复制计划和报错明细。

### Fixed

- 缺少联系人映射时，可用搜索返回的会话标识打开原消息上下文。
- 含 SQLite 保留锁页的大型加密数据库可正常生成明文快照。
- 新版创建的部分文章归档可以直接重试缺图地址。旧归档缺少补图信息时，首次重试仍需重新读取原文。

## [0.5.0] - 2026-12-07

### Added

- `unread --scope all/unmuted/muted/aggregate`：按提醒状态筛选未读会话（未开免打扰/已开免打扰/折叠聚合入口），
  汇总分别列出各分组计数；`--notification-layout` 可显式指定三端通知字段口径
  （macOS 本机自动判定；Windows 群聊字段有两种公开解释，默认标为未知，可指定
  `windows-zero-muted` / `windows-one-muted`；导入数据默认未知）。
- 正文来源字段 `messages_basis`（本地未读 ID 精确对应 / `recent_preview` 最近消息）。
- `docs/unread-scopes.md`：未读与免打扰口径、三平台判定依据及参考实现。

### Changed

- README 重构：场景速查表 + 能力清单双表结构；未读口径细节移至 `docs/unread-scopes.md`。


## [0.4.0] - 2026-12-07

### Added

- **清理计划（plan 即合同）**：`clean plan --save <名>` 保存候选清单（含每文件的
  size / mtime_ns / ctime_ns / dev / ino / nlink / 属主指纹）；`clean apply --plan <名>`
  复核后执行，**变更、消失或漂移的文件自动剔除**；清单不可覆盖、绑定账号目录、防路径注入。
- **断点续跑**：`clean resume --batch <id>` 续跑被中断的批次，已隔离文件自动识别、不重复移动。
- **精确回收**：`clean gc --batch <id>`（可重复）预览/回收指定批次；删除时保留清单、
  遇错中断；`lost-found` 非空时拒绝回收。
- **真实释放量**：通过系统 API 读取卷可用空间，回收/清理报告给出操作前后的净增量
  （注明受其他进程影响）。
- **存储快照差分**：`storage snapshot` / `snapshots` / `diff [--from --to --top]`，
  按类型和会话对比两次盘点，含归属数据可用性提示（对应"自动巡检"场景）。
- **按会话定制清理**：`--chat` 可重复指定；`--chat-kind '会话=类型'` 为单个会话选择类型；
  `--protect 会话` 保护会话（属主或目录归属命中即整文件保护）。
- **缩略图安全防护**：清理缩略图/视频封面默认要求本地存在原件或高清替代
  （且不在本批被清理），否则跳过并标注状态；`--allow-unverified-thumbs` 显式放行。
- **并发防护**：清理执行期间对账号加操作锁（flock），防止多进程同时清理。
- 批次格式 v2：清单条目记录文件身份（dev/ino/mtime_ns/ctime_ns）与替代文件路径，
  v1 批次仍可 `verify` / `restore`。
- `clean plan --details` / `--json` 输出逐文件明细；人类可读输出改为按会话汇总。
- 扫描与清理的终端进度显示；扫描错误计数（`read_errors`）进入报告。

### Changed

- 执行日志（journal）只在 `--hash` 模式逐文件落盘；位置对账依据 manifest，
  大批量清理速度显著提升。
- `changed-since-plan` 从"整批回滚"改为"软跳过该文件并继续"。
- summary 的 `dedupe.reclaimable_if_deduped` 语义修正：硬链接本已共享物理数据，
  不再虚报可回收空间（字段更名为 `already_shared_logical_bytes`）。
- `fatal` 回滚只回滚本次进程移动的文件；续跑场景批次保持 `running` 以便恢复。

### Security

- 微信运行检测在确认之后、移动文件之前再次执行（消除计划与执行之间的窗口）。
- 批次路径/账号目录/计划名全面增加规范化校验（safe_component / canonicalize 一致性）。

## [0.3.0] - 2026-12-07

### Added

- **存储盘点**：`storage summary / chats / files / plan`——分类学（chat_media/transient/
  business/db_storage/misc）、图片按 `md5(用户名)` 目录归因、消息库按会话（dbstat）、
  inode 去重统计、`--media-only` 零密钥模式、布局指纹。
- **隔离式清理**：`clean plan / run / list / verify / restore / gc / export-files`。
  安全红线：白名单前缀、微信退出守卫、同卷隔离区、24h 保护窗、硬链接组跳过、
  `--yes` 强制、大批量二次确认、manifest+journal、两级失败策略（致命回滚/软跳过）。
- **媒体资源归因**：`--scope media`（message_resource / media_N / fts / hardlink）；
  通过 `message_resource.db` 把视频与聊天文件归因到会话（详见 `docs/media-mapping.md`）。
- 多会话共享内容识别（`content_shared`）与保护。

### Fixed

- Windows：避免未稳定 API（`windows_by_handle`），去重统计在 Windows 暂时禁用。

## [0.2.0] - 2026-12-03

### Added

- 未读摘要 `unread`、增量消息 `new-messages`、统计 `stats`。
- 收藏夹 `favorites list/search/export`。
- 联系人标签 `contacts labels`、群公告 `contacts announcement`。
- CI 三平台矩阵、Release 工作流、安装脚本与 Homebrew formula 生成脚本。

## [0.1.0] - 2026-12-02

### Added

- 多账号发现与数据库清单（`accounts`、`keys status/sync`、`db list/schema/decrypt`）。
- 纯 Rust SQLCipher 4 解密、事务级 WAL 合并。
- 联系人/会话/消息/群成员查询与导出（`contacts`、`sessions`、`messages`）。
- 收藏表情地址提取与下载（`emoji urls/export`）。
- macOS / Windows / Linux 三平台密钥抓取。
