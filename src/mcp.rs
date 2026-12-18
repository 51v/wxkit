//! MCP 服务器：通过 stdio JSON-RPC 暴露 wxkit 命令，供 Claude/Cursor/OpenCode 调用。
//!
//! 协议：Model Context Protocol stdio 传输（换行分隔的 JSON-RPC 2.0）。
//! 每个工具调用都以子进程方式运行本二进制的对应命令（统一 --json 输出），
//! 与 CLI 共享同一套实现；清理类工具只暴露只读预览，不接受 --execute。

use anyhow::{Context as _, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Seek, Write};
use std::path::PathBuf;
use std::process::Command as Process;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};

const PROTOCOL_VERSION: &str = "2024-11-05";
const DEFAULT_TIMEOUT_SECS: u64 = 900;

pub fn run(extra_globals: &[String]) -> Result<()> {
    spawn_warmup(extra_globals);
    let stdin = std::io::stdin();
    let pending = Mutex::new(std::collections::HashMap::<Value, Arc<AtomicBool>>::new());
    let (tx, rx) = mpsc::sync_channel::<(Value, Value, Arc<AtomicBool>)>(32);
    let rx = Mutex::new(rx);
    std::thread::scope(|scope| -> Result<()> {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let job = rx.lock().unwrap().recv();
                let Ok((id, params, cancel)) = job else { break };
                let reply = dispatch(&id, "tools/call", &params, extra_globals, &cancel);
                pending.lock().unwrap().remove(&id);
                if !cancel.load(Ordering::Acquire) && write_message(reply).is_err() {
                    break;
                }
            });
        }
        for line in stdin.lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let message: Value = match serde_json::from_str(&line) {
                Ok(value) => value,
                Err(_) => {
                    write_message(error_response(&Value::Null, -32700, "Parse error"))?;
                    continue;
                }
            };
            let Some(id) = message.get("id") else {
                if message["method"] == "notifications/cancelled" {
                    if let Some(flag) = pending.lock().unwrap().get(&message["params"]["requestId"])
                    {
                        flag.store(true, Ordering::Release);
                    }
                }
                continue;
            };
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            let params = message.get("params").cloned().unwrap_or(json!({}));
            if method == "tools/call" {
                let flag = Arc::new(AtomicBool::new(false));
                let mut map = pending.lock().unwrap();
                if map.contains_key(id) {
                    drop(map);
                    write_message(error_response(id, -32600, "请求 ID 重复"))?;
                } else if tx.try_send((id.clone(), params, flag.clone())).is_err() {
                    drop(map);
                    write_message(error_response(id, -32000, "队列已满，请稍后重试"))?;
                } else {
                    map.insert(id.clone(), flag);
                }
            } else {
                write_message(dispatch(
                    id,
                    method,
                    &params,
                    extra_globals,
                    &AtomicBool::new(false),
                ))?;
            }
        }
        drop(tx);
        Ok(())
    })
}

fn write_message(message: Value) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{message}")?;
    stdout.flush()?;
    Ok(())
}

/// 后台预热：把账号下 session/message/contact 库的明文快照提前建好。
/// snapshot() 对已有缓存是毫秒级返回，所以与前台查询的锁竞争可以忽略。
/// 只写 stderr 日志（stdout 是 MCP 通道），任何失败都不影响服务器。
fn spawn_warmup(extra_globals: &[String]) {
    if std::env::var("WXKIT_MCP_WARMUP").is_ok_and(|v| v == "0") {
        return;
    }
    let args = extra_globals.to_vec();
    let spawned = std::thread::Builder::new()
        .name("wxkit-warmup".into())
        .spawn(move || match warm_cache(&args) {
            Ok(count) => eprintln!("wxkit mcp: warmup complete ({count} databases ready)"),
            Err(error) => eprintln!("wxkit mcp: warmup skipped: {error:#}"),
        });
    if let Err(error) = spawned {
        eprintln!("wxkit mcp: warmup thread unavailable: {error}");
    }
}

fn warm_cache(extra_globals: &[String]) -> Result<usize> {
    let mut dir: Option<PathBuf> = None;
    let mut wxid: Option<String> = None;
    let mut rest = extra_globals.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--wechat-data-dir" => dir = rest.next().map(PathBuf::from),
            "--wxid" => wxid = rest.next().cloned(),
            _ => {}
        }
    }
    let root = crate::core::paths::data_root(dir.as_deref())?;
    let mut accounts = crate::core::accounts::discover(&root)?;
    if let Some(wxid) = &wxid {
        accounts.retain(|a| &a.wxid == wxid);
    }
    let home = crate::core::paths::home()?;
    let (data, cache_dir) = crate::platform::storage(&home);
    let mut warmed = 0;
    for account in &accounts {
        let store = match crate::core::keystore::Store::load(&data, &account.wxid) {
            Ok(store) => store,
            Err(error) => {
                eprintln!(
                    "wxkit mcp: warmup {}: keys unavailable: {error:#}",
                    account.wxid
                );
                continue;
            }
        };
        let dbs = account.scan()?;
        for db in dbs
            .iter()
            .filter(|d| matches!(d.category, "session" | "message" | "contact"))
        {
            match crate::core::cache::snapshot(
                &root,
                &cache_dir,
                &account.wxid,
                db,
                store.keys.get(&db.rel_path),
            ) {
                Ok(_) => warmed += 1,
                Err(error) => {
                    eprintln!("wxkit mcp: warmup {}: {error:#}", db.rel_path);
                }
            }
        }
    }
    Ok(warmed)
}

