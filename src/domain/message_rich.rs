use super::{element, tag_text};
use crate::domain::{article_xml::elements, sns::redact};
use serde_json::{json, Value};

pub(super) fn forwarded(body: &str) -> Vec<Value> {
    let Some(record) = element(body, "recorditem") else {
        return vec![];
    };
    let xml = if record.starts_with('<') && !record.starts_with("<![CDATA[") {
        record.to_owned()
    } else {
        tag_text(body, "recorditem").unwrap_or_default()
    };
    let Some(nodes) = elements(&xml) else {
        return vec![];
    };
    let Some(list) = nodes.iter().find(|n| n.name == "datalist") else {
        return vec![];
    };
    let mut items = Vec::new();
    for n in list
        .children
        .iter()
        .map(|&i| &nodes[i])
        .filter(|n| n.name == "dataitem")
    {
        let field = |names: &[&str]| {
            names.iter().find_map(|name| {
                n.children
                    .iter()
                    .map(|&i| &nodes[i])
                    .find(|c| c.name == *name)?
                    .text(&xml)
            })
        };
        let ty = n
            .attribute("datatype")
            .or_else(|| field(&["datatype"]))
            .and_then(|s| s.parse::<u32>().ok());
        let title = field(&["datatitle", "title"]);
        let filename = field(&["filename", "datafilename"])
            .or_else(|| title.clone().filter(|_| ty == Some(8)));
        items.push(json!({
            "sender":field(&["sourcename","fromusr","sender"]),
            "time":field(&["sourcetime","srcMsgCreateTime","createtime"]),
            "type":ty,"content":field(&["datadesc","content","desc"]),
            "title":title,"filename":filename,
            "size_bytes":field(&["datasize","totallen","size"]).and_then(|s|s.parse::<u64>().ok())
        }));
    }
    items
}

pub(super) fn meta(kind: &str, body: &str) -> Option<Value> {
    let mut value = match kind {
        "video_channel" => {
            let nodes = elements(body)?;
            let feed = nodes
                .iter()
                .find(|n| n.name.eq_ignore_ascii_case("finderFeed"))?;
            let field = |name: &str| {
                feed.children
                    .iter()
                    .map(|&i| &nodes[i])
                    .find(|n| n.name.eq_ignore_ascii_case(name))?
                    .text(body)
            };
            // 微信标识可能超过 JavaScript 的安全整数范围，保留原字符串。
            json!({"feed_id":field("objectId").or_else(||field("id")),
                "author":field("nickname"),"username":field("username"),
                "title":field("title").or_else(||tag_text(body,"title")),
                "desc":field("desc"),"create_time":field("createtime").and_then(|t|t.parse::<i64>().ok())})
        }
        "miniprogram" => {
            let app = element(body, "weappinfo")?;
            json!({"title":tag_text(body,"title"),"app_id":tag_text(app,"appid"),
                "username":tag_text(app,"username"),"name":tag_text(body,"sourcedisplayname")})
        }
        "quote" => {
            let r = element(body, "refermsg")?;
            json!({"display_name":tag_text(r,"displayname"),"username":tag_text(r,"chatusr").or_else(||tag_text(r,"fromusr")),"content":tag_text(r,"content"),"server_id":tag_text(r,"svrid").and_then(|s|s.parse::<i64>().ok())})
        }
        "link" => {
            json!({"title":tag_text(body,"title"),"desc":tag_text(body,"des").or_else(||tag_text(body,"desc")),"url":tag_text(body,"url").map(|u|redact(&u)),"source":tag_text(body,"sourcedisplayname").or_else(||tag_text(body,"appname")).or_else(||tag_text(body,"sourceusername"))})
        }
        "card" | "location" | "video" | "emoji" => {
            let nodes = elements(body)?;
            let tag = match kind {
                "card" => "msg",
                "video" => "videomsg",
                _ => kind,
            };
            let n = nodes.iter().find(|n| n.name == tag)?;
            let a = |k: &str| n.attribute(k);
            let num = |k: &str| a(k)?.parse::<u64>().ok();
            let coord = |k: &str| a(k)?.parse::<f64>().ok();
            match kind {
                "location" => {
                    json!({"label":a("label"),"poiname":a("poiname"),"lat":coord("x").or_else(||coord("lat")),"lng":coord("y").or_else(||coord("lng"))})
                }
                "card" => {
                    json!({"nickname":a("nickname"),"username":a("username"),"alias":a("alias")})
                }
                "video" => {
                    json!({"duration_secs":num("playlength").or_else(||num("duration")),"size_bytes":num("length").or_else(||num("size"))})
                }
                _ => json!({"md5":a("md5"),"width":num("width"),"height":num("height")}),
            }
        }
        _ => return None,
    };
    value.as_object_mut()?.retain(|_, v| !v.is_null());
    (!value.as_object()?.is_empty()).then_some(value)
}

