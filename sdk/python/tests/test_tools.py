"""SDK-05: the model's tools come from `spec/agent-tools.json`, list receivers by label
with their currency, carry nothing the model must not see (D108), and come in the
OpenAI/Ollama and Anthropic formats."""

import json

import pytest
from test_agent import config

from liquidgate import Agent, AgentKey, call, spec, tool_definitions


class FakeAgent(Agent):
    def __init__(self) -> None:
        super().__init__(config("http://127.0.0.1:9"), AgentKey.from_secret_hex("07" * 32))
        self.calls = []

    def pay(self, receiver, amount, memo):
        self.calls.append(("pay", receiver, amount, memo))
        return {"status": "pending"}

    def payment_status(self, payment_id):
        self.calls.append(("payment_status", payment_id))
        return {"status": "settled"}


def test_sdk_05_receivers_appear_by_label_and_nothing_the_model_must_not_see():
    agent = FakeAgent()
    for style in ["openai", "anthropic"]:
        tools = tool_definitions(agent, style)
        text = json.dumps(tools)
        assert "Vendor A (CC), Vendor B (cETH)" in text
        for hidden in ["vendor-a::", "1220", "DSO::", "canton", "reg-0001", "x-enum-from", "{receivers}"]:
            assert hidden not in text, (style, hidden)
    openai = tool_definitions(agent, "openai")
    assert [t["function"]["name"] for t in openai] == ["pay", "payment_status"]
    pay = openai[0]["function"]["parameters"]
    assert pay["properties"]["receiver"]["enum"] == ["Vendor A", "Vendor B"]
    assert pay["required"] == ["receiver", "amount", "memo"]
    anthropic = tool_definitions(agent, "anthropic")
    assert anthropic[1]["name"] == "payment_status"
    assert anthropic[1]["input_schema"] == spec.agent_tools()["tools"][1]["input_schema"]
    with pytest.raises(ValueError):
        tool_definitions(agent, "gemini")


def test_sdk_05_a_call_runs_the_tool_with_json_text_or_an_object():
    agent = FakeAgent()
    assert call(agent, "pay", '{"receiver": "Vendor A", "amount": "1", "memo": "m"}') == {"status": "pending"}
    assert call(agent, "payment_status", {"payment_id": "pay_x"}) == {"status": "settled"}
    assert agent.calls == [("pay", "Vendor A", "1", "m"), ("payment_status", "pay_x")]
    for name, args in [("pay", {"receiver": "Vendor A"}), ("pay", {"receiver": "A", "amount": "1", "memo": "m", "rail": "arc"}), ("refund", {})]:
        with pytest.raises(ValueError):
            call(agent, name, args)
