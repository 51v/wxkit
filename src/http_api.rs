use crate::{
    cli::Cli,
    core::{
        accounts,
        keystore::Store,
        paths::{data_root, home},
    },
    domain::{message, watch::Watcher, Databases},
    platform,
};
use anyhow::{ensure, Result};
use clap::Parser;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    /// 监听地址和端口，端口填 0 时由系统自动分配空闲端口
    #[arg(long, default_value = "127.0.0.1:8765")]
    bind: SocketAddr,
    /// HTTP Bearer 令牌，也可用 WXKIT_HTTP_TOKEN
    #[arg(long)]
    token: Option<String>,
    /// 允许监听非回环地址，须配置令牌
    #[arg(long)]
    allow_remote: bool,
    /// 允许跨域请求，须配置令牌
    #[arg(long)]
    allow_cors: bool,
    /// 限定跨域来源（协议和主机，可带端口），默认允许所有来源
    #[arg(long, requires = "allow_cors")]
    cors_origin: Option<String>,
}

struct Server {
    root: PathBuf,
    wxid: Option<String>,
    token: Option<String>,
    cors: String,
    external_root: bool,
    allow_remote: bool,
    queries: AtomicUsize,
    streams: AtomicUsize,
    stop: AtomicBool,
}

pub struct Handle {
    pub address: SocketAddr,
    server: Arc<Server>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Handle {
    fn wait(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("HTTP 服务线程异常"))??;
        }
        Ok(())
    }
    pub fn shutdown(&mut self) -> Result<()> {
        self.server.stop.store(true, Ordering::Release);
        self.wait()
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub fn serve(options: &Options, root: Option<&Path>, wxid: Option<String>) -> Result<()> {
    let mut handle = bind(options, root, wxid)?;
    eprintln!("wxkit http://{}", handle.address);
    handle.wait()
}

pub fn bind(options: &Options, root: Option<&Path>, wxid: Option<String>) -> Result<Handle> {
    let token = options
        .token
        .clone()
        .or_else(|| std::env::var("WXKIT_HTTP_TOKEN").ok());
    if let Some(t) = &token {
        ensure!(
            !t.trim().is_empty() && t.trim() == t,
            "HTTP token 不能为空或包含首尾空白"
        );
    }
    ensure!(
        options.bind.ip().is_loopback() || (options.allow_remote && token.is_some()),
        "非回环地址必须指定 --allow-remote 和 --token 或 WXKIT_HTTP_TOKEN"
    );
    ensure!(
        !options.allow_remote || token.is_some(),
        "--allow-remote 必须配置 --token 或 WXKIT_HTTP_TOKEN"
    );
    ensure!(
        !options.allow_cors || token.is_some(),
        "--allow-cors 必须配置 --token 或 WXKIT_HTTP_TOKEN"
    );
    let mut cors = String::new();
    if options.allow_cors {
        let origin = if let Some(value) = &options.cors_origin {
            let url = url::Url::parse(value)?;
            ensure!(
                matches!(url.scheme(), "http" | "https")
                    && url.origin().ascii_serialization() == *value,
                "--cors-origin 必须是完整的 HTTP 或 HTTPS 来源，不含路径"
            );
            value.as_str()
        } else {
            "*"
        };
        cors=format!("Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Headers: Authorization\r\nAccess-Control-Allow-Methods: GET, OPTIONS\r\n");
    }
    let server = Arc::new(Server {
        root: data_root(root)?,
        wxid,
        token,
        cors,
        external_root: root.is_some(),
        allow_remote: options.allow_remote,
        queries: AtomicUsize::new(0),
        streams: AtomicUsize::new(0),
        stop: AtomicBool::new(false),
    });
    let listener = match TcpListener::bind(options.bind) {
        Ok(listener) => listener,
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => anyhow::bail!(
            "监听地址 {} 已被占用，请用 --bind 指定其他端口，或用 --bind {} 让系统自动分配空闲端口",
            options.bind,
            SocketAddr::new(options.bind.ip(), 0)
        ),
        Err(err) => return Err(err.into()),
    };
    let address = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let s = server.clone();
    let worker = thread::spawn(move || {
        let mut workers: Vec<(TcpStream, JoinHandle<()>)> = vec![];
        while !s.stop.load(Ordering::Acquire) {
            workers.retain(|(_, t)| !t.is_finished());
            if workers.len() < 32 {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let s = s.clone();
                        let control = stream.try_clone()?;
                        workers.push((
                            control,
                            thread::spawn(move || {
                                let _ = s.handle(stream);
                            }),
                        ));
                        continue;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e),
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        // 唤醒阻塞的读写。正在等待快照锁的工作线程不能无限拖住服务关闭。
        for (socket, _) in &workers {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while !workers.is_empty() && Instant::now() < deadline {
            workers.retain(|(_, w)| !w.is_finished());
            if !workers.is_empty() {
                thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    });
    Ok(Handle {
        address,
        server,
        worker: Some(worker),
    })
}

// 路径、固定只读子命令、允许的查询字段（* 表示可重复）。用户输入不能成为选项名或子命令。
const ROUTES: &[(&str, &str, &str)] = &[
    ("/health", "", ""),
    ("/api/v1", "", ""),
    ("/api/v1/accounts", "accounts", ""),
    (
        "/api/v1/sessions",
        "sessions list",
        "limit offset include_hidden",
    ),
    (
        "/api/v1/unread",
        "unread",
        "limit messages_per_chat include_hidden scope notification_layout raw max_bytes",
    ),
    (
        "/api/v1/new-messages",
        "new-messages",
        "since until tz offset hours limit_chats messages_per_chat include_hidden raw max_bytes",
    ),
    (
        "/api/v1/contacts",
        "contacts list",
        "kind label limit offset",
    ),
    ("/api/v1/messages/status", "messages status", "chat deep"),
    ("/api/v1/contacts/search", "contacts search", "query limit"),
    ("/api/v1/contacts/detail", "contacts detail", "query"),
    (
        "/api/v1/messages",
        "messages list",
        "chat since until tz raw limit offset desc type* expand_forwarded",
    ),
    (
        "/api/v1/messages/search",
        "messages search",
        "keyword chat* sender* since until tz raw limit type* cursor offset no_index content_only expand_forwarded max_bytes",
    ),
    (
        "/api/v1/messages/context",
        "messages context",
        "chat server_id local_id source_shard before after raw",
    ),
    (
        "/api/v1/messages/revoked",
        "messages revoked",
        "chat* since until tz limit before after no_index use_index with_meta",
    ),
    ("/api/v1/stats", "stats", "chat since until tz top"),
    ("/api/v1/report", "report", "chat year since until tz top"),
    (
        "/api/v1/extras/money",
        "extras money",
        "chat* since until tz top limit",
    ),
    (
        "/api/v1/extras/files",
        "extras files",
        "chat* since until tz top limit",
    ),
    (
        "/api/v1/extras/mini",
        "extras mini",
        "chat* since until tz top limit",
    ),
    (
        "/api/v1/relations/awaiting",
        "relations awaiting",
        "days include_groups include_muted limit as_of tz notification_layout",
    ),
    (
        "/api/v1/relations/bonds",
        "relations bonds",
        "recent_days baseline_days min_messages include_groups sort limit as_of tz",
    ),
    ("/api/v1/index/status", "index status", ""),
    (
        "/api/v1/sns",
        "sns list",
        "user since until tz raw limit offset with_comments",
    ),
    (
        "/api/v1/sns/search",
        "sns search",
        "keyword user since until tz raw limit offset with_comments",
    ),
    (
        "/api/v1/sns/notifications",
        "sns notifications",
        "kind since until tz limit offset raw",
    ),
    ("/api/v1/storage/summary", "storage summary", "media_only"),
    ("/api/v1/storage/chats", "storage chats", "top media_only"),
    (
        "/api/v1/clean/plan",
        "clean plan",
        "kind* chat* chat_kind* protect* since before tz min_size max_size ext* include_shared allow_recent allow_unverified_thumbs details details_limit",
    ),
    (
        "/api/v1/events",
        "",
        "chat* interval_ms max_events timeout_secs since tz raw token",
    ),
];

type Params = BTreeMap<String, Vec<String>>;
fn one<'a>(params: &'a Params, name: &str) -> Option<&'a str> {
    params.get(name)?.first().map(String::as_str)
}
fn decode(s: &str) -> Option<String> {
    let mut bytes = s.bytes();
    let mut out = vec![];
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let a = (bytes.next()? as char).to_digit(16)?;
                let b = (bytes.next()? as char).to_digit(16)?;
                (a * 16 + b) as u8
            }
            b'+' => b' ',
            b => b,
        });
    }
    String::from_utf8(out).ok().filter(|s| !s.contains('\0'))
}
fn parse_params(query: &str) -> Option<Params> {
    let mut params = Params::new();
    for part in query.split('&').filter(|s| !s.is_empty()) {
        let (name, value) = part.split_once('=')?;
        let name = decode(name)?;
        let mut value = decode(value)?;
        if name == "tz" && value.starts_with(' ') && value.len() == 6 {
            value.replace_range(..1, "+");
        }
        if value.trim().is_empty() {
            return None;
        }
        params.entry(name).or_default().push(value);
    }
    Some(params)
}
fn boolean(v: &str) -> Option<bool> {
    match v {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}
fn query_cli(command: &str, params: &Params) -> Option<Cli> {
    if one(params, "cursor").is_some() && one(params, "offset").is_some() {
        return None;
    }
    let mut args = vec!["wxkit".to_owned()];
    args.extend(command.split_whitespace().map(str::to_owned));
    message::time_range_in_offset(
        one(params, "since"),
        one(params, "until"),
        one(params, "tz"),
    )
    .ok()?;
    if let Some(t) = one(params, "as_of") {
        message::time_range_in_offset(None, Some(t), one(params, "tz")).ok()?;
    }
    for (name, values) in params {
        let flag = format!("--{}", name.replace('_', "-"));
        for value in values {
            match name.as_str() {
                "query" | "keyword" => continue,
                "raw"
                | "deep"
                | "desc"
                | "include_hidden"
                | "with_comments"
                | "media_only"
                | "details"
                | "include_shared"
                | "include_groups"
                | "include_muted"
                | "no_index"
                | "use_index"
                | "with_meta"
                | "content_only"
                | "expand_forwarded"
                | "allow_recent"
                | "allow_unverified_thumbs" => {
                    if boolean(value)? {
                        args.push(flag.clone());
                    }
                }
                _ => {
                    if matches!(
                        name.as_str(),
                        "limit" | "offset" | "top" | "messages_per_chat" | "limit_chats"
                    ) && value.parse::<usize>().ok()? > 10000
                    {
                        return None;
                    }
                    if matches!(name.as_str(), "before" | "after")
                        && command.starts_with("messages")
                        && value.parse::<usize>().ok()? > 100
                    {
                        return None;
                    }
                    if matches!(name.as_str(), "local_id" | "server_id")
                        && value.parse::<i64>().ok()? <= 0
                    {
                        return None;
                    }
                    args.push(format!("{flag}={value}"));
                }
            }
        }
    }
    if let Some(v) = one(params, "query").or_else(|| one(params, "keyword")) {
        args.push("--".into());
        args.push(v.into());
    }
    Cli::try_parse_from(args).ok()
}

fn matches_token(expected: &str, actual: &str) -> bool {
    let a = Sha256::digest(expected.as_bytes());
    let b = Sha256::digest(actual.as_bytes());
    a.iter()
        .zip(b.iter())
        .fold(0u8, |diff, (a, b)| diff | std::hint::black_box(a ^ b))
        == 0
}

// 在每次底层读取时扣减预算，单行分多次到达也不能延长截止时间。
struct HeaderReader<'a> {
    socket: &'a TcpStream,
    deadline: Instant,
}
impl Read for HeaderReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.socket.set_read_timeout(Some(left))?;
        self.socket.read(buf)
    }
}