fn snippet(text: &str, key: &str) -> Option<String> {
    if !text.to_lowercase().contains(key) {
        return None;
    }
    let safe = redact(text);
    let lower = safe.to_lowercase();
    let start = lower
        .find(key)
        .map(|i| lower[..i].chars().count().saturating_sub(40))
        .unwrap_or_default();
    Some(safe.chars().skip(start).take(160).collect())
}

pub(super) fn find(
    key: &str,
    only: bool,
    content: &str,
    body: &str,
    items: &[Value],
    meta: Option<&Value>,
) -> Option<(&'static str, String)> {
    let visible = if let Some(url) = meta.and_then(|v| v["url"].as_str()) {
        content
            .trim_end()
            .lines()
            .filter(|s| redact(s) != url)
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        content.to_owned()
    };
    if let Some(s) = snippet(&visible, key) {
        return Some(("content", s));
    }
    for item in items {
        for k in ["content", "title", "filename", "sender", "time"] {
            if let Some(s) = item[k].as_str().and_then(|v| snippet(v, key)) {
                return Some(("forwarded", s));
            }
        }
    }
    if only {
        return None;
    }
    for v in meta
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|o| o.values())
    {
        let text = match v {
            Value::String(s) => s.clone(),
            _ => v.to_string(),
        };
        if let Some(s) = snippet(&text, key) {
            return Some(("meta", s));
        }
    }
    snippet(body, key).map(|s| ("raw_xml", s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structured_metadata() {
        assert_eq!(meta("miniprogram","<appmsg><title>订单</title><weappinfo><appid>wx123</appid><username>demo</username></weappinfo></appmsg>"),
            Some(json!({"title":"订单","app_id":"wx123","username":"demo"})));
        assert!(meta("video_channel", "<finderFeed><bad>").is_none());
        let quote=meta("quote","<refermsg><displayname>A</displayname><content>hey</content><svrid>123</svrid></refermsg>").unwrap();
        assert_eq!(
            quote,
            json!({"display_name":"A","content":"hey","server_id":123})
        );
        let link = meta(
            "link",
            "<title>A</title><des>D</des><url>https://example.invalid</url><appname>B</appname>",
        )
        .unwrap();
        assert_eq!(link["source"], "B");
        assert_eq!(link["desc"], "D");
        assert_eq!(
            meta("location", "<location label='L' poiname='P' x='1' y='2'/>"),
            Some(json!({"label":"L","poiname":"P","lat":1.0,"lng":2.0}))
        );
        assert_eq!(
            meta("card", "<msg nickname='A' username='B' alias='C'/>"),
            Some(json!({"nickname":"A","username":"B","alias":"C"}))
        );
        assert_eq!(
            meta(
                "video",
                "<msg><videomsg playlength='9' length='300'/></msg>"
            ),
            Some(json!({"duration_secs":9,"size_bytes":300}))
        );
        assert_eq!(
            meta("emoji", "<emoji md5='abc' width='3' height='5'/>"),
            Some(json!({"md5":"abc","width":3,"height":5}))
        );
        assert!(meta("emoji", "<bad>").is_none());
    }
    #[test]
    fn escaped_forwarded_xml() {
        let items=forwarded("<recorditem>&lt;datalist&gt;&lt;dataitem datatype=&quot;1&quot;&gt;&lt;datadesc&gt;ok&lt;/datadesc&gt;&lt;/dataitem&gt;&lt;/datalist&gt;</recorditem>");
        assert_eq!(items[0]["content"], "ok");
    }
}
