use super::{Feed, SnsMedia};
use crate::platform::media_output;
use anyhow::{ensure, Context, Result};
use reqwest::{Client, Url};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    num::Wrapping,
    path::{Path, PathBuf},
    time::Duration,
};

const MAX: usize = 64 * 1024 * 1024;
const MP4_ENCRYPTED_PREFIX: usize = 128 * 1024;

fn mix(state: &mut [Wrapping<u64>; 8]) {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    a -= e;
    f ^= h >> 9;
    h += a;
    b -= f;
    g ^= a << 9;
    a += b;
    c -= g;
    h ^= b >> 23;
    b += c;
    d -= h;
    a ^= c << 15;
    c += d;
    e -= a;
    b ^= d >> 14;
    d += e;
    f -= b;
    c ^= e << 20;
    e += f;
    g -= c;
    d ^= f >> 17;
    f += g;
    h -= d;
    e ^= g << 14;
    g += h;
    *state = [a, b, c, d, e, f, g, h];
}

fn isaac64(bytes: &mut [u8], seed: u64) {
    // randinit(true)：第一轮加入种子，第二轮混入完整状态。
    let mut memory = [Wrapping(0u64); 256];
    let mut results = memory;
    results[0] = Wrapping(seed);
    let mut state = [Wrapping(0x9e3779b97f4a7c13u64); 8];
    for _ in 0..4 {
        mix(&mut state);
    }
    for round in 0..2 {
        for i in (0..256).step_by(8) {
            for j in 0..8 {
                state[j] += if round == 0 {
                    results[i + j]
                } else {
                    memory[i + j]
                };
            }
            mix(&mut state);
            memory[i..i + 8].copy_from_slice(&state);
        }
    }
    let [mut a, mut b, mut c] = [Wrapping(0u64); 3];
    for chunk in bytes.chunks_mut(2048) {
        c += Wrapping(1);
        b += c;
        for i in 0..256 {
            let x = memory[i];
            a = match i % 4 {
                0 => !(a ^ (a << 21)),
                1 => a ^ (a >> 5),
                2 => a ^ (a << 12),
                _ => a ^ (a >> 33),
            } + memory[(i + 128) & 255];
            let y = memory[((x.0 >> 3) & 255) as usize] + a + b;
            memory[i] = y;
            b = memory[((y.0 >> 11) & 255) as usize] + x;
            results[i] = b;
        }
        for (part, word) in chunk.chunks_mut(8).zip(results.iter().rev()) {
            for (byte, mask) in part.iter_mut().zip(word.0.to_be_bytes()) {
                *byte ^= mask;
            }
        }
    }
}

#[derive(Debug)]
struct External;
impl std::fmt::Display for External {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("外部媒体")
    }
}

fn request(item: &SnsMedia, thumb: bool) -> Result<(Url, Option<u64>)> {
    let endpoint = if thumb && item.thumbnail.address.is_some() {
        &item.thumbnail
    } else {
        [
            &item.original,
            &item.low_band,
            &item.live_photo,
            &item.thumbnail,
        ]
        .into_iter()
        .find(|e| e.address.is_some())
        .context("缺少媒体地址")?
    };
    let mut url = Url::parse(endpoint.address.as_deref().context("缺少媒体地址")?)
        .map_err(|_| anyhow::Error::msg(External))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url.domain().is_some_and(|host| {
                matches!(
                    host,
                    "mmsns.hk.wechat.com" | "mmsns.c2c.wechat.com" | "snsvideo.c2c.wechat.com"
                ) || [".qpic.cn", ".video.qq.com", ".tc.qq.com", ".qlogo.cn"]
                    .iter()
                    .any(|suffix| {
                        host.ends_with(suffix) && host.split('.').all(|label| !label.is_empty())
                    })
            }),
        External
    );
    url.set_scheme("https")
        .map_err(|_| anyhow::anyhow!("无效的媒体协议"))?;
    url.set_fragment(None);
    if let Some(token) = endpoint.token.as_deref().filter(|v| !v.is_empty()) {
        let idx = endpoint
            .enc_idx
            .as_deref()
            .filter(|s| !s.is_empty() && *s != "0")
            .unwrap_or("1");
        let other = url
            .query_pairs()
            .into_owned()
            .filter(|(k, _)| k != "token" && k != "idx")
            .collect::<Vec<_>>();
        url.set_query(None);
        url.query_pairs_mut()
            .extend_pairs(other)
            .append_pair("token", token)
            .append_pair("idx", idx);
    }
    Ok((url, endpoint.key.or(item.enc_key).or(item.original.key)))
}

