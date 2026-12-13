use super::{MAX_OUTPUT, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::collections::HashSet;

pub(super) fn url(input: &str, op: usize) -> Result<String> {
    if op == 0 {
        return Ok(flowgo_core::launch::template::url_component(input));
    }
    let mut bytes = Vec::new();
    let mut iter = input.bytes().enumerate();
    while let Some((i, c)) = iter.next() {
        if c != b'%' {
            bytes.push(c);
            continue;
        }
        let mut hex = || {
            iter.next()
                .and_then(|(_, c)| char::from(c).to_digit(16))
                .ok_or_else(|| format!("第 {} 字节处的百分号编码不完整", i + 1))
        };
        bytes.push((hex()? * 16 + hex()?) as u8);
    }
    String::from_utf8(bytes).map_err(|_| "解码结果不是 UTF-8 文本".into())
}

pub(super) fn base64(input: &str, op: usize) -> Result<String> {
    if op == 0 {
        return Ok(STANDARD.encode(input));
    }
    let clean: Vec<_> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let bytes = STANDARD
        .decode(clean)
        .map_err(|_| "Base64 数据无效，请检查字符和末尾的填充")?;
    String::from_utf8(bytes).map_err(|_| "解码结果不是 UTF-8 文本".into())
}

pub(super) fn transform(input: &str, op: usize) -> String {
    match op {
        0 => input.to_uppercase(),
        1 => input.to_lowercase(),
        2 => input.trim().to_owned(),
        3 => {
            let mut seen = HashSet::new();
            input
                .lines()
                .filter(|line| seen.insert(*line))
                .collect::<Vec<_>>()
                .join("\n")
        }
        4 => input
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => unreachable!(),
    }
}

fn parse_error(e: serde_json::Error) -> String {
    format!(
        "JSON 格式错误 · 第 {} 行，第 {} 列",
        e.line().max(1),
        e.column().max(1)
    )
}

/// Validate first. Reflow whitespace outside strings without converting numeric
/// literals to f64, reordering keys or overwriting duplicate object members.
pub(super) fn json(input: &str, op: usize) -> Result<String> {
    if op == 2 {
        return serde_json::to_string(input).map_err(parse_error);
    }
    if op == 3 {
        return serde_json::from_str::<String>(input).map_err(parse_error);
    }
    serde_json::from_str::<serde::de::IgnoredAny>(input).map_err(parse_error)?;
    let mut output = String::with_capacity(input.len());
    let (mut inside, mut escaped, mut depth, mut last) = (false, false, 0usize, ' ');
    let pretty = op == 0;
    for c in input.chars() {
        if output.len() > MAX_OUTPUT {
            return Err("输出过长，请缩短输入或改为压缩".into());
        }
        if inside {
            output.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                inside = false;
            }
            continue;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        let close = matches!(c, ']' | '}');
        if close {
            depth = depth.checked_sub(1).ok_or("括号不匹配")?;
        }
        if pretty {
            let after_open = matches!(last, '[' | '{');
            if (close && !after_open) || (!close && (after_open || last == ',')) {
                output.push('\n');
                output.extend(std::iter::repeat_n(' ', depth * 2));
            } else if last == ':' {
                output.push(' ');
            }
        }
        if matches!(c, '[' | '{') {
            depth += 1;
            if depth > 64 {
                return Err("JSON 最多支持 64 层嵌套".into());
            }
        }
        inside = c == '"';
        output.push(c);
        last = c;
    }
    Ok(output)
}

#[test]
fn formatting_preserves_exact_literals_and_does_not_echo_invalid_data() {
    let input = r#"{"a":" x [ ] \" ","n":90071992547409931234,"n":2e-9,"z":[[],{}]}"#;
    let pretty = json(input, 0).unwrap();
    assert!(pretty.contains("\n  \"n\": 90071992547409931234"));
    assert_eq!(json(&pretty, 1).unwrap(), input);
    assert_eq!(json(&json(input, 2).unwrap(), 3).unwrap(), input);
    let error = json("{\n  \"sample\": nope}", 0).unwrap_err();
    assert!(error.contains("第 2 行") && !error.contains("sample"));
    assert!(json(&format!("{}{}", "[".repeat(65), "]".repeat(65)), 0).is_err());
}

#[test]
fn strict_text_decoders_preserve_unicode_and_literal_plus() {
    let sample = "简体 中文 + % /?🚀";
    assert_eq!(url(&url(sample, 0).unwrap(), 1).unwrap(), sample);
    assert_eq!(url("%2b+", 1).unwrap(), "++");
    assert_eq!(base64(&base64(sample, 0).unwrap(), 1).unwrap(), sample);
    for bad in ["%", "%G0", "%ff", "%a"] {
        assert!(url(bad, 1).is_err());
    }
    assert!(base64("/w==", 1).is_err());
    assert_eq!(transform("一\r\n二\n一\n", 3), "一\n二");
}
