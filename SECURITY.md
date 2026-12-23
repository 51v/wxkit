# 安全策略

wxkit 直接操作用户的微信本地数据（数据库密钥、消息库、媒体文件）。
本文件回答两个问题：**wxkit 如何保证不破坏你的数据**，以及**发现安全问题怎么办**。

## 数据边界

各平台实测范围、进程接触方式和可逆性见[微信版本兼容性与操作风险](docs/guides/compatibility-and-risk.md)。

| 位置 | wxkit 的行为 |
| --- | --- |
| `xwechat_files/<wxid>/db_storage/**` | **只读**。所有解密都发生在 wxkit 自己的缓存目录（明文快照），源库零写入 |
| `xwechat_files/<wxid>/{msg,cache,temp,business}/**` | 清理候选区。`clean` 只做**同卷 rename 到隔离区**，绝不原地删除 |
| `xwechat_files/<wxid>/**` 其它（config、Backup、MMKV 等） | 不进入清理候选集 |
| `xwechat_files/all_users/**`、`Backup/**` | 永不在清理候选集 |
| wxkit 自身数据目录（密钥库、隔离区、快照、计划） | Unix 私有文件 0600、目录 0700 |
| `<cache>/index/<wxid>/messages.index.db` | 明文消息内容、发送者和可选全文索引。用 `wxkit index clear` 清除当前账号的索引，其他快照单独保留 |
| `<data>/voice-asr-cache/<wxid>.json` | 本地明文转写文本。使用 `--no-cache` 跳过读写，已有缓存仍保留 |
| `<data>/accounts/<wxid>/image_key.json` | 独立图片密钥、样本摘要和更新时间。Unix 0600，用 `wxkit media key clear` 删除 |
| 用户指定的微信目录外路径 | 消息、媒体、报告、数据库导出件和保留的 WAV 可能含明文，需自行保护或删除 |

`<data>` 和 `<cache>` 分别指 wxkit 的应用数据和缓存目录。语音命令会将音频临时写入 `<data>/voice-work`，交给所选解码或转写程序。只使用可信的本地程序。

普通 `sns list`、`sns search`、`sns export --format jsonl`、HTTP `/api/v1/sns` 和 MCP `sns_*` 返回的动态默认包含 `media[].url` 与 `media[].thumb`，CDN 地址可能附带访问参数。Markdown 导出优先引用已保存的本地文件，未保存时展示原图地址，缺失时使用缩略图。在动态查询或 JSONL 导出中启用 `--raw` 还会暴露原始 XML 中的 `key` 等访问属性。分享输出前请脱敏，MCP 客户端可能将结果传给模型服务。

`sns media` 和 `sns export --format html --media`（含 Markdown 的 `--media`）会向白名单内的微信 CDN 请求媒体，使用 HTTPS 且不跟随重定向。请求可能包含访问凭据，导出文档和同名媒体目录均需妥善保管。空结果诊断只代表本机缓存。

只读缓存仅复用通过源库、WAL、快照大小和密钥检查的已有快照。明文文件仍需限制访问。SILK v3 解码需可信的 `silk_v3_decoder` 或 `--decoder-cmd`，标准 ffmpeg 默认不支持。

报告区分私聊本人回复与双向换边，分词过滤常见虚词后仍可能泄露隐私。红包金额覆盖率和无名小程序跳过数体现数据缺口。待回复的问句筛选和免打扰未知数、互动的低频过滤和单向标志都仅供参考。撤回只识别已存通知，完整直扫成功后才提示建索引。

`watch` 仅在显式指定 `--webhook <URL>` 时向该地址 POST 事件，包含消息内容和会话信息。请使用可信 HTTPS 接收端。进度提交前中断可能重复投递，推送失败会告警并跳过。

## 本地 HTTP 服务（`wxkit serve`）

- 默认监听 `127.0.0.1:8765`，未设置令牌时本机进程可直接读取查询结果。共享主机建议设置 `WXKIT_HTTP_TOKEN`，客户端发送 `Authorization: Bearer <token>`。
- 绑定非回环地址必须加 `--allow-remote`。只要启用该选项，就必须提供 `--token` 或 `WXKIT_HTTP_TOKEN`。服务使用明文 HTTP，令牌和消息都可能被窃听。远程使用时通过可信 TLS 代理或加密隧道连接，限制可访问的客户端。
- CORS 默认关闭。`--allow-cors` 同样强制配置令牌，预检请求不返回业务数据。开启后默认允许所有来源，建议用 `--cors-origin` 限定可信来源（协议、主机和可选端口，不含路径）。跨域查询仍需鉴权。
- 只有 SSE 路由 `/api/v1/events` 额外接受 `?token=…`。URL 可能出现在访问日志、代理日志和浏览器历史中，优先使用请求头，避免记录带令牌的 URL。

