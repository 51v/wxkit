use super::{
    article_xml::{elements, Element},
    contact::ContactBook,
    decode_wcdb_text,
};
use anyhow::Result;
use rusqlite::{types::ValueRef, Connection};
use serde::Serialize;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    io::Write,
};

pub const DB: &str = "sns/sns.db";
pub const COVERAGE: &str =
    "互动来自本机通知表 SnsMessage*，仅覆盖本地通知缓存，不代表完整评论列表。";

#[path = "sns_media.rs"]
pub mod media;

#[derive(Serialize)]
pub struct Feed {
    feed_id: String,
    username: String,
    display_name: String,
    create_time: i64,
    text: String,
    content_style: Option<i64>,
    link_title: Option<String>,
    link_url: Option<String>,
    location: Option<Location>,
    app_name: Option<String>,
    media: Vec<SnsMedia>,
    pack_info_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comments: Option<Vec<Notification>>,
}

#[derive(Serialize)]
struct Location {
    poi_name: Option<String>,
    city: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
}

#[derive(Serialize)]
struct SnsMedia {
    id: Option<String>,
    r#type: Option<i64>,
    title: Option<String>,
    description: Option<String>,
    url: Option<String>,
    thumb: Option<String>,
    md5: Option<String>,
    url_type: Option<String>,
    thumb_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_video: Option<Box<SnsMedia>>,
    #[serde(serialize_with = "redacted_index")]
    enc_idx: Option<String>,
    has_enc_key: bool,
    video_duration: Option<f64>,
    media_size: Option<MediaSize>,
    #[serde(skip)]
    original: Endpoint,
    #[serde(skip)]
    thumbnail: Endpoint,
    #[serde(skip)]
    low_band: Endpoint,
    #[serde(skip)]
    live_photo: Endpoint,
    #[serde(skip)]
    enc_key: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_path: Option<String>,
}

fn redacted_index<S: serde::Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    v.as_ref().map(|_| "[REDACTED]").serialize(s)
}

#[derive(Default)]
struct Endpoint {
    address: Option<String>,
    md5: Option<String>,
    video_md5: Option<String>,
    url_type: Option<String>,
    enc_idx: Option<String>,
    key: Option<u64>,
    token: Option<String>,
}

fn sensitive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase().replace(['-', '_'], "");
    lower.ends_with("key")
        || lower.ends_with("token")
        || matches!(
            lower.as_str(),
            "encidx" | "signature" | "sign" | "auth" | "ticket" | "secret" | "password"
        )
}

// 直接在输出副本上替换值，保留 XML、CDATA 和实体转义的结构。
pub(super) fn redact(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut start = 0;
    for (pos, delimiter) in input.match_indices(['=', '<']) {
        if pos < start {
            continue;
        }
        if delimiter == "<" {
            let tail = &input[pos + 1..];
            let name = tail
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                .next()
                .unwrap_or_default();
            if !name.is_empty() && sensitive(name) {
                if let Some((tag, content)) = tail.split_once('>') {
                    if !tag.trim_end().ends_with('/') {
                        if let Some(end) = content.find(&format!("</{name}>")) {
                            let from = input.len() - content.len();
                            out.push_str(&input[start..from]);
                            out.push_str("[REDACTED]");
                            start = from + end;
                        }
                    }
                }
            }
            continue;
        }
        let key = input[..pos]
            .trim_end()
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '%'))
            .next()
            .unwrap_or_default();
        if !sensitive(key)
            && !(key.contains('%')
                && url::form_urlencoded::parse(key.as_bytes()).any(|(k, _)| sensitive(&k)))
        {
            continue;
        }
        let tail = input[pos + 1..].trim_start();
        let quote = ["\"", "'", "&quot;", "&apos;"]
            .into_iter()
            .find(|q| tail.starts_with(q));
        let from = input.len() - tail.len() + quote.map_or(0, str::len);
        let rest = &input[from..];
        let len = match quote {
            Some(q) => rest.find(q),
            None => rest.find(|c: char| c.is_whitespace() || "&<>\"'#]".contains(c)),
        }
        .unwrap_or(rest.len());
        out.push_str(&input[start..from]);
        out.push_str("[REDACTED]");
        start = from + len;
    }
    out.push_str(&input[start..]);
    out
}

