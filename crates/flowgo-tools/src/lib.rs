//! Pure, bounded conversions. No clipboard, file, network or process access.
#![forbid(unsafe_code)]
mod color;
mod text;
mod time;
mod units;

use qrcode::{Color, QrCode};
type Result<T> = std::result::Result<T, Error>;

/// Conversion diagnostics never carry input data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Message(&'static str),
    PercentEncoding(usize),
    Json { line: usize, column: usize },
}
impl From<&'static str> for Error {
    fn from(message: &'static str) -> Self {
        Self::Message(message)
    }
}

pub const MAX_INPUT: usize = 32 * 1024;
const MAX_OUTPUT: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    Time,
    Units,
    #[default]
    Json,
    Url,
    Base64,
    Color,
    Text,
    Qr,
}
#[derive(Debug)]
pub enum Visual {
    Swatch([u8; 3]),
    Qr { modules: usize, dark: Vec<bool> },
}
impl Visual {
    /// Integral scaling and four quiet modules on each side keep the code readable.
    pub fn bitmap(&self, max: usize) -> Option<(u32, Vec<u8>)> {
        let Self::Qr { modules, dark } = self else {
            return None;
        };
        if !(21..=177).contains(modules) || dark.len() != modules * modules {
            return None;
        }
        let side = modules + 8;
        let scale = max.min(1024) / side;
        if scale == 0 {
            return None;
        }
        let width = scale * side;
        let margin = 4 * scale;
        let mut pixels = vec![255; 4 * width * width];
        for y in margin..width - margin {
            let row = (y - margin) / scale * modules;
            for x in margin..width - margin {
                if dark[row + (x - margin) / scale] {
                    let p = (y * width + x) * 4;
                    pixels[p..p + 3].fill(0);
                }
            }
        }
        Some((width as u32, pixels))
    }
}

#[derive(Debug, Default)]
pub struct Output {
    pub text: String,
    pub visual: Option<Visual>,
}

impl Tool {
    pub const ALL: [Self; 8] = [
        Self::Time,
        Self::Units,
        Self::Json,
        Self::Url,
        Self::Base64,
        Self::Color,
        Self::Text,
        Self::Qr,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Time => "时间与日期",
            Self::Units => "单位换算",
            Self::Json => "JSON",
            Self::Url => "URL 编解码",
            Self::Base64 => "Base64",
            Self::Color => "颜色",
            Self::Text => "文本转换",
            Self::Qr => "二维码",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Units => "unit",
            Self::Json => "json",
            Self::Url => "url",
            Self::Base64 => "base64",
            Self::Color => "color",
            Self::Text => "text",
            Self::Qr => "qr",
        }
    }
    pub fn named(key: &str) -> Option<Self> {
        if matches!(key, "tools" | "本地工具") {
            return Some(Self::default());
        }
        Self::ALL
            .into_iter()
            .find(|t| t.key().eq_ignore_ascii_case(key) || t.name().eq_ignore_ascii_case(key))
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::Time => "时间戳支持 s 和 ms。无时区的日期按本地时间解析",
            Self::Units => "12 km to m、32 °F 转 °C、1 GiB = MiB",
            Self::Json => "输入 JSON 对象、数组或其他合法值",
            Self::Url => "按 UTF-8 处理 URL 组件，保留原始加号",
            Self::Base64 => "标准 Base64 与 UTF-8 文本互转",
            Self::Color => "#00652C、#0AC 或 rgb(0, 101, 44)",
            Self::Text => "输入文本或多行内容",
            Self::Qr => "输入文字或网址，最多 1024 字节，仅在本机生成",
        }
    }
    pub fn operations(self) -> &'static [&'static str] {
        match self {
            Self::Time => &["UTC", "本地时间", "Unix 秒", "毫秒"],
            Self::Units => &["换算"],
            Self::Json => &["格式化", "压缩", "转义", "反转义"],
            Self::Url | Self::Base64 => &["编码", "解码"],
            Self::Color => &["HEX", "RGB", "HSL"],
            Self::Text => &["大写", "小写", "去首尾空白", "行去重", "去空行"],
            Self::Qr => &["生成二维码"],
        }
    }
    pub fn convert(self, input: &str, op: usize) -> Result<Output> {
        if input.is_empty() {
            return Err("请输入要处理的内容".into());
        }
        if input.len() > MAX_INPUT {
            return Err("输入超过 32 KiB，请缩短内容".into());
        }
        if op >= self.operations().len() {
            return Err("操作不可用".into());
        }
        let mut visual = None;
        let text = match self {
            Self::Time => time::convert(input, op)?,
            Self::Units => units::convert(input)?,
            Self::Json => text::json(input, op)?,
            Self::Url => text::url(input, op)?,
            Self::Base64 => text::base64(input, op)?,
            Self::Text => text::transform(input, op),
            Self::Color => {
                let rgb = color::parse(input)?;
                visual = Some(Visual::Swatch(rgb));
                color::format(rgb, op)
            }
            Self::Qr => {
                if input.len() > 1024 {
                    return Err("二维码最多支持 1024 字节".into());
                }
                let code =
                    QrCode::new(input.as_bytes()).map_err(|_| "无法生成二维码，请缩短输入")?;
                visual = Some(Visual::Qr {
                    modules: code.width(),
                    dark: code
                        .into_colors()
                        .into_iter()
                        .map(|c| c == Color::Dark)
                        .collect(),
                });
                input.into()
            }
        };
        if text.len() > MAX_OUTPUT {
            return Err("输出超过 128 KiB，请缩短输入".into());
        }
        if text.contains('\0') {
            return Err("结果包含空字符，无法作为文本复制".into());
        }
        Ok(Output { text, visual })
    }
}