fn format(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        match &bytes[8..12] {
            b"isom" | b"iso2" | b"iso5" | b"iso6" | b"mp41" | b"mp42" | b"avc1" | b"M4V "
            | b"qt  " | b"dash" | b"MSNV" | b"3gp4" | b"3gp5" | b"f4v " => Some("mp4"),
            b"heic" | b"heix" | b"hevc" | b"hevx" => Some("heic"),
            b"mif1" | b"msf1" => Some("heif"),
            b"avif" | b"avis" => Some("avif"),
            _ => None,
        }
    } else {
        None
    }
}

fn decrypt_media(data: &mut [u8], key: u64) {
    // 先在副本上识别格式，避免改写 MP4 的明文尾部或重置图片的密钥流。
    if data.len() > MP4_ENCRYPTED_PREFIX {
        let mut header = [0; 16];
        header.copy_from_slice(&data[..16]);
        isaac64(&mut header, key);
        if format(&header) == Some("mp4") {
            return isaac64(&mut data[..MP4_ENCRYPTED_PREFIX], key);
        }
    }
    isaac64(data, key);
}

struct Download {
    data: Vec<u8>,
    format: &'static str,
    decrypted: bool,
}

#[cfg(test)]
thread_local! {
    pub(crate) static MOCK: std::cell::Cell<Option<std::net::SocketAddrV4>> = const { std::cell::Cell::new(None) };
}

#[derive(Debug)]
struct Transport(String);
impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

async fn fetch(client: &Client, url: Url, key: Option<u64>) -> Result<Download> {
    #[cfg(test)]
    let url = if let Some(addr) = MOCK.get() {
        assert!(addr.ip().is_loopback());
        Url::parse(&format!(
            "http://{addr}{}",
            &url[url::Position::BeforePath..]
        ))?
    } else {
        url
    };
    let mut attempt = 0;
    let mut response = loop {
        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|_| anyhow::Error::msg(Transport("媒体请求失败".into())))?;
        if attempt == 2
            || !(response.status().as_u16() == 429 || response.status().is_server_error())
        {
            break response;
        }
        drop(response);
        tokio::time::sleep(Duration::from_millis(200 << attempt)).await;
        attempt += 1;
    };
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        Transport(format!("媒体请求失败 HTTP {}", response.status().as_u16()))
    );
    ensure!(
        response.content_length().is_none_or(|n| n <= MAX as u64),
        "媒体超过 64 MiB"
    );
    let encrypted = response.headers().contains_key("x-enc");
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::Error::msg(Transport("媒体传输中断".into())))?
    {
        ensure!(chunk.len() <= MAX - data.len(), "媒体超过 64 MiB");
        data.extend_from_slice(&chunk);
    }
    let decrypted = encrypted || (format(&data).is_none() && key.is_some());
    if decrypted {
        decrypt_media(&mut data, key.context("缺少媒体解密密钥")?);
    }
    let format = format(&data).context("媒体格式或解密校验失败")?;
    crate::domain::image_dat::validate(format, &data)?;
    Ok(Download {
        data,
        format,
        decrypted,
    })
}

async fn download(client: &Client, mut url: Url, key: Option<u64>) -> Result<Download> {
    let result = fetch(client, url.clone(), key).await;
    if result.as_ref().is_err_and(|e| e.is::<Transport>())
        && url
            .domain()
            .is_some_and(|s| s.ends_with(".qpic.cn") && s != "mmsns.qpic.cn")
    {
        url.set_host(Some("mmsns.qpic.cn"))?;
        return fetch(client, url, key).await.or(result);
    }
    result
}