fn initialize() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "instructions": concat!(
            "wxkit 是为 AI Agent 打造的微信工具箱，提供 39 个本地工具。未指定账号时先用 accounts 列出账号，多账号请用户选择并传 wxid。用 status 检查数据库和密钥状态。",
            "key_state 只反映数据库首页检查结果。no_databases 表示范围内没有数据库。incomplete_header 表示有数据库不足一页，单独计数。缺少密钥时，不要据此推断微信未登录、版本不兼容或建议降级。",
            "日期默认使用本机时区，可传 tz（CLI 用 --tz）。检查 has_more、truncated、truncated_by_bytes、skipped_shards、shard_errors 和 warnings。用 messages_status 检查哪些消息库可读。朋友圈仅限本机缓存。",
            "经授权用 CLI 运行 wxkit sns media、wxkit sns export --media、wxkit articles fetch、wxkit media decrypt 或 wxkit clean run --execute。",
            "如需配套 Skill，可运行 npx skills add liusheng22/skills --skill wxkit -g"
        ),
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "wxkit",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn dispatch(
    id: &Value,
    method: &str,
    params: &Value,
    globals: &[String],
    cancel: &AtomicBool,
) -> Value {
    let result = match method {
        "initialize" => initialize(),
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let argv = match tool_args(params, globals) {
                Ok(args) => args,
                Err(e) => return error_response(id, -32602, &format!("{e:#}")),
            };
            match call_tool(&argv, cancel) {
                Ok(result) => result,
                Err(e) => return error_response(id, -32603, &format!("{e:#}")),
            }
        }
        _ => return error_response(id, -32601, "Method not found"),
    };
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

fn tool_args(params: &Value, extra_globals: &[String]) -> Result<Vec<String>> {
    use clap::Parser;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .context("缺少工具名")?;
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
    let argv = build_argv(name, &arguments, extra_globals)?;
    crate::cli::Cli::try_parse_from(
        std::iter::once("wxkit").chain(argv.iter().map(String::as_str)),
    )?;
    Ok(argv)
}

