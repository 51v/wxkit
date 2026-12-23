# wxkit command examples and output fields

[Documentation](../README.md) · [Project home](../../README.en.md) · [简体中文](commands.md)

Run `wxkit --help` for the commands in your installed version or `wxkit messages export --help` for an individual command. Replace example names, IDs and paths with your own. Save exports outside the WeChat data directory.

[Accounts and shards](#accounts-and-shards) · [Search and indexing](#search-and-indexing) · [Export and verification](#export-and-verification) · [Attachments and voice](#attachments-and-voice) · [Images and Moments](#images-and-moments) · [Official Account articles](#official-account-articles) · [Statistics and stickers](#statistics-and-stickers) · [Storage and cleanup](#storage-and-cleanup) · [MCP and HTTP](#mcp-and-http)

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
| **Quarantine** | Review a plan, move files and restore them before permanent deletion | `clean` |

Use `--json` for structured query results. See the [Skill command reference](https://github.com/liusheng22/skills/blob/main/skills/wxkit/references/cli-reference.md).

## Accounts and shards

WeChat can split chat history across several databases called shards. Start with `accounts`. If you see multiple accounts, add `--wxid <account-directory-name>` to subsequent commands.

```sh
wxkit accounts --json
wxkit status --json
wxkit keys status --json
wxkit messages status --deep --json
wxkit messages status --chat 'Team A' --json
```

- `accounts` shows message shard counts and the latest database or WAL modification time (Unix seconds) for selecting `--wxid`. HTTP clients can check shards with `GET /api/v1/messages/status?deep=true` and an optional `chat`.
- `wxkit status --json` returns `key_state` and `next_step`. Use `wxkit keys sync --from <file>` to import valid keys when none are available or all have expired.
- `ready` means the selected databases passed the first-page check. It does not guarantee complete chat history. If you see `no_databases`, check the account and scope.
- If any database is shorter than one page, `key_state` is `incomplete_header`. The count appears in `coverage.incomplete_header`. Only the remaining databases count toward `readable` and `missing_or_stale`.
- Decryption and indexing report `missing_key` for an absent key and `stale_key` for a salt or key verification mismatch. Capturing zero keys does not establish login status or client compatibility.
- A read-only cache can reuse a snapshot if its size, source and WAL stamps and any required database key pass verification. Stale snapshots require write access.
- `messages status` checks shard headers. Pass `--deep` or `--chat` for per-shard row counts and time ranges. Counts can overlap. The MCP tool is `messages_status`. Use `--type video-channel` for video channel cards.
- `messages status --deep` parses each message and reports body decoding problems in `decode_errors`. A short shard reports `incomplete_header` and blocks replacement of existing exports.
- Account status counts databases. Use the deep check's `readable/total` to assess chat shards. Partial message queries, reports and full exports include `shard_errors` with the shard, stage, reason and `retryable` flag. Retry `source_changed` with the same filters after a short wait. If all shards fail, run `messages status --deep --json`.

## Search and indexing

```sh
wxkit messages search 'meeting notes' --chat 'Team A' --chat 'Team B' --type file --limit 50 --json
wxkit messages search --chat 'Team A' --chat 'Team B' --type file --json
wxkit messages search 'I will' --chat 'Team A' --sender 'Alice' --since 2026-12-08 --until 2026-12-08 --tz +08:00 --json
wxkit messages context --chat 'Team A' --server-id 123456 --before 3 --after 3 --json
wxkit contacts detail 'contact name or WeChat ID' --json
wxkit messages list --chat 'Team A' --type video-channel --json
wxkit index build
wxkit index status --json
wxkit messages revoked --limit 20 --json
```

Repeat `--chat`, `--sender`, and `--type` to include multiple values. Use `--sender @me` to find your own messages. The keyword is optional when filtering by sender or type. `--tz` applies a fixed offset to dates and times without an explicit offset. Use `--expand-forwarded` for all forwarded items and `--source-shard` in context for duplicate local IDs. Keyword search uses an existing FTS5 index with exact verification. Use `--content-only` to exclude XML attributes and link addresses, or `--no-index` to scan directly. Continue with `next_cursor` and the same filters. `skipped_shards` reports gaps in the query.

- `messages revoked` refreshes changed shards only if an index exists. Type 10000 requires recall XML or a standard notice. Only a completed fallback scan suggests `wxkit index build`. Use `--use-index` to create one or `index build --with-fts` to enable full-text indexing. Use `--no-index` for a direct scan, `index build --rebuild` to refresh all shards, and `index clear` to remove only this account's message index. Notices provide context without recovering the original message.

JSON output for `messages search`, `unread` and `new-messages` defaults to 256 KiB. If `truncated_by_bytes` is set, narrow the query or increase `--max-bytes`.

## Export and verification

Choose one example below. Check `wxkit messages export --help` for `--resume` and `--retry-media` in your version. Add `--json` for an export receipt with message counts and media status.

```sh
wxkit messages export --chat 'Team A' --format txt --out chat.txt --json
wxkit messages export --chat 'Team A' --format html --with-media --out ./export/chat.html
wxkit messages export --chat 'Team A' --format jsonl --incremental --append --out ./export/chat.jsonl
wxkit messages export --chat 'Team A' --format jsonl --incremental --append --resume --with-media --out ./export/history.jsonl --json
```

### Check the receipt

- `messages_complete=true` means the current export skipped no shards and hit no truncation. Check `truncated` and `skipped_shards` separately. For body decoding errors, `decode_error_count` counts affected messages written this run and `decode_error_total` covers the entire file. The total is `null` when a legacy checkpoint lacks the historical count.
- JSONL exports with `--with-media` include per-message `media.status` and, on success, a `relative_path` relative to the output directory.
- Check the entire output file against `file_sha256` in the receipt. Verify media separately. The first incremental export creates a file and checkpoint even for an empty result. Appends check the time range, file size and SHA-256. New checkpoints also check `--raw` and `--with-media`.
- Chat exports with `--with-media` save local images, videos and voice files separately. Check `degraded_media_count` for thumbnail fallbacks. HTML exports are full only. `messages export --no-overwrite` rejects existing targets. MCP always enables this protection.

### Incremental exports, recovery and media retries

- By default incremental exports replace the destination at the end. Use `--progress` for progress on stderr. With `--incremental --append --resume`, the first batch replaces the file atomically. Subsequent batches append up to 8,192 rows and save a checkpoint. After interruption, repeat the command with the same account and time zone to recover or clean up the recorded temporary file. Do not edit the output during export.
- Incremental exports check message IDs across the selected time range to catch late arrivals with lower local IDs. Existing JSONL files can supply IDs for legacy checkpoints. Start a new file or reset legacy Markdown and TXT checkpoints. Appending preserves previously exported content. Later edits and deletions in the source do not update earlier entries.
- For incremental JSONL started with `--with-media`, add `--retry-media` on append to retry failed local media lookups. Check `media_retried`, `media_recovered` and `media_still_missing` for old rows and `media_missing` for new rows.

## Attachments and voice

```sh
wxkit messages attachments --chat 'Team A' --server-id 123456 --json
wxkit messages attachments --chat 'Team A' --server-id 123456 --file 'msg/file/2026-12/budget.pdf' --out './export/budget.pdf' --json
wxkit clean export-files --chat 'Team A' --out './export' --preview --json
wxkit voice export --chat 'Team A' --out ./export/voice
```

Context and attachment lookups also accept `--local-id`. Review any `candidate` identified by filename and size. Supply the reported `relative_path` as `--file` to copy a selected attachment to a new output file. A bulk `--preview` reports attribution and planned copies before exporting. Chat-filtered bulk copies require ownership in the file path.

Add `--decrypt` to `messages attachments --file … --out …` to decode the selected image. Standalone decoding needs no database key. V2 accepts 16 ASCII bytes or 32 hex digits. If automatic offline derivation fails, set `WXKIT_IMAGE_AES_KEY` and run `wxkit media key set --sample <V2_DAT>` to validate a local sample offline. Only a successful check replaces the account key. Use `wxkit media key status` to check verification and update time, or `wxkit media key clear` to remove the saved key. Select an account with `--wxid` when needed.

- WeChat SILK v3 needs `silk_v3_decoder` or a WAV-producing `--decoder-cmd 'program {input} {output}'`. Stock ffmpeg lacks SILK support.
- `voice transcribe` uses a local decoder and speech recognition backend.

Chat exports prefer original images, then HD versions and thumbnails. Check `failed` and `skipped` after batch voice exports.

## Images and Moments

`media decrypt`, attachment decryption and `messages export --with-media` check `--aes-key`, the environment variable, the saved account key and offline candidates from local `kvcomm` records in that order. Automatic decoding verifies each file without saving the key. `media key derive` verifies a V2 sample before saving. Use `--sample <V2_DAT>` to choose one. Standalone decoding reads a saved key only for an explicit or uniquely identifiable account. Images are limited to 256 MiB each. Supply two hex digits via `--xor-key` for WebP, BMP or TIFF XOR tails and single-byte GIF XOR tails.

```sh
wxkit media decrypt --in ./images --out ./decoded --json
wxkit media key derive --json
wxkit sns list --with-comments --limit 10 --json
wxkit sns search "travel" --since 2026-01-01 --tz +08:00 --json
wxkit sns notifications --kind comment --json
wxkit sns export --format jsonl --out ./export/moments.jsonl
# Replace 123456 with a feed_id returned by sns list
wxkit sns media --feed-id 123456 --out ./export/images --json
wxkit sns export --format html --media --out ./export/moments.html --json
```

`sns media` and `sns export --format html --media` or `--format md --media` contact the WeChat CDN and support LivePhoto video. `sns media` marks `live_video` and `skipped_external` per item. Gallery exports count skipped external links in `media_skipped_external`. Keep the sibling `_media` folder with the document. Check `media_failed` and the per-file results for expired links. Empty lists print cache coverage to stderr.

Read posts from `items` and check `cache_status` for desktop cache coverage.

## Official Account articles

`mp` is an alias for `articles`. Exports include all matching records by default.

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

## Statistics and stickers

```sh
wxkit report --year 2026 --tz +08:00 --json
wxkit emoji extract --md5 0123456789abcdef0123456789abcdef --out-dir ./stickers --json
wxkit report --chat 'Team A' --since 2026-01-01 --top 15 --json
wxkit extras money --chat 'Team A' --json
wxkit extras files --top 20 --json
wxkit extras mini --limit 50 --json
wxkit relations awaiting --days 30 --json
wxkit relations bonds --recent-days 30 --baseline-days 90 --min-messages 3 --sort change-asc --json
```

- Reports highlight your direct replies. `self_reply_*`, `other_reply_*` and `direct_self_reply_*` give median, mean and sample count. `median_reply_minutes` and `avg_reply_minutes` still cover both directions within four hours in the same chat.
- Use either `--year` or a `--since` / `--until` range. The fixed offset `--tz` (current local offset by default, UTC on failure) sets both date boundaries and time buckets. `wxkit report` prints a terminal summary by default. Add `--json` for pure JSON with peak periods, send ratio, message types and rankings of bracketed emoji labels in text messages. The [Agent Skill](https://github.com/liusheng22/skills/tree/main/skills/wxkit) renders offline HTML reports for a year or a single chat.
- Transfers are grouped by transaction ID and reported in fen by the last observed state. Events without IDs may repeat. File totals cover known sizes. Unnamed mini programs appear under `unknown`.
- `relations awaiting` lists chats whose last eligible message came from another person, longest wait first. `relations bonds` compares counts and daily rates across two windows.

### Extract stickers

- The offline report counts stickers you sent with a valid MD5. `sent_sticker_total` counts sends and `sent_sticker_unique` counts distinct stickers. `top_sent_stickers` contains only `md5` and `count`, sorted by descending count then ascending lowercase MD5. The limit is the smaller of `--top` and 10. Both totals remain available with `--top 0`.
- Replace the sample MD5 with a value from the ranking. Pass comma-separated values or repeat `--md5`. `emoji extract` keeps the first occurrence of each ID, checks the account's local cache and decodes supported XOR/V1/V2 files. It identifies GIF, PNG, WebP and JPEG by signature and saves `<md5>.<ext>` outside the WeChat data directory. The default `--max-bytes` is 5 MiB per file.
- Add `--download` to preserve animated originals. If a usable local original exists, no network request is made. Otherwise wxkit checks both regular and store sticker tables and message metadata for official WeChat image links. If the original is unavailable or too large, wxkit tries a local thumbnail first, then a remote one. Annual reports use `--download --max-bytes 3145728` (3 MiB per sticker) by default. Chat history stays on your device.
- Each item reports `ok` with `quality` set to `original` or `thumbnail`, `missing` if no source exists, or `failed` if decoding, size limits or download errors prevent extraction.

## Storage and cleanup

```sh
wxkit storage summary --json
wxkit storage chats --top 20 --json
wxkit clean plan --json
```

`clean plan` previews the selection. `--before` is exclusive and `--details-limit` defaults to 200. HD images without originals are protected. Read the [cleanup safeguards](../../SECURITY.md#清理的可回滚保证) before moving files.

## MCP and HTTP

Configure `wxkit mcp` using the [installation instructions](../../README.en.md#installation-and-agent-setup).

Multiple accounts? Set `"args": ["mcp", "--wxid", "wxid_xxx"]`.

To speed up the first query, the MCP server creates local plaintext copies of session, message and contact databases at startup. Disable with `WXKIT_MCP_WARMUP=0`. Tune per-call timeout with `WXKIT_MCP_TIMEOUT_SECS`.

This source tree provides 39 tools. Check `tools/list` for your installed version. Use `accounts` to select an account, then `status` to check its databases. Every tool except `accounts` accepts `wxid` to override the default account. Match concurrent responses by ID and check warnings and pagination flags.

| Task | MCP tools |
| --- | --- |
| Accounts, chats and unread messages | `accounts`, `status`, `sessions_list`, `unread`, `new_messages` |
| Messages and database checks | `messages_status`, `messages_list`, `messages_search`, `messages_context`, `messages_revoked`, `messages_export`, `messages_attachments` |
| Moments | `sns_list`, `sns_search`, `sns_notifications` |
| Contacts and groups | `contacts_list`, `contacts_search`, `contacts_detail`, `contacts_members`, `contacts_announcements`, `contacts_labels` |
| Favorites, Official Accounts and voice | `favorites_list`, `favorites_search`, `mp_list`, `mp_search`, `voice_status` |
| Statistics and reports | `stats`, `stats_report` |
| Payments, files and mini programs | `extras_money`, `extras_files`, `extras_mini` |
| Last sender and interaction counts | `relations_awaiting`, `relations_bonds` |
| Index and storage | `index_status`, `storage_summary`, `storage_chats`, `storage_files`, `storage_diff` |
| Cleanup preview | `clean_plan` |

The analysis and index tools include `stats_report`, `extras_money`, `extras_files`, `extras_mini`, `relations_awaiting`, `relations_bonds` and `index_status`. Corresponding HTTP GET paths are `/api/v1/report`, `/api/v1/extras/{money,files,mini}`, `/api/v1/relations/{awaiting,bonds}` and `/api/v1/index/status`. Reports return JSON only. Index management and cleanup execution are CLI-only.

wxkit is listed in the [Glama MCP directory](https://glama.ai/mcp/servers/liusheng22/wxkit). Before installing, you can browse the server's MCP tools and quality score there, or test it online with [MCP Inspector](https://glama.ai/mcp/inspector).

### Watch messages and serve HTTP

```sh
wxkit watch --chat 'Team A' --once
wxkit serve --bind 127.0.0.1:8765
```

- `watch` establishes a baseline on first use. Treat stdout as at-least-once delivery. An interruption before checkpointing can replay events. Only `--webhook <URL>` sends event JSON by POST. After three failed attempts the watcher stops before acknowledging the event. Deduplicate replays on the receiver.
- `serve` defaults to loopback. If the port is busy or you want the system to pick a free port, pass `--bind 127.0.0.1:0`. Both `--allow-remote` and `--allow-cors` require `--token` or `WXKIT_HTTP_TOKEN`. Use `GET /api/v1` to discover routes.
