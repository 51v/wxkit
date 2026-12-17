<div align="center">

<h1><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.png">
  <img src="docs/assets/logo.png" width="254" alt="wxkit">
</picture></h1>

### A WeChat toolkit for AI agents

Search chats, contacts, Moments, Official Account posts and Favorites. Analyze activity, extract media, export data and manage disk space.

**CLI · MCP · Agent Skill**

[![CI](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml/badge.svg)](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml)
[![Release](https://github.com/liusheng22/wxkit/actions/workflows/release.yml/badge.svg)](https://github.com/liusheng22/wxkit/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Glama MCP server](https://glama.ai/mcp/servers/liusheng22/wxkit/badges/score.svg)](https://glama.ai/mcp/servers/liusheng22/wxkit)

[简体中文](README.md) · **English**

</div>

## Installation and agent setup

Send this to an agent that can run commands on your computer, such as Codex, Claude Code or Cursor.

```text
Follow https://github.com/liusheng22/wxkit to install and verify the wxkit CLI and companion Skill.
Check local databases with wxkit accounts and wxkit status. Ask me to choose if there are multiple accounts.
Do not read chat content or capture or import keys. Tell me what’s ready and what to do next.
```

The **CLI** also works on its own. The [companion Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit) helps agents verify messages and prepare briefings and reports. Clients that support **MCP** can call wxkit tools directly.

[MCP Registry](https://registry.modelcontextprotocol.io/v0.1/servers?search=io.github.liusheng22/wxkit) · `mcp-name: io.github.liusheng22/wxkit`

<details>
<summary>Install the CLI and optional Skill manually</summary>

**macOS / Linux**

```bash
curl -fsSL https://raw.githubusercontent.com/liusheng22/wxkit/main/scripts/install-wxkit.sh | bash
```

**Windows (cmd)**

```bat
curl -fsSL https://raw.githubusercontent.com/liusheng22/wxkit/main/scripts/install-wxkit.cmd -o "%TEMP%\install-wxkit.cmd" && "%TEMP%\install-wxkit.cmd"
```

The installers verify archives against the release’s `SHA256SUMS` before extraction. Older releases without this file require a different installation method.

For Homebrew, run `brew tap liusheng22/wxkit && brew install wxkit`. To build from source, run `cargo build --release` in the repository (Rust 1.89+).

**Install the companion Skill for your user account (requires Node.js)**

```bash
npx skills add liusheng22/skills --skill wxkit -g
```

Run `wxkit --version` to verify the CLI. Run `npx skills list -g` to check installed Skills. If wxkit is unavailable in the current session, confirm you selected the right agent during installation and start a new session.

List accounts with `wxkit accounts --json`. For one account, run `wxkit status --json`. For multiple accounts, run `wxkit status --wxid <account-directory-name> --json` for the account you choose. This checks database and key status. It cannot confirm that your chat history is complete.

</details>

<details>
<summary>Configure MCP</summary>

If your client supports `mcpServers`, merge this entry into its configuration. Make sure the client can find the `wxkit` executable.

```json
{
  "mcpServers": {
    "wxkit": { "command": "wxkit", "args": ["mcp"] }
  }
}
```

At startup, the MCP server prepares local plaintext copies of your chat databases to speed up the first query. Set `WXKIT_MCP_WARMUP=0` to disable preloading. See [account selection and tools](docs/reference/commands.en.md#mcp-and-http).

</details>

## Common tasks

| Task | Ask your agent |
| --- | --- |
| Daily briefing | Which messages from yesterday might need a reply? Include muted groups. |
| Cross-group search | Several groups discussed the delivery date last week. What did we agree on? Quote the message and name the group. |
| Chat export | Save my conversation with Lin about our trip as an offline page with photos. Flag any missing images. |
| Disk usage | Which three groups use the most space for videos? List the files and their sizes. Leave them in place. |
| Annual report | Who did I chat with most this year? Make an offline report with my favorite stickers. Use only local images. |

[More prompts in Chinese](docs/guides/prompts.md)

## Security and privacy

wxkit runs locally with desktop WeChat 4.x on macOS, Windows and Linux. Queries only read data on this computer and leave your WeChat records unchanged.

- Protect caches, search indexes and exports. They can contain plaintext.
- Your agent may send results to a model provider. For annual reports, the Skill fetches missing stickers online unless you request local images only.
- Preview files before cleanup. You can restore quarantined files until you permanently delete them.

[Security policy](SECURITY.md) · [Compatibility and key capture risks](docs/guides/compatibility-and-risk.md)

## Documentation

[Guides (中文)](docs/README.md) · [CLI reference](docs/reference/commands.en.md) · [FAQ](https://liusheng22.github.io/wxkit/faq.html) · [Articles](https://liusheng22.github.io/wxkit/) · [Agent index](docs/llms.txt) · [Changelog](CHANGELOG.md)

## Community and contributing

Share tips and agent prompts. Please keep chat history, databases and keys out of public discussions.

[Telegram group](https://t.me/wxkit_community) · [GitHub Issues](https://github.com/liusheng22/wxkit/issues) · [Contribute](CONTRIBUTING.md) · [Report a vulnerability privately](https://github.com/liusheng22/wxkit/security/advisories/new)

---

<p align="center">
  <a href="LICENSE">MIT License</a> · <a href="https://linux.do">LINUX DO</a>
</p>
