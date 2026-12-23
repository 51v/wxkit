<div align="center">

<h1><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.png">
  <img src="docs/assets/logo.png" width="254" alt="wxkit">
</picture></h1>

### 为 AI Agent 打造的微信工具箱

覆盖聊天记录、联系人、朋友圈、公众号与收藏，支持数据检索、统计分析、媒体提取、数据导出及空间管理等功能。

**CLI · MCP · Agent Skill**

[![CI](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml/badge.svg)](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml)
[![Release](https://github.com/liusheng22/wxkit/actions/workflows/release.yml/badge.svg)](https://github.com/liusheng22/wxkit/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Glama MCP server](https://glama.ai/mcp/servers/liusheng22/wxkit/badges/score.svg)](https://glama.ai/mcp/servers/liusheng22/wxkit)

**简体中文** · [English](README.en.md)

</div>

## 安装与 Agent 接入

把这段话发给能在本机运行命令的 Agent（如 Codex、Claude Code 或 Cursor）。

```text
请按 https://github.com/liusheng22/wxkit 的说明安装并验证 wxkit CLI 和配套 Skill。
用 wxkit accounts 和 wxkit status 检查本机数据库。多个账号先让我选。
不要读聊天内容，也不要采集或导入密钥。告诉我检查结果和下一步。
```

也可以单独使用 **CLI**。[配套 Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit) 帮助 Agent 核对消息、整理简报和生成报告。支持 **MCP** 的客户端还可以直接调用 wxkit 工具。

<details>
<summary>手动安装 CLI 和可选的 Skill</summary>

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

**为当前用户安装配套 Skill（需要 Node.js）**

```bash
npx skills add liusheng22/skills --skill wxkit -g
```

运行 `wxkit --version` 确认版本。用 `npx skills list -g` 查看已安装的 Skill。如果当前会话找不到 wxkit，确认安装时选对了 Agent，再开一个新会话。

用 `wxkit accounts --json` 查看本机账号。只有一个账号时运行 `wxkit status --json`，有多个时运行 `wxkit status --wxid <账号目录名> --json`。这一步只检查数据库和密钥状态，无法确认聊天记录是否完整。

</details>

<details>
<summary>配置 MCP</summary>

在支持 `mcpServers` 的客户端中合并以下配置。请确保客户端能找到 `wxkit` 可执行文件。

```json
{
  "mcpServers": {
    "wxkit": { "command": "wxkit", "args": ["mcp"] }
  }
}
```

MCP 服务启动时会在本机预先生成聊天数据库的明文副本，以缩短首次查询的等待时间。设置 `WXKIT_MCP_WARMUP=0` 可关闭预加载。详见[多账号配置与工具列表](docs/reference/commands.md#mcp-与-http)。

</details>

## 常见使用场景

| 场景 | 直接问 Agent |
| --- | --- |
| 每日简报 | 昨天有哪些消息需要我回复？免打扰的群里也帮我看看。 |
| 跨群查找 | 上周几个群都在讨论交付时间。最后定在哪天？附上确认日期的原话和出处。 |
| 聊天导出 | 把和小林这次旅行的聊天连同照片存成离线网页，告诉我哪些照片没找到。 |
| 空间清理 | 哪三个群的视频最占空间？先列出文件和大小，别移动或删除。 |
| 年度报告 | 今年我和谁聊得最多？做一份离线年报，配上我常发的表情包，只用本机图片。 |

[更多场景与提示词](docs/guides/prompts.md) · **[🎨 微信年度报告在线体验（9 套模板）](docs/guides/annual-report-examples.md)** <img src="docs/assets/new.svg" alt="新增" width="46" height="18" align="absmiddle">

## 安全与隐私

wxkit 支持 macOS、Windows 和 Linux 上的桌面微信 4.x。查询只读本机数据。

- 缓存、搜索索引和导出文件可能含有明文，请妥善保管。
- Agent 可能将结果发给模型服务。年报默认联网补齐表情，可指定只用本机图片。
- 清理前可预览文件清单。移入隔离区后仍可还原，永久删除后无法恢复。

[安全说明](SECURITY.md) · [兼容性与密钥采集风险](docs/guides/compatibility-and-risk.md)

## 文档

[使用指南](docs/README.md) · [命令参考](docs/reference/commands.md) · [常见问题](https://liusheng22.github.io/wxkit/faq.html) · [技术文章](https://liusheng22.github.io/wxkit/) · [Agent 索引](docs/llms.txt) · [更新日志](CHANGELOG.md)

## 社区与贡献

欢迎分享使用经验和 Agent 提示词。公开交流时，请勿贴出聊天记录、数据库或密钥。

[Telegram 交流群](https://t.me/wxkit_community) · [问题反馈](https://github.com/liusheng22/wxkit/issues) · [参与贡献](CONTRIBUTING.md) · [私下报告漏洞](SECURITY.md#报告漏洞)

---

<p align="center">
  <a href="LICENSE">MIT License</a> · <a href="https://linux.do">LINUX DO</a>
</p>
