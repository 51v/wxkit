use super::{
    article_xml::elements, contact::ContactBook, has_table, image_dat, message, Databases,
};
use crate::core::paths::outside_source;
use aes::{
    cipher::{BlockDecrypt, KeyInit},
    Aes128,
};
use anyhow::{bail, ensure, Context, Result};
use reqwest::{header::CONTENT_TYPE, Client};
use rusqlite::Connection;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::task::JoinSet;
use url::Url;

pub const DB: &str = "emoticon/emoticon.db";
const EXTENSIONS: [&str; 4] = ["gif", "jpg", "png", "webp"];

fn candidates(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '\\'))
        .filter_map(|s| {
            let start = s
                .find("http://")
                .into_iter()
                .chain(s.find("https://"))
                .min()?;
            let candidate = s[start..].trim_end_matches(')');
            Url::parse(candidate).ok()?.host_str()?;
            Some(candidate)
        })
}

pub fn file_urls(path: &Path) -> Result<Vec<String>> {
    let input = fs::read_to_string(path)?;
    let mut seen = HashSet::new();
    let urls: Vec<_> = candidates(&input)
        .filter(|u| seen.insert(*u))
        .map(str::to_owned)
        .collect();
    ensure!(!urls.is_empty(), "文件中没有 HTTP 表情地址");
    Ok(urls)
}

fn score_emoticon_url(url: &str) -> i32 {
    let u = url.to_ascii_lowercase();
    let mut score = 0;
    for (pattern, points) in [
        ("/stodownload", 1000),
        ("filekey=", 100),
        ("m=", 50),
        ("mmbiz.qpic.cn", -300),
        ("/mmemoticon/", -100),
    ] {
        if u.contains(pattern) {
            score += points;
        }
    }
    if u.starts_with("https://") {
        score += 20;
    }
    if u.contains("wxapp.tc.qq.com") {
        score += 500;
    } else if u.contains("vweixinf.tc.qq.com") {
        score += 400;
    }
    score
}

pub fn urls(db: &Connection) -> Result<Vec<String>> {
    for table in [
        "kFavEmoticonOrderTable",
        "kCustomEmoticonOrderTable",
        "kNonStoreEmoticonTable",
    ] {
        let from = if table == "kNonStoreEmoticonTable" {
            "kNonStoreEmoticonTable n ORDER BY n.rowid".to_owned()
        } else {
            if !has_table(db, table)? {
                continue;
            }
            format!(
                "{table} o JOIN kNonStoreEmoticonTable n ON o.md5=n.md5 ORDER BY o.rowid, n.rowid"
            )
        };
        let mut stmt = db.prepare(&format!("SELECT n.md5, n.cdn_url, n.tp_url, n.thumb_url, n.extern_url, n.encrypt_url FROM {from}"))?;
        let mut rows = stmt.query([])?;
        let mut urls = Vec::new();
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            let Some(md5) = row.get::<_, Option<String>>(0)? else {
                continue;
            };
            if md5.trim().is_empty() || seen.contains(&md5) {
                continue;
            }
            let mut best = None;
            for i in 1..=5 {
                if let Some(value) = row.get::<_, Option<String>>(i)? {
                    for candidate in candidates(&value) {
                        let url = candidate
                            .strip_prefix("http://")
                            .map_or_else(|| candidate.to_owned(), |s| format!("https://{s}"));
                        let rank = (score_emoticon_url(&url), url.len());
                        if best.as_ref().is_none_or(|(previous, _)| rank > *previous) {
                            best = Some((rank, url));
                        }
                    }
                }
            }
            if let Some((_, url)) = best {
                seen.insert(md5);
                urls.push(url);
            }
        }
        if !urls.is_empty() {
            return Ok(urls);
        }
    }
    Ok(Vec::new())
}

fn download_candidates(input: &str) -> Result<Vec<Url>> {
    let original = Url::parse(input)?;
    let mut urls = Vec::new();
    let mut push = |mut u: Url| {
        if !urls.contains(&u) {
            urls.push(u.clone());
        }
        if u.host_str() == Some("vweixinf.tc.qq.com")
            && u.set_host(Some("wxapp.tc.qq.com")).is_ok()
            && !urls.contains(&u)
        {
            urls.push(u);
        }
    };
    push(original.clone());
    if let Some((prefix, tail)) = original.path().rsplit_once("/stodownload") {
        if (tail.is_empty() || tail.starts_with('.')) && original.query().is_some() {
            for ext in EXTENSIONS {
                let mut u = original.clone();
                u.set_path(&format!("{prefix}/stodownload.{ext}"));
                push(u);
            }
        }
    }
    Ok(urls)
}

fn magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some("webp");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    None
}

fn extension(bytes: &[u8], mime: &str, url: &Url) -> Option<&'static str> {
    if let Some(ext) = magic(bytes) {
        return Some(ext);
    }
    let mime = mime.split(';').next()?.trim().to_ascii_lowercase();
    match mime.as_str() {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "text/html" => None,
        _ => {
            let suffix = url.path().rsplit_once('.')?.1;
            if suffix.eq_ignore_ascii_case("jpeg") {
                Some("jpg")
            } else {
                EXTENSIONS
                    .into_iter()
                    .find(|ext| suffix.eq_ignore_ascii_case(ext))
            }
        }
    }
}

