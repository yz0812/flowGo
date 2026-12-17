use crate::{Context, Item, ItemAction, Manifest, Plugin, Query};
use chrono::{DateTime, Datelike, Local, NaiveTime, Offset, TimeZone, Utc};
use chrono_tz::Tz;
use flowgo_tools::Tool;
use regex::Regex;

/// City and country aliases. IANA names are always accepted as well.
const ALIASES: &[(&[&str], &str)] = &[
    (&["beijing", "北京", "shanghai", "上海", "china", "中国", "cst", "shenzhen", "深圳", "guangzhou", "广州"], "Asia/Shanghai"),
    (&["hongkong", "hong kong", "hk", "香港"], "Asia/Hong_Kong"),
    (&["taipei", "台北", "taiwan", "台湾"], "Asia/Taipei"),
    (&["tokyo", "东京", "japan", "日本", "jst"], "Asia/Tokyo"),
    (&["seoul", "首尔", "korea", "韩国", "kst"], "Asia/Seoul"),
    (&["singapore", "新加坡", "sg"], "Asia/Singapore"),
    (&["bangkok", "曼谷", "thailand", "泰国"], "Asia/Bangkok"),
    (&["mumbai", "孟买", "delhi", "新德里", "india", "印度", "ist"], "Asia/Kolkata"),
    (&["dubai", "迪拜", "uae"], "Asia/Dubai"),
    (&["moscow", "莫斯科", "russia", "俄罗斯"], "Europe/Moscow"),
    (&["london", "伦敦", "uk", "英国", "bst"], "Europe/London"),
    (&["paris", "巴黎", "france", "法国"], "Europe/Paris"),
    (&["berlin", "柏林", "germany", "德国", "cet"], "Europe/Berlin"),
    (&["amsterdam", "阿姆斯特丹"], "Europe/Amsterdam"),
    (&["new york", "newyork", "ny", "nyc", "纽约", "est", "edt", "eastern"], "America/New_York"),
    (&["chicago", "芝加哥", "central"], "America/Chicago"),
    (&["denver", "丹佛", "mountain"], "America/Denver"),
    (&["los angeles", "la", "洛杉矶", "san francisco", "sf", "旧金山", "seattle", "西雅图", "pst", "pdt", "pacific"], "America/Los_Angeles"),
    (&["toronto", "多伦多"], "America/Toronto"),
    (&["vancouver", "温哥华"], "America/Vancouver"),
    (&["sao paulo", "圣保罗", "brazil", "巴西"], "America/Sao_Paulo"),
    (&["sydney", "悉尼", "melbourne", "墨尔本"], "Australia/Sydney"),
    (&["auckland", "奥克兰", "new zealand", "新西兰"], "Pacific/Auckland"),
    (&["utc", "gmt", "z", "zulu", "世界时"], "UTC"),
];

#[derive(Clone, Copy)]
enum Zone {
    Local,
    Named(Tz),
}

fn zone(text: &str) -> Option<(Zone, String)> {
    let t = text.trim().trim_end_matches("时间").trim();
    if t.is_empty() {
        return None;
    }
    let lower = t.to_lowercase();
    if matches!(lower.as_str(), "local" | "本地" | "here" | "这里") {
        return Some((Zone::Local, "本地".into()));
    }
    for (names, iana) in ALIASES {
        if names.contains(&lower.as_str()) {
            return Some((Zone::Named(iana.parse().ok()?), t.to_string()));
        }
    }
    let underscored = lower.replace(' ', "_");
    chrono_tz::TZ_VARIANTS
        .iter()
        .find(|tz| {
            let name = tz.name().to_lowercase();
            name == underscored || name.rsplit('/').next() == Some(underscored.as_str())
        })
        .map(|tz| (Zone::Named(*tz), tz.name().to_string()))
}

fn weekday(d: chrono::Weekday, en: bool) -> &'static str {
    use chrono::Weekday::*;
    match (d, en) {
        (Mon, false) => "星期一",
        (Tue, false) => "星期二",
        (Wed, false) => "星期三",
        (Thu, false) => "星期四",
        (Fri, false) => "星期五",
        (Sat, false) => "星期六",
        (Sun, false) => "星期日",
        (Mon, true) => "Monday",
        (Tue, true) => "Tuesday",
        (Wed, true) => "Wednesday",
        (Thu, true) => "Thursday",
        (Fri, true) => "Friday",
        (Sat, true) => "Saturday",
        (Sun, true) => "Sunday",
    }
}

