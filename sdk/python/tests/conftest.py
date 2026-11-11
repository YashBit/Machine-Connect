"""Shared paths. The golden vectors are read from the repo, never copied (P3)."""

import json
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[3]
GOLDEN = REPO / "tests" / "golden"
SPEC = REPO / "spec"


def golden(name: str) -> dict:
    return json.loads((GOLDEN / name).read_text(encoding="utf-8"))


@pytest.fixture
def canton_v3_vectors() -> dict:
    return golden("canton_v3/vectors.json")


@pytest.fixture
def request_v1_vectors() -> dict:
    return golden("lg_request_v1/vectors.json")