async fn download(client: &Client, url: Url, dir: &Path, root: &Path, stem: &str) -> Result<()> {
    let mut response = client.get(url).send().await?.error_for_status()?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let mut header = Vec::with_capacity(12);
    while let Some(chunk) = response.chunk().await? {
        header.extend(chunk.iter().take(12 - header.len()));
        file.write_all(&chunk)?;
    }
    ensure!(!header.is_empty(), "表情文件为空");
    let mime = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let ext = extension(&header, mime, response.url()).context("无法识别图片格式")?;
    file.persist(outside_source(root, &dir.join(format!("{stem}.{ext}")))?)?;
    Ok(())
}

fn existing(root: &Path, dir: &Path, stem: &str) -> Result<bool> {
    for ext in EXTENSIONS {
        if outside_source(root, &dir.join(format!("{stem}.{ext}")))?.is_file() {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn download_one(
    client: &Client,
    source: &str,
    root: &Path,
    dir: &Path,
    stem: &str,
) -> Result<()> {
    fs::create_dir_all(dir)?;
    let mut last_error = None;
    for url in download_candidates(source)? {
        match download(client, url, dir, root, stem).await {
            Ok(()) => return Ok(()),
            Err(e) => last_error = Some(e),
        }
    }
    bail!("表情下载失败：{}", last_error.context("没有下载地址")?)
}

fn http_client(timeout: u64) -> Result<reqwest::ClientBuilder> {
    let builder = Client::builder()
        .timeout(Duration::from_secs(timeout))
        .user_agent(concat!("wxkit/", env!("CARGO_PKG_VERSION")));
    // 无桌面会话的 macOS CLI 也可下载，代理从标准环境变量读取。
    #[cfg(target_os = "macos")]
    let builder = {
        let mut builder = builder.no_proxy();
        for (scheme, env) in [
            ("https", "https_proxy"),
            ("http", "http_proxy"),
            ("all", "all_proxy"),
        ] {
            if let Some(value) = [env.to_owned(), env.to_uppercase()]
                .iter()
                .filter_map(|key| std::env::var(key).ok())
                .find(|v| !v.is_empty())
            {
                let proxy = match scheme {
                    "https" => reqwest::Proxy::https(value),
                    "http" => reqwest::Proxy::http(value),
                    _ => reqwest::Proxy::all(value),
                }
                .map_err(|_| anyhow::anyhow!("代理地址无效：{env}"))?;
                builder = builder.proxy(proxy.no_proxy(reqwest::NoProxy::from_env()));
            }
        }
        builder
    };
    Ok(builder)
}

#[derive(Default, Serialize)]
pub struct Counts {
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: usize,
}

pub async fn export(
    root: &Path,
    out: &Path,
    urls: Vec<String>,
    group_size: usize,
    skip_existing: bool,
    concurrency: usize,
    timeout: u64,
) -> Result<Counts> {
    ensure!(concurrency > 0 && timeout > 0, "并发数与超时必须大于零");
    let out = outside_source(root, out)?;
    fs::create_dir_all(&out)?;
    let mut client = None;
    let mut jobs = urls.into_iter().enumerate();
    let mut active = JoinSet::new();
    let mut counts = Counts::default();
    loop {
        while active.len() < concurrency {
            let Some((index, url)) = jobs.next() else {
                break;
            };
            let dir = if let Some(group) = index.checked_div(group_size) {
                let first = group * group_size + 1;
                out.join(format!(
                    "{}_{}_组",
                    first,
                    first.saturating_add(group_size - 1)
                ))
            } else {
                out.clone()
            };
            let dir = outside_source(root, &dir)?;
            let stem = format!("{:06}", index + 1);
            if skip_existing && existing(root, &dir, &stem)? {
                counts.skipped += 1;
                continue;
            }
            let client = match &client {
                Some(c) => Client::clone(c),
                None => client.insert(http_client(timeout)?.build()?).clone(),
            };
            let root = root.to_owned();
            active.spawn(
                async move { (index, download_one(&client, &url, &root, &dir, &stem).await) },
            );
        }
        let Some(result) = active.join_next().await else {
            break;
        };
        match result? {
            (_, Ok(())) => counts.downloaded += 1,
            (index, Err(e)) => {
                eprintln!("第 {} 个表情失败：{e}", index + 1);
                counts.failed += 1;
            }
        }
    }
    Ok(counts)
}

pub fn parse_md5(value: &str) -> Result<String, &'static str> {
    if value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err("MD5 必须为 32 位十六进制")
    }
}

pub(super) fn message_md5(m: &message::Message) -> Option<String> {
    parse_md5(m.meta.as_ref()?.get("md5")?.as_str()?).ok()
}

#[derive(Default)]
struct CacheFiles {
    originals: Vec<PathBuf>,
    thumbs: Vec<PathBuf>,
}

fn cache_files(account: &Path, wanted: &HashSet<&str>) -> HashMap<String, CacheFiles> {
    let mut files = HashMap::<String, CacheFiles>::new();
    let is_dir = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_dir());
    let mut dirs = vec![];
    let mut thumbs = vec![];
    let business = account.join("business");
    let store = business.join("emoticon");
    if is_dir(&business) && is_dir(&store) {
        dirs.extend([store.join("Persist"), store.join("PersistStore")]);
    }
    let cache = account.join("cache");
    if is_dir(&cache) {
        for month in fs::read_dir(cache).into_iter().flatten().flatten() {
            if month.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(month.path().join("Emoticon"));
            }
        }
    }
    dirs.push(account.join("emoticon"));
    if is_dir(&account.join("msg")) {
        dirs.push(account.join("msg/emoticon"));
    }
    if is_dir(&business) && is_dir(&store) {
        thumbs.extend([store.join("Thumb"), store.join("ThumbStore")]);
    }
    let buckets: HashSet<_> = wanted.iter().map(|s| &s[..2]).collect();
    for (dir, thumb) in dirs
        .into_iter()
        .map(|p| (p, false))
        .chain(thumbs.into_iter().map(|p| (p, true)))
    {
        for path in std::iter::once(dir.clone()).chain(buckets.iter().map(|b| dir.join(b))) {
            if !is_dir(&path) {
                continue;
            }
            for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                let p = entry.path();
                let Some(id) = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| parse_md5(s).ok())
                else {
                    continue;
                };
                if wanted.contains(id.as_str()) && entry.file_type().is_ok_and(|t| t.is_file()) {
                    let local = files.entry(id).or_default();
                    if thumb {
                        local.thumbs.push(p);
                    } else {
                        local.originals.push(p);
                    }
                }
            }
        }
    }
    files
}

