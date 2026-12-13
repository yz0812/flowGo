use super::Result;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};

fn timestamp(text: &str) -> Result<DateTime<Utc>> {
    let s = text.trim();
    let (number, millis) = if let Some(v) = s.strip_suffix("ms") {
        (v.trim(), true)
    } else if let Some(v) = s.strip_suffix('s') {
        (v.trim(), false)
    } else {
        (s, s.trim_start_matches('-').len() >= 13)
    };
    if let Ok(n) = number.parse::<i64>() {
        return if millis {
            DateTime::from_timestamp_millis(n)
        } else {
            DateTime::from_timestamp(n, 0)
        }
        .filter(|v| (0..=9999).contains(&chrono::Datelike::year(v)))
        .ok_or_else(|| "时间戳超出范围".into());
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.with_timezone(&Utc));
    }
    let (body, utc) = s.strip_suffix(" UTC").map_or((s, false), |s| (s, true));
    let time = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S%.f",
    ]
    .iter()
    .find_map(|fmt| NaiveDateTime::parse_from_str(body, fmt).ok())
    .or_else(|| {
        NaiveDate::parse_from_str(body, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(0, 0, 0)
    })
    .ok_or("请输入 Unix 秒或毫秒、日期时间或带时区的 ISO 8601 时间")?;
    if utc {
        return Ok(time.and_utc());
    }
    Local
        .from_local_datetime(&time)
        .single()
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| "本地时间有歧义或不存在，请补充时区偏移".into())
}

pub(super) fn convert(s: &str, op: usize) -> Result<String> {
    let time = timestamp(s)?;
    Ok(match op {
        0 => time.format("%Y-%m-%d %H:%M:%S%.f UTC").to_string(),
        1 => time
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S%.f %:z")
            .to_string(),
        2 => time.timestamp().to_string(),
        3 => time.timestamp_millis().to_string(),
        _ => unreachable!(),
    })
}

#[test]
fn epoch_offsets_subseconds_and_invalid_dates() {
    assert_eq!(convert("1700000000", 0).unwrap(), "2023-11-14 22:13:20 UTC");
    assert_eq!(
        convert("1700000000001", 0).unwrap(),
        "2023-11-14 22:13:20.001 UTC"
    );
    assert_eq!(
        convert("2023-11-15T06:13:20+08:00", 2).unwrap(),
        "1700000000"
    );
    assert_eq!(convert("1969-12-31 23:59:59.999 UTC", 3).unwrap(), "-1");
    assert_eq!(convert("-1ms", 0).unwrap(), "1969-12-31 23:59:59.999 UTC");
    for bad in ["2025-02-29", "2026-04-31 24:15", "9223372036854775807"] {
        assert!(convert(bad, 0).is_err());
    }
}