fn describe<T: TimeZone>(t: &DateTime<T>, label: &str, cx: &Context) -> Item
where
    T::Offset: std::fmt::Display,
{
    let text = t.format("%Y-%m-%d %H:%M:%S").to_string();
    let offset = t.offset().fix().local_minus_utc();
    let local = Local::now().offset().fix().local_minus_utc();
    let diff = (offset - local) as f64 / 3600.0;
    let rel = if diff == 0.0 {
        cx.l("与本地相同", "same as local").to_string()
    } else if cx.english {
        format!("{} h {}", diff.abs(), if diff > 0.0 { "ahead" } else { "behind" })
    } else {
        format!("比本地{} {} 小时", if diff > 0.0 { "快" } else { "慢" }, diff.abs())
    };
    Item::new(
        text.clone(),
        format!(
            "{label} · {} · UTC{} · {rel}",
            weekday(t.weekday(), cx.english),
            t.format("%:z")
        ),
        ItemAction::copy(text),
    )
    .icon("clock")
    .score(90)
}

pub struct Time {
    manifest: Manifest,
    convert: Regex,
    iso: Regex,
}
impl Time {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::TIME,
                "时间",
                "now 当前时间；time in tokyo 时区时间；10:00 utc to 上海 时区换算；直接输入时间戳或日期",
                &[("now", "当前时间与时区", &["now", "time", "时间"])],
            ),
            convert: Regex::new(
                r"(?i)^(\d{1,2})(?::(\d{2}))?\s*(am|pm)?\s*(.*?)\s*(?:\bto\b|\bin\b|转换?到?|->|=>|到)\s*(.+)$",
            )
            .unwrap(),
            iso: Regex::new(r"^\d{4}-\d{2}-\d{2}([ T]\d{2}:\d{2}(:\d{2}(\.\d+)?)?)?( UTC|Z|[+-]\d{2}:?\d{2})?$").unwrap(),
        }
    }

    fn now(&self, cx: &Context) -> Vec<Item> {
        let now = Local::now();
        let mut out = vec![describe(&now, cx.l("本地时间", "Local time"), cx).score(95)];
        let utc = Utc::now();
        let rows = [
            (utc.format("%Y-%m-%d %H:%M:%S UTC").to_string(), "UTC"),
            (utc.timestamp().to_string(), cx.l("Unix 秒", "Unix seconds")),
            (utc.timestamp_millis().to_string(), cx.l("Unix 毫秒", "Unix milliseconds")),
            (now.to_rfc3339_opts(chrono::SecondsFormat::Secs, false), "ISO 8601"),
        ];
        for (text, label) in rows {
            out.push(Item::new(text.clone(), label, ItemAction::copy(text)).icon("clock").score(80));
        }
        out
    }

    fn in_zone(&self, z: Zone, label: &str, cx: &Context) -> Item {
        match z {
            Zone::Local => describe(&Local::now(), label, cx),
            Zone::Named(tz) => describe(&Utc::now().with_timezone(&tz), &format!("{label} · {}", tz.name()), cx),
        }
    }

    fn conversion(&self, text: &str, require_source: bool, cx: &Context) -> Option<Item> {
        let c = self.convert.captures(text.trim())?;
        let mut hour: u32 = c[1].parse().ok()?;
        let minute: u32 = c.get(2).map_or(Some(0), |m| m.as_str().parse().ok())?;
        match c.get(3).map(|m| m.as_str().to_ascii_lowercase()) {
            Some(ap) if hour == 0 || hour > 12 => {
                let _ = ap;
                return None;
            }
            Some(ap) if ap == "pm" && hour != 12 => hour += 12,
            Some(ap) if ap == "am" && hour == 12 => hour = 0,
            _ => {}
        }
        let source = c.get(4).map_or("", |m| m.as_str()).trim();
        if source.is_empty() && require_source {
            return None;
        }
        let (from, from_label) = if source.is_empty() {
            (Zone::Local, cx.l("本地", "local").to_string())
        } else {
            zone(source)?
        };
        let (to, to_label) = zone(&c[5])?;
        let time = NaiveTime::from_hms_opt(hour, minute, 0)?;
        let instant: DateTime<Utc> = match from {
            Zone::Local => Local
                .from_local_datetime(&Local::now().date_naive().and_time(time))
                .earliest()?
                .with_timezone(&Utc),
            Zone::Named(tz) => tz
                .from_local_datetime(&Utc::now().with_timezone(&tz).date_naive().and_time(time))
                .earliest()?
                .with_timezone(&Utc),
        };
        let label = format!("{from_label} {hour:02}:{minute:02} → {to_label}");
        Some(match to {
            Zone::Local => describe(&instant.with_timezone(&Local), &label, cx),
            Zone::Named(tz) => describe(&instant.with_timezone(&tz), &format!("{label} · {}", tz.name()), cx),
        }
        .score(100))
    }

    fn convert_rows(input: &str, ops: &[(usize, &str)]) -> Vec<Item> {
        ops.iter()
            .filter_map(|(op, label)| {
                let text = Tool::Time.convert(input, *op).ok()?.text;
                Some(Item::new(text.clone(), *label, ItemAction::copy(text)).icon("clock").score(85))
            })
            .collect()
    }
}