fn sticker_key(code: u64, id: &str) -> [u8; 16] {
    md5::compute(format!("{code}{}EMOTICON", image_dat::clean_id(id))).0
}

// 本地缓存与 encrypturl 都以密钥本身为 IV。先检查首块，避免对每个
// kvcomm 候选都复制整份缓存，也不会把 wxgf 封装当成浏览器图片。
fn decrypt_sticker(bytes: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    let (blocks, tail) = bytes.as_chunks::<16>();
    if blocks.is_empty() || !tail.is_empty() {
        return None;
    }
    let cipher = Aes128::new(key.into());
    let mut prev = key;
    let mut plain = Vec::new();
    for block in blocks {
        let mut decoded = *block;
        cipher.decrypt_block((&mut decoded).into());
        for (byte, mask) in decoded.iter_mut().zip(prev) {
            *byte ^= mask;
        }
        if plain.is_empty() {
            magic(&decoded)?;
            plain.reserve(bytes.len());
        }
        plain.extend_from_slice(&decoded);
        prev = block;
    }
    let pad = *plain.last()?;
    if !(1..=16).contains(&pad) || !plain.ends_with(&[pad; 16][..pad as usize]) {
        return None;
    }
    plain.truncate(plain.len() - pad as usize);
    image_dat::validate(magic(&plain)?, &plain).ok()?;
    Some(plain)
}

fn read_local(
    path: &Path,
    keys: &image_dat::Keys,
    sticker_keys: &[[u8; 16]],
    limit: u64,
) -> Result<Vec<u8>> {
    // V1/V2 最多多出 15 字节头和一块 AES 填充。
    let max = limit.saturating_add(31);
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.len() <= max, "缓存过大");
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "缓存过大");
    if magic(&bytes).is_none() {
        bytes = match sticker_keys
            .iter()
            .find_map(|key| decrypt_sticker(&bytes, key))
        {
            Some(plain) => plain,
            None => image_dat::decode(bytes, keys)?.bytes,
        };
    }
    ensure!(
        bytes.len() as u64 <= limit && magic(&bytes).is_some(),
        "无效或过大的表情"
    );
    Ok(bytes)
}

fn cdn_url(input: &str) -> Option<String> {
    let mut url = Url::parse(input).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    // 消息正文来自外部发送者，不能将任意链接或重定向当成可信下载源。
    let host = url.domain()?;
    if url.port().is_some()
        || ![
            ".qq.com",
            ".qpic.cn",
            ".wechat.com",
            ".weixin.com",
            ".qlogo.cn",
        ]
        .iter()
        .any(|s| host.ends_with(s))
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    Some(url.to_string())
}

#[derive(PartialEq, Eq)]
struct Source {
    url: String,
    key: Option<[u8; 16]>,
    thumb: bool,
}

fn aes_key(value: &str) -> Option<[u8; 16]> {
    let mut key = [0; 16];
    hex::decode_to_slice(value, &mut key).ok()?;
    Some(key)
}

