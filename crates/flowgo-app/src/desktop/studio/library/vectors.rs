//! Local mean-pooled word embeddings. Longest dictionary matches take
//! precedence. Limit the prefix of large .vec files, never download a model.
use super::*;
mod sentence;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
};
#[derive(Default, PartialEq)]
pub(super) struct Model {
    terms: HashMap<String, Vec<f32>>,
    max_chars: usize,
    neural: Option<sentence::Encoder>,
}
impl Model {
    pub(super) fn len(&self) -> usize {
        self.neural
            .as_ref()
            .map_or(self.terms.len(), |n| n.tokens.len())
    }
    pub(super) fn is_neural(&self) -> bool {
        self.neural.is_some()
    }
    pub(super) fn memory(&self) -> usize {
        if let Some(net) = &self.neural {
            return net.memory();
        }
        self.terms
            .iter()
            .map(|(k, v)| k.len() + v.len() * 4 + 64)
            .sum()
    }
    pub(super) fn load(path: &Path, t: &Ticket) -> R<Self> {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("flowembed"))
        {
            if !t.current() || sensitive(path) {
                return Err(bad());
            }
            let net = sentence::Encoder::parse(&read(path, 16 << 20)?)?;
            return Ok(Self {
                neural: Some(net),
                ..Default::default()
            });
        }
        let mut terms: HashMap<String, Vec<f32>> = HashMap::new();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vec"))
        {
            let parent = path.parent().ok_or_else(bad)?;
            let id = windows::directory_identity(parent).map_err(ioerr)?;
            let src = windows::ScopedFile::open(parent, &id, path).map_err(ioerr)?;
            let mut reader = BufReader::new(src.take(96 << 20));
            let mut buf = String::new();
            (&mut reader).take(128).read_line(&mut buf).map_err(ioerr)?;
            let header = buf
                .split_whitespace()
                .map(|v| v.parse::<usize>().map_err(|_| bad()))
                .collect::<R<Vec<_>>>()?;
            let [count, dim] = header.as_slice() else {
                return Err(bad());
            };
            if *dim == 0 || *dim > 384 {
                return Err(bad());
            }
            for _ in 0..(*count).min(20_000) {
                if !t.current() {
                    return Err(bad());
                }
                buf.clear();
                if (&mut reader)
                    .take(16385)
                    .read_line(&mut buf)
                    .map_err(ioerr)?
                    > 16384
                {
                    return Err(bad());
                }
                let mut fields = buf.split_whitespace();
                let key = fields.next().ok_or_else(bad)?.to_lowercase();
                let v = fields
                    .map(|s| s.parse::<f32>().map_err(|_| bad()))
                    .collect::<R<Vec<_>>>()?;
                if v.len() != *dim {
                    return Err(bad());
                }
                if name_ok(&key) {
                    terms.entry(key).or_insert(v);
                }
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            let values: BTreeMap<String, Vec<f32>> =
                serde_json::from_slice(&read(path, 1 << 20)?).map_err(|_| bad())?;
            for (key, v) in values {
                terms.insert(key.to_lowercase(), v);
            }
        } else {
            return Err(bad());
        }
        let dim = terms.values().next().ok_or_else(bad)?.len();
        if dim == 0
            || dim > 384
            || terms.len() > 20000
            || terms.iter().any(|(k, v)| {
                !name_ok(k) || v.len() != dim || v.iter().any(|x| !x.is_finite() || x.abs() > 1000.)
            })
        {
            return Err(bad());
        }
        let max_chars = terms.keys().map(|k| k.chars().count()).max().unwrap_or(0);
        Ok(Self {
            terms,
            max_chars,
            neural: None,
        })
    }
    pub(super) fn vector(&self, s: &str) -> Vec<f32> {
        if let Some(net) = &self.neural {
            return net.encode(s);
        }
        if self.terms.is_empty() {
            return vec![];
        }
        let text = s.to_lowercase();
        let mut at: Vec<_> = text.char_indices().map(|(i, _)| i).collect();
        at.push(text.len());
        let mut pos = 0;
        let mut output = vec![];
        while pos + 1 < at.len() {
            let end = (pos + self.max_chars).min(at.len() - 1);
            if let Some((next, word)) = (pos + 1..=end)
                .rev()
                .find_map(|i| self.terms.get(&text[at[pos]..at[i]]).map(|w| (i, w)))
            {
                if output.is_empty() {
                    output.resize(word.len(), 0f32)
                }
                for (x, y) in output.iter_mut().zip(word) {
                    *x += *y;
                }
                pos = next;
            } else {
                pos += 1;
            }
        }
        let norm = output.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0. {
            for x in &mut output {
                *x /= norm
            }
        }
        output
    }
}