fn public_url(value: &str) -> String {
    let Some((base, query)) = value.split_once('?') else {
        return value.to_owned();
    };
    if url::form_urlencoded::parse(query.as_bytes()).any(|(k, _)| sensitive(&k)) {
        base.to_owned()
    } else {
        value.to_owned()
    }
}

#[derive(Serialize)]
struct MediaSize {
    width: Option<f64>,
    height: Option<f64>,
    total_size: Option<f64>,
}

#[derive(Serialize)]
pub struct Notification {
    local_id: i64,
    create_time: i64,
    r#type: i64,
    kind: &'static str,
    feed_id: i64,
    feed_id_u64: String,
    from_username: String,
    from_nickname: String,
    to_username: String,
    to_nickname: String,
    reply_to: Option<String>,
    content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw: Option<String>,
    del_status: i64,
    is_relative_me: i64,
}

#[derive(Clone, Copy)]
struct Node<'a> {
    xml: &'a str,
    nodes: &'a [Element<'a>],
    item: &'a Element<'a>,
}

impl<'a> Node<'a> {
    fn children(self) -> impl Iterator<Item = Self> {
        self.item.children.iter().map(move |&i| Self {
            item: &self.nodes[i],
            ..self
        })
    }

    fn child(self, name: &str) -> Option<Self> {
        self.children()
            .find(|n| n.item.name.eq_ignore_ascii_case(name))
    }

    fn field(self, name: &str) -> Option<String> {
        self.child(name)
            .and_then(|n| n.item.text(self.xml))
            .or_else(|| self.item.attribute(name))
    }

    fn number(self, name: &str) -> Option<f64> {
        self.field(name)?.parse().ok()
    }

    fn nested(self, name: &str) -> Option<Self> {
        self.child(name).or_else(|| {
            self.children()
                .filter(|n| !n.item.name.eq_ignore_ascii_case("LivePhoto"))
                .find_map(|n| n.nested(name))
        })
    }

    fn key(self) -> Option<u64> {
        self.field("key")?.parse().ok().filter(|&k| k != 0)
    }

    fn endpoint(self, names: &[&str]) -> Endpoint {
        for &name in names {
            if let Some(n) = self.nested(name) {
                if let Some(address) = n.item.text(self.xml).or_else(|| n.field("url")) {
                    return Endpoint {
                        address: Some(address),
                        md5: n.field("md5"),
                        video_md5: n.field("videomd5"),
                        url_type: n.item.attribute("type").or_else(|| n.field("url_type")),
                        enc_idx: n.field("enc_idx"),
                        key: n.key(),
                        token: n.field("token"),
                    };
                }
            }
            if let Some(address) = self.item.attribute(name) {
                return Endpoint {
                    address: Some(address),
                    ..Endpoint::default()
                };
            }
        }
        Endpoint::default()
    }

    fn collect_media(self, items: &mut Vec<SnsMedia>) {
        if self.item.name.eq_ignore_ascii_case("media") {
            items.push(self.media());
            return;
        }
        let before = items.len();
        for child in self.children() {
            child.collect_media(items);
        }
        if items.len() == before
            && [
                "coverUrl",
                "thumbUrl",
                "mediaType",
                "lowBandUrl",
                "LivePhoto",
            ]
            .iter()
            .any(|s| self.child(s).is_some() || self.item.attribute(s).is_some())
        {
            let item = self.media();
            if item.url.is_some() || item.thumb.is_some() {
                items.push(item);
            }
        }
    }