fn message_sources(xml: &str, id: &str) -> Vec<Source> {
    let Some(nodes) = elements(xml) else {
        return Vec::new();
    };
    let Some(node) = nodes.iter().find(|n| {
        n.name == "emoji"
            && n.attribute("md5")
                .is_some_and(|m| m.eq_ignore_ascii_case(id))
    }) else {
        return Vec::new();
    };
    let key = node.attribute("aeskey").as_deref().and_then(aes_key);
    ["cdnurl", "externurl", "encrypturl", "thumburl"]
        .into_iter()
        .filter_map(|name| {
            Some(Source {
                url: cdn_url(&node.attribute(name)?)?,
                key: if name == "encrypturl" { key } else { None },
                thumb: name == "thumburl",
            })
        })
        .collect()
}

// 商店表常用 md5_、cdn_url_ 等列名。只按单张表情的 MD5 取图，不能用整包封面替代。
fn table_sources(
    db: &Connection,
    table: &str,
    wanted: &HashSet<&str>,
    add: &mut impl FnMut(&str, Source),
) -> Result<()> {
    let columns = db
        .prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut id_col = None;
    let mut keys = Vec::new();
    let mut urls = Vec::new();
    for name in &columns {
        let field = name.to_ascii_lowercase().replace('_', "");
        match field.as_str() {
            "md5" | "filemd5" | "emoticonmd5" => id_col = Some(name),
            "aeskey" => keys.push(name.as_str()),
            "cdnurl" | "tpurl" | "externurl" | "encrypturl" | "thumburl" => {
                urls.push((name.as_str(), field));
            }
            _ => {}
        }
    }
    let Some(id_col) = id_col.filter(|_| !urls.is_empty()) else {
        return Ok(());
    };
    // 表名来自固定列表，列名仅允许上面匹配的字母、数字和下划线。
    let mut stmt = db.prepare(&format!(
        r#"SELECT * FROM "{table}" WHERE "{id_col}" = ?1 COLLATE NOCASE"#
    ))?;
    for &id in wanted {
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let key = keys
                .iter()
                .find_map(|&col| aes_key(&row.get::<_, String>(col).ok()?));
            for (col, field) in &urls {
                let Ok(value) = row.get::<_, String>(*col) else {
                    continue;
                };
                for url in candidates(&value).filter_map(cdn_url) {
                    add(
                        id,
                        Source {
                            url,
                            key: if field == "encrypturl" { key } else { None },
                            thumb: field == "thumburl",
                        },
                    );
                }
            }
        }
    }
    Ok(())
}

fn download_urls(dbs: &Databases<'_>, wanted: &HashSet<&str>) -> HashMap<String, Vec<Source>> {
    let mut found = HashMap::<String, Vec<Source>>::new();
    let mut add = |id: &str, source: Source| {
        let list = found.entry(id.to_owned()).or_default();
        if !list.contains(&source) {
            list.push(source);
        }
    };
    let _ = dbs.read(DB, |db| {
        for table in [
            "kNonStoreEmoticonTable",
            "kStoreEmoticonFilesTable",
            "kStoreEmoticonPackageTable",
        ] {
            let _ = table_sources(db, table, wanted, &mut add);
        }
        Ok(())
    });
    // 表情库里的地址可能已经失效。保留消息中同一节点的地址与密钥配对。
    let _ = message::visit_shards(dbs, &ContactBook::default(), |s| {
        s.each(&[], None, None, &[message::Kind::Emoji], |m| {
            if let (Some(id), Some(xml)) = (message_md5(&m), m.raw.as_deref()) {
                if wanted.contains(id.as_str()) {
                    for source in message_sources(xml, &id) {
                        add(&id, source);
                    }
                }
            }
            Ok(())
        })
    });
    for list in found.values_mut() {
        list.sort_by_cached_key(|s| {
            (
                s.thumb,
                std::cmp::Reverse(score_emoticon_url(&s.url)),
                s.key.is_some(),
            )
        });
    }
    found
}

async fn fetch_image(client: &Client, sources: &[Source], limit: u64) -> Option<Vec<u8>> {
    let mut seen = HashSet::new();
    for source in sources {
        for url in download_candidates(&source.url).ok().into_iter().flatten() {
            if cdn_url(url.as_str()).as_deref() != Some(url.as_str())
                || !seen.insert((url.clone(), source.key))
            {
                continue;
            }
            if let Ok(bytes) = fetch_candidate(client, url, source.key.as_ref(), limit).await {
                return Some(bytes);
            }
        }
    }
    None
}

#[cfg(test)]
thread_local! {
    static MOCK: std::cell::Cell<Option<std::net::SocketAddr>> = const { std::cell::Cell::new(None) };
}

async fn fetch_candidate(
    client: &Client,
    url: Url,
    key: Option<&[u8; 16]>,
    limit: u64,
) -> Result<Vec<u8>> {
    let max = if key.is_some() {
        limit.saturating_add(16)
    } else {
        limit
    };
    #[cfg(test)]
    let url = if let Some(addr) = MOCK.get() {
        assert!(addr.ip().is_loopback());
        Url::parse(&format!(
            "http://{addr}/{}{}",
            url.host_str().unwrap(),
            &url[url::Position::BeforePath..]
        ))?
    } else {
        url
    };
    let mut response = client.get(url).send().await?;
    ensure!(response.status().is_success(), "请求失败");
    ensure!(
        response.content_length().is_none_or(|n| n <= max),
        "表情过大"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len().saturating_add(chunk.len()) as u64 <= max,
            "表情过大"
        );
        bytes.extend_from_slice(&chunk);
    }
    if magic(&bytes).is_none() {
        bytes = key
            .and_then(|k| decrypt_sticker(&bytes, k))
            .context("未知表情格式")?;
    }
    ensure!(bytes.len() as u64 <= limit, "表情过大");
    Ok(bytes)
}