## 密钥管理

- 采集数据库密钥时，macOS 退出微信后向临时副本注入 DYLD 动态库，Linux 退出微信后启动临时实例并读取其内存，Windows 扫描运行中进程，微信未运行时也可能启动临时实例。`keys sync --from <TSV>` 与 `--reuse-local` 均不接触微信进程。
- 数据库密钥保存在 `<data>/accounts/<wxid>/keys.json`（Unix 权限 0600，目录 0700）。
- 自动离线派生 V2 密钥仅读取本机 `kvcomm` 记录的文件名和元数据，按图片校验，不主动保存。`media key derive` 校验样本后将密钥写入当前账号的 `image_key.json`。该文件含敏感数据。
- 密钥与解密回执不展示明文密钥。推荐用 `WXKIT_IMAGE_AES_KEY` 提供密钥，避免进入命令历史。`media key set --sample <V2_DAT>` 在离线验证通过后才原子替换记录。校验摘要用于发现损坏，文件本身未加密。
- 密钥仅用于本机操作。显式下载表情或运行 `articles fetch` 会请求选中的地址和媒体。
- 文章归档限制 HTTPS 来源、逐跳验证重定向，并限制页面和图片的大小。归档 HTML 使用清理后的正文、相对图片路径和明确可点击的来源链接。
- `articles import-html` 仅处理传入的 HTML 和它旁边同名 `_files` 目录中的常规光栅图片。路径穿越和符号链接会被跳过，远程图片以缺失状态记入结果。

## 清理的可回滚保证

1. 执行前生成 `manifest.jsonl`（计划清单，Unix 记录每个文件的 dev/ino/mtime_ns/ctime_ns/nlink，Windows 限制见下文）并落盘。
2. 移动前逐文件复核身份指纹；不匹配的文件跳过（`changed-since-plan`），不再整批回滚。
3. 隔离区与微信数据**同卷**（逐文件 rename，不立即释放磁盘空间）；跨卷配置被拒绝。
4. `clean verify` 可对账每个条目的位置；`clean restore` 把文件移回原位，**绝不覆盖已存在的目标**。
5. `clean gc --force` 是唯一的物理删除入口；`lost-found` 非空或批次含未知内容时拒绝回收。
6. `clean run` 和 `clean apply` 执行时会在筛选或复核前、确认后移动前各检查一次微信进程。微信运行时拒绝执行。

## 已知限制（诚实清单）

- Windows 的 `storage` 暂无硬链接去重，`clean` 的 `shared-hardlink` 守卫不生效。`dev`、`ino`、`ctime_ns` 固定为 0，`nlink` 固定为 1。身份复核依赖路径、大小和修改时间，无法可靠识别保留大小和时间的文件替换，预计可释放空间也可能偏高。
- 消息索引另有独立保护。Windows 的 `msg_index` 通过文件句柄检查已有索引及相关 SQLite 文件，只接受单链接、非重解析点的普通文件。
- 解密后的明文快照保存在 wxkit 缓存目录（与源库同权限主体可见）；如你的威胁模型包含
  "本机其他管理员账户"，请对 wxkit 数据目录额外加密。
- 清理后的媒体在微信中显示为"已过期或被清理"；文字记录不受影响，但被清内容不可从微信恢复
  （隔离区未 `gc` 前可 `restore`）。

## 报告漏洞

**请不要在公开 issue 中描述漏洞。**

1. 首选：GitHub 仓库的 **Security → Report a vulnerability**（私有漏洞报告）。
2. 报告请包含：wxkit 版本（`wxkit --version`）、平台、复现步骤、影响评估。

我们会在 72 小时内确认，修复发布后公开致谢（可要求匿名）。

## 范围外

- 微信本体、Tencent 服务端、用户机器上其他软件的漏洞。
- 社交工程获取用户密钥（wxkit 的密钥与微信进程同信任级别）。