fn local_host(host: &str, addr: SocketAddr) -> bool {
    if host == addr.to_string() {
        return true;
    }
    let name = match host.rsplit_once(':') {
        Some((name, port))
            if port.parse::<u16>().is_ok() && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            name
        }
        _ => host,
    };
    name.eq_ignore_ascii_case("localhost")
        || matches!(name, "127.0.0.1" | "[::1]")
        || name == addr.ip().to_string()
}

struct Permit<'a>(&'a AtomicUsize);
impl<'a> Permit<'a> {
    fn acquire(counter: &'a AtomicUsize, limit: usize) -> Option<Self> {
        if counter.fetch_add(1, Ordering::AcqRel) >= limit {
            counter.fetch_sub(1, Ordering::Release);
            return None;
        }
        Some(Self(counter))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

struct Request {
    host: Option<String>,
    method: String,
    path: String,
    params: Params,
    auth: Option<String>,
}
fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut r = BufReader::new(
        HeaderReader {
            socket: stream,
            deadline: Instant::now() + Duration::from_secs(5),
        }
        .take(16384),
    );
    let mut line = String::new();
    let start = Instant::now();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_ascii_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?;
    if !matches!(parts.next()?, "HTTP/1.0" | "HTTP/1.1") || parts.next().is_some() {
        return None;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = decode(path)?;
    let params = parse_params(query);
    let mut auth = None;
    let mut host = None;
    loop {
        line.clear();
        if start.elapsed() > Duration::from_secs(5) || r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        let (name, value) = line.split_once(':')?;
        if name.trim() != name {
            return None;
        }
        if name.eq_ignore_ascii_case("host") && host.replace(value.trim().to_owned()).is_some() {
            return None;
        }
        if name.eq_ignore_ascii_case("authorization") {
            if auth.is_some() {
                return None;
            }
            auth = Some(value.trim().to_owned());
        }
    }
    Some(Request {
        host,
        method,
        path,
        params: params?,
        auth,
    })
}

fn error_status(error: &anyhow::Error) -> u16 {
    if error.is::<crate::cli::NotFound>()
        || crate::cli::chat_error(error).is_some_and(|v| v["error"]["code"] == "chat_not_found")
    {
        404
    } else if error.is::<clap::Error>() || error.is::<crate::cli::InvalidArgument>() {
        400
    } else {
        500
    }
}

impl Server {
    fn respond(&self, s: &mut TcpStream, status: u16, body: &[u8]) -> io::Result<()> {
        let reason = match status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            503 => "Service Unavailable",
            405 => "Method Not Allowed",
            _ => "Internal Server Error",
        };
        let err;
        let payload = if status != 200 && body.is_empty() {
            let (code, hint) = match status {
                400 => (
                    "invalid_argument",
                    "请检查参数、日期和时区，正偏移可写成 %2B08:00",
                ),
                401 => ("unauthorized", "请核对访问令牌"),
                404 => ("not_found", "请核对路由、会话或联系人"),
                405 => ("method_not_allowed", "请使用 GET"),
                503 => ("busy", "请稍后重试"),
                _ => ("internal_error", "请检查服务日志与数据库状态"),
            };
            err = json!({"error":{"code":code,"message":reason,"hint":hint}}).to_string();
            err.as_bytes()
        } else {
            body
        };
        write!(s,"HTTP/1.1 {status} {reason}\r\n{}Content-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",self.cors,payload.len())?;
        s.write_all(payload)
    }
    fn handle(&self, mut s: TcpStream) -> io::Result<()> {
        // 部分平台会继承监听套接字的非阻塞模式，分段请求须等待剩余首部。
        s.set_nonblocking(false)?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        let Some(Request {
            host,
            method,
            path,
            params,
            auth,
        }) = read_request(&s)
        else {
            return self.respond(&mut s, 400, &[]);
        };
        let addr = s.local_addr()?;
        if !self.allow_remote && !host.is_some_and(|h| local_host(&h, addr)) {
            return self.respond(&mut s, 400, &[]);
        }
        if method == "OPTIONS" && !self.cors.is_empty() {
            return self.respond(&mut s, 200, b"{}");
        }
        if method != "GET" {
            return self.respond(&mut s, 405, &[]);
        }
        let events = path == "/api/v1/events";
        if let Some(token) = &self.token {
            let supplied = auth
                .as_deref()
                .and_then(|a| a.split_once(' '))
                .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
                .map(|(_, t)| t)
                .or_else(|| if events { one(&params, "token") } else { None });
            if !supplied.is_some_and(|v| matches_token(token, v)) {
                return self.respond(&mut s, 401, &[]);
            }
        }
        let Some((_, cmd, fields)) = ROUTES.iter().find(|r| r.0 == path) else {
            return self.respond(&mut s, 404, &[]);
        };
        if params.iter().any(|(k, v)| {
            !fields
                .split_whitespace()
                .any(|f| f.strip_suffix('*') == Some(k.as_str()) || (f == k && v.len() == 1))
        }) {
            return self.respond(&mut s, 400, &[]);
        }
        let (counter, limit) = if events {
            (&self.streams, 8)
        } else {
            (&self.queries, 24)
        };
        let Some(_permit) = Permit::acquire(counter, limit) else {
            return self.respond(&mut s, 503, &[]);
        };
        if events {
            return self.events(&mut s, &params);
        }
        let body = match path.as_str() {
            "/health" => json!({"ok":true,"status":"ok"}).to_string().into_bytes(),
            "/api/v1" => {
                let routes: Vec<_> = ROUTES
                    .iter()
                    .map(|(path, _, fields)| {
                        let params: Vec<_> = fields
                            .split_whitespace()
                            .map(|s| s.trim_end_matches('*'))
                            .collect();
                        let repeatable: Vec<_> = fields
                            .split_whitespace()
                            .filter_map(|s| s.strip_suffix('*'))
                            .collect();
                        json!({"method":"GET","path":path,"params":params,"repeatable":repeatable})
                    })
                    .collect();
                json!({"routes":routes}).to_string().into_bytes()
            }
            _ => {
                let Some(cli) = query_cli(cmd, &params) else {
                    return self.respond(&mut s, 400, &[]);
                };
                match cli.http_json(
                    self.external_root.then_some(self.root.as_path()),
                    self.wxid.as_deref(),
                ) {
                    Ok(body) => body,
                    Err(e) => {
                        let body = crate::cli::chat_error(&e)
                            .map(|v| v.to_string())
                            .unwrap_or_default();
                        return self.respond(&mut s, error_status(&e), body.as_bytes());
                    }
                }
            }
        };
        self.respond(&mut s, 200, &body)
    }

    fn events(&self, s: &mut TcpStream, p: &Params) -> io::Result<()> {
        let interval = one(p, "interval_ms").unwrap_or("1000").parse::<u64>();
        let max = one(p, "max_events").map_or(Ok(usize::MAX), str::parse);
        let timeout = one(p, "timeout_secs").map_or(Ok(u64::MAX), str::parse);
        let (Ok(interval), Ok(mut left), Ok(timeout), Some(raw)) = (
            interval,
            max,
            timeout,
            boolean(one(p, "raw").unwrap_or("false")),
        ) else {
            return self.respond(s, 400, &[]);
        };
        if interval < 200
            || message::time_range_in_offset(one(p, "since"), None, one(p, "tz")).is_err()
        {
            return self.respond(s, 400, &[]);
        }
        let mut started = false;
        let mut stream = || -> Result<()> {
            let mut accounts = accounts::discover(&self.root)?;
            accounts.retain(|a| self.wxid.as_ref().is_none_or(|id| id == &a.wxid));
            ensure!(accounts.len() == 1, "需指定账号");
            let account = &accounts[0];
            let (data, cache) = platform::storage(&home()?);
            let store = Store::load(&data, &account.wxid)?;
            let sources = Databases {
                root: &self.root,
                cache: &cache,
                wxid: &account.wxid,
                dbs: &account.scan()?,
                store: &store,
            };
            let mut watcher = Watcher::new(
                &sources,
                p.get("chat").map_or(&[], Vec::as_slice),
                one(p, "since"),
                one(p, "tz"),
                raw,
            )?;
            if !p.contains_key("since") {
                watcher.poll_once(account, &sources, left, |_| Ok(()))?;
            }
            started = true;
            write!(s,"HTTP/1.1 200 OK\r\n{}Content-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n: ready\n\n",self.cors)?;
            let start = Instant::now();
            let duration = Duration::from_secs(timeout);
            let mut ping = Instant::now();
            while left > 0 && start.elapsed() < duration && !self.stop.load(Ordering::Acquire) {
                left -= watcher.poll_once(account, &sources, left.min(512), |event| {
                    ensure!(!self.stop.load(Ordering::Acquire), "服务关闭");
                    event.sse(s)
                })?;
                let sleep = Instant::now();
                while left > 0
                    && sleep.elapsed() < Duration::from_millis(interval)
                    && start.elapsed() < duration
                    && !self.stop.load(Ordering::Acquire)
                {
                    if ping.elapsed() >= Duration::from_secs(10) {
                        s.write_all(b": heartbeat\n\n")?;
                        ping = Instant::now();
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }
            Ok(())
        };
        if let Err(error) = stream() {
            eprintln!("SSE 轮询失败，连接已关闭");
            if !started {
                return self.respond(s, error_status(&error), &[]);
            }
            writeln!(
                s,
                "event: error\ndata: {}\n",
                json!({"error":{"code":"poll_failed","message":"消息轮询失败","hint":"检查本地数据库状态后重试"}})
            )?;
            s.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn http_error_categories() {
        assert_eq!(
            error_status(&crate::cli::invalid_argument(anyhow::anyhow!(
                "bad parameter"
            ))),
            400
        );
        assert_eq!(error_status(&anyhow::anyhow!("database unavailable")), 500);
        let err = Cli::try_parse_from(["wxkit", "report", "--year=0000"])
            .err()
            .unwrap();
        assert_eq!(error_status(&err.into()), 400);
    }

    #[test]
    fn headers_share_one_deadline() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let mut tx = TcpStream::connect(listener.local_addr()?)?;
        let (rx, _) = listener.accept()?;
        let worker = thread::spawn(move || {
            for _ in 0..20 {
                if tx.write_all(b"a").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
        });
        let start = Instant::now();
        let reader = HeaderReader {
            socket: &rx,
            deadline: start + Duration::from_millis(100),
        };
        assert!(BufReader::new(reader)
            .read_line(&mut String::new())
            .is_err());
        assert!(start.elapsed() < Duration::from_millis(450));
        drop(rx);
        worker.join().unwrap();
        Ok(())
    }

    #[test]
    fn occupied_address_suggests_automatic_port() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let options = Options {
            bind: listener.local_addr()?,
            token: Some("abc".into()),
            allow_remote: false,
            allow_cors: false,
            cors_origin: None,
        };
        let Err(err) = bind(&options, Some(dir.path()), None) else {
            panic!("binding an occupied address should fail");
        };
        let message = err.to_string();
        assert!(message.contains(&options.bind.to_string()));
        assert!(message.contains("--bind 127.0.0.1:0"));
        Ok(())
    }

    #[test]
    fn binding_and_shutdown() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut options = Options {
            bind: "0.0.0.0:0".parse()?,
            token: Some("abc".into()),
            allow_remote: false,
            allow_cors: false,
            cors_origin: None,
        };
        assert!(bind(&options, Some(dir.path()), None).is_err());
        options.bind = "127.0.0.1:0".parse()?;
        let mut handle = bind(&options, Some(dir.path()), None)?;
        let mut s = TcpStream::connect(handle.address)?;
        s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n")?;
        thread::sleep(Duration::from_millis(60));
        s.write_all(b"Authorization: Bearer abc\r\n\r\n")?;
        let mut response = String::new();
        s.read_to_string(&mut response)?;
        assert!(response.starts_with("HTTP/1.1 200"));
        let mut pending = TcpStream::connect(handle.address)?;
        pending.write_all(b"GET /health")?;
        thread::sleep(Duration::from_millis(60));
        let start = Instant::now();
        handle.shutdown()?;
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(TcpStream::connect(handle.address).is_err());
        Ok(())
    }
}
