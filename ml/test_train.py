"""Tests for ml/train.py. Run from the repo root: python -m pytest ml"""

import json
import sys
from pathlib import Path

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).parent))
import train  # noqa: E402

SCAM = [
    "we need your bank account number and credit card details to release your prize money",
    "your computer has a virus so give us remote access and your login credentials now",
    "this is the irs and there is a warrant so pay with gift cards and your bank information",
    "you won a free vacation so send your credit card number and pay a small processing fee",
] * 5
LEGIT = [
    "this is your pharmacy and your prescription is ready for pickup whenever you like",
    "we are calling to confirm your dental appointment on tuesday would you like to reschedule",
    "your library book is due soon and you can renew it online or at any branch",
    "hello this is your school about the spring concert would you like to volunteer to help",
] * 5


def fitted():
    pipe = train.make_pipeline_()
    pipe.fit(SCAM + LEGIT, [1] * len(SCAM) + [0] * len(LEGIT))
    return pipe


def test_clean_removes_numbering_placeholders_and_curly_quotes():
    assert train.clean("12.\t[Greetings], this is [Company] Bank.") == " , this is   Bank."
    assert train.clean("Don\u2019t tell anyone") == "Don't tell anyone"
    assert train.clean("5 gift cards") == "5 gift cards"  # no dot, so untouched


def test_split_paragraphs_handles_windows_line_endings_and_blank_runs():
    raw = "1.\tfirst call\r\n\r\n\r\n2.\tsecond call\r\n"
    assert train.split_paragraphs(raw) == ["first call", "second call"]


def test_load_dump_reads_voicemail_blocks_and_honours_exclude():
    bar = "=" * 40
    raw = f"# header\n\n{bar}\nFILE: voicemail-AAAA1111-x.m4a\n{bar}\nfirst text\n\n{bar}\nFILE: voicemail-BBBB2222-y.m4a\n{bar}\nsecond text\n"
    assert train.load_dump(raw, set()) == ["first text", "second text"]
    assert train.load_dump(raw, {"BBBB2222"}) == ["first text"]


def test_exported_model_scores_exactly_like_sklearn():
    pipe = fitted()
    model = train.export_model(pipe)
    for text in train.PARITY_TEXTS + SCAM[:2] + LEGIT[:2]:
        expected = pipe.predict_proba([train.clean(text)])[0, 1]
        assert train.score(model, text) == pytest.approx(expected, abs=1e-4), text


def test_exported_model_has_the_fields_the_rust_loader_needs():
    model = json.loads(json.dumps(train.export_model(fitted())))
    assert model["version"] == 1
    assert model["min_words"] == train.MIN_WORDS
    assert all(len(v) == 2 for v in model["features"].values())
    assert len(model["parity"]) == len(train.PARITY_TEXTS)


def test_model_separates_the_two_classes():
    model = train.export_model(fitted())
    scam = [train.score(model, t) for t in SCAM[:4]]
    legit = [train.score(model, t) for t in LEGIT[:4]]
    assert min(scam) > 0.5 > max(legit)


def test_near_duplicate_groups_keep_copies_of_a_script_together():
    texts = [
        "call me back about your loan file today please",
        "call me back about your loan file today thanks",
        "your prescription is ready for pickup at the pharmacy",
    ]
    groups = train.near_duplicate_groups(texts)
    assert groups[0] == groups[1] != groups[2]


def test_score_is_just_the_bias_when_no_ngram_is_known():
    model = {"bias": -1.0, "features": {}}
    assert train.score(model, "completely unknown words here") == pytest.approx(
        1 / (1 + np.exp(1.0))
    )
