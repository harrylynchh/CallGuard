"""Trains the scam-wording classifier and writes detector/model.json.

    python ml/train.py
    python ml/train.py --extra-scam path/to/transcripts-all.txt --exclude BA48FDC4

Model: TF-IDF (word unigrams + bigrams, binary term presence, L2-normalised)
into logistic regression. The exported JSON holds, per n-gram, its IDF and its
weight, plus the bias, so the Rust detector can score text without Python.
The tokenizer here and in detector/src/model.rs must stay identical.
"""

import argparse
import json
import re
from pathlib import Path

import numpy as np
from scipy.sparse.csgraph import connected_components
from sklearn.feature_extraction.text import TfidfVectorizer
from sklearn.linear_model import LogisticRegression
from sklearn.metrics.pairwise import cosine_similarity
from sklearn.model_selection import GroupKFold, StratifiedKFold, cross_val_predict
from sklearn.pipeline import make_pipeline

ROOT = Path(__file__).resolve().parent
TOKEN_PATTERN = r"[a-z0-9']+"
MIN_WORDS = 12  # the detector ignores calls shorter than this
C = 10

# Hand-written texts used to check the Rust scorer against this exporter.
PARITY_TEXTS = [
    "This is the IRS. There is a warrant for your arrest, so buy gift cards right now.",
    "Hi, it's Maria from Dr. Patel's office confirming your cleaning on Tuesday morning, please call if you need to reschedule.",
    "We need your bank account number and your social security number to release your grant money today.",
    "Your prescription is ready for pickup at the pharmacy, and there is no charge for the refill this week.",
    "Don\u2019t hang up! Your computer has a virus and we need remote access to fix it immediately.",
]


def clean(text: str) -> str:
    """Removes dataset artifacts that would let the model cheat."""
    text = re.sub(r"^\s*\d+\.\s*", "", text)  # "12." numbering only in the scam file
    text = re.sub(r"\[[^\]]*\]", " ", text)  # [Greetings], [Company] placeholders
    return text.replace("\u2019", "'")


def split_paragraphs(raw: str) -> list[str]:
    raw = raw.replace("\r\n", "\n")
    return [clean(p.strip()) for p in re.split(r"\n\s*\n", raw) if p.strip()]


def load_dump(raw: str, exclude: set[str]) -> list[str]:
    """Reads a `FILE: voicemail-XXXXXXXX...` transcript dump."""
    blocks = re.split(r"={10,}\nFILE: voicemail-(.{8}).*?\n={10,}\n", raw)[1:]
    return [
        clean(blocks[i + 1].strip())
        for i in range(0, len(blocks), 2)
        if blocks[i] not in exclude and blocks[i + 1].strip()
    ]


def load_extra(path: Path, exclude: set[str]) -> list[str]:
    raw = path.read_text(encoding="utf-8", errors="replace")
    return load_dump(raw, exclude) if "FILE: voicemail-" in raw else split_paragraphs(raw)


def make_pipeline_():
    return make_pipeline(
        TfidfVectorizer(
            lowercase=True,
            token_pattern=TOKEN_PATTERN,
            ngram_range=(1, 2),
            min_df=3,
            binary=True,
        ),
        LogisticRegression(C=C, max_iter=3000),
    )


def near_duplicate_groups(texts: list[str], threshold: float = 0.5) -> np.ndarray:
    """Groups near-identical texts (the same robocall script) so they never
    land on both sides of a train/test split."""
    vectors = TfidfVectorizer(token_pattern=TOKEN_PATTERN).fit_transform(texts)
    similar = cosine_similarity(vectors) >= threshold
    return connected_components(similar)[1]


def export_model(pipe) -> dict:
    vec, lr = pipe[0], pipe[1]
    features = {
        gram: [round(float(vec.idf_[i]), 6), round(float(lr.coef_[0][i]), 6)]
        for gram, i in vec.vocabulary_.items()
    }
    # Parity examples use the exact floats written to the file, so rounding
    # above is part of what the Rust scorer is checked against.
    model = {
        "version": 1,
        "bias": round(float(lr.intercept_[0]), 6),
        "min_words": MIN_WORDS,
        "features": dict(sorted(features.items())),
    }
    model["parity"] = [
        {"text": t, "p": round(score(model, t), 6)} for t in PARITY_TEXTS
    ]
    return model


