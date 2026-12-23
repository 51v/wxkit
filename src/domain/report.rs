use super::{
    contact, emoji,
    message::{self, Position},
    Databases,
};
use crate::cli::{contact_book_or_empty, resolve_chat_username};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
};
use time::{Date, OffsetDateTime, UtcOffset};

#[derive(clap::Args)]
pub struct Options {
    /// 统计指定年份，与 --since、--until 互斥
    #[arg(long,value_name="YYYY", conflicts_with_all=["since","until"],value_parser=parse_year)]
    year: Option<u16>,
    /// 起始时间（含），支持日期、时间或 Unix 秒
    #[arg(long, allow_negative_numbers = true)]
    since: Option<String>,
    /// 截止时间（含），仅填日期时包含当天
    #[arg(long, allow_negative_numbers = true)]
    until: Option<String>,
    /// 日期边界和统计分桶使用的时区偏移，如 +08:00
    #[arg(long, allow_hyphen_values = true)]
    tz: Option<String>,
    /// 限定单个会话，默认统计所有会话
    #[arg(long)]
    chat: Option<String>,
    /// 各项排行最多显示的条数
    #[arg(long, default_value_t = 15)]
    top: usize,
}

fn parse_year(s: &str) -> Result<u16, &'static str> {
    if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) && s != "0000" {
        return s.parse().map_err(|_| "年份无效");
    }
    Err("请输入四位年份")
}

type Counts = HashMap<String, u64>;

fn is_xml(text: &str) -> bool {
    text.starts_with('<') && text.contains('>')
}

fn collect_emojis(text: &str, emojis: &mut Counts) {
    if is_xml(text.trim_start()) {
        return;
    }
    for line in text.lines() {
        if line.contains('<') && line.contains('>') {
            continue;
        }
        for part in line.split_inclusive(']') {
            let Some((prefix, label)) = part.strip_suffix(']').and_then(|s| s.rsplit_once('['))
            else {
                continue;
            };
            if (1..=6).contains(&label.chars().count())
                && !label.contains(['/', '\\'])
                && !label.contains(char::is_whitespace)
            {
                *emojis.entry(part[prefix.len()..].to_owned()).or_default() += 1;
            }
        }
    }
}

/// 只统计同一会话中相邻有效消息换边的间隔。超过四小时视为新话题。
pub(super) const REPLY_WINDOW: i64 = 4 * 3600;

pub(super) fn reply_minutes(secs: &mut [i64]) -> (Option<f64>, Option<f64>) {
    if secs.is_empty() {
        return (None, None);
    }
    secs.sort_unstable();
    let n = secs.len();
    let median = (secs[n / 2] as f64 + secs[(n - 1) / 2] as f64) / 120.;
    let avg = secs.iter().map(|&s| s as f64).sum::<f64>() / (60. * n as f64);
    (Some(median), Some(avg))
}

fn rank(counts: Counts, top: usize) -> Vec<(String, u64)> {
    let mut items: Vec<_> = counts.into_iter().collect();
    items.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    items.truncate(top);
    items
}

// 直接使用 reply_minutes 排好序的窗口内样本。
fn reply_buckets(sorted: &[i64]) -> Value {
    let [a, b, c] = [60, 300, 1800].map(|limit| sorted.partition_point(|&s| s < limit));
    json!({"under_1m":a, "m1_to_5":b-a, "m5_to_30":c-b, "m30_to_4h":sorted.len()-c})
}

#[derive(Default)]
struct Activity {
    total: u64,
    sent: u64,
    received: u64,
}

impl Activity {
    fn record(&mut self, role: &str) {
        self.total += 1;
        self.sent += u64::from(role == "self");
        self.received += u64::from(role == "other");
    }

    fn unknown(&self) -> u64 {
        self.total - self.sent - self.received
    }
}

struct Chat {
    id: String,
    counts: Activity,
}

impl Chat {
    fn is_group(&self) -> bool {
        self.id.ends_with("@chatroom")
    }

    fn send_ratio(&self) -> f64 {
        self.counts.sent as f64 / self.counts.total as f64
    }
}

