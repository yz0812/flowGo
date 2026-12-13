use super::Result;

pub(super) fn parse(input: &str) -> Result<[u8; 3]> {
    let value = input.trim().to_ascii_lowercase();
    let invalid = "请输入 #RGB、#RRGGBB 或 rgb(0, 101, 44)";
    if let Some(inner) = value.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        return inner
            .split(',')
            .map(|s| s.trim().parse::<u8>())
            .collect::<std::result::Result<Vec<_>, _>>()
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| invalid.into());
    }
    let hex = value.strip_prefix('#').ok_or(invalid)?;
    if !(hex.len() == 3 || hex.len() == 6) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid.into());
    }
    let n = hex.len() / 3;
    let mut out = [0; 3];
    for (i, channel) in out.iter_mut().enumerate() {
        *channel = u8::from_str_radix(&hex[i * n..(i + 1) * n], 16).map_err(|_| invalid)?
            * if n == 1 { 17 } else { 1 };
    }
    Ok(out)
}
pub(super) fn format([r, g, b]: [u8; 3], op: usize) -> String {
    match op {
        0 => format!("#{r:02X}{g:02X}{b:02X}"),
        1 => format!("rgb({r}, {g}, {b})"),
        2 => {
            let [r, g, b] = [r, g, b].map(|v| f64::from(v) / 255.);
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let l = (max + min) / 2.;
            let diff = max - min;
            let (h, s) = if diff == 0. {
                (0., 0.)
            } else {
                let hue = if max == r {
                    (g - b) / diff
                } else if max == g {
                    (b - r) / diff + 2.
                } else {
                    (r - g) / diff + 4.
                };
                (
                    (hue * 60.).rem_euclid(360.),
                    diff / (1. - (2. * l - 1.).abs()),
                )
            };
            format!(
                "hsl({}, {:.1}%, {:.1}%)",
                h.round() as u32 % 360,
                s * 100.,
                l * 100.
            )
        }
        _ => unreachable!(),
    }
}
#[test]
fn colors_are_checked_before_rendering() {
    assert_eq!(format(parse("#00652C").unwrap(), 1), "rgb(0, 101, 44)");
    assert_eq!(
        format(parse("rgb(255, 0, 0)").unwrap(), 2),
        "hsl(0, 100.0%, 50.0%)"
    );
    assert_eq!(format(parse("#0ac").unwrap(), 0), "#00AACC");
    assert_eq!(format(parse("#fff").unwrap(), 2), "hsl(0, 0.0%, 100.0%)");
    for bad in ["#🐱", "#12345", "#GGG", "rgb(0, 10, 300)"] {
        assert!(parse(bad).is_err());
    }
}