#[derive(Serialize, Clone, Default)]
pub struct Receipt {
    feed_id: String,
    degraded_to_thumb: bool,
    primary_error: Option<String>,
    index: usize,
    live_video: bool,
    skipped_external: bool,
    path: Option<PathBuf>,
    format: Option<&'static str>,
    decrypted: bool,
    bytes: usize,
    error: Option<String>,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub media_saved: usize,
    pub media_decrypted: usize,
    pub media_failed: usize,
    pub media_skipped_external: usize,
    pub items: Vec<Receipt>,
}

fn persist(
    root: &Path,
    dir: &Path,
    name: &str,
    file: Download,
    overwrite: bool,
) -> Result<Receipt> {
    let path = dir.join(format!("{name}.{}", file.format));
    ensure!(media_output(root, &path)? == path, "媒体目标路径无效");
    fs::create_dir_all(dir)?;
    ensure!(media_output(root, dir)? == dir, "媒体目录已变化");
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&file.data)?;
    ensure!(media_output(root, &path)? == path, "媒体路径已变化");
    if overwrite {
        tmp.persist(&path)?;
    } else {
        tmp.persist_noclobber(&path)?;
    }
    Ok(Receipt {
        path: Some(path),
        format: Some(file.format),
        decrypted: file.decrypted,
        bytes: file.data.len(),
        ..Receipt::default()
    })
}