    fn media(self) -> SnsMedia {
        let original = self.endpoint(&["url", "coverUrl"]);
        let thumbnail = self.endpoint(&["thumb", "thumbUrl"]);
        let low_band = self.endpoint(&["lowBandUrl"]);
        let live_video = self
            .child("LivePhoto")
            .and_then(|n| n.child("liveMedia"))
            .map(|n| Box::new(n.media()));
        let live_photo = if live_video.is_none() {
            self.endpoint(&["LivePhoto"])
        } else {
            Endpoint::default()
        };
        let enc_key = self.nested("enc").and_then(Node::key);
        let primary = [&original, &low_band, &live_photo]
            .into_iter()
            .find(|e| e.address.is_some())
            .unwrap_or(&original);
        SnsMedia {
            id: self.field("id"),
            r#type: self
                .field("type")
                .or_else(|| self.field("mediaType"))
                .and_then(|t| t.parse().ok()),
            title: self.field("title"),
            description: self.field("description"),
            url: primary.address.as_deref().map(public_url),
            thumb: thumbnail.address.as_deref().map(public_url),
            md5: primary
                .md5
                .clone()
                .or_else(|| primary.video_md5.clone())
                .or_else(|| thumbnail.md5.clone())
                .or_else(|| self.field("md5")),
            live_video,
            thumb_type: thumbnail.url_type.clone(),
            url_type: primary
                .url_type
                .clone()
                .or_else(|| thumbnail.url_type.clone()),
            enc_idx: primary
                .enc_idx
                .clone()
                .or_else(|| thumbnail.enc_idx.clone()),
            has_enc_key: primary.key.or(thumbnail.key).or(enc_key).is_some(),
            video_duration: self.number("videoDuration").filter(|n| n.is_finite()),
            original,
            thumbnail,
            low_band,
            live_photo,
            enc_key,
            local_path: None,
            media_size: self
                .child("mediaSize")
                .or_else(|| self.child("size"))
                .map(|size| MediaSize {
                    width: size.number("width"),
                    height: size.number("height"),
                    total_size: size.number("totalSize"),
                }),
        }
    }
}

fn clean_xml(xml: &str) -> Cow<'_, str> {
    let mut result = String::new();
    let mut start = 0;
    for (i, _) in xml.match_indices("&#") {
        let rest = &xml[i + 2..];
        let (digits, radix) = rest
            .strip_prefix(['x', 'X'])
            .map_or((rest, 10), |s| (s, 16));
        let n = digits.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        if digits[n..].starts_with(';')
            && matches!(
                u32::from_str_radix(&digits[..n], radix),
                Ok(0..=8 | 11..=12 | 14..=31)
            )
        {
            result.push_str(&xml[start..i]);
            start = xml.len() - digits.len() + n + 1;
        }
    }
    if start == 0 {
        return Cow::Borrowed(xml);
    }
    result.push_str(&xml[start..]);
    Cow::Owned(result)
}

fn parse(xml: &str, tid: i64, user: String, book: &ContactBook) -> Option<Feed> {
    let cleaned = clean_xml(xml);
    let xml = cleaned.as_ref();
    let nodes = elements(xml)?;
    let item = nodes.iter().find(|n| n.name == "TimelineObject")?;
    let timeline = Node {
        xml,
        nodes: &nodes,
        item,
    };
    let obj = timeline
        .child("contentObj")
        .or_else(|| timeline.child("ContentObject"));
    let username = timeline.field("username").unwrap_or(user);
    let feed_id = timeline
        .field("id")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(tid as u64)
        .to_string();
    let mut media = Vec::new();
    obj.unwrap_or(timeline).collect_media(&mut media);
    Some(Feed {
        feed_id,
        display_name: book.name(&username).to_owned(),
        username,
        create_time: timeline.field("createTime")?.parse().ok()?,
        text: redact(&timeline.field("contentDesc").unwrap_or_default()),
        content_style: obj
            .and_then(|o| o.field("contentStyle").or_else(|| o.field("type")))
            .and_then(|s| s.parse().ok()),
        link_title: obj.and_then(|o| o.field("title")),
        link_url: obj
            .and_then(|o| o.field("contentUrl"))
            .map(|s| public_url(&s)),
        location: timeline.child("location").and_then(|loc| {
            let poi_name = loc.field("poiName").filter(|s| !s.trim().is_empty());
            let city = loc.field("city").filter(|s| !s.trim().is_empty());
            let latitude = loc
                .number("latitude")
                .filter(|v| (-90.0..=90.0).contains(v));
            let longitude = loc
                .number("longitude")
                .filter(|v| (-180.0..=180.0).contains(v));
            let located = matches!((latitude,longitude),(Some(a),Some(b)) if a!=0.0 || b!=0.0);
            (poi_name.is_some() || city.is_some() || located).then_some(Location {
                poi_name,
                city,
                latitude,
                longitude,
            })
        }),
        app_name: timeline
            .child("appInfo")
            .and_then(|app| app.field("appName")),
        media,
        pack_info_bytes: 0,
        raw: None,
        comments: None,
    })
}

pub struct Page {
    pub feed_id: Option<u64>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub offset: usize,
    pub limit: usize,
}