impl Plugin for Time {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        let text = q.text.trim();
        if text.is_empty() {
            return self.now(cx);
        }
        if let Some(item) = self.conversion(text, false, cx) {
            return vec![item];
        }
        let target = text.strip_prefix("in ").unwrap_or(text);
        match zone(target) {
            Some((z, label)) => vec![self.in_zone(z, &label, cx)],
            None => vec![],
        }
    }
    fn direct(&self, input: &str, cx: &Context) -> Vec<Item> {
        let digits = input.trim_start_matches('-');
        if matches!(digits.len(), 10 | 13) && digits.bytes().all(|b| b.is_ascii_digit()) {
            return Self::convert_rows(
                input,
                &[(1, cx.l("本地时间", "Local time")), (0, "UTC"), (if digits.len() == 10 { 3 } else { 2 }, cx.l("另一种精度", "Other precision"))],
            );
        }
        if self.iso.is_match(input) {
            return Self::convert_rows(
                input,
                &[(2, cx.l("Unix 秒", "Unix seconds")), (3, cx.l("Unix 毫秒", "Unix milliseconds")), (0, "UTC")],
            );
        }
        // "10:00 utc to tokyo" — both zones required so ordinary words never trigger.
        if input.contains(':') || input.to_ascii_lowercase().contains("am") || input.to_ascii_lowercase().contains("pm") {
            return self.conversion(input, true, cx).into_iter().collect();
        }
        let lower = input.to_lowercase();
        if let Some(rest) = lower.strip_prefix("time in ").or_else(|| lower.strip_suffix(" time")) {
            if let Some((z, label)) = zone(rest) {
                return vec![self.in_zone(z, &label, cx)];
            }
        }
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Preferences;
    #[test]
    fn zones_conversions_and_timestamps() {
        let p = Preferences::default();
        let cx = Context { prefs: &p, english: false };
        let t = Time::new();
        assert!(zone("东京").is_some() && zone("Asia/Tokyo").is_some() && zone("tokyo").is_some());
        assert!(zone("nowhere").is_none());
        let q = |text: &str| Query { feature: "now".into(), keyword: "time".into(), text: text.into(), mode: crate::Mode::Keyword };
        assert_eq!(t.query(&q(""), &cx).len(), 5);
        assert!(t.query(&q("in london"), &cx)[0].subtitle.contains("Europe/London"));
        let item = &t.query(&q("10:00 utc to 上海"), &cx)[0];
        assert!(item.title.ends_with("18:00:00"), "{}", item.title);
        let item = &t.direct("9pm tokyo to utc", &cx)[0];
        assert!(item.title.ends_with("12:00:00"), "{}", item.title);
        assert_eq!(t.direct("1700000000", &cx)[1].title, "2023-11-14 22:13:20 UTC");
        assert_eq!(t.direct("2023-11-14 22:13:20 UTC", &cx)[0].title, "1700000000");
        assert!(t.direct("time in tokyo", &cx)[0].subtitle.contains("Asia/Tokyo"));
        assert!(t.direct("hello", &cx).is_empty());
        assert!(t.direct("12345", &cx).is_empty());
        assert!(t.direct("a:b", &cx).is_empty());
    }
}