pub fn save(
    root: &Path,
    feeds: &mut [Feed],
    out: &Path,
    thumb: bool,
    overwrite: bool,
    export: bool,
) -> Result<Report> {
    let out = media_output(root, out)?;
    let (dir, prefix) = if export {
        let name = format!(
            "{}_media",
            out.file_stem()
                .and_then(|s| s.to_str())
                .context("导出文件名无效")?
        );
        let dir = out.with_file_name(&name);
        ensure!(media_output(root, &dir)? == dir, "媒体目录无效");
        let prefix: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
        (dir, prefix.replace('+', "%20"))
    } else {
        (out, String::new())
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = cdn_client()?;
    let mut report = Report::default();
    let mut cache = HashMap::new();
    let mut jobs = Vec::new();
    for (fi, feed) in feeds.iter().enumerate() {
        for (index, photo) in feed.media.iter().enumerate() {
            for (live, item) in [(false, Some(photo)), (true, photo.live_video.as_deref())] {
                let Some(item) = item else { continue };
                let primary = if feed.content_style == Some(3) {
                    Err(anyhow::Error::msg(External))
                } else {
                    request(item, thumb)
                };
                let fallback = if !thumb
                    && !live
                    && feed.content_style != Some(3)
                    && item.thumbnail.address.is_some()
                    && item.original.address != item.thumbnail.address
                {
                    request(item, true)
                        .ok()
                        .filter(|(url, _)| primary.as_ref().ok().is_none_or(|(u, _)| url != u))
                } else {
                    None
                };
                let mut cell = std::rc::Rc::new(tokio::sync::OnceCell::<Receipt>::new());
                if export {
                    if let Ok(id) = &primary {
                        cell = cache
                            .entry((id.clone(), fallback.clone()))
                            .or_insert(cell)
                            .clone();
                    }
                }
                jobs.push((
                    fi,
                    index,
                    live,
                    feed.feed_id.clone(),
                    primary,
                    fallback,
                    cell,
                ));
            }
        }
    }
    let jobs = std::cell::RefCell::new(jobs.into_iter().enumerate());
    let worker = || async {
        let mut results = vec![];
        loop {
            let Some((order, (fi, index, live, feed_id, primary, fallback, cell))) =
                jobs.borrow_mut().next()
            else {
                break;
            };
            let mut receipt = cell
                .get_or_init(|| async {
                    let mut row = Receipt::default();
                    let first = match primary {
                        Ok((url, key)) => download(&client, url, key).await,
                        Err(e) => Err(e),
                    };
                    let result = match (first, fallback) {
                        (Err(e), Some((url, key))) => {
                            row.primary_error = Some(e.to_string());
                            let file = download(&client, url, key).await;
                            row.degraded_to_thumb = file.is_ok();
                            file
                        }
                        (other, _) => other,
                    };
                    let saved = result.and_then(|file| {
                        let name = if export {
                            format!("{:x}", Sha256::digest(&file.data))
                        } else {
                            format!(
                                "{feed_id}_{index}{}{}",
                                if live { "_live" } else { "" },
                                if thumb || row.degraded_to_thumb {
                                    "_thumb"
                                } else {
                                    ""
                                }
                            )
                        };
                        persist(root, &dir, &name, file, overwrite)
                    });
                    match saved {
                        Ok(mut saved) => {
                            saved.primary_error = row.primary_error;
                            saved.degraded_to_thumb = row.degraded_to_thumb;
                            saved
                        }
                        Err(e) => {
                            if e.is::<External>() {
                                row.skipped_external = true
                            } else {
                                row.error = Some(e.to_string())
                            }
                            row
                        }
                    }
                })
                .await
                .clone();
            receipt.feed_id = feed_id;
            receipt.index = index;
            receipt.live_video = live;
            results.push((order, fi, receipt));
        }
        results
    };
    let (mut rows, b, c, d) =
        rt.block_on(async { tokio::join!(worker(), worker(), worker(), worker()) });
    rows.extend(b);
    rows.extend(c);
    rows.extend(d);
    rows.sort_by_key(|r| r.0);
    for (_, fi, receipt) in rows {
        if export {
            if let Some(path) = &receipt.path {
                let name = path
                    .file_name()
                    .context("媒体文件名无效")?
                    .to_string_lossy();
                let photo = &mut feeds[fi].media[receipt.index];
                let item = if receipt.live_video {
                    photo.live_video.as_deref_mut().context("缺少视频")?
                } else {
                    photo
                };
                item.local_path = Some(format!("{prefix}/{name}"));
            }
        }
        report.media_saved += usize::from(receipt.path.is_some());
        report.media_decrypted += usize::from(receipt.decrypted);
        report.media_failed += usize::from(receipt.error.is_some());
        report.media_skipped_external += usize::from(receipt.skipped_external);
        report.items.push(receipt);
    }
    Ok(report)
}

fn cdn_client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .user_agent("MicroMessenger Client")
        .timeout(Duration::from_secs(30))
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::Cli,
        domain::{contact::ContactBook, sns::parse},
    };
    use clap::Parser;
    use std::io::{BufRead, BufReader};

    #[test]
    fn bmff_and_truncated_images() {
        for brand in [
            b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1", b"avif", b"avis",
        ] {
            let mut data = b"0000ftyp".to_vec();
            data.extend_from_slice(brand);
            data.resize(MP4_ENCRYPTED_PREFIX + 8, 7);
            let plain = data.clone();
            isaac64(&mut data, 7);
            decrypt_media(&mut data, 7);
            assert!(data == plain);
            assert!(matches!(format(&data), Some("heic" | "heif" | "avif")));
        }
        assert_eq!(format(b"0000ftypfake"), None);
        for bytes in [
            b"GIF89atest".as_slice(),
            b"\xff\xd8\xff12345678",
            b"\x89PNG\r\n\x1a\nxxxx",
            b"RIFF\x10\0\0\0WEBPdata",
        ] {
            assert!(crate::domain::image_dat::validate(format(bytes).unwrap(), bytes).is_err());
        }
    }

    #[test]
    fn live_video_cache_and_external() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("source");
        fs::create_dir(&root)?;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let std::net::SocketAddr::V4(addr) = listener.local_addr()? else {
            unreachable!()
        };
        MOCK.set(Some(addr));
        let seed = u64::from(addr.port());
        let xml = format!(
            r#"<TimelineObject><createTime>9</createTime><contentObj><type>1</type><media>
        <url type="2">https://mmsns.hk.wechat.com/mock</url><thumb type="4">https://mmsns.c2c.wechat.com/small</thumb>
        <LivePhoto><liveMedia><url type="6">https://snsvideo.c2c.wechat.com/live</url>
        <thumb type="5">https://mmsns.c2c.wechat.com/mock</thumb><enc key="{seed}"/></liveMedia></LivePhoto></media></contentObj></TimelineObject>"#
        );
        let mut feeds: Vec<_> = (0..5)
            .map(|id| parse(&xml, id, String::new(), &ContactBook::default()).unwrap())
            .collect();
        let item = &feeds[0].media[0];
        assert_eq!(item.url_type.as_deref(), Some("2"));
        assert_eq!(item.thumb_type.as_deref(), Some("4"));
        assert!(request(item, true)?.1.is_none());
        let live = item.live_video.as_ref().unwrap();
        assert_eq!(live.thumb_type.as_deref(), Some("5"));
        assert!(request(live, false)?.1 == Some(seed));
        let other = feeds[3].media[0].live_video.as_mut().unwrap();
        other.enc_key = Some(seed + 1);
        other.original.address = Some("https://snsvideo.c2c.wechat.com/other".into());
        feeds[4].content_style = Some(3);
        let server = std::thread::spawn(move || -> Result<()> {
            let mut retry = true;
            for _ in 0..5 {
                let (mut socket, _) = listener.accept()?;
                let mut head = String::new();
                let mut reader = BufReader::new(&socket);
                while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head)? != 0 {}
                let data = if head.starts_with("GET /mock ") {
                    if retry {
                        retry = false;
                        socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
                        continue;
                    }
                    b"GIF89abad".to_vec()
                } else if head.starts_with("GET /small ") {
                    b"GIF89aok;".to_vec()
                } else {
                    let mut data = b"0000ftypmp42sample".to_vec();
                    isaac64(
                        &mut data,
                        if head.starts_with("GET /live ") {
                            seed
                        } else {
                            seed + 1
                        },
                    );
                    data
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                )?;
                socket.write_all(&data)?;
            }
            Ok(())
        });
        let report = save(
            &root,
            &mut feeds,
            &tmp.path().join("export.html"),
            false,
            true,
            true,
        )?;
        server.join().unwrap()?;
        assert_eq!(
            (
                report.media_saved,
                report.media_decrypted,
                report.media_failed,
                report.media_skipped_external
            ),
            (8, 4, 0, 2)
        );
        assert!(report.items[0].degraded_to_thumb && report.items[0].primary_error.is_some());
        assert_eq!(report.items[2].feed_id, feeds[1].feed_id);
        assert!(report.items[1].live_video);
        assert!(fs::read(report.items[1].path.as_ref().unwrap())? == b"0000ftypmp42sample");
        let mut html = Vec::new();
        super::super::export(&mut html, &feeds, "html")?;
        assert!(String::from_utf8(html)?.contains(".mp4"));
        Ok(())
    }

    #[test]
    fn decrypt_media_large_mp4_preserves_plain_tail() {
        let mut plain =
            b"\x00\x00\x00\x14ftypisom\x00\x00\x00\x00isom\x00\x00\x00\x00mdat".to_vec();
        plain.resize(140_003, 0x5a);
        let mut data = plain.clone();
        isaac64(&mut data[..131_072], 42);

        decrypt_media(&mut data, 42);
        assert_eq!(format(&data), Some("mp4"));
        assert!(data[..131_072] == plain[..131_072]);
        assert!(data[131_072..] == plain[131_072..]);
    }

    #[test]
    fn decrypt_media_large_jpeg_decrypts_entire_file() {
        let mut plain = b"\xff\xd8\xff".to_vec();
        plain.resize(140_003, 0x5a);
        plain.extend([0xff, 0xd9]);
        let mut data = plain.clone();
        isaac64(&mut data, 42);

        decrypt_media(&mut data, 42);
        assert_eq!(format(&data), Some("jpg"));
        assert!(data == plain);
    }

    #[test]
    fn request_policy_and_endpoint_attributes() {
        let seed = u64::MAX - 15;
        let xml = format!(
            r#"<TimelineObject><createTime>7</createTime><media>
          <url key="0" token="a/b" enc_idx="0" url_type="2" md5="digest">http://synthetic.qpic.cn/demo/0?size=full</url>
          <thumb key="{}" token="tiny" enc_idx="2" videomd5="thumbdigest">https://synthetic.qpic.cn/demo/150</thumb>
          <enc key="{seed}"/></media></TimelineObject>"#,
            seed - 1
        );
        let mut item = parse(&xml, 0, String::new(), &ContactBook::default())
            .unwrap()
            .media
            .remove(0);
        let (url, key) = request(&item, false).unwrap();
        assert!(key == Some(seed));
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.path(), "/demo/0");
        assert!(url.query() == Some("size=full&token=a%2Fb&idx=1"));
        let (url, key) = request(&item, true).unwrap();
        assert!(key == Some(seed - 1));
        assert_eq!(url.path(), "/demo/150");
        assert!(url.query() == Some("token=tiny&idx=2"));
        assert_eq!(item.thumbnail.video_md5.as_deref(), Some("thumbdigest"));
        item.original.key = Some(seed - 2);
        assert!(request(&item, false).unwrap().1 == Some(seed - 2));
        for bad in [
            "http://127.0.0.1",
            "https://test.qpic.cn.invalid",
            "https://foo@fake.tc.qq.com",
            "https://fake.qlogo.cn:81",
            "ftp://fake.video.qq.com",
            "file:///test",
        ] {
            item.original.address = Some(bad.into());
            assert!(request(&item, false).is_err());
        }
    }

    #[test]
    fn redirects_size_limit_and_video_policy() -> Result<()> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let std::net::SocketAddr::V4(addr) = listener.local_addr()? else {
            unreachable!()
        };
        MOCK.set(Some(addr));
        let server = std::thread::spawn(move || -> Result<()> {
            for reply in [
                "302 Found\r\nLocation: /refused\r\nContent-Length: 0",
                "200 OK\r\nContent-Length: 67108865",
                "200 OK\r\nContent-Length: 6",
                "503 Unavailable\r\nContent-Length: 0",
                "200 OK\r\nContent-Length: 8",
            ] {
                let (mut socket, _) = listener.accept()?;
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut reader = BufReader::new(&socket);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head)? != 0 {}
                assert!(head.starts_with("GET /test "));
                write!(
                    socket,
                    "HTTP/1.1 {reply}\r\nConnection: close\r\n\r\nGIF89ax;"
                )?;
            }
            Ok(())
        });
        let client = cdn_client()?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        for reason in ["302", "64 MiB", "结构不完整"] {
            let url = Url::parse(if reason == "302" {
                "https://synthetic.video.qq.com/test"
            } else {
                "https://test.qpic.cn/test"
            })?;
            let err = rt
                .block_on(download(&client, url, None))
                .err()
                .context("预期拒绝响应")?;
            assert!(err.to_string().contains(reason));
        }
        let url = Url::parse("https://synthetic.qpic.cn/test")?;
        let file = rt.block_on(download(&client, url, None))?;
        assert_eq!(file.format, "gif");
        assert!(!file.decrypted);
        server.join().unwrap()?;
        Ok(())
    }

    // 子进程单独设置缓存和账号目录，避免影响同时运行的测试。
    #[test]
    fn sns_cli_mock_download() -> Result<()> {
        let Some(home) = std::env::var_os("WXKIT_MOCK_HOME") else {
            let temp = tempfile::tempdir()?;
            let result = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", std::thread::current().name().unwrap()])
                .env("WXKIT_MOCK_HOME", temp.path())
                .env("HOME", temp.path())
                .env("USERPROFILE", temp.path())
                .env("XDG_DATA_HOME", temp.path())
                .env("XDG_CACHE_HOME", temp.path())
                .env("LOCALAPPDATA", temp.path())
                .output()?;
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            return Ok(());
        };
        let home = PathBuf::from(home);
        let root = home.join("xwechat_files");
        let dbdir = root.join("demo/db_storage/sns");
        fs::create_dir_all(&dbdir)?;
        let path = dbdir.join("sns.db");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let std::net::SocketAddr::V4(addr) = listener.local_addr()? else {
            unreachable!()
        };
        MOCK.set(Some(addr));
        let seed = u64::from(addr.port()).rotate_left(37);
        let xml = format!(
            r#"<TimelineObject><createTime>7</createTime><contentDesc>&lt;script&gt;&#0;测试</contentDesc><ContentObject><mediaList><media>
          <url key="{seed}" token="opaque" enc_idx="0">http://synthetic.qpic.cn/mock/0</url>
          <thumb key="{}">https://synthetic.qpic.cn/mock/150</thumb></media></mediaList></ContentObject></TimelineObject>"#,
            seed + 1
        );
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE SnsTimeLine(tid,user_name,content,pack_info_buf);
          CREATE TABLE SnsMessage_mock(local_id,create_time,type,feed_id,content);
          INSERT INTO SnsMessage_mock VALUES(1,8,2,1,'评论<demo>');",
        )?;
        for id in [1, 2] {
            db.execute(
                "INSERT INTO SnsTimeLine VALUES(?1,'demo',?2,NULL)",
                rusqlite::params![id, xml],
            )?;
        }
        drop(db);
        let original = fs::read(&path)?;
        let mut plain = b"\xff\xd8\xff".to_vec();
        plain.resize(140_003, 123);
        plain.extend([0xff, 0xd9]);
        let mut encrypted = plain.clone();
        isaac64(&mut encrypted, seed);
        let server = std::thread::spawn(move || -> Result<()> {
            for index in 0..4 {
                let (mut socket, _) = listener.accept()?;
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut reader = BufReader::new(&socket);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head)? != 0 {}
                assert!(head
                    .to_lowercase()
                    .contains("user-agent: micromessenger client"));
                let mut small = b"GIF89asmall;".to_vec();
                isaac64(&mut small, seed + 1);
                let data = if index == 1 {
                    assert!(head.starts_with("GET /mock/150 "));
                    &small
                } else {
                    assert!(head.starts_with("GET /mock/0?token=opaque&idx=1 "));
                    &encrypted
                };
                write!(socket,"HTTP/1.1 200 OK\r\nx-Enc: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",data.len())?;
                socket.write_all(data)?;
            }
            Ok(())
        });
        let run = |args: &[&str]| -> Result<serde_json::Value> {
            let cli =
                Cli::try_parse_from(["wxkit", "sns"].into_iter().chain(args.iter().copied()))?;
            let output = cli.http_json(Some(&root), Some("demo"))?;
            assert!(!String::from_utf8_lossy(&output).contains("opaque"));
            Ok(serde_json::from_slice(&output)?)
        };
        let dir = home.join("media");
        let args = ["media", "--feed-id", "1", "--out", dir.to_str().unwrap()];
        let rows = run(&args)?;
        assert_eq!(rows[0]["decrypted"], true);
        assert!(fs::read(rows[0]["path"].as_str().unwrap())? == plain);
        let rows = run(&[args.as_slice(), &["--thumb"]].concat())?;
        assert_eq!(
            fs::read(rows[0]["path"].as_str().unwrap())?,
            b"GIF89asmall;"
        );
        for ext in ["html", "md"] {
            let out = home.join(format!("feed {ext}.{ext}"));
            let report = run(&[
                "export",
                "--format",
                ext,
                "--out",
                out.to_str().unwrap(),
                "--media",
            ])?;
            assert_eq!(report["media_saved"], 2);
            assert_eq!(report["media_failed"], 0);
            assert_eq!(report["media_decrypted"], 2);
            let text = fs::read_to_string(out)?;
            let relative = format!("feed%20{ext}_media/{:x}.jpg", Sha256::digest(&plain));
            assert_eq!(
                text.matches(&relative).count(),
                if ext == "html" { 4 } else { 2 }
            );
            assert!(fs::read(home.join(relative.replace("%20", " ")))? == plain);
            assert!(!text.contains("opaque"));
            if ext == "html" {
                assert!(
                    text.contains("&lt;script&gt;测试")
                        && text.contains("评论&lt;demo&gt;")
                        && text.contains("default-src 'none'")
                );
            } else {
                assert!(text.contains("![媒体](<"));
            }
        }
        server.join().unwrap()?;
        assert!(fs::read(path)? == original);
        Ok(())
    }

    #[test]
    fn zero_seed_and_refills() {
        let mut stream = vec![0; 4096 + 19];
        isaac64(&mut stream, 0);
        for (pos, vector) in [
            (0, "9d39247e33776d412af7398005aaa5c7"),
            (2048, "7f9b6af1ebf78baf58627e1a149bba21"),
            (4096, "001f837cc73505241877b51e57a764d5"),
        ] {
            assert_eq!(hex::encode(&stream[pos..pos + 16]), vector);
        }
        isaac64(&mut stream, 0);
        assert!(stream.iter().all(|&b| b == 0));
    }
}