pub struct Suggestion {
    pub tool: Tool,
    pub result: String,
    pub hint: &'static str,
    pub local_time: Option<String>,
}

/// Operate only on a small, unambiguous subset of ordinary typed input.
pub fn suggest(input: &str) -> Option<Suggestion> {
    let input = input.trim();
    if input.is_empty() || input.len() > 2048 {
        return None;
    }
    let first = input.chars().next()?;
    let (tool, op, hint) = if matches!(first, '{' | '[') {
        (Tool::Json, 0, "JSON 格式化")
    } else if first == '#' || input.starts_with("rgb(") {
        (Tool::Color, 1, "颜色转换")
    } else if matches!(input.trim_start_matches('-').len(), 10 | 13)
        && input
            .trim_start_matches('-')
            .bytes()
            .all(|c| c.is_ascii_digit())
    {
        (Tool::Time, 0, "本地时间")
    } else if first.is_ascii_digit() || first == '-' {
        (Tool::Units, 0, "单位换算")
    } else if input.contains('%')
        && input
            .as_bytes()
            .windows(3)
            .any(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
    {
        (Tool::Url, 1, "URL 解码")
    } else if input.len() >= 8
        && input.ends_with('=')
        && input.len().is_multiple_of(4)
        && !input.contains(char::is_whitespace)
    {
        (Tool::Base64, 1, "Base64 解码")
    } else {
        return None;
    };
    let result = tool.convert(input, op).ok()?.text;
    if result.is_empty() || result.chars().any(|c| c.is_control() && !c.is_whitespace()) {
        return None;
    }
    let local_time = if tool == Tool::Time {
        Some(time::convert(input, 1).ok()?)
    } else {
        None
    };
    Some(Suggestion {
        tool,
        result,
        hint,
        local_time,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_are_explicitly_bounded_and_never_evaluate_commands() {
        for s in [
            "",
            "rm sample",
            ">echo 42",
            "100",
            "1+3",
            "12345678",
            "[invalid",
            "%FF",
            "a=b",
            "https://example.invalid",
        ] {
            assert!(suggest(s).is_none(), "{s}");
        }
        for (input, tool) in [
            ("1700000000", Tool::Time),
            ("12 km to m", Tool::Units),
            (r#"{"x":1}"#, Tool::Json),
            ("#f00", Tool::Color),
            ("a%20b", Tool::Url),
            ("SGVsbG8=", Tool::Base64),
        ] {
            assert_eq!(suggest(input).unwrap().tool, tool);
        }
        assert!(Tool::Json.convert(&"x".repeat(MAX_INPUT + 1), 0).is_err());
        assert!(Tool::Qr.convert(&"字".repeat(342), 0).is_err());
        assert!(Tool::Base64.convert("AA==", 1).is_err());
        assert!(Tool::Time.convert("1", 9).is_err());
    }
    #[test]
    fn qr_bitmap_has_integral_modules_and_a_clean_quiet_zone() {
        let output = Tool::Qr.convert("flowGo", 0).unwrap();
        let visual = output.visual.unwrap();
        assert!(visual.bitmap(24).is_none());
        let (side, pixels) = visual.bitmap(180).unwrap();
        assert_eq!(side, 29 * 6);
        let width = side as usize;
        for y in 0..width {
            for x in 0..width {
                let pixel = &pixels[(y * width + x) * 4..][..4];
                if x < 24 || y < 24 || x >= width - 24 || y >= width - 24 {
                    assert_eq!(pixel, [255; 4]);
                }
                if y == 24 && (24..66).contains(&x) {
                    assert_eq!(pixel, [0, 0, 0, 255]);
                }
            }
        }
    }
}