fn chat_rankings(
    result: &mut Value,
    mut chats: Vec<Chat>,
    top: usize,
    display: impl Fn(&str) -> String,
) {
    let row = |chat: &Chat| {
        let n = &chat.counts;
        json!({"chat_username":chat.id,"chat_name":display(&chat.id),"count":n.total,
            "sent":n.sent,"received":n.received})
    };
    let group_row = |chat: &Chat| {
        let mut item = row(chat);
        item["send_ratio"] = json!(chat.send_ratio());
        item
    };
    chats.sort_unstable_by(|a, b| b.counts.total.cmp(&a.counts.total).then(a.id.cmp(&b.id)));
    result["top_chats"] = Value::Array(
        chats
            .iter()
            .take(top)
            .map(|chat| {
                let mut item = row(chat);
                item["unknown_sender"] = json!(chat.counts.unknown());
                item["is_group"] = json!(chat.is_group());
                item
            })
            .collect(),
    );
    result["top_direct_chats"] = Value::Array(
        chats
            .iter()
            .filter(|c| !c.is_group() && contact::kind(&c.id, 1) == "person")
            .take(top)
            .map(row)
            .collect(),
    );
    chats.retain(Chat::is_group);
    result["top_group_chats"] = Value::Array(chats.iter().take(top).map(group_row).collect());
    let limit = top.min(5);
    chats.sort_unstable_by(|a, b| b.counts.sent.cmp(&a.counts.sent).then(a.id.cmp(&b.id)));
    result["top_sent_groups"] = Value::Array(
        chats
            .iter()
            .filter(|c| c.counts.sent > 0)
            .take(limit)
            .map(group_row)
            .collect(),
    );
    chats.retain(|c| c.counts.received >= 50);
    chats.sort_unstable_by(|a, b| {
        a.send_ratio()
            .total_cmp(&b.send_ratio())
            .then(b.counts.received.cmp(&a.counts.received))
            .then(a.id.cmp(&b.id))
    });
    result["top_lurked_groups"] = Value::Array(chats.iter().take(limit).map(group_row).collect());
}

#[derive(Default)]
struct Part {
    // 不保留消息正文，只对同一会话的轻量时间序列排序。
    timeline: HashMap<String, Vec<(Position, &'static str, bool)>>,
    decode_errors: u64,
    types: Counts,
    senders: Counts,
    emojis: Counts,
    sent_stickers: Counts,
    sent_chars: u64,
    received_chars: u64,
}

fn sticker_rankings(result: &mut Value, counts: Counts, top: usize) {
    result["sent_sticker_total"] = json!(counts.values().sum::<u64>());
    result["sent_sticker_unique"] = json!(counts.len() as u64);
    result["top_sent_stickers"] = Value::Array(
        rank(counts, top.min(10))
            .into_iter()
            .map(|(md5, count)| json!({"md5":md5,"count":count}))
            .collect(),
    );
}

pub(super) fn local_time(t: i64, offset: UtcOffset) -> Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(t)?
        .checked_to_offset(offset)
        .context("时间超出有效范围")
}

