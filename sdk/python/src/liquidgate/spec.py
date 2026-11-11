"""The model's tools and the reasons, from the copies of `spec/` shipped with the SDK
(D107). Loaded once."""

import json
from functools import lru_cache
from importlib import resources


@lru_cache(maxsize=None)
def agent_tools() -> dict:
    """`spec/agent-tools.json`."""
    return json.loads(resources.files("liquidgate").joinpath("spec/agent-tools.json").read_text("utf-8"))


@lru_cache(maxsize=None)
def reasons() -> dict:
    """Each reason by its code: `outcomes`, `sdk_retries` and the model's `message`."""
    data = json.loads(resources.files("liquidgate").joinpath("spec/reasons.json").read_text("utf-8"))
    return {reason["code"]: reason for reason in data["reasons"]}


def status_message(status: str) -> str:
    """What a status means to the model."""
    return agent_tools()["statuses"][status]


def reason_message(code: str) -> str:
    """What a reason means to the model, and what to do."""
    return reasons()[code]["message"]


def sdk_retries(code: str) -> bool:
    """True if the SDK re-signs a payment refused for this reason (D103)."""
    reason = reasons().get(code)
    return bool(reason and reason["sdk_retries"])
