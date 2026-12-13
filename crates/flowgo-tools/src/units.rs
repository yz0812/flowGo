//! No external rates or locale data. Explicit dimensions prevent accidental cross-unit conversions.
use super::Result;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Length,
    Mass,
    Time,
    Bytes,
    Temperature,
    Speed,
    Area,
    Volume,
}

fn unit(name: &str) -> Option<(Dimension, f64, f64)> {
    use Dimension::*;
    let normalized = name.trim().to_ascii_lowercase();
    Some(match normalized.as_str() {
        "mm" | "毫米" => (Length, 0.001, 0.),
        "cm" | "厘米" => (Length, 0.01, 0.),
        "m" | "米" => (Length, 1., 0.),
        "km" | "千米" | "公里" => (Length, 1000., 0.),
        "in" | "inch" | "英寸" => (Length, 0.0254, 0.),
        "ft" | "英尺" => (Length, 0.3048, 0.),
        "mi" | "英里" => (Length, 1609.344, 0.),
        "mg" | "毫克" => (Mass, 0.000001, 0.),
        "g" | "克" => (Mass, 0.001, 0.),
        "kg" | "千克" | "公斤" => (Mass, 1., 0.),
        "斤" => (Mass, 0.5, 0.),
        "lb" | "磅" => (Mass, 0.45359237, 0.),
        "t" | "吨" => (Mass, 1000., 0.),
        "ms" | "毫秒" => (Time, 0.001, 0.),
        "s" | "sec" | "秒" => (Time, 1., 0.),
        "min" | "分" | "分钟" => (Time, 60., 0.),
        "h" | "hr" | "时" | "小时" => (Time, 3600., 0.),
        "d" | "天" => (Time, 86400., 0.),
        "b" | "字节" => (Bytes, 1., 0.),
        "kb" => (Bytes, 1e3, 0.),
        "mb" => (Bytes, 1e6, 0.),
        "gb" => (Bytes, 1e9, 0.),
        "tb" => (Bytes, 1e12, 0.),
        "kib" => (Bytes, 1024., 0.),
        "mib" => (Bytes, 1048576., 0.),
        "gib" => (Bytes, 1073741824., 0.),
        "tib" => (Bytes, 1099511627776., 0.),
        "c" | "°c" | "℃" | "摄氏度" => (Temperature, 1., 0.),
        "f" | "°f" | "℉" | "华氏度" => (Temperature, 5. / 9., -32. * 5. / 9.),
        "k" | "开尔文" => (Temperature, 1., -273.15),
        "m/s" | "米每秒" => (Speed, 1., 0.),
        "km/h" | "千米每小时" => (Speed, 1. / 3.6, 0.),
        "mph" => (Speed, 0.44704, 0.),
        "m2" | "m²" | "平方米" => (Area, 1., 0.),
        "km2" | "km²" | "平方千米" => (Area, 1e6, 0.),
        "ha" | "公顷" => (Area, 1e4, 0.),
        "ml" | "毫升" => (Volume, 0.001, 0.),
        "l" | "升" => (Volume, 1., 0.),
        "m3" | "m³" | "立方米" => (Volume, 1000., 0.),
        _ => return None,
    })
}

pub(super) fn convert(input: &str) -> Result<String> {
    let input = input.trim();
    let end = input
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '+' | '-' | '.'))
        .unwrap_or(input.len());
    let amount = input[..end]
        .parse::<f64>()
        .map_err(|_| "请输入数值和单位，如 12 km to m")?;
    let parts = input[end..]
        .trim()
        .replace("->", " ")
        .replace(['→', '转', '='], " ");
    let mut iter = parts.split_whitespace();
    let from = iter.next().ok_or("请输入起始单位")?;
    let into = iter
        .next()
        .and_then(|v| {
            if v.eq_ignore_ascii_case("to") {
                iter.next()
            } else {
                Some(v)
            }
        })
        .filter(|_| iter.next().is_none())
        .ok_or("请指定目标单位，如 12 km to m")?;
    let (a, scale, offset) = unit(from).ok_or("不支持该起始单位")?;
    let (b, other, zero) = unit(into).ok_or("不支持该目标单位")?;
    if a != b {
        return Err("无法在不同量纲之间换算".into());
    }
    let base = amount * scale + offset;
    if a == Dimension::Temperature && base < -273.15 - 1e-9 {
        return Err("温度低于绝对零度".into());
    }
    let value = (base - zero) / other;
    if !value.is_finite() {
        return Err("数值超出范围".into());
    }
    let number = if value.abs() >= 1e14 || (value != 0. && value.abs() < 1e-10) {
        format!("{value:.10e}")
    } else {
        let fixed = format!("{value:.10}");
        let display = fixed.trim_end_matches('0').trim_end_matches('.');
        if display == "-0" {
            "0".into()
        } else {
            display.into()
        }
    };
    Ok(format!("{number} {into}"))
}

#[test]
fn conversion_checks_dimensions_offsets_and_prefixes() {
    for (from, expected) in [
        ("12 km to m", "12000 m"),
        ("1公斤转斤", "2 斤"),
        ("32°F -> °C", "0 °C"),
        ("-40 °C to °F", "-40 °F"),
        ("1 GiB = MiB", "1024 MiB"),
        ("1 GB to MB", "1000 MB"),
        ("1英寸→毫米", "25.4 毫米"),
        ("2 h to min", "120 min"),
        ("90 km/h to m/s", "25 m/s"),
    ] {
        assert_eq!(convert(from).unwrap(), expected);
    }
    for bad in [
        "1 kg to m",
        "-2 K to ℃",
        "1 km to",
        "nan kg to g",
        "1 t to kg kg",
    ] {
        assert!(convert(bad).is_err());
    }
}
