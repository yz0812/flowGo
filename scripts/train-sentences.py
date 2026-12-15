"""Train a small local sentence encoder from UTF-8 JSON groups of paraphrases."""
import argparse
from collections import Counter
import json
from pathlib import Path

import numpy as np


def tokens(text):
    chars = [c for c in text.lower() if not c.isspace()]
    return chars + [a + b for a, b in zip(chars, chars[1:])]


def train(groups, epochs):
    if not 2 <= len(groups) <= 128 or not all(isinstance(g, list) and len(g) >= 2 for g in groups):
        raise ValueError("Provide 2–128 groups of at least two related sentences")
    rows = [(label, tokens(s)) for label, group in enumerate(groups) for s in group]
    if len(rows) > 2048 or not all(0 < len(words) <= 1023 for _, words in rows):
        raise ValueError("Limit input to 2048 non-empty examples of up to 512 characters")
    vocab = {word: i for i, (word, _) in enumerate(
        Counter(w for _, words in rows for w in words).most_common(20000))}
    counts = np.zeros((len(rows), len(vocab)), dtype=np.float32)
    for i, (_, words) in enumerate(rows):
        for word in words:
            if word in vocab:
                counts[i, vocab[word]] += 1
    if not counts.sum(axis=1).all():
        raise ValueError("A training row has no known tokens")
    counts /= counts.sum(axis=1, keepdims=True)
    labels = np.array([label for label, _ in rows])
    targets = (labels[:, None] == labels[None, :]).astype(np.float32)
    rng = np.random.default_rng(42)
    weights = [rng.normal(0, .12, (len(vocab), 32)).astype(np.float32),
               rng.normal(0, .12, (32, 24)).astype(np.float32)]
    moment = [np.zeros_like(w) for w in weights]
    variance = [np.zeros_like(w) for w in weights]
    # Train both the input embeddings and nonlinear encoder to approximate
    # pairwise similarity labels. All data and gradients stay in this process.
    for step in range(1, epochs + 1):
        pooled = counts @ weights[0]
        hidden = np.tanh(pooled @ weights[1])
        scale = np.maximum(np.linalg.norm(hidden, axis=1, keepdims=True), 1e-8)
        encoded = hidden / scale
        residual = encoded @ encoded.T - targets
        grad = 4 * residual @ encoded / residual.size
        delta = (grad - encoded * (grad * encoded).sum(axis=1, keepdims=True)) / scale
        delta *= 1 - hidden * hidden
        grads = [counts.T @ (delta @ weights[1].T), pooled.T @ delta]
        for w, m, v, g in zip(weights, moment, variance, grads):
            m[:] = .9 * m + .1 * g
            v[:] = .999 * v + .001 * g * g
            w -= .01 * (m / (1 - .9 ** step)) / (np.sqrt(v / (1 - .999 ** step)) + 1e-8)
    print(f"{len(rows)} sentences, {len(vocab)} tokens, training MSE {np.mean(residual**2):.6f}")
    return {"version": 1, "tokens": {k: weights[0][i].astype(float).round(6).tolist() for k, i in vocab.items()},
            "projection": weights[1].T.astype(float).round(6).tolist()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pairs", type=Path)
    parser.add_argument("model", type=Path)
    parser.add_argument("--epochs", type=int, default=120)
    args = parser.parse_args()
    if args.model.suffix != ".flowembed" or not 1 <= args.epochs <= 10000:
        parser.error("Use .flowembed and 1–10000 epochs")
    data = train(json.loads(args.pairs.read_text(encoding="utf-8")), args.epochs)
    payload = json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()
    if len(payload) > 16 << 20:
        raise ValueError("Model too large")
    with args.model.open("xb") as output:
        output.write(payload)
