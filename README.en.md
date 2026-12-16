<div align="center">

# wxkit

**Local data engine CLI for WeChat 4.x · single file · macOS / Windows / Linux**

Query chats, contacts and Moments locally in read-only mode by default. Decrypt images, export voice messages and generate reports.
Network downloads, webhooks, the HTTP service and reversible quarantine cleanup are opt-in.

[![CI](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml/badge.svg)](https://github.com/liusheng22/wxkit/actions/workflows/ci.yml)
[![Release](https://github.com/liusheng22/wxkit/actions/workflows/release.yml/badge.svg)](https://github.com/liusheng22/wxkit/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Glama MCP server](https://glama.ai/mcp/servers/liusheng22/wxkit/badges/score.svg)](https://glama.ai/mcp/servers/liusheng22/wxkit)

简体中文 · **English**

</div>

## Installation

### Ask your AI Agent to install it

Copy this prompt into Claude Code, Codex, OpenClaw or Cursor.

```text
Please follow the installation instructions at https://github.com/liusheng22/wxkit to install the wxkit CLI for this computer,
then run npx skills add liusheng22/skills --skill wxkit to install the companion Skill.
Verify the installation works, then tell me how to get started.
```

### Manual installation

Choose the CLI installer for your system.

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

**Install the companion Skill (requires Node.js)**

```bash
npx skills add liusheng22/skills --skill wxkit
```

Check the installed version and make sure wxkit can read your local WeChat records. If you’ve used more than one WeChat account on this computer, run the last command to list them. Then repeat the status check with `--wxid` to select an account.

```bash
wxkit --version
wxkit status --json
wxkit accounts --json
```

## Ask, and it answers

| Task | Commands or Skill workflow |
| --- | --- |
| **Create an offline HTML report for this year or a single chat** | `annual-report` offers 5 templates and uses `wxkit report` for statistics and `wxkit emoji extract` for your top 5 sent stickers |
| Get a daily briefing and check muted chats | `daily-briefing`, `wxkit unread --scope muted`, `wxkit new-messages` |
| Search across groups and export a chat with images | `wxkit messages search`, `wxkit messages export` |
| Rank chats by disk usage | `wxkit storage chats --top 20 --json` |
| Track changes in disk usage | Save two snapshots with `wxkit storage snapshot`, then run `wxkit storage diff` |
| Preview cleanup, confirm quarantine and restore files if needed | `wxkit clean plan --json`, `wxkit clean apply`, `wxkit clean restore` |
| Find Moments, favorites and cached stickers | `wxkit sns search`, `wxkit favorites search`, `wxkit emoji extract` |
| List locally received Official Account articles | `wxkit articles list --json` |
| See who posts most in a group and when | `wxkit stats --chat "<group>"` |

**[docs/prompts.md](docs/prompts.md)** has ready-to-copy AI Agent prompts in Chinese.

## Capabilities

| Area | What it does | Command |
| --- | --- | --- |
| **Chat history** | Search and export Markdown / JSONL / TXT / HTML, review revoke notices with context | `messages` |
| **Local analysis** | Annual reports, payments, files, mini programs and interaction trends | `report`, `extras`, `relations` |
| **Sessions & unread** | Session list, unread digest (mute/aggregated-entry scopes), incremental new messages | `sessions` / `unread` / `new-messages` |
| **Contacts & groups** | Contact search, labels, group members, group announcements | `contacts` |
| **Statistics** | Sender rankings, hourly distribution, message types | `stats` |
| **Moments** | List or search local posts, read notifications and download media and export HTML, Markdown or JSONL | `sns` |
| **Images** | Decode a file or a directory of XOR, V1 or V2 .dat images | `media decrypt` |
| **Favorites & emoji** | Favorite search and export, emoji URL extraction and batch download | `favorites` / `emoji` |
| **Official Account articles** | Query local pushes, archive selected articles, and search and export offline copies | `articles` |
| **Disk audit** | Totals, per-chat ranking, file details, snapshots and diffs | `storage` |
| **Quarantined cleanup** | Plan → review → execute → restore; nothing is unrecoverable before `gc --force` | `clean` |

Use `--json` for structured query results. See the
[skill repo command reference](https://github.com/liusheng22/skills/tree/main/skills/wxkit).

## Find and archive Official Account articles

```bash
wxkit articles status --json
wxkit articles accounts --json
wxkit articles list --keyword keyword --json
wxkit articles new --peek --json
wxkit articles fetch --url 'https://mp.weixin.qq.com/s/ARTICLE_ID' --json
wxkit articles search 'phrase in the article' --json
wxkit articles export-archive --id ARCHIVE_ID --out archived-articles --json
wxkit articles usage --json
```

Local queries report the coverage of locally available push records. `fetch` accepts selected public links or a UTF-8 `--urls-file` with one link per line. Each archive includes Markdown, HTML, metadata, and any downloaded images. Use `--no-images` for text-only archives. Videos link back to the original. Exported directories keep their images alongside the documents for offline use.

When `wxkit status --json` reports `partial_missing_keys`, run `wxkit keys sync --scope articles --reuse-local`. It checks already validated keys from the same account against each shard and saves the matches locally.

If an article requires access verification, open the original in a regular browser and save it as a complete webpage once the article is visible. Keep the companion `_files` folder next to the HTML. Import with `wxkit articles import-html --file article.html --url ORIGINAL_URL`. The import reads locally saved JPEG, PNG, GIF, and WebP files. Remote-only images are marked as missing.

Both `fetch` and `import-html` accept `--max-html-mib`, `--max-images`, `--max-image-mib`, and `--max-total-image-mib`. Their defaults are 8 MiB, 48 images, 5 MiB, and 24 MiB respectively. These limits apply to each article in a single attempt. A partial archive with saved retry data can fetch missing images directly from their saved URLs. Older archives without retry data need to fetch the original page first.

## Search multiple chats and inspect a message

```bash
wxkit messages search 'meeting notes' --chat 'Team A' --chat 'Team B' --type file --limit 50 --json
wxkit messages search 'I will' --chat 'Team A' --sender 'Alice' --since 2026-12-08 --until 2026-12-08 --tz +08:00 --json
wxkit messages context --chat 'Team A' --server-id 123456 --before 3 --after 3 --json
wxkit messages attachments --chat 'Team A' --server-id 123456 --json
wxkit messages attachments --chat 'Team A' --server-id 123456 --file 'msg/file/2026-12/budget.pdf' --out './export/budget.pdf' --json
wxkit clean export-files --chat 'Team A' --out './export' --preview --json
wxkit contacts detail 'contact name or WeChat ID' --json
wxkit messages export --chat 'Team A' --format txt --out chat.txt --json
```

Repeat `--chat`, `--sender`, and `--type` to include multiple values. Use `--sender @me` to find your own messages. The keyword is optional when filtering by sender or type. `--tz` applies a fixed offset to dates and times without an explicit offset. Use `--expand-forwarded` for all forwarded items and `--source-shard` in context for duplicate local IDs. Keyword search uses an existing FTS5 index with exact verification. Use `--content-only` to exclude XML attributes and link addresses, or `--no-index` to scan directly. Continue with `next_cursor` and the same filters. `skipped_shards` reports gaps in the query.

Context and attachment lookups also accept `--local-id`. Review any `candidate` identified by filename and size. Supply the reported `relative_path` as `--file` to copy a selected attachment to a new output file. A bulk `--preview` reports attribution and planned copies before exporting. Chat-filtered bulk copies require ownership in the file path.

Add `--decrypt` to `messages attachments --file … --out …` to decode the selected image. Standalone decoding needs no database key. V2 accepts 16 ASCII bytes or 32 hex digits. If automatic offline derivation fails, set `WXKIT_IMAGE_AES_KEY` and run `wxkit media key set --sample <V2_DAT>` to validate a local sample offline. Only a successful check replaces the account key. Use `wxkit media key status` to check verification and update time, or `wxkit media key clear` to remove the saved key. Select an account with `--wxid` when needed.

`media decrypt`, attachment decryption and `messages export --with-media` check `--aes-key`, the environment variable, the saved account key and offline candidates from local `kvcomm` records in that order. Automatic decoding verifies each file without saving the key. `media key derive` verifies a V2 sample before saving. Use `--sample <V2_DAT>` to choose one. Standalone decoding reads a saved key only for an explicit or uniquely identifiable account. Images are limited to 256 MiB each. Supply two hex digits via `--xor-key` for WebP, BMP or TIFF XOR tails and single-byte GIF XOR tails.

```sh
wxkit media decrypt --in ./images --out ./decoded --json
wxkit media key derive --json
wxkit sns list --with-comments --limit 10 --json
wxkit sns search "travel" --since 2026-01-01 --tz +08:00 --json
wxkit sns notifications --kind comment --json
wxkit sns export --format jsonl --out ./export/moments.jsonl
wxkit sns media --feed-id "$FEED_ID" --out ./export/images --json
wxkit sns export --format html --media --out ./export/moments.html --json
```

`sns media` and `sns export --format html --media` or `--format md --media` contact the WeChat CDN and support LivePhoto video. `sns media` marks `live_video` and `skipped_external` per item. Gallery exports count skipped external links in `media_skipped_external`. Keep the sibling `_media` folder with the document. Check `media_failed` and the per-file results for expired links. Empty lists print cache coverage to stderr.

## Offline reports and incremental queries

```sh
wxkit messages export --chat 'Team A' --format html --with-media --out ./export/chat.html
wxkit messages export --chat 'Team A' --format jsonl --incremental --append --out ./export/chat.jsonl
wxkit watch --chat 'Team A' --once
wxkit voice export --chat 'Team A' --out ./export/voice
wxkit report --year 2026 --tz +08:00 --json
wxkit emoji extract --md5 0123456789abcdef0123456789abcdef --out-dir ./stickers --json
wxkit report --chat 'Team A' --since 2026-01-01 --top 15 --json
wxkit extras money --chat 'Team A' --json
wxkit extras files --top 20 --json
wxkit extras mini --limit 50 --json
wxkit relations awaiting --days 30 --json
wxkit relations bonds --recent-days 30 --baseline-days 90 --min-messages 3 --sort change-asc --json
wxkit index build
wxkit index status --json
wxkit messages revoked --limit 20 --json
wxkit serve --bind 127.0.0.1:8765
```

- A read-only cache can reuse a snapshot if its size, source and WAL stamps and any required database key pass verification. Stale snapshots require write access.
- WeChat SILK v3 needs `silk_v3_decoder` or a WAV-producing `--decoder-cmd 'program {input} {output}'`. Stock ffmpeg lacks SILK support.
- Reports highlight your direct replies. `self_reply_*`, `other_reply_*` and `direct_self_reply_*` give median, mean and sample count. `median_reply_minutes` and `avg_reply_minutes` still cover both directions within four hours in the same chat.
- Use either `--year` or a `--since` / `--until` range. The fixed offset `--tz` (current local offset by default, UTC on failure) sets both date boundaries and time buckets. `wxkit report` prints a terminal summary by default. Add `--json` for pure JSON with peak periods, send ratio, message types and rankings of bracketed emoji labels in text messages. The [Agent Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit) renders offline HTML reports for a year or a single chat.
- The offline report counts stickers you sent with a valid MD5. `sent_sticker_total` counts sends and `sent_sticker_unique` counts distinct stickers. `top_sent_stickers` contains only `md5` and `count`, sorted by descending count then ascending lowercase MD5. The limit is the smaller of `--top` and 10. Both totals remain available with `--top 0`.
- Replace the sample MD5 with a value from the ranking. Pass comma-separated values or repeat `--md5`. `emoji extract` keeps the first occurrence of each ID, checks the account's local cache and decodes supported XOR/V1/V2 files. It identifies GIF, PNG, WebP and JPEG by signature and saves `<md5>.<ext>` outside the WeChat data directory. The default `--max-bytes` is 5 MiB per file.
- Add `--download` to preserve animated originals. If a usable local original exists, no network request is made. Otherwise wxkit checks both regular and store sticker tables and message metadata for official WeChat image links. If the original is unavailable or too large, wxkit tries a local thumbnail first, then a remote one. Annual reports use `--download --max-bytes 3145728` (3 MiB per sticker) by default. Chat history stays on your device.
- Each item reports `ok` with `quality` set to `original` or `thumbnail`, `missing` if no source exists, or `failed` if decoding, size limits or download errors prevent extraction.
- Chat exports with `--with-media` save local images, videos and voice files separately. Check `degraded_media_count` for thumbnail fallbacks. HTML exports are full only. Incremental appends check `--since`, `--until`, file size and SHA-256. `messages export --no-overwrite` rejects existing targets. MCP always enables this protection.
- Transfers are grouped by transaction ID and reported in fen by the last observed state. Events without IDs may repeat. File totals cover known sizes. Unnamed mini programs appear under `unknown`.
- `relations awaiting` lists chats whose last eligible message came from another person, longest wait first. `relations bonds` compares counts and daily rates across two windows.
- `messages revoked` refreshes changed shards only if an index exists. Type 10000 requires recall XML or a standard notice. Only a completed fallback scan suggests `wxkit index build`. Use `--use-index` to create one or `index build --with-fts` to enable full-text indexing. Use `--no-index` for a direct scan, `index build --rebuild` to refresh all shards, and `index clear` to remove only this account's message index. Notices provide context without recovering the original message.
- `watch` establishes a baseline on first use. Treat stdout as at-least-once delivery. An interruption before checkpointing can replay events. Only `--webhook <URL>` sends event JSON by POST. After three failed attempts the watcher stops before acknowledging the event. Deduplicate replays on the receiver.
- `voice transcribe` uses a local decoder and speech recognition backend.
- `serve` defaults to loopback. If the port is busy or you want the system to pick a free port, pass `--bind 127.0.0.1:0`. Both `--allow-remote` and `--allow-cors` require `--token` or `WXKIT_HTTP_TOKEN`. Use `GET /api/v1` to discover routes.

## Version compatibility and risks

| Platform | WeChat version | Tested on device | Limitations and untested features |
| --- | --- | --- | --- |
| macOS | 4.1.9 (build 268599) | `sns`, `report`, `extras`, `relations`, `media decrypt`, offline V2 derivation and Moments image export | Some media downloads failed. All 11 MP4 files decoded fully. Two produced duplicate timestamp warnings with the default ffmpeg output. Voice transcription remains untested. |

On Windows, database key capture scans running WeChat processes and may launch a temporary instance if WeChat is closed. Run `wxkit keys status --json` to check local database keys offline. The [compatibility and risk tables](docs/compatibility-and-risk.md) cover platform testing, process access during key capture and reversible cleanup.

## Three promises

1. **Read-only queries**: querying and auditing never write into the WeChat data directory.
2. **Runs locally.** Queries, search, and export run offline. Explicit Moments media downloads, emoji downloads and article fetches request the selected links and media. `watch --webhook` sends message events. HTTP clients can read query results and MCP clients may forward them to a model service. Database keys stay on your machine (mode 0600 on Unix).
3. **Reversible cleanup**: Moving files to quarantine on the same volume does not free space. Use `clean restore` to put them back before `clean gc --force` permanently deletes them.

Full threat model: [SECURITY.md](SECURITY.md).

JSON output for `messages search`, `unread` and `new-messages` defaults to 256 KiB. If `truncated_by_bytes` is set, narrow the query or increase `--max-bytes`. Moments queries return `items` and `cache_status`. The `mp` alias supports full article exports by default. For cleanup, `--before` is exclusive and `--details-limit` defaults to 200. HD images without originals are protected.

## Agent setup (recommended MCP + Agent Skill)

Use MCP for quick, read-only local queries without a shell. Pair it with the [wxkit Agent Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit) for workflows that cover daily briefings, cross-group search and analysis, confirmation before disk cleanup, and offline reports. Add the following entry to your MCP client configuration.

MCP Registry name: `mcp-name: io.github.liusheng22/wxkit`

```json
{
  "mcpServers": {
    "wxkit": { "command": "wxkit", "args": ["mcp"] }
  }
}
```

Multiple accounts? Set `"args": ["mcp", "--wxid", "wxid_xxx"]`.

On startup the MCP server pre-builds plaintext snapshots of your message databases in the background, which can reduce query latency after warmup. Disable with `WXKIT_MCP_WARMUP=0`; tune per-call timeout with `WXKIT_MCP_TIMEOUT_SECS`.

The MCP server exposes 38 tools. Start with `status`. Every tool except `accounts` accepts `wxid` to override the default account. Match concurrent responses by ID and check warnings and pagination flags.

`accounts`, `clean_plan`, `contacts_announcements`, `contacts_detail`, `contacts_labels`, `contacts_list`, `contacts_members`, `contacts_search`, `extras_files`, `extras_mini`, `extras_money`, `favorites_list`, `favorites_search`, `index_status`, `messages_attachments`, `messages_context`, `messages_export`, `messages_list`, `messages_revoked`, `messages_search`, `mp_list`, `mp_search`, `new_messages`, `relations_awaiting`, `relations_bonds`, `sessions_list`, `sns_list`, `sns_notifications`, `sns_search`, `stats`, `stats_report`, `status`, `storage_chats`, `storage_diff`, `storage_files`, `storage_summary`, `unread`, `voice_status`.

The analysis and index tools include `stats_report`, `extras_money`, `extras_files`, `extras_mini`, `relations_awaiting`, `relations_bonds` and `index_status`. Corresponding HTTP GET paths are `/api/v1/report`, `/api/v1/extras/{money,files,mini}`, `/api/v1/relations/{awaiting,bonds}` and `/api/v1/index/status`. Reports return JSON only. Index management and cleanup execution are CLI-only.

See [Installation](#installation) for the CLI and Skill. For ready-to-copy prompts in Chinese, see [docs/prompts.md](docs/prompts.md).

## Glama MCP directory

wxkit is listed in the [Glama MCP directory](https://glama.ai/mcp/servers/liusheng22/wxkit). Before installing, you can browse the server's MCP tools and quality score there, or test it online with [MCP Inspector](https://glama.ai/mcp/inspector).

## Documentation

| Topic | Where |
| --- | --- |
| Documentation index | [docs/README.md](docs/README.md) |
| Scenario prompts for AI Agents (Chinese) | [docs/prompts.md](docs/prompts.md) |
| Full command reference | [liusheng22/skills · wxkit](https://github.com/liusheng22/skills/tree/main/skills/wxkit) |
| Changelog | [CHANGELOG.md](CHANGELOG.md) |
| Architecture, formats, glossary | [docs/architecture.md](docs/architecture.md) |
| Media resource mapping | [docs/media-mapping.md](docs/media-mapping.md) |
| Project blog | [Tutorials and technical articles](https://liusheng22.github.io/wxkit/) |
| Release process | [docs/release.md](docs/release.md) |
| Contributing | [CONTRIBUTING.md](CONTRIBUTING.md) |
| Security & privacy | [SECURITY.md](SECURITY.md) |

Most documentation is in Chinese.

## License

[MIT](LICENSE)