fn call_tool(argv: &[String], cancel: &AtomicBool) -> Result<Value> {
    anyhow::ensure!(!cancel.load(Ordering::Acquire), "已取消");
    let started = Instant::now();
    // 输出写入临时文件而不是管道：大体积 JSON 会占满管道缓冲区，
    // 导致子进程永远阻塞在 write 上，父进程只能等到超时。
    let mut out_file = tempfile::tempfile().context("无法创建临时文件")?;
    let mut err_file = tempfile::tempfile().context("无法创建临时文件")?;
    let mut child = Process::new(std::env::current_exe()?)
        .args(argv)
        .stdin(std::process::Stdio::null())
        .stdout(out_file.try_clone().context("无法复制临时文件句柄")?)
        .stderr(err_file.try_clone().context("无法复制临时文件句柄")?)
        .spawn()
        .context("无法启动 wxkit 子进程")?;
    let timeout = Duration::from_secs(
        std::env::var("WXKIT_MCP_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_TIMEOUT_SECS),
    );
    let mut timed_out = false;
    let mut status: Option<std::process::ExitStatus> = None;
    loop {
        match child.try_wait()? {
            Some(s) => {
                status = Some(s);
                break;
            }
            None if cancel.load(Ordering::Acquire) => {
                let _ = child.kill();
                child.wait()?;
                anyhow::bail!("已取消")
            }
            None if started.elapsed() > timeout => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let mut stdout = String::new();
    let mut stderr = String::new();
    out_file.seek(std::io::SeekFrom::Start(0))?;
    out_file.read_to_string(&mut stdout)?;
    err_file.seek(std::io::SeekFrom::Start(0))?;
    err_file.read_to_string(&mut stderr)?;
    if timed_out {
        return Ok(text_result(
            format!("命令超时（超过 {} 秒未完成）。", timeout.as_secs()),
            true,
        ));
    }
    if !status.unwrap_or_default().success() {
        let detail = if stderr.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            stderr.trim().to_string()
        };
        return Ok(text_result(detail, true));
    }
    let mut text = stdout.trim().to_string();
    if text.is_empty() {
        text = "(no output)".to_string();
    }
    Ok(success_result(text, &stderr))
}

fn success_result(text: String, stderr: &str) -> Value {
    let lines: Vec<_> = stderr
        .lines()
        .map(|s| {
            s.chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .filter(|s| !s.is_empty())
        .collect();
    if lines.is_empty() {
        return text_result(text, false);
    }
    if let Ok(Value::Object(mut obj)) = serde_json::from_str(&text) {
        if let Some(warnings) = obj
            .entry("warnings")
            .or_insert_with(|| json!([]))
            .as_array_mut()
        {
            warnings.extend(lines.into_iter().map(Value::String));
            return text_result(Value::Object(obj).to_string(), false);
        }
    }
    json!({"content":[{"type":"text","text":text},{"type":"text","text":lines.join("\n")}],"isError":false})
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

/// 简单校验：必填字段存在；未在 schema 中声明的字段报错。
fn validate_arguments(schema: &Value, arguments: &Value) -> std::result::Result<(), String> {
    let Some(object) = arguments.as_object() else {
        return Err("参数必须是对象".to_string());
    };
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for field in required {
            if !object.contains_key(field.as_str().unwrap_or_default()) {
                return Err(format!("缺少必填参数：{field}"));
            }
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (key, value) in object {
            let Some(spec) = properties.get(key) else {
                return Err(format!("未知参数：{key}"));
            };
            let valid = match spec["type"].as_str() {
                Some("string") => value.as_str().is_some_and(|v| !v.contains('\0')),
                Some("integer") => value.as_u64().is_some_and(|v| {
                    usize::try_from(v).is_ok()
                        && v >= spec["minimum"].as_u64().unwrap_or(0)
                        && v <= spec["maximum"].as_u64().unwrap_or(u64::MAX)
                }),
                Some("boolean") => value.is_boolean(),
                Some("array") => value.as_array().is_some_and(|items| {
                    items.len() as u64 >= spec["minItems"].as_u64().unwrap_or(0)
                        && items.iter().all(|v| {
                            v.as_str().is_some_and(|s| !s.contains('\0'))
                                && spec["items"]["enum"]
                                    .as_array()
                                    .is_none_or(|a| a.contains(v))
                        })
                }),
                _ => true,
            };
            if !valid
                || spec["enum"]
                    .as_array()
                    .is_some_and(|allowed| !allowed.contains(value))
            {
                return Err(format!("参数类型或取值无效：{key}"));
            }
        }
    }
    let matches = |group: &Value| {
        group["required"].as_array().is_some_and(|keys| {
            keys.iter()
                .all(|k| object.contains_key(k.as_str().unwrap_or_default()))
        })
    };
    if let Some(groups) = schema["oneOf"].as_array() {
        if groups.iter().filter(|g| matches(g)).count() != 1 {
            return Err("server_id 与 local_id 必须二选一".into());
        }
    }
    if schema["anyOf"]
        .as_array()
        .is_some_and(|a| !a.iter().any(matches))
    {
        return Err("省略 keyword 时需提供 types 或 senders".into());
    }
    if let Some(groups) = schema["not"]["anyOf"].as_array() {
        if let Some(group) = groups.iter().find(|g| matches(g)) {
            return Err(format!("参数互斥：{}", group["required"]));
        }
    }
    Ok(())
}

// 只翻译工具清单明确允许的字段，所有选项先于位置参数。
fn build_argv(tool: &str, args: &Value, globals: &[String]) -> Result<Vec<String>> {
    let spec = tools()
        .into_iter()
        .find(|s| s["name"] == tool)
        .context("未知工具")?;
    validate_arguments(&spec["inputSchema"], args).map_err(anyhow::Error::msg)?;
    let mut argv = globals.to_vec();
    if tool == "accounts" || args["wxid"].is_string() {
        if let Some(i) = argv.iter().position(|v| v == "--wxid") {
            argv.drain(i..i + 2);
        }
    }
    if let Some(account) = args["wxid"].as_str() {
        anyhow::ensure!(
            !account.trim().is_empty() && !account.starts_with('-'),
            "无效账号"
        );
        argv.extend(["--wxid".into(), account.to_owned()]);
    }
    match tool {
        "contacts_announcements" => argv.extend(["contacts".into(), "announcement".into()]),
        "stats_report" => argv.push("report".into()),
        "new_messages" => argv.push("new-messages".into()),
        _ => argv.extend(tool.split('_').map(str::to_owned)),
    }
    if tool == "messages_export" {
        argv.push("--no-overwrite".into());
        if args.get("format").is_none() {
            argv.push("--format=md".into());
        }
    }
    let mut positional = None;
    for (key, value) in args.as_object().context("参数必须是对象")? {
        let flag = match key.as_str() {
            "wxid" => continue,
            "keyword" if tool == "mp_list" => "keyword".into(),
            "keyword" | "query" => {
                positional = value.as_str();
                continue;
            }
            "kinds" if matches!(tool, "clean_plan" | "storage_files") => "kind".into(),
            "types" | "kinds" => "type".into(),
            "chats" => "chat".into(),
            "senders" => "sender".into(),
            "exts" => "ext".into(),
            "chat_kinds" => "chat-kind".into(),
            _ => key.replace('_', "-"),
        };
        match value {
            Value::Bool(true) => argv.push(format!("--{flag}")),
            Value::Array(items) => {
                for item in items {
                    argv.push(format!("--{flag}={}", item.as_str().unwrap()));
                }
            }
            Value::String(s) => argv.push(format!("--{flag}={s}")),
            Value::Number(n) if flag == "year" => {
                argv.push(format!("--year={:04}", n.as_u64().unwrap()))
            }
            Value::Number(n) => argv.push(format!("--{flag}={n}")),
            _ => {}
        }
    }
    argv.push("--json".into());
    if let Some(value) = positional {
        argv.extend(["--".into(), value.to_owned()]);
    }
    Ok(argv)
}

fn string_schema(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn integer_schema(description: &str) -> Value {
    json!({ "type": "integer","minimum":0, "description": description })
}

fn boolean_schema(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

fn array_schema(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

fn bounded(description: &str, min: u64, max: u64) -> Value {
    json!({"type":"integer","minimum":min,"maximum":max,"description":description})
}

fn variants<T: clap::ValueEnum>() -> Value {
    let names: Vec<_> = T::value_variants()
        .iter()
        .filter_map(T::to_possible_value)
        .flat_map(|v| {
            v.get_name_and_aliases()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    json!({"type":"string","enum":names})
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut item = json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,"additionalProperties":false,
        },
    });
    let input = &mut item["inputSchema"];
    if name != "accounts" {
        input["properties"]["wxid"] = string_schema("指定账号，覆盖启动参数");
    }
    if matches!(name, "messages_search" | "new_messages" | "unread") {
        input["properties"]["max_bytes"] = integer_schema("JSON 字节预算，默认 262144");
    }
    match name {
        "messages_context" | "messages_attachments" => {
            input["oneOf"] = json!([{"required":["server_id"]},{"required":["local_id"]}])
        }
        "messages_search" => {
            input["anyOf"] = json!([{"required":["keyword"]},{"required":["types"]},{"required":["kinds"]},{"required":["senders"]}]);
            input["not"] = json!({"anyOf":[{"required":["cursor","offset"]}]});
            input["properties"]["senders"]["minItems"] = json!(1);
        }
        "stats_report" => {
            input["not"] =
                json!({"anyOf":[{"required":["year","since"]},{"required":["year","until"]}]})
        }
        _ => {}
    }
    if name == "clean_plan" {
        input["properties"]["tz"] = string_schema("日期时区偏移");
        input["properties"]["kinds"]["items"] = variants::<crate::domain::storage::Group>();
    }
    if matches!(name, "messages_list" | "messages_search") {
        let types = json!({"type":"array","minItems":1,"items":variants::<crate::domain::message::Kind>(),"description":"消息类型，可多个"});
        input["properties"]["types"] = types.clone();
        input["properties"]["kinds"] = types;
    }
    if matches!(
        name,
        "messages_list"
            | "messages_search"
            | "messages_context"
            | "messages_export"
            | "new_messages"
            | "unread"
    ) {
        input["properties"]["raw"] = boolean_schema("附带原始消息内容");
    }
    item
}

/// 工具清单：[{name, description, inputSchema}]
pub fn tools() -> Vec<Value> {
    let extras = json!({"chats":array_schema("限定会话，可多个"),"since":string_schema("起始时间"),
        "until":string_schema("结束时间"),"tz":string_schema("固定时区偏移"),"top":integer_schema("排行条数，默认 20"),"limit":integer_schema("明细条数，默认 50")});
    let relation = |name, desc, mut props: Value| {
        props["as_of"] = string_schema("分析截止时间，默认当前");
        props["tz"] = string_schema("固定时区偏移");
        props["limit"] = integer_schema("返回条数");
        tool(name, desc, props, &[])
    };
    let mut feeds = json!({
        "user": string_schema("微信 ID 或联系人名称"),
        "since": string_schema("起始时间"),
        "until": string_schema("结束时间"),
        "tz": string_schema("时区偏移"),
        "limit": integer_schema("返回条数，默认 30"),
        "offset": integer_schema("跳过条数"),
        "with_comments": boolean_schema("附带可关联的本地互动通知"),
        "raw": boolean_schema("包含脱敏 XML"),
    });
    let sns_guide = "桌面微信仅缓存本机浏览过的朋友圈。下载并用 ISAAC-64 解密真实图片和 MP4，请在 CLI 运行 wxkit sns media --feed-id <feed_id> --out <目录>。导出离线画廊请运行 wxkit sns export --format html --media --out <文件.html>。两者均会访问微信 CDN。";
    let list = tool(
        "sns_list",
        &format!("按时间倒序列出本地朋友圈动态。{sns_guide}"),
        feeds.clone(),
        &[],
    );
    feeds["keyword"] = string_schema("搜索正文、链接和媒体说明的关键词");
    let mut favorites = json!({"kind":{"type":"string","enum":["all","text","image","voice","video","link","article","file","location","other","playlist","video_channel"]},"since":string_schema("起始时间"),"until":string_schema("截止时间"),"tz":string_schema("时区偏移"),"limit":integer_schema("条数"),"offset":integer_schema("跳过条数"),"raw":boolean_schema("原始内容")});
    let fav_list = tool("favorites_list", "列出收藏", favorites.clone(), &[]);
    favorites["keyword"] = string_schema("关键词");
    vec![
        list,
        tool("status","诊断数据库、密钥状态与覆盖率",json!({"scope":variants::<crate::core::accounts::Scope>(),"db":string_schema("库相对路径")}),&[]),
        tool("contacts_members","分页列出群成员",json!({"chat":string_schema("群聊"),"limit":integer_schema("条数，默认 100"),"offset":integer_schema("跳过条数")}),&["chat"]),
        tool("contacts_announcements","列出群公告",json!({"chat":string_schema("群聊"),"limit":integer_schema("条数")}),&[]),
        tool("contacts_labels","列出联系人标签",json!({}),&[]),
        tool("messages_attachments","只读定位本地附件",json!({"chat":string_schema("会话"),"server_id":string_schema("服务器 ID"),"local_id":string_schema("本地 ID")}),&["chat"]),
        fav_list,tool("favorites_search","搜索收藏",favorites,&["keyword"]),
        tool("mp_list","查询本地公众号推送",json!({"account":string_schema("公众号"),"keyword":string_schema("关键词"),"since":string_schema("起始时间"),"until":string_schema("截止时间"),"tz":string_schema("时区偏移"),"limit":bounded("条数",1,10000),"offset":integer_schema("跳过条数")}),&[]),
        tool("mp_search","搜索本地归档的公众号正文",json!({"keyword":string_schema("关键词"),"limit":bounded("条数",1,10000)}),&["keyword"]),
        tool("voice_status","本地语音统计与解码器可用性",json!({}),&[]),
        tool("storage_files","查询本地文件占用",json!({"kinds":{"type":"array","items":variants::<crate::domain::storage::Group>()},"chat":string_schema("会话"),"since":string_schema("起始时间"),"until":string_schema("截止时间"),"tz":string_schema("时区偏移"),"min_size":string_schema("最小大小"),"max_size":string_schema("最大大小"),"exts":array_schema("扩展名"),"limit":integer_schema("条数")}),&[]),
        tool("storage_diff","比较存储快照",json!({"from":string_schema("起始快照"),"to":string_schema("结束快照"),"top":integer_schema("排行条数")}),&[]),
        tool(
            "stats_report",
            "统计全局或单会话的活跃时段、回复时长与文本表情出现次数，仅返回 JSON",
            json!({
                "chat":string_schema("会话"),"year":bounded("年份，与 since、until 互斥",1,9999),
                "since":string_schema("起始时间"),"until":string_schema("结束时间"),"tz":string_schema("固定时区偏移"),
                "top":integer_schema("排行条数，默认 15")
            }),
            &[],
        ),
        tool(
            "extras_money",
            "汇总转账和红包，未知金额单列",
            extras.clone(),
            &[],
        ),
        tool(
            "extras_files",
            "汇总文件大小、类型和聊天记录卡片",
            extras.clone(),
            &[],
        ),
        tool("extras_mini", "汇总小程序分享", extras, &[]),
        relation(
            "relations_awaiting",
            "查找可能等待回复的会话",
            json!({"days":bounded("回看天数，默认 30",1,u32::MAX.into()),"include_groups":boolean_schema("包含群聊"),"notification_layout":variants::<crate::domain::session::NotificationLayout>(),"include_muted":boolean_schema("包含免打扰")}),
        ),
        relation(
            "relations_bonds",
            "比较近期与基线日均互动",
            json!({"recent_days":bounded("近期天数，默认 30",1,u32::MAX.into()),"min_messages":bounded("两窗口合计最低消息数，默认 3",0,u32::MAX.into()),"baseline_days":bounded("基线天数，默认 90",1,u32::MAX.into()),"include_groups":boolean_schema("包含群聊"),"sort":{"type":"string","enum":["change-asc","change-desc","active","last-time"]}}),
        ),
        tool("index_status", "查看本地消息索引状态", json!({}), &[]),
        tool(
            "sns_search",
            &format!("搜索本地朋友圈正文、链接和媒体说明。{sns_guide}"),
            feeds,
            &["keyword"],
        ),
        tool(
            "sns_notifications",
            "查询本地朋友圈点赞、评论等通知",
            json!({
                "raw":boolean_schema("附带脱敏通知正文"),"kind":{"type":"string","enum":["all","like","comment"]},
                "since": string_schema("起始时间"),
                "until": string_schema("结束时间"),
                "tz": string_schema("时区偏移"),
                "limit": integer_schema("返回条数，默认 50"),
                "offset": integer_schema("跳过条数"),
            }),
            &[],
        ),
        tool(
            "accounts",
            "列出本机所有微信账号及其数据库分类统计（只读）",
            json!({}),
            &[],
        ),
        tool(
            "sessions_list",
            "列出会话列表（按最近消息排序）",
            json!({
                "limit": integer_schema("返回条数，默认 20"),
                "offset": integer_schema("跳过条数"),
                "include_hidden": boolean_schema("包含隐藏会话"),
            }),
            &[],
        ),
        tool(
            "unread",
            "汇总未读会话及每个会话的最近消息",
            json!({
                "limit": integer_schema("会话条数，默认 20，最多 100"),
                "scope":variants::<crate::domain::session::UnreadScope>(),
                "notification_layout":variants::<crate::domain::session::NotificationLayout>(),
                "messages_per_chat": integer_schema("每个会话返回的消息条数，默认 5，最多 20"),
                "include_hidden": boolean_schema("包含隐藏会话"),
            }),
            &[],
        ),
        tool(
            "new_messages",
            "按时间查询跨会话的新消息",
            json!({
                "since": string_schema("起始时间（日期或 RFC 3339）"),
                "until":string_schema("截止时间"),"tz":string_schema("时区偏移"),"offset":integer_schema("跳过会话数"),"hours": integer_schema("最近多少小时，默认 24"),
                "messages_per_chat":integer_schema("每会话条数，默认 20，最多 100"),
                "limit_chats": integer_schema("最多统计多少个会话，默认 30，上限 100"),
                "include_hidden": boolean_schema("包含隐藏会话"),
            }),
            &[],
        ),
        tool("messages_status","诊断聊天消息分片。默认只查首页，指定 chat 或 deep 时返回各分片条数、时间范围、失败原因和 retryable。账号 status 的库总数包含其他类型的数据库。",
            json!({"chat":string_schema("会话名称或微信 ID"),"deep":boolean_schema("深查消息表")}), &[]),
        tool(
            "messages_list",
            "列出指定会话的聊天记录",
            json!({
                "chat": string_schema("会话 ID（wxid_xxx 或群 ID）"),
                "since": string_schema("起始时间（日期或 RFC 3339）"),
                "until": string_schema("结束时间"),
                "tz": string_schema("无偏移日期使用的时区偏移，默认本机当前偏移"),
                "limit": integer_schema("返回条数，默认 50，最多 500"),
                "offset": integer_schema("跳过条数"),
                "expand_forwarded":boolean_schema("展开合并转发"),"desc": boolean_schema("按时间倒序"),

            }),
            &["chat"],
        ),
        tool(
            "messages_search",
            "全文搜索聊天记录，省略 keyword 时需提供 types 或 senders",
            json!({
                "expand_forwarded":boolean_schema("展开合并转发"),"content_only":boolean_schema("仅搜索正文"),"no_index":boolean_schema("直接扫描"),"keyword": string_schema("关键词（指定 types 或 senders 时可省略）"),
                "chats": array_schema("限定会话，可多个"),
                "senders": array_schema("限定发言人（wxid 或名称，@me 表示当前账号）"),
                "since": string_schema("起始时间"),
                "until": string_schema("结束时间"),
                "tz": string_schema("时区偏移"),
                "limit": integer_schema("返回条数，默认 50，最多 500"),

                "cursor": string_schema("上一页返回的 next_cursor"),
                "offset": integer_schema("跳过的命中数"),
            }),
            &[],
        ),
        tool(
            "messages_context",
            "查看指定消息的前后文",
            json!({
                "chat": string_schema("会话 ID"),
                "server_id": string_schema("消息 server_id（与 local_id 二选一）"),
                "source_shard":string_schema("锚点来源分片"),"local_id": string_schema("消息 local_id（与 server_id 二选一）"),
                "before": bounded("前文条数，默认 5",0,100),
                "after": bounded("后文条数，默认 5",0,100),
            }),
            &["chat"],
        ),
        tool(
            "messages_revoked",
            "汇总撤回通知及前后文，无法恢复撤回原文。默认复用已有索引，无索引时直扫。建索引请在 CLI 运行 wxkit index build",
            json!({
                "chats": array_schema("限定会话，可多个"),
                "since": string_schema("起始时间"),
                "until": string_schema("结束时间"),
                "tz": string_schema("时区偏移"),
                "limit": integer_schema("返回条数，默认 20，最多 100"),
                "before": integer_schema("每条通知附带的前文条数，默认 5"),
                "after": integer_schema("每条通知附带的后文条数，默认 3"),
                "with_meta":boolean_schema("附带分片信息"),
                "no_index":boolean_schema("直接扫描，不使用本地索引"),
            }),
            &[],
        ),
        tool(
            "messages_export",
            "将单个会话导出为 md、jsonl、txt 或 html 文件，写入微信数据目录外，默认 md，不覆盖已有文件。核对 messages_complete、shard_errors 与 file_sha256，另查正文解码异常数 decode_error_total。携带媒体或增量追加请用 CLI",
            json!({
                "chat": string_schema("会话 ID"),
                "format": {"type":"string","enum":["md","jsonl","txt","html"],"default":"md"},
                "out": string_schema("输出文件路径"),
                "since": string_schema("起始时间"),
                "until": string_schema("结束时间"),
                "tz": string_schema("时区偏移"),
                "limit": integer_schema("最多导出条数"),
            }),
            &["chat", "out"],
        ),
        tool(
            "contacts_list",
            "列出联系人",
            json!({
                "kind": {"type":"string","enum":["all","person","group","official"]},
                "label": string_schema("按标签过滤"),
                "limit": integer_schema("返回条数，默认 50"),
                "offset": integer_schema("跳过条数"),
            }),
            &[],
        ),
        tool(
            "contacts_search",
            "搜索联系人（名称、备注或微信号）",
            json!({
                "query": string_schema("搜索关键词"),
                "limit": integer_schema("返回条数，默认 20"),
            }),
            &["query"],
        ),
        tool(
            "contacts_detail",
            "查看指定联系人的详细资料",
            json!({ "query": string_schema("联系人名称或微信 ID") }),
            &["query"],
        ),
        tool(
            "stats",
            "统计会话、发送者、消息类型和小时分布",
            json!({
                "chat": string_schema("只统计指定会话"),
                "since": string_schema("起始时间"),
                "until": string_schema("结束时间"),
                "tz": string_schema("时区偏移"),
                "top": integer_schema("Top N 条数，默认 10，最多 100"),
            }),
            &[],
        ),
        tool(
            "storage_summary",
            "汇总微信数据目录的磁盘占用（只读）",
            json!({ "media_only": boolean_schema("仅扫描媒体与文件，不读数据库（无需密钥）") }),
            &[],
        ),
        tool(
            "storage_chats",
            "每个会话的媒体与数据库占用排行",
            json!({
                "top": integer_schema("Top N 条数，默认 50"),
                "media_only": boolean_schema("仅统计媒体"),
            }),
            &[],
        ),
        tool(
            "clean_plan",
            "预览清理候选与预计释放空间（只读，不会删除任何文件）",
            json!({
                "kinds": array_schema("清理组：thumb/img-hd/img-orig/rec/video/cache/temp/migrate/business"),
                "chats": array_schema("限定会话"),
                "protect": array_schema("保护的会话"),
                "since": string_schema("起始时间"),
                "before": string_schema("结束时间"),
                "min_size": string_schema("最小文件大小，如 100M"),
                "max_size": string_schema("最大文件大小"),
                "exts": array_schema("按扩展名过滤"),
                "chat_kinds":array_schema("按会话选择清理组"),
                "allow_recent":boolean_schema("预览近期文件"),
                "allow_unverified_thumbs":boolean_schema("预览未验证缩略图"),
                "include_shared": boolean_schema("包含硬链接共享文件"),
                "details": boolean_schema("返回文件明细"),"details_limit":integer_schema("明细上限，默认 200"),
            }),
            &[],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_top_level() {
        for (method, params, code) in [
            ("bad", json!({}), -32601),
            (
                "tools/call",
                json!({"name":"messages_context","arguments":{"chat":"demo"}}),
                -32602,
            ),
        ] {
            let reply = dispatch(&json!(11), method, &params, &[], &AtomicBool::new(false));
            assert_eq!(reply["error"]["code"], code);
            assert_eq!(reply["id"], 11);
            assert!(reply.get("result").is_none());
        }
    }

    #[test]
    fn protocol_export_and_year_contract() {
        let reply = dispatch(
            &json!(1),
            "initialize",
            &json!({"protocolVersion":"future"}),
            &[],
            &AtomicBool::new(false),
        );
        assert_eq!(reply["result"]["protocolVersion"], PROTOCOL_VERSION);
        let instructions = reply["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains(&format!("{} 个本地工具", tools().len())));
        assert!(instructions.contains("no_databases"));
        assert!(instructions.contains("incomplete_header"));
        assert!(instructions.contains("npx skills add liusheng22/skills --skill wxkit"));
        for year in [1, 999, 9999] {
            assert!(tool_args(
                &json!({"name":"stats_report","arguments":{"year":year}}),
                &[]
            )
            .unwrap()
            .contains(&format!("--year={year:04}")));
        }
        let argv=tool_args(&json!({"name":"messages_export","arguments":{"chat":"demo","out":"file","format":"html"}}),&[]).unwrap();
        assert!(argv.contains(&"--no-overwrite".into()));
        for (name, expected) in [
            ("messages_export", "不覆盖已有文件"),
            ("messages_revoked", "wxkit index build"),
        ] {
            assert!(tools().iter().any(
                |v| v["name"] == name && v["description"].as_str().unwrap().contains(expected)
            ));
        }
    }

    #[test]
    fn status_forwards_chat_depth_and_replaces_default_account() {
        let args = build_argv(
            "messages_status",
            &json!({"wxid":"second","chat":"room","deep":true}),
            &["--wxid".into(), "first".into()],
        )
        .unwrap();
        assert_eq!(
            args,
            [
                "--wxid",
                "second",
                "messages",
                "status",
                "--chat=room",
                "--deep",
                "--json"
            ]
        );
    }

    #[test]
    fn all_tools_parse_and_enforce_constraints() {
        for spec in tools() {
            let name = spec["name"].as_str().unwrap();
            let mut args = json!({});
            for (key, field) in spec["inputSchema"]["properties"].as_object().unwrap() {
                if matches!(key.as_str(), "cursor" | "local_id" | "year") {
                    continue;
                }
                args[key] = match field["type"].as_str().unwrap() {
                    "string" if matches!(key.as_str(), "keyword" | "query") => json!("-foo"),
                    "string" if field["enum"].is_array() => field["enum"][0].clone(),
                    "string" => json!("1"),
                    "integer" => json!(1),
                    "boolean" => json!(true),
                    "array" if field["items"]["enum"].is_array() => {
                        json!([field["items"]["enum"][0]])
                    }
                    "array" => json!(["demo"]),
                    _ => unreachable!(),
                };
            }
            let argv = tool_args(&json!({"name":name,"arguments":args}), &[])
                .unwrap_or_else(|e| panic!("{name} {e}"));
            if matches!(
                name,
                "messages_search" | "sns_search" | "contacts_search" | "contacts_detail"
            ) {
                assert!(argv.ends_with(&["--".into(), "-foo".into()]));
            }
        }
        for (name, args) in [
            ("messages_export", json!({"chat":"a"})),
            ("messages_search", json!({"chats":["a"]})),
            ("messages_search", json!({"types":[]})),
            (
                "messages_context",
                json!({"chat":"a","server_id":"1","local_id":"1"}),
            ),
            (
                "messages_context",
                json!({"chat":"a","local_id":"2","before":101}),
            ),
            (
                "messages_context",
                json!({"chat":"a","local_id":"2","after":101}),
            ),
            ("stats_report", json!({"year":0})),
            ("stats_report", json!({"year":10000})),
            ("stats_report", json!({"year":2026,"until":"1"})),
            ("stats_report", json!({"year":2026,"since":"0"})),
            ("relations_bonds", json!({"recent_days":4294967296u64})),
            ("relations_awaiting", json!({"days":0})),
        ] {
            assert!(build_argv(name, &args, &[]).is_err(), "{name} {args}");
        }
    }

    #[test]
    fn tools_list_has_expected_names() {
        let tools = tools();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(names.len(), 39);
        for expected in [
            "status",
            "contacts_members",
            "contacts_announcements",
            "contacts_labels",
            "messages_attachments",
            "favorites_list",
            "favorites_search",
            "mp_list",
            "mp_search",
            "voice_status",
            "storage_files",
            "storage_diff",
            "stats_report",
            "extras_money",
            "extras_files",
            "extras_mini",
            "relations_awaiting",
            "relations_bonds",
            "index_status",
            "sns_list",
            "sns_search",
            "sns_notifications",
            "accounts",
            "sessions_list",
            "unread",
            "new_messages",
            "messages_status",
            "messages_list",
            "messages_search",
            "messages_context",
            "messages_revoked",
            "messages_export",
            "contacts_list",
            "contacts_search",
            "contacts_detail",
            "stats",
            "storage_summary",
            "storage_chats",
            "clean_plan",
        ] {
            assert!(names.contains(&expected), "缺少工具 {expected}");
        }
    }

    #[test]
    fn analysis_schemas_and_arguments() {
        use clap::Parser;
        for (name, args) in [
            (
                "stats_report",
                json!({"year":2026,"chat":"demo","tz":"-05:00"}),
            ),
            ("extras_money", json!({"chats":["x","y"],"top":4})),
            ("extras_files", json!({"since":"0","until":"100"})),
            ("extras_mini", json!({"limit":3})),
            (
                "relations_awaiting",
                json!({"include_groups":true,"include_muted":true}),
            ),
            (
                "relations_bonds",
                json!({"recent_days":3,"baseline_days":5,"min_messages":2,"sort":"active"}),
            ),
            ("index_status", json!({})),
        ] {
            let schema = tools().into_iter().find(|t| t["name"] == name).unwrap();
            let input = &schema["inputSchema"];
            assert!(validate_arguments(input, &args).is_ok());
            for invalid in [
                json!({"out":"x"}),
                json!({"rebuild":true}),
                json!({"clear":true}),
            ] {
                assert!(validate_arguments(input, &invalid).is_err());
            }
            let argv = build_argv(name, &args, &[]).unwrap();
            crate::cli::Cli::try_parse_from(std::iter::once("wxkit".into()).chain(argv)).unwrap();
        }
    }

    #[test]
    fn sns_schemas_and_arguments() {
        use clap::Parser;
        for (name, valid, bad) in [
            (
                "sns_search",
                json!({"keyword":"--help","user":"A","tz":"-05:00"}),
                vec![json!({}), json!({"keyword":3})],
            ),
            (
                "sns_list",
                json!({"limit":1,"with_comments":true,"raw":true}),
                vec![
                    json!({"out":"x"}),
                    json!({"limit":-1}),
                    json!({"raw":"true"}),
                ],
            ),
            (
                "sns_notifications",
                json!({"kind":"like","offset":2}),
                vec![json!({"kind":"other"}), json!({"execute":true})],
            ),
        ] {
            let schema = tools().into_iter().find(|t| t["name"] == name).unwrap();
            let schema = &schema["inputSchema"];
            assert!(validate_arguments(schema, &valid).is_ok());
            for args in bad {
                assert!(validate_arguments(schema, &args).is_err());
            }
            let argv = build_argv(name, &valid, &[]).unwrap();
            crate::cli::Cli::try_parse_from(std::iter::once("wxkit".into()).chain(argv)).unwrap();
        }
    }

    #[test]
    fn tools_schema_requires_chat_for_messages_list() {
        let tool = tools()
            .into_iter()
            .find(|t| t.get("name").and_then(Value::as_str) == Some("messages_list"))
            .expect("messages_list");
        let expected: Vec<Value> = vec![json!("chat")];
        assert_eq!(
            tool["inputSchema"]["required"]
                .as_array()
                .expect("required"),
            &expected
        );
    }

    #[test]
    fn warning_and_account_contract() {
        let result = success_result(r#"{"warnings":["one"]}"#.into(), " two \n\nthree ");
        let obj: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(obj["warnings"], json!(["one", "two", "three"]));
        assert_eq!(
            success_result("[]".into(), "note")["content"][1]["text"],
            "note"
        );
        let globals = ["--wxid".into(), "old".into()];
        assert_eq!(
            build_argv("status", &json!({"wxid":"new"}), &globals).unwrap(),
            ["--wxid", "new", "status", "--json"]
        );
        assert_eq!(
            build_argv("accounts", &json!({}), &globals).unwrap(),
            ["accounts", "--json"]
        );
        for spec in tools() {
            assert_eq!(
                spec["inputSchema"]["properties"]["wxid"]["type"] == "string",
                spec["name"] != "accounts"
            );
        }
        for flag in ["out", "decrypt", "file"] {
            assert!(build_argv(
                "messages_attachments",
                &json!({"chat":"demo","server_id":"1",flag:"x"}),
                &[]
            )
            .is_err());
        }
    }

    #[test]
    fn build_argv_accounts() {
        let argv = build_argv("accounts", &json!({}), &[]).unwrap();
        assert_eq!(argv, vec!["accounts", "--json"]);
    }

    #[test]
    fn build_argv_messages_list() {
        let args = json!({
            "chat": "wxid_demo",
            "since": "2026-01-01",
            "limit": 10,
            "desc": true,
            "kinds": ["text", "image"],
        });
        let argv = build_argv(
            "messages_list",
            &args,
            &["--wxid", "wxid_a"].map(str::to_string),
        )
        .unwrap();
        assert_eq!(
            argv,
            vec![
                "--wxid",
                "wxid_a",
                "messages",
                "list",
                "--chat=wxid_demo",
                "--desc",
                "--type=text",
                "--type=image",
                "--limit=10",
                "--since=2026-01-01",
                "--json",
            ]
        );
    }

    #[test]
    fn build_argv_clean_plan_is_read_only() {
        let args = json!({ "kinds": ["cache"], "details": true });
        let argv = build_argv("clean_plan", &args, &[]).unwrap();
        let joined = argv.join(" ");
        assert!(joined.contains("clean plan"));
        assert!(!joined.contains("--execute"));
        assert!(!joined.contains("run"));
    }

    #[test]
    fn build_argv_rejects_unknown_tool() {
        assert!(build_argv("rm_rf", &json!({}), &[]).is_err());
    }

    #[test]
    fn validate_arguments_checks_required_and_unknown() {
        let schema = json!({
            "properties": { "chat": {} },
            "required": ["chat"],
        });
        assert!(validate_arguments(&schema, &json!({ "chat": "a" })).is_ok());
        assert!(validate_arguments(&schema, &json!({})).is_err());
        assert!(validate_arguments(&schema, &json!({ "chat": "a", "evil": 1 })).is_err());
    }
}
