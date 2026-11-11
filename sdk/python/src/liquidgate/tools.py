"""The model's two tools, from `spec/agent-tools.json` (D107), in the format a model
provider expects. The `pay` tool lists the config's receivers by label, with their
currency; nothing else about them reaches the model (D108).

    agent = Agent.from_config_file("liquidgate.json")
    tools = tool_definitions(agent, style="openai")      # also Ollama
    result = call(agent, "pay", '{"receiver": "Vendor A", "amount": "12.50", "memo": "…"}')
"""

import copy
import json

from . import spec

STYLES = ("openai", "anthropic")


def _schema_for_model(schema: dict) -> dict:
    """The input schema without our `x-` notes, which some providers refuse."""
    if isinstance(schema, dict):
        return {k: _schema_for_model(v) for k, v in schema.items() if not k.startswith("x-")}
    if isinstance(schema, list):
        return [_schema_for_model(v) for v in schema]
    return schema


def tool_definitions(agent, style: str = "openai") -> list:
    """The two tools, ready to hand to a model. `style`: `openai` (OpenAI, Ollama) or
    `anthropic`."""
    if style not in STYLES:
        raise ValueError(f"style must be one of {STYLES}")
    receivers = agent.config.receivers
    listed = ", ".join(f"{label} ({receiver.currency})" for label, receiver in receivers.items())
    tools = []
    for tool in spec.agent_tools()["tools"]:
        description = tool["description"].replace("{receivers}", listed)
        schema = _schema_for_model(copy.deepcopy(tool["input_schema"]))
        if tool["name"] == "pay":
            schema["properties"]["receiver"]["enum"] = list(receivers)
        if style == "openai":
            tools.append(
                {"type": "function", "function": {"name": tool["name"], "description": description, "parameters": schema}}
            )
        else:
            tools.append({"name": tool["name"], "description": description, "input_schema": schema})
    return tools


def call(agent, name: str, arguments) -> dict:
    """Runs the tool the model called. `arguments` may be a dict or JSON text (OpenAI
    sends text). Unknown tools and arguments are the caller's error: `ValueError`."""
    if isinstance(arguments, str):
        arguments = json.loads(arguments or "{}")
    if not isinstance(arguments, dict):
        raise ValueError("tool arguments must be an object")
    tool = next((t for t in spec.agent_tools()["tools"] if t["name"] == name), None)
    if tool is None:
        raise ValueError(f"no tool named {name!r}")
    allowed = set(tool["input_schema"]["properties"])
    required = set(tool["input_schema"]["required"])
    if not required <= set(arguments) or not set(arguments) <= allowed:
        raise ValueError(f"{name} takes {sorted(required)}")
    if name == "pay":
        return agent.pay(arguments["receiver"], arguments["amount"], arguments["memo"])
    return agent.payment_status(arguments["payment_id"])
