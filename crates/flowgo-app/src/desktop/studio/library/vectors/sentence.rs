//! Mean character and bigram embeddings, learned tanh projection, L2 norm.
//! Only numeric weights are accepted. Never deserialize executable operators.
use super::*;

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Encoder {
    version: u32,
    pub tokens: HashMap<String, Vec<f32>>,
    projection: Vec<Vec<f32>>,
}

impl Encoder {
    pub fn parse(raw: &[u8]) -> R<Self> {
        let net: Self = serde_json::from_slice(raw).map_err(|_| bad())?;
        let dim = net.tokens.values().next().ok_or_else(bad)?.len();
        if net.version != 1
            || !(1..=128).contains(&dim)
            || net.tokens.len() > 20000
            || !(2..=384).contains(&net.projection.len())
            || net.tokens.keys().any(|k| {
                !(1..=2).contains(&k.chars().count()) || k.chars().any(char::is_whitespace)
            })
            || net
                .tokens
                .values()
                .chain(net.projection.iter())
                .any(|v| v.len() != dim || v.iter().any(|x| !x.is_finite() || x.abs() > 1000.0))
        {
            return Err(bad());
        }
        Ok(net)
    }

    pub fn memory(&self) -> usize {
        self.tokens
            .iter()
            .map(|(k, v)| k.len() + v.len() * 4 + 64)
            .sum::<usize>()
            + self
                .projection
                .iter()
                .map(|row| row.len() * 4 + 24)
                .sum::<usize>()
    }

    pub fn encode(&self, text: &str) -> Vec<f32> {
        let mut pooled = vec![0.0; self.projection[0].len()];
        let mut count = 0usize;
        let mut token = String::with_capacity(8);
        let mut prev = None;
        for c in text
            .to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .take(512)
        {
            token.clear();
            token.push(c);
            for first in std::iter::once(None).chain(prev.map(Some)) {
                if let Some(a) = first {
                    token.insert(0, a)
                }
                if let Some(v) = self.tokens.get(&token) {
                    for (x, y) in pooled.iter_mut().zip(v) {
                        *x += *y;
                    }
                    count += 1;
                }
            }
            prev = Some(c);
        }
        if count == 0 {
            return vec![];
        }
        let mut out: Vec<_> = self
            .projection
            .iter()
            .map(|weights| {
                let sum = weights.iter().zip(&pooled).map(|(w, x)| w * x).sum::<f32>();
                (sum / count as f32).tanh()
            })
            .collect();
        let norm = out.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm <= f32::EPSILON {
            return vec![];
        }
        for x in &mut out {
            *x /= norm;
        }
        out
    }
}

#[test]
fn neural_retrieval_without_a_literal_match() {
    let raw = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/validation/m4-m5/demo.flowembed"
    ));
    let net = Encoder::parse(raw).unwrap();
    let query = net.encode("断电后如何接着建索引");
    let score = |text: &str| {
        query
            .iter()
            .zip(net.encode(text))
            .map(|(a, b)| a * b)
            .sum::<f32>()
    };
    let good = score("使用检查点恢复时，先核对卷身份与日志编号。");
    let unrelated = score("供应商含税采购报价");
    assert!(good > 0.25 && good > unrelated, "{good} vs {unrelated}");
    assert!(net.encode("🧩").is_empty());
    assert!(
        Encoder::parse(br#"{"version":1,"tokens":{"x":[1]},"projection":[[1],[2,3]]}"#).is_err()
    );
}