impl Page {
    fn contains(&self, time: i64) -> bool {
        self.since.is_none_or(|t| time >= t) && self.until.is_none_or(|t| time <= t)
    }
}

#[derive(Default)]
pub struct Timeline {
    pub feeds: Vec<Feed>,
    pub count: usize,
    pub latest: Option<i64>,
    pub xml_errors: usize,
    pub skipped_notification_tables: Vec<String>,
}

pub fn list(
    db: &Connection,
    book: &ContactBook,
    page: &Page,
    user: Option<&str>,
    keyword: Option<&str>,
    raw: bool,
    with_comments: bool,
) -> Result<Timeline> {
    let mut timeline = Timeline::default();
    let keyword = keyword.map(str::to_lowercase);
    let user = user
        .map(|s| {
            book.resolve_chat(s)
                .map_err(crate::cli::invalid_argument)
                .map(|c| c.map_or(s, |c| &c.username))
        })
        .transpose()?;
    let mut stmt = db.prepare("SELECT tid,user_name,content,pack_info_buf FROM SnsTimeLine")?;
    let mut rows = stmt.query([])?;
    // 时间在 XML 内，不能按有符号 tid 排序。只保留当前页及之前的结果。
    let mut newest = BTreeMap::new();
    while let Some(row) = rows.next()? {
        timeline.count += 1;
        let tid: i64 = row.get(0)?;
        let xml = decode_wcdb_text(row.get_ref(2)?, None);
        let Some(mut feed) = parse(&xml, tid, decode_wcdb_text(row.get_ref(1)?, None), book) else {
            timeline.xml_errors += 1;
            continue;
        };
        timeline.latest = timeline.latest.max(Some(feed.create_time));
        if !page.contains(feed.create_time)
            || user.is_some_and(|u| u != feed.username)
            || page
                .feed_id
                .is_some_and(|id| id.to_string() != feed.feed_id)
        {
            continue;
        }
        if let Some(word) = &keyword {
            if ![
                Some(&feed.text),
                feed.link_title.as_ref(),
                feed.link_url.as_ref(),
            ]
            .into_iter()
            .flatten()
            .chain(feed.media.iter().flat_map(|m| {
                [m.title.as_ref(), m.description.as_ref()]
                    .into_iter()
                    .flatten()
            }))
            .any(|s| s.to_lowercase().contains(word))
            {
                continue;
            }
        }
        feed.pack_info_bytes = match row.get_ref(3)? {
            ValueRef::Blob(b) | ValueRef::Text(b) => b.len(),
            _ => 0,
        };
        feed.raw = raw.then(|| redact(&xml));
        newest.insert((feed.create_time, tid as u64), feed);
        if newest.len() > page.offset.saturating_add(page.limit) {
            newest.pop_first();
        }
    }
    let mut feeds = Vec::new();
    let mut indices = HashMap::new();
    for ((_, tid), mut feed) in newest.into_iter().rev().skip(page.offset) {
        if with_comments {
            indices.insert(tid.to_string(), feeds.len());
            indices.insert(feed.feed_id.clone(), feeds.len());
            feed.comments = Some(Vec::new());
        }
        feeds.push(feed);
    }
    if with_comments {
        for notice in read_notifications(db, &mut timeline.skipped_notification_tables)? {
            if let Some(&i) = indices.get(&notice.feed_id_u64) {
                feeds[i].comments.get_or_insert_default().push(notice);
            }
        }
    }
    timeline.feeds = feeds;
    Ok(timeline)
}