#[derive(Serialize)]
struct Item {
    md5: String,
    status: &'static str,
    source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quality: Option<&'static str>,
    path: Option<PathBuf>,
    mime: Option<&'static str>,
    bytes: Option<u64>,
    error: Option<&'static str>,
}

impl Item {
    fn fail(&mut self, error: &'static str) {
        self.status = "failed";
        self.error = Some(error);
    }

    fn save(
        &mut self,
        root: &Path,
        out: &Path,
        source: &'static str,
        quality: &'static str,
        bytes: &[u8],
    ) {
        let Some(ext) = magic(bytes) else {
            return self.fail("未知表情格式");
        };
        let path = out.join(format!("{}.{ext}", self.md5));
        if path.is_symlink()
            || super::write_export(root, &path, |file| Ok(file.write_all(bytes)?)).is_err()
        {
            return self.fail("无法写入表情文件");
        }
        self.status = "ok";
        self.source = Some(source);
        self.quality = Some(quality);
        self.path = Some(path);
        self.mime = Some(match ext {
            "jpg" => "image/jpeg",
            "png" => "image/png",
            "webp" => "image/webp",
            _ => "image/gif",
        });
        self.bytes = Some(bytes.len() as u64);
        self.error = None;
    }
}

#[derive(Serialize)]
pub struct Extraction {
    total_requested: usize,
    extracted: usize,
    missing: usize,
    items: Vec<Item>,
}