def score(model: dict, text: str) -> float:
    """Pure-Python twin of the Rust scorer (used by tests, no sklearn)."""
    tokens = re.findall(TOKEN_PATTERN, text.replace("\u2019", "'").lower())
    grams = set(tokens) | {f"{a} {b}" for a, b in zip(tokens, tokens[1:])}
    present = [model["features"][g] for g in grams if g in model["features"]]
    z = model["bias"]
    if present:
        norm = sum(idf * idf for idf, _ in present) ** 0.5
        z += sum(idf * w for idf, w in present) / norm
    return 1.0 / (1.0 + np.exp(-z))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--scam", type=Path, default=ROOT / "data/English_Scam.txt")
    ap.add_argument("--nonscam", type=Path, default=ROOT / "data/English_NonScam.txt")
    ap.add_argument("--extra-scam", type=Path, action="append", default=[])
    ap.add_argument("--extra-nonscam", type=Path, action="append", default=[])
    ap.add_argument("--exclude", action="append", default=[], help="voicemail IDs to skip")
    ap.add_argument("--out", type=Path, default=ROOT.parent / "detector/model.json")
    args = ap.parse_args()
    exclude = set(args.exclude)

    scam = split_paragraphs(args.scam.read_text(encoding="utf-8", errors="replace"))
    non = split_paragraphs(args.nonscam.read_text(encoding="utf-8", errors="replace"))
    x = scam + non
    y = np.array([1] * len(scam) + [0] * len(non))
    print(f"dataset: {len(scam)} scam, {len(non)} non-scam")

    p = cross_val_predict(
        make_pipeline_(), x, y,
        cv=StratifiedKFold(5, shuffle=True, random_state=0), method="predict_proba",
    )[:, 1]
    fp, fn = int(((p > 0.5) & (y == 0)).sum()), int(((p <= 0.5) & (y == 1)).sum())
    print(f"5-fold CV on dataset: accuracy {((p > 0.5) == y).mean():.3f} (false alarms {fp}, misses {fn})")
    print("  (optimistic: the dataset is templated, so folds share wording)")

    extra_scam = [t for f in args.extra_scam for t in load_extra(f, exclude)]
    extra_non = [t for f in args.extra_nonscam for t in load_extra(f, exclude)]
    for label, extra in (("scam", extra_scam), ("non-scam", extra_non)):
        if len(extra) < 5:
            continue
        groups = near_duplicate_groups(extra)
        k = min(5, len(set(groups)))
        hits = 0
        for tr, te in GroupKFold(k).split(extra, groups=groups):
            m = make_pipeline_().fit(
                x + [extra[i] for i in tr],
                list(y) + [1 if label == "scam" else 0] * len(tr),
            )
            pred = m.predict_proba([extra[i] for i in te])[:, 1] > 0.5
            hits += int(pred.sum() if label == "scam" else (~pred).sum())
        what = "flagged as scam" if label == "scam" else "kept as non-scam"
        print(f"extra {label}: {len(extra)} texts in {len(set(groups))} distinct scripts; "
              f"{hits}/{len(extra)} {what} when their script was held out")

    pipe = make_pipeline_().fit(
        x + extra_scam + extra_non,
        list(y) + [1] * len(extra_scam) + [0] * len(extra_non),
    )
    names = np.array(pipe[0].get_feature_names_out())
    order = np.argsort(pipe[1].coef_[0])
    print("most 'scam' n-grams:", list(names[order[-15:]][::-1]))
    print("most 'legit' n-grams:", list(names[order[:15]]))

    model = export_model(pipe)
    args.out.write_text(json.dumps(model, separators=(",", ":")) + "\n")
    print(f"wrote {args.out} ({len(model['features'])} n-grams, {args.out.stat().st_size // 1024} KB)")


if __name__ == "__main__":
    main()