pub fn run(dbs: &Databases<'_>, o: &Options) -> Result<Value> {
    let offset = message::parse_offset(o.tz.as_deref())?;
    let range = if let Some(year) = o.year {
        message::time_range_in_offset(
            Some(&format!("{year:04}-01-01")),
            Some(&format!("{year:04}-12-31")),
            o.tz.as_deref(),
        )?
    } else {
        message::time_range_in_offset(o.since.as_deref(), o.until.as_deref(), o.tz.as_deref())?
    };
    let book = contact_book_or_empty(dbs);
    let chat = o
        .chat
        .as_deref()
        .map(|s| resolve_chat_username(dbs, &book, s))
        .transpose()?;
    let (parts, skipped) = message::analyze(
        dbs,
        &book,
        chat.as_slice(),
        range,
        &[],
        |p: &mut Part, m| {
            if m.msg_type == "emoji" && m.sender_role == "self" {
                if let Some(md5) = emoji::message_md5(&m) {
                    *p.sent_stickers.entry(md5).or_default() += 1;
                }
            }
            if m.msg_type == "text" && !is_xml(&m.content) {
                let chars = m.content.chars().count() as u64;
                match m.sender_role {
                    "self" => p.sent_chars += chars,
                    "other" => p.received_chars += chars,
                    _ => {}
                }
                if o.top != 0 {
                    collect_emojis(&m.content, &mut p.emojis);
                }
            }
            *p.types.entry(m.msg_type.to_owned()).or_default() += 1;
            p.decode_errors += u64::from(m.decode_error);
            let point = (
                m.position(),
                m.sender_role,
                !matches!(m.msg_type, "system" | "revoke"),
            );
            if chat.is_some() && o.top != 0 {
                *p.senders
                    .entry(m.sender_username.unwrap_or_default())
                    .or_default() += 1;
            }
            p.timeline.entry(m.chat_username).or_default().push(point);
        },
    )?;
    let mut all = Part::default();
    for p in parts {
        all.decode_errors += p.decode_errors;
        all.sent_chars += p.sent_chars;
        all.received_chars += p.received_chars;
        for (name, items) in p.timeline {
            all.timeline.entry(name).or_default().extend(items);
        }
        for (dest, source) in [
            (&mut all.types, p.types),
            (&mut all.senders, p.senders),
            (&mut all.emojis, p.emojis),
            (&mut all.sent_stickers, p.sent_stickers),
        ] {
            for (key, n) in source {
                *dest.entry(key).or_default() += n;
            }
        }
    }
    let mut days = BTreeMap::<Date, Activity>::new();
    let mut nights = BTreeMap::<Date, (u8, u8)>::new();
    let mut months = BTreeMap::<String, Activity>::new();
    let mut chats = Vec::new();
    if let Some(y) = o.year {
        for i in 1..=12 {
            months.insert(format!("{y:04}-{i:02}"), Activity::default());
        }
    }
    let mut hours = [0u64; 24];
    let mut heat = [[0u64; 24]; 7];
    let mut times = vec![];
    let mut self_times = vec![];
    let mut other_times = vec![];
    let mut direct_self_times = vec![];
    let mut excluded = 0usize;
    let mut overall = Activity::default();
    let (mut first, mut last) = (i64::MAX, i64::MIN);
    for (id, mut points) in all.timeline {
        let direct = contact::kind(&id, 1) == "person";
        let mut counts = Activity::default();
        points.sort_unstable();
        let mut prev = None;
        for ((t, ..), role, meaningful) in points {
            let me = role == "self";
            let date = local_time(t, offset)?;
            let hour = date.hour() as usize;
            hours[hour] += 1;
            heat[date.weekday().number_days_from_monday() as usize][hour] += 1;
            first = first.min(t);
            last = last.max(t);
            counts.record(role);
            days.entry(date.date()).or_default().record(role);
            if me && hour < 5 {
                let latest = nights.entry(date.date()).or_default();
                *latest = (*latest).max((date.hour(), date.minute()));
            }
            months
                .entry(format!("{:04}-{:02}", date.year(), date.month() as u8))
                .or_default()
                .record(role);
            if role == "unknown" {
                if meaningful {
                    prev = None;
                }
                continue;
            }
            if meaningful {
                if let Some((time, other)) = prev.replace((t, me)) {
                    if me != other {
                        if t - time <= REPLY_WINDOW {
                            let gap = t - time;
                            times.push(gap);
                            if me {
                                self_times.push(gap);
                                if direct {
                                    direct_self_times.push(gap);
                                }
                            } else {
                                other_times.push(gap);
                            }
                        } else {
                            excluded += 1
                        }
                    }
                }
            }
        }
        overall.total += counts.total;
        overall.sent += counts.sent;
        overall.received += counts.received;
        if chat.is_none() && o.top != 0 {
            chats.push(Chat { id, counts });
        }
    }
    let total = overall.total;
    let (median, avg) = reply_minutes(&mut times);
    let (self_median, self_avg) = reply_minutes(&mut self_times);
    let (other_median, other_avg) = reply_minutes(&mut other_times);
    let (direct_median, direct_avg) = reply_minutes(&mut direct_self_times);
    let (mut streak, mut longest, mut next) = (0, 0, None);
    for date in days.keys() {
        streak = if next == Some(*date) { streak + 1 } else { 1 };
        longest = longest.max(streak);
        next = date.next_day();
    }
    let peak = days
        .iter()
        .max_by_key(|(d, n)| (n.total, Reverse(**d)))
        .map(|(date, n)| json!({"date":date.to_string(),"count":n.total}));
    let peak_sent = days
        .iter()
        .filter(|(_, n)| n.sent > 0)
        .max_by_key(|(d, n)| (n.sent, Reverse(**d)))
        .map(|(date, n)| json!({"date":date.to_string(),"count":n.sent}));
    let quietest = days
        .iter()
        .min_by_key(|(_, n)| n.total)
        .map(|(date, n)| json!({"date":date.to_string(),"count":n.total}));
    let latest_night = nights.iter().max_by_key(|(d, time)| (**time, Reverse(**d)))
        .map(|(date, (hour, minute))| json!({
            "date":date.to_string(),"time":format!("{hour:02}:{minute:02}"),"hour":hour,"minute":minute
        }));
    let daily: Vec<_> = days.iter().map(|(date, n)| {
        let mut row = json!({"date":date.to_string(),"total":n.total,"sent":n.sent,"received":n.received});
        if n.unknown() > 0 {
            row["unknown_sender"] = json!(n.unknown());
        }
        row
    }).collect();
    let night = (hours[23] + hours[..5].iter().sum::<u64>()) as f64 / total.max(1) as f64;
    let peak_bucket = |counts: &[u64]| {
        counts
            .iter()
            .copied()
            .enumerate()
            .filter(|&(_, n)| n > 0)
            .max_by_key(|&(i, n)| (n, Reverse(i)))
    };
    let peak_hour = peak_bucket(&hours).map(|(hour, count)| json!({"hour":hour,"count":count}));
    let weekdays = heat.map(|row| row.iter().sum::<u64>());
    let peak_weekday = peak_bucket(&weekdays).map(|(i, count)| {
        let label = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][i];
        json!({"weekday":i+1,"label":label,"count":count})
    });
    let totals: Vec<_> = months.values().map(|n| n.total).collect();
    let monthly: Vec<_> = months.into_iter().map(|(month, n)| {
        json!({"month":month,"total":n.total,"sent":n.sent,"received":n.received,"unknown_sender":n.unknown()})
    }).collect();
    let peak_month = peak_bucket(&totals).map(|(i, _)| &monthly[i]);
    let emojis = rank(all.emojis, o.top);
    let mut result = json!({
        "year":o.year,"since":range.0,"until":range.1,"tz":message::timezone(o.tz.as_deref())?,"skipped_shards":skipped.skipped_shards,"shard_errors":skipped.shard_errors,
        "total_messages":total,"sent":overall.sent,"received":overall.received,"unknown_sender":overall.unknown(),"active_days":days.len(),"longest_streak_days":longest,
        "peak_day":peak,"first_message_time":(total>0).then_some(first),"last_message_time":(total>0).then_some(last),
        "peak_hour":peak_hour,"peak_weekday":peak_weekday,"peak_month":peak_month,
        "send_ratio":overall.sent as f64 / total.max(1) as f64,
        "emoji_basis":"bracket_tokens","decode_error_count":all.decode_errors,"top_emojis":emojis.iter().map(|(emoji,count)|json!({"emoji":emoji,"count":count})).collect::<Vec<_>>(),
        "reply_sample_count":times.len(),"reply_excluded_gap_count":excluded,
        "reply_scope":"bidirectional",
        "self_reply_median_minutes":self_median,"self_reply_avg_minutes":self_avg,"self_reply_sample_count":self_times.len(),
        "other_reply_median_minutes":other_median,"other_reply_avg_minutes":other_avg,"other_reply_sample_count":other_times.len(),
        "direct_self_reply_median_minutes":direct_median,"direct_self_reply_avg_minutes":direct_avg,"direct_self_reply_sample_count":direct_self_times.len(),
        "night_owl_ratio":night,"median_reply_minutes":median,"avg_reply_minutes":avg,
        "monthly":monthly,"heatmap":heat,"hourly":hours,"by_type":all.types
    });
    sticker_rankings(&mut result, all.sent_stickers, o.top);
    result["sent_chars"] = json!(all.sent_chars);
    result["received_chars"] = json!(all.received_chars);
    result["daily"] = Value::Array(daily);
    result["peak_sent_day"] = json!(peak_sent);
    result["quietest_day"] = json!(quietest);
    result["late_night_sent_days"] = json!(nights.len());
    result["latest_sent_night"] = json!(latest_night);
    result["reply_buckets"] = json!({
        "direct_self":reply_buckets(&direct_self_times),"other":reply_buckets(&other_times)
    });
    let display = |s: &str| {
        if s.is_empty() {
            "未知".to_owned()
        } else {
            book.name(s).to_owned()
        }
    };
    if let Some(id) = &chat {
        result["chat_username"] = json!(id);
        result["chat_name"] = json!(display(id));
        result["top_senders"] = json!(rank(all.senders, o.top)
            .iter()
            .map(|(s, n)| json!({"sender_username":s,"sender_name":display(s),"count":n}))
            .collect::<Vec<_>>());
    } else {
        chat_rankings(&mut result, chats, o.top, display);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stickers_keep_totals_and_break_ties_before_truncating() {
        let counts: Counts = (0..12)
            .map(|i| (format!("{i:032x}"), if i == 11 { 3 } else { 1 }))
            .collect();
        for (top, len) in [(0, 0), (2, 2), (20, 10)] {
            let mut r = json!({});
            sticker_rankings(&mut r, counts.clone(), top);
            assert_eq!(r["sent_sticker_total"], 14);
            assert_eq!(r["sent_sticker_unique"], 12);
            let rows = r["top_sent_stickers"].as_array().unwrap();
            assert_eq!(rows.len(), len);
            if top > 0 {
                assert_eq!(rows[0], json!({"md5":format!("{:032x}",11),"count":3}));
                assert_eq!(rows[1], json!({"md5":"0".repeat(32),"count":1}));
            }
        }
    }

    #[test]
    fn four_digit_year_bounds() {
        for year in ["0001", "0999", "9999"] {
            assert_eq!(parse_year(year).unwrap(), year.parse::<u16>().unwrap());
        }
        for bad in ["0000", "1", "10000", "-001"] {
            assert!(parse_year(bad).is_err());
        }
    }

    #[test]
    fn emoji_boundaries_and_repetitions() {
        let mut emojis = Counts::new();
        collect_emojis(
            "甲[笑][Abc笑笑笑]乙[][1234567][a b][a/b][a\\b]\n[笑][a\tb][未闭合",
            &mut emojis,
        );
        assert_eq!(
            emojis,
            Counts::from([("[笑]".into(), 2), ("[Abc笑笑笑]".into(), 1)])
        );
    }

    #[test]
    fn emojis_skip_xml_messages_and_markup_lines() {
        let mut emojis = Counts::new();
        collect_emojis("  <xml>\n[忽略]\n</xml>", &mut emojis);
        collect_emojis("正文[笑]\n含标签 <b>[忽略]</b>\n[捂脸]", &mut emojis);
        assert_eq!(
            emojis,
            Counts::from([("[笑]".into(), 1), ("[捂脸]".into(), 1)])
        );
    }

    #[test]
    fn reply_minutes_for_even_sample() {
        assert_eq!(reply_minutes(&mut [120, 60]), (Some(1.5), Some(1.5)));
    }

    #[test]
    fn reply_bucket_edges_share_sorted_samples() {
        let mut gaps = [14400, 1800, 1799, 300, 299, 60, 59, 0];
        reply_minutes(&mut gaps);
        assert_eq!(
            reply_buckets(&gaps),
            json!({"under_1m":2,"m1_to_5":2,"m5_to_30":2,"m30_to_4h":2})
        );
        assert_eq!(
            reply_buckets(&[]),
            json!({"under_1m":0,"m1_to_5":0,"m5_to_30":0,"m30_to_4h":0})
        );
    }

    #[test]
    fn group_rankings_break_ties_and_cap_at_five() {
        let mut result = json!({});
        let chats = (1..=7)
            .rev()
            .map(|i| Chat {
                id: format!("{i}@chatroom"),
                counts: Activity {
                    sent: i,
                    received: 50 * i,
                    total: 51 * i,
                },
            })
            .collect();
        chat_rankings(&mut result, chats, 10, str::to_owned);
        assert_eq!(result["top_group_chats"].as_array().unwrap().len(), 7);
        for key in ["top_sent_groups", "top_lurked_groups"] {
            let sent: Vec<_> = result[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["sent"].as_u64().unwrap())
                .collect();
            assert_eq!(sent, [7, 6, 5, 4, 3]);
        }
        let chats = ["b@chatroom", "a@chatroom"].map(|id| Chat {
            id: id.into(),
            counts: Activity {
                sent: 1,
                received: 50,
                total: 51,
            },
        });
        chat_rankings(&mut result, chats.into(), 1, str::to_owned);
        for key in [
            "top_chats",
            "top_group_chats",
            "top_sent_groups",
            "top_lurked_groups",
        ] {
            assert_eq!(result[key].as_array().unwrap().len(), 1);
            assert_eq!(result[key][0]["chat_username"], "a@chatroom");
        }
    }
}