pub async fn extract(
    dbs: &Databases<'_>,
    data: &Path,
    ids: &[String],
    out: &Path,
    download: bool,
    limit: u64,
) -> Result<Extraction> {
    let out = outside_source(dbs.root, out)?;
    fs::create_dir_all(&out)?;
    let wanted = ids.iter().map(String::as_str).collect();
    let files = cache_files(&dbs.root.join(dbs.wxid), &wanted);
    let keys = image_dat::Keys::resolve(dbs.root, data, Some(dbs.wxid), None, None)?;
    let sticker_keys: Vec<_> = image_dat::kvcomm_codes(dbs.root)
        .map(|code| sticker_key(code, dbs.wxid))
        .collect();
    let mut items = Vec::new();
    let local_image = |paths: &[PathBuf]| {
        paths
            .iter()
            .find_map(|p| read_local(p, &keys, &sticker_keys, limit).ok())
    };
    let mut pending = HashSet::new();
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            continue;
        }
        let mut item = Item {
            md5: id.clone(),
            status: "missing",
            source: None,
            quality: None,
            path: None,
            mime: None,
            bytes: None,
            error: Some("未找到可用表情"),
        };
        if let Some(bytes) = files.get(id).and_then(|f| local_image(&f.originals)) {
            item.save(dbs.root, &out, "local_cache", "original", &bytes);
        } else {
            pending.insert(id.as_str());
        }
        items.push(item);
    }
    let urls = if download && !pending.is_empty() {
        download_urls(dbs, &pending)
    } else {
        HashMap::new()
    };
    let client = if urls.is_empty() {
        None
    } else {
        http_client(30)
            .and_then(|b| Ok(b.redirect(reqwest::redirect::Policy::none()).build()?))
            .ok()
    };
    for item in &mut items {
        if !pending.contains(item.md5.as_str()) {
            continue;
        }
        let sources = urls.get(&item.md5).map_or(&[][..], Vec::as_slice);
        let (originals, thumbs) = sources.split_at(sources.partition_point(|s| !s.thumb));
        if let Some(client) = &client {
            if let Some(bytes) = fetch_image(client, originals, limit).await {
                item.save(dbs.root, &out, "download", "original", &bytes);
                continue;
            }
        }
        if let Some(local) = files.get(&item.md5) {
            if let Some(bytes) = local_image(&local.thumbs) {
                item.save(dbs.root, &out, "local_cache", "thumbnail", &bytes);
                continue;
            }
            item.fail("缓存无法解码或超过 --max-bytes");
        }
        if let Some(client) = &client {
            if let Some(bytes) = fetch_image(client, thumbs, limit).await {
                item.save(dbs.root, &out, "download", "thumbnail", &bytes);
                continue;
            }
        }
        if !sources.is_empty() {
            item.fail("下载失败、格式无效或超过 --max-bytes");
        }
    }
    Ok(Extraction {
        total_requested: items.len(),
        extracted: items.iter().filter(|i| i.status == "ok").count(),
        missing: items.iter().filter(|i| i.status == "missing").count(),
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticker_cbc_requires_valid_padding_and_image() {
        use cbc::cipher::{block_padding::NoPadding, BlockEncryptMut, KeyIvInit};
        let key = sticker_key(42, "demo_ab12");
        assert!(key == md5::compute("42demoEMOTICON").0);
        let encrypt = |mut data: Vec<u8>| {
            let len = data.len();
            cbc::Encryptor::<Aes128>::new(&key.into(), &key.into())
                .encrypt_padded_mut::<NoPadding>(&mut data, len)
                .unwrap();
            data
        };
        let gif = b"GIF89a123456789;";
        let padded = [gif.as_slice(), &[16; 16]].concat();
        let cipher = encrypt(padded.clone());
        assert_eq!(
            decrypt_sticker(&cipher, &key).as_deref(),
            Some(gif.as_slice())
        );
        assert!(decrypt_sticker(&cipher, &[0; 16]).is_none());
        assert!(decrypt_sticker(&cipher[..31], &key).is_none());
        assert!(decrypt_sticker(&[], &key).is_none());
        for (index, value) in [(31, 0), (31, 17), (16, 15)] {
            let mut invalid = padded.clone();
            invalid[index] = value;
            assert!(decrypt_sticker(&encrypt(invalid), &key).is_none());
        }
        assert!(
            decrypt_sticker(&encrypt([b"wxgf".as_slice(), &[12; 12]].concat()), &key).is_none()
        );
    }

    #[test]
    fn sticker_message_sources_survive_stale_db_entry() -> Result<()> {
        use crate::core::{accounts::Account, keystore::Store};
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("source");
        let account = Account {
            wxid: "demo".into(),
            storage: root.join("demo/db_storage"),
        };
        for dir in ["message", "emoticon"] {
            fs::create_dir_all(account.storage.join(dir))?;
        }
        let id = "a".repeat(32);
        let key = [0xab; 16];
        let base = format!("{}://{}", "https", "test.qq.com");
        let xml = format!(
            r#"<msg><emoji md5="{}" cdnurl="{base}/full" externurl="{base}/extra" encrypturl="{base}/enc?a=1&amp;b=2" aeskey="{}" thumburl="{base}/thumb"/></msg>"#,
            id.to_uppercase(),
            hex::encode_upper(key)
        );
        let db = Connection::open(account.storage.join(DB))?;
        db.execute_batch("CREATE TABLE kNonStoreEmoticonTable(md5,cdn_url)")?;
        db.execute(
            "INSERT INTO kNonStoreEmoticonTable VALUES (?,?)",
            [&id, &format!("{base}/expired")],
        )?;
        drop(db);
        let db = Connection::open(account.storage.join("message/msg_0.db"))?;
        let table = message::table_name("demo");
        db.execute_batch(&format!(
            "CREATE TABLE Name2Id(user_name);
             INSERT INTO Name2Id VALUES ('demo');
             CREATE TABLE {table} (local_id, server_id, sort_seq, create_time, local_type,
                 real_sender_id, message_content, compress_content, WCDB_CT_message_content);"
        ))?;
        db.execute(
            &format!("INSERT INTO {table} VALUES (1,1,1,1,47,1,?,NULL,NULL)"),
            [&xml],
        )?;
        drop(db);
        let reads = Databases {
            root: &root,
            cache: &tmp.path().join("cache"),
            wxid: &account.wxid,
            dbs: &account.scan()?,
            store: &Store::load(&tmp.path().join("data"), &account.wxid)?,
        };
        let found = download_urls(&reads, &HashSet::from([id.as_str()]));
        let sources = &found[&id];
        assert_eq!(sources.len(), 5);
        assert!(sources[0].url.ends_with("/expired"));
        assert!(sources[1].key.is_none() && sources[1].url.ends_with("/full"));
        assert!(sources[2].key.is_none() && sources[2].url.ends_with("/extra"));
        assert!(sources[3].key == Some(key) && sources[3].url.ends_with("?a=1&b=2"));
        assert!(sources[4].key.is_none() && sources[4].thumb);
        assert_eq!(
            message_sources(
                &xml.replace(&format!("{base}/extra"), "http://localhost/extra"),
                &id
            )
            .len(),
            3
        );
        assert!(message_sources(&xml, &"b".repeat(32)).is_empty());
        assert!(aes_key(&"g".repeat(32)).is_none());
        assert!(aes_key(&"0".repeat(16)).is_none());
        Ok(())
    }

    #[tokio::test]
    async fn sticker_originals_before_thumbs_and_store_retries() -> Result<()> {
        use crate::core::{accounts::Account, keystore::Store};
        use cbc::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        use std::io::{BufRead, BufReader};
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("source");
        let data = tmp.path().join("data");
        let out = tmp.path().join("out");
        let account = Account {
            wxid: "demo".into(),
            storage: root.join("demo/db_storage"),
        };
        let persist = root.join("demo/business/emoticon/PersistStore");
        let thumb = root.join("demo/business/emoticon/ThumbStore");
        for dir in [&persist, &thumb, &account.storage.join("emoticon")] {
            fs::create_dir_all(dir)?;
        }
        let ids = ["a", "b", "c", "d", "e", "f", "1", "2", "3", "4"].map(|s| s.repeat(32));
        // 两帧 GIF 与单帧 PNG。
        let gif = hex::decode("47494638396102000200810000ff000000000000000000000021ff0b4e45545343415045322e30030100000021f904000a0000002c00000000020002000008060001080410100021f904010a0001002c0000000002000200810000ff0000000000000000000806000108041010003b")?;
        let png = hex::decode("89504e470d0a1a0a0000000d4948445200000002000000020802000000fdd49a730000001049444154789c63fccf00024c609201000d1d010382c971ff0000000049454e44ae426082")?;
        for id in &ids[..3] {
            fs::write(persist.join(id), b"wxgf")?;
            fs::write(thumb.join(id), &png)?;
        }
        fs::write(persist.join(&ids[3]), &gif)?;
        let key = [0x51; 16];
        let mut padded = gif.clone();
        padded.resize(gif.len() + 16, 0);
        let cipher = cbc::Encryptor::<Aes128>::new(&key.into(), &key.into())
            .encrypt_padded_mut::<Pkcs7>(&mut padded, gif.len())
            .unwrap()
            .to_vec();
        let db = Connection::open(account.storage.join(DB))?;
        db.execute_batch("CREATE TABLE kStoreEmoticonFilesTable(md5_,cdn_url_,externUrl,thumb_url_,encrypt_url_,aes_key_);
            CREATE TABLE kStoreEmoticonPackageTable(package_id_,store_icon_url_);")?;
        let base = "https://test.qq.com";
        for (id, path) in ids.iter().zip([
            "stale", "large", "error", "local", "expired", "bad", "bad", "large", "blocked",
            "retry",
        ]) {
            let primary = format!("{base}/{path}");
            let (cdn, extra) = match path {
                "stale" => (
                    primary.clone(),
                    "https://vweixinf.tc.qq.com/stodownload?m=a".to_owned(),
                ),
                "retry" => (primary.clone(), format!("{base}/next")),
                "blocked" => ("http://localhost/forbidden".to_owned(), String::new()),
                _ => (primary.clone(), primary),
            };
            db.execute(
                "INSERT INTO kStoreEmoticonFilesTable VALUES(?,?,?,?,?,?)",
                rusqlite::params![
                    id.to_uppercase(),
                    cdn,
                    extra,
                    (ids[..3].contains(id) || id == &ids[5]).then(|| format!("{base}/thumb")),
                    (id == &ids[4]).then(|| format!("{base}/cipher")),
                    hex::encode(key)
                ],
            )?;
        }
        drop(db);
        let reads = Databases {
            root: &root,
            cache: &tmp.path().join("cache"),
            wxid: &account.wxid,
            dbs: &account.scan()?,
            store: &Store::load(&data, &account.wxid)?,
        };
        let limit = gif.len() as u64;
        let offline = extract(&reads, &data, &ids, &out, false, limit).await?;
        assert_eq!(offline.extracted, 4);
        assert_eq!(offline.items[0].quality, Some("thumbnail"));
        assert_eq!(fs::read(offline.items[0].path.as_ref().unwrap())?, png);

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        MOCK.set(Some(listener.local_addr()?));
        let expected = gif.clone();
        let worker = std::thread::spawn(move || -> Result<_> {
            let mut requests = Vec::new();
            for conn in listener.incoming() {
                let mut stream = conn?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut lines = BufReader::new(&stream).lines();
                let Some(line) = lines.next() else { break };
                let path = line?.split_whitespace().nth(1).unwrap().to_owned();
                for line in lines {
                    if line?.is_empty() {
                        break;
                    }
                }
                let large = [expected.as_slice(), &[0]].concat();
                let (status, bytes) = match path.as_str() {
                    "/test.qq.com/next" | "/wxapp.tc.qq.com/stodownload.gif?m=a" => {
                        ("200 OK", expected.as_slice())
                    }
                    "/test.qq.com/large" => ("200 OK", large.as_slice()),
                    "/test.qq.com/thumb" => ("200 OK", png.as_slice()),
                    "/test.qq.com/cipher" => ("200 OK", cipher.as_slice()),
                    "/test.qq.com/bad" | "/test.qq.com/expired" => ("200 OK", b"wxgf".as_slice()),
                    _ => ("500 Error", b"".as_slice()),
                };
                requests.push(path);
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                )?;
                stream.write_all(bytes)?;
            }
            Ok(requests)
        });
        let online = extract(&reads, &data, &ids, &out, true, limit).await?;
        drop(std::net::TcpStream::connect(MOCK.take().unwrap())?);
        let requests = worker.join().unwrap()?;
        assert_eq!(
            requests,
            [
                "/vweixinf.tc.qq.com/stodownload?m=a",
                "/wxapp.tc.qq.com/stodownload?m=a",
                "/vweixinf.tc.qq.com/stodownload.gif?m=a",
                "/wxapp.tc.qq.com/stodownload.gif?m=a",
                "/test.qq.com/large",
                "/test.qq.com/error",
                "/test.qq.com/expired",
                "/test.qq.com/cipher",
                "/test.qq.com/bad",
                "/test.qq.com/thumb",
                "/test.qq.com/bad",
                "/test.qq.com/large",
                "/test.qq.com/retry",
                "/test.qq.com/next"
            ]
        );
        for i in [0, 3, 4, 9] {
            let item = &online.items[i];
            assert_eq!(item.quality, Some("original"));
            assert_eq!(
                item.source,
                Some(if i == 3 { "local_cache" } else { "download" })
            );
            assert_eq!(fs::read(item.path.as_ref().unwrap())?, gif);
        }
        for i in [1, 2, 5] {
            let item = &online.items[i];
            assert_eq!(
                item.source,
                Some(if i == 5 { "download" } else { "local_cache" })
            );
            assert_eq!(item.quality, Some("thumbnail"));
            assert_eq!(item.mime, Some("image/png"));
            assert!(item.error.is_none());
        }
        assert_eq!(online.items[6].status, "failed");
        assert_eq!(online.items[7].status, "failed");
        assert_eq!(online.items[8].status, "missing");
        assert_eq!(online.extracted, 7);
        Ok(())
    }

    #[test]
    fn sticker_cache_requires_a_matching_name_and_supported_magic() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("msg/emoticon");
        fs::create_dir_all(&dir)?;
        let id = "b".repeat(32);
        let wanted = HashSet::from([id.as_str()]);
        let file = dir.join(format!("{}.dat", id.to_uppercase()));
        let keys = image_dat::Keys::default();
        assert!(cache_files(tmp.path(), &wanted).is_empty());
        for (ext, plain) in [
            ("gif", b"GIF89a123;".as_slice()),
            ("jpg", b"\xff\xd8\xff123\xff\xd9"),
            ("webp", b"RIFF\x08\0\0\0WEBPdata"),
            ("png", b"\x89PNG\r\n\x1a\nIEND\xaeB\x60\x82"),
        ] {
            for mask in [0, 0x27] {
                fs::write(&file, plain.iter().map(|b| b ^ mask).collect::<Vec<_>>())?;
                let bytes = read_local(&file, &keys, &[], plain.len() as u64)?;
                assert_eq!(bytes, plain);
                assert_eq!(magic(&bytes), Some(ext));
                assert!(read_local(&file, &keys, &[], plain.len() as u64 - 1).is_err());
            }
        }
        assert_eq!(cache_files(tmp.path(), &wanted)[&id].originals, [file]);
        assert!(parse_md5(&"0".repeat(33)).is_err());
        assert!(parse_md5(&"x".repeat(32)).is_err());
        Ok(())
    }

    #[test]
    fn sticker_dat_versions_allow_encryption_overhead() -> Result<()> {
        use aes::{
            cipher::{BlockEncrypt, KeyInit},
            Aes128,
        };
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("test.dat");
        let plain = b"GIF89a123456789;";
        for &version in b"12" {
            let key = if version == b'1' {
                b"cfcd208495d565ef"
            } else {
                b"0123456789abcdef"
            };
            let keys = image_dat::Keys::parse(Some(std::str::from_utf8(key)?), None)?;
            let mut data = b"\x07\x08V1\x08\x07\x10\0\0\0\0\0\0\0\0".to_vec();
            data[3] = version;
            let cipher = Aes128::new(key.into());
            for mut block in [*plain, [16; 16]] {
                cipher.encrypt_block((&mut block).into());
                data.extend(block);
            }
            fs::write(&file, data)?;
            assert_eq!(read_local(&file, &keys, &[], 16)?, plain);
        }
        Ok(())
    }

    #[test]
    fn sticker_message_urls_are_limited_to_cdn_hosts() {
        assert!(cdn_url("http://127.0.0.1:10000/x").is_none());
        assert!(cdn_url("https://a.qq.com.example.org/x").is_none());
        assert_eq!(
            cdn_url("http://wxapp.tc.qq.com/x").as_deref(),
            Some("https://wxapp.tc.qq.com/x")
        );
    }

    #[test]
    fn image_format_precedence_and_cdn_fallback() -> Result<()> {
        let url = Url::parse("https://vweixinf.tc.qq.com/stodownload.JPG?m=a")?;
        assert_eq!(extension(b"GIF89a", "image/png", &url), Some("gif"));
        assert_eq!(extension(b"RIFF1234WEBP", "image/gif", &url), Some("webp"));
        assert_eq!(
            extension(b"", "image/png; charset=binary", &url),
            Some("png")
        );
        assert_eq!(
            extension(b"", "application/octet-stream", &url),
            Some("jpg")
        );
        assert_eq!(extension(b"<html>", "text/html", &url), None);
        let urls = download_candidates(url.as_str())?;
        assert_eq!(urls[0], url);
        assert_eq!(urls[1].host_str(), Some("wxapp.tc.qq.com"));
        assert!(urls
            .iter()
            .any(|u| u.path() == "/stodownload.gif" && u.query() == Some("m=a")));
        Ok(())
    }
}