fn read_notifications(db: &Connection, skipped: &mut Vec<String>) -> Result<Vec<Notification>> {
    let mut tables = db.prepare("SELECT name FROM main.sqlite_schema WHERE type='table' AND name LIKE 'SnsMessage%' ORDER BY name")?;
    let mut notices = Vec::new();
    for name in tables.query_map([], |row| row.get::<_, String>(0))? {
        let name = name?;
        let mut columns = db.prepare("SELECT lower(name) FROM pragma_table_info(?)")?;
        let columns = columns
            .query_map([&name], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !["local_id", "create_time", "type", "feed_id"]
            .iter()
            .all(|s| columns.iter().any(|c| c == s))
        {
            eprintln!("跳过字段不兼容的通知表 {name:?}");
            skipped.push(name);
            continue;
        }
        let optional = [
            "from_username",
            "from_nickname",
            "to_username",
            "to_nickname",
            "content",
            "del_status",
            "is_relative_me",
        ]
        .map(|s| {
            if columns.iter().any(|c| c == s) {
                s
            } else {
                "NULL"
            }
        })
        .join(",");
        let mut stmt = db.prepare(&format!(
            "SELECT local_id,create_time,type,feed_id,{optional} FROM main.\"{}\"",
            name.replace('"', "\"\"")
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let number = |i: usize| row.get::<_, Option<i64>>(i).map(Option::unwrap_or_default);
            let text = |i: usize| row.get_ref(i).map(|v| decode_wcdb_text(v, None));
            let ty = number(2)?;
            let feed_id = number(3)?;
            notices.push(Notification {
                local_id: number(0)?,
                create_time: number(1)?,
                r#type: ty,
                kind: match ty {
                    1 => "like",
                    2 => "comment",
                    _ => "other",
                },
                feed_id,
                feed_id_u64: (feed_id as u64).to_string(),
                from_username: text(4)?,
                from_nickname: text(5)?,
                to_username: text(6)?,
                to_nickname: text(7)?,
                reply_to: if ty == 2 {
                    [text(7)?, text(6)?].into_iter().find(|s| !s.is_empty())
                } else {
                    None
                },
                content: redact(&text(8)?),
                raw: None,
                del_status: number(9)?,
                is_relative_me: number(10)?,
            });
        }
    }
    notices.sort_by_key(|n| std::cmp::Reverse((n.create_time, n.local_id)));
    Ok(notices)
}

pub fn notifications(
    db: &Connection,
    page: &Page,
    kind: &str,
    raw: bool,
    skipped: &mut Vec<String>,
) -> Result<Vec<Notification>> {
    if page.limit == 0 {
        return Ok(Vec::new());
    }
    Ok(read_notifications(db, skipped)?
        .into_iter()
        .map(|mut n| {
            if raw {
                n.raw = Some(n.content.clone())
            }
            n
        })
        .filter(|n| page.contains(n.create_time) && (kind == "all" || n.kind == kind))
        .skip(page.offset)
        .take(page.limit)
        .collect())
}

impl Notification {
    fn annotation(&self) -> String {
        let mut note = String::new();
        if let Some(reply_to) = &self.reply_to {
            note.push_str(&format!(" 回复 {reply_to}"));
        }
        if self.del_status != 0 {
            note.push_str(" [已删除]");
        }
        note
    }
}
pub fn timestamp(seconds: Option<i64>) -> String {
    use time::{format_description::well_known::Rfc3339, OffsetDateTime};
    seconds
        .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
        .and_then(|t| t.format(&Rfc3339).ok())
        .unwrap_or_else(|| "未知".to_owned())
}

const STYLE: &str = r#"*{box-sizing:border-box}body{margin:auto;max-width:680px;color:#232d32;background:#f5f7f7;font:16px/1.6 system-ui,sans-serif;overflow-wrap:anywhere}
header{position:sticky;top:0;background:#f5f7f7;padding:12px 16px;z-index:1}h1{font-size:22px;margin:0 0 8px}
nav{display:flex;gap:8px}input,select{font:inherit;min-width:0;border:1px solid #bccaca;border-radius:8px;padding:6px;background:white;color:inherit}input{flex:1}select{max-width:40%}
article{background:white;padding:20px;margin:0 12px 12px;border-radius:12px}strong{color:#275d68}p{white-space:pre-wrap;margin:8px 0}
small,time{display:block;color:#57676b;font-size:13px}.grid{display:grid;grid-template-columns:repeat(3,1fr);gap:4px;margin:12px 0}
.grid img,.grid video{display:block;width:100%;aspect-ratio:1;object-fit:cover;border-radius:4px}.grid a:only-child,.grid video:only-child{grid-column:1/-1}
.grid a:only-child img,.grid video:only-child{aspect-ratio:auto;max-height:65vh;object-fit:contain}
footer{background:#f2f5f5;padding:6px 12px;font-size:14px;border-radius:6px}footer p{margin:4px 0}"#;
const SCRIPT: &str = r#"const search=document.querySelector('input'),author=document.querySelector('select'),posts=document.querySelectorAll('article');
function filter(){const word=search.value.trim().toLowerCase();for(const post of posts){post.hidden=(author.value!==''&&post.dataset.author!==author.value)||!post.textContent.toLowerCase().includes(word)}}
search.addEventListener('input',filter);author.addEventListener('change',filter);"#;

fn html(out: &mut impl Write, feeds: &[Feed]) -> Result<()> {
    use super::message::export::escape;
    writeln!(
        out,
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; base-uri 'none'; form-action 'none'; img-src 'self' file:; media-src 'self' file:; style-src 'sha256-hjlRAfz1sJhX4ils3DG1FTXMO+dgOND+0srhRlFoYiw='; script-src 'sha256-OmmJdo6TKstOOe1tsMUgrHlicwgBw8T3LrgKFFxRyZk='"><meta name="viewport" content="width=device-width,initial-scale=1"><title>朋友圈</title><style>{STYLE}</style></head><body>
<header><h1>朋友圈 · {} 条动态</h1><nav><input type="search" aria-label="搜索动态" placeholder="搜索动态"><select aria-label="作者"><option value="">全部作者</option>"#,
        feeds.len()
    )?;
    let authors: BTreeMap<_, _> = feeds
        .iter()
        .map(|f| (&f.username, &f.display_name))
        .collect();
    for (id, name) in authors {
        writeln!(
            out,
            r#"<option value="{}">{}</option>"#,
            escape(id),
            escape(name)
        )?;
    }
    writeln!(
        out,
        "</select></nav><small>{COVERAGE}</small></header><main>"
    )?;
    for feed in feeds {
        writeln!(
            out,
            r#"<article data-author="{}"><strong>{}</strong><time>{}</time><p>{}</p>"#,
            escape(&feed.username),
            escape(&feed.display_name),
            timestamp(Some(feed.create_time)),
            escape(&feed.text)
        )?;
        for text in [&feed.link_title, &feed.link_url, &feed.app_name]
            .into_iter()
            .flatten()
        {
            writeln!(out, "<p>{}</p>", escape(text))?;
        }
        if let Some(loc) = &feed.location {
            writeln!(
                out,
                "<small>{} {}</small>",
                escape(loc.city.as_deref().unwrap_or_default()),
                escape(loc.poi_name.as_deref().unwrap_or_default())
            )?;
        }
        if !feed.media.is_empty() {
            writeln!(out, r#"<div class="grid">"#)?;
            for m in feed
                .media
                .iter()
                .flat_map(|m| std::iter::once(m).chain(m.live_video.as_deref()))
            {
                let alt = escape(
                    m.description
                        .as_deref()
                        .or(m.title.as_deref())
                        .unwrap_or("媒体"),
                );
                if let Some(path) = &m.local_path {
                    let src = escape(path);
                    if path.ends_with(".mp4") {
                        writeln!(
                            out,
                            r#"<video controls preload="metadata" src="{src}"></video>"#
                        )?;
                    } else {
                        writeln!(
                            out,
                            r#"<a href="{src}" target="_blank" rel="noopener noreferrer"><img loading="lazy" alt="{alt}" src="{src}"></a>"#
                        )?;
                    }
                } else {
                    writeln!(out, "<small>{alt}（未下载）</small>")?;
                }
            }
            writeln!(out, "</div>")?;
        }
        if let Some(comments) = feed.comments.as_ref().filter(|c| !c.is_empty()) {
            writeln!(out, "<footer>")?;
            for c in comments {
                let name = if c.from_nickname.is_empty() {
                    &c.from_username
                } else {
                    &c.from_nickname
                };
                let text = if c.kind == "like" {
                    "赞了这条动态"
                } else {
                    &c.content
                };
                writeln!(
                    out,
                    "<p><strong>{}</strong> {}</p>",
                    escape(&format!("{name}{}", c.annotation())),
                    escape(text)
                )?;
            }
            writeln!(out, "</footer>")?;
        }
        writeln!(out, "</article>")?;
    }
    writeln!(out, "</main><script>{SCRIPT}</script></body></html>")?;
    Ok(())
}

pub fn export(out: &mut impl Write, feeds: &[Feed], format: &str) -> Result<()> {
    if format == "html" {
        return html(out, feeds);
    }
    for feed in feeds {
        if format == "jsonl" {
            serde_json::to_writer(&mut *out, feed)?;
            writeln!(out)?;
            continue;
        }
        writeln!(
            out,
            "## {} · {} · {}\n\n{}\n",
            feed.display_name, feed.create_time, feed.feed_id, feed.text
        )?;
        for value in [
            feed.link_title.as_ref(),
            feed.link_url.as_ref(),
            feed.app_name.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            writeln!(out, "{value}\n")?;
        }
        if let Some(loc) = &feed.location {
            writeln!(
                out,
                "{} {}\n",
                loc.city.as_deref().unwrap_or_default(),
                loc.poi_name.as_deref().unwrap_or_default()
            )?;
        }
        for media in feed
            .media
            .iter()
            .flat_map(|m| std::iter::once(m).chain(m.live_video.as_deref()))
        {
            if let Some(path) = &media.local_path {
                if path.ends_with(".mp4") {
                    writeln!(out, "[视频](<{path}>)\n")?;
                } else {
                    writeln!(out, "![媒体](<{path}>)\n")?;
                }
            } else if let Some(url) = media.url.as_ref().or(media.thumb.as_ref()) {
                writeln!(out, "- {url}")?;
            }
        }
        if let Some(comments) = &feed.comments {
            for comment in comments {
                writeln!(
                    out,
                    "- {}{} {}",
                    if comment.from_nickname.is_empty() {
                        &comment.from_username
                    } else {
                        &comment.from_nickname
                    },
                    comment.annotation(),
                    if comment.kind == "like" {
                        "赞了这条动态"
                    } else {
                        &comment.content
                    }
                )?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_redacted_without_mutating_endpoints() -> Result<()> {
        let xml = r#"<enc key = 'alpha'/><url enc_idx="bravo" AUTHKEY="charlie"><![CDATA[https://example.invalid/?token=delta&key=echo&ok=1]]></url><aeskey>foxtrot</aeskey>"#;
        let safe = redact(xml);
        assert_eq!(safe.matches("[REDACTED]").count(), 6);
        assert!(safe.contains("ok=1"));
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE SnsMessage(local_id,create_time,type,feed_id,content)")?;
        db.execute("INSERT INTO SnsMessage VALUES(1,2,2,3,?)", [xml])?;
        let page = Page {
            since: None,
            until: None,
            feed_id: None,
            limit: 1,
            offset: 0,
        };
        let n = notifications(&db, &page, "all", true, &mut Vec::new())?;
        assert_eq!(n[0].raw.as_deref(), Some(safe.as_str()));
        assert_eq!(
            db.query_row("SELECT content FROM SnsMessage", [], |r| r
                .get::<_, String>(0))?,
            xml
        );
        Ok(())
    }
    #[test]
    fn alternate_names_and_nested_titles() {
        let xml = r#"<TimelineObject><createTime>22</createTime><contentObj>
            <contentStyle>3</contentStyle><mediaList><media><title>单图</title>
            <mediaSize><width>40</width><height>80</height></mediaSize></media></mediaList>
            </contentObj><location><city>测试市</city></location></TimelineObject>"#;
        let feed = parse(xml, -1, "demo".to_owned(), &ContactBook::default()).unwrap();
        assert_eq!(feed.feed_id, u64::MAX.to_string());
        assert_eq!(feed.display_name, "demo");
        assert_eq!(feed.content_style, Some(3));
        assert!(feed.link_title.is_none());
        assert_eq!(
            feed.media[0].media_size.as_ref().unwrap().height,
            Some(80.0)
        );
        assert_eq!(feed.location.unwrap().city.as_deref(), Some("测试市"));
        assert!(parse("<broken>", 1, String::new(), &ContactBook::default()).is_none());
    }

    #[test]
    fn notification_tables_are_optional() -> Result<()> {
        let db = Connection::open_in_memory()?;
        let mut skipped = Vec::new();
        assert!(read_notifications(&db, &mut skipped)?.is_empty());
        db.execute_batch(
            "CREATE TABLE SnsMessageIndex(dummy);
          CREATE TABLE SnsMessage_tmp9(local_id,create_time,type,feed_id);
          INSERT INTO SnsMessage_tmp9 VALUES(4,1,9,-1);",
        )?;
        let rows = read_notifications(&db, &mut skipped)?;
        assert_eq!(skipped, ["SnsMessageIndex"]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "other");
        assert_eq!(rows[0].feed_id_u64, u64::MAX.to_string());
        Ok(())
    }
}
