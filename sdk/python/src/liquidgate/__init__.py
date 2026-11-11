"""liquidgate: the Liquid Gate agent SDK (milestone 10, ADR 0009).

It holds the agent's key, signs every payment inside the SDK, and gives the model two
tools, `pay` and `payment_status`. The model never sees a key, a rail, a fee, a nonce or
an address.

    from liquidgate import Agent, tool_definitions, call

    agent = Agent.from_config_file("liquidgate.json")
    tools = tool_definitions(agent, style="openai")   # hand these to the model
    result = call(agent, name, arguments)             # run what the model called
"""

from .agent import Agent, new_payment_id
from .config import Config, ConfigError
from .keys import AgentKey
from .tools import call, tool_definitions

__version__ = "0.1.0"
__all__ = ["Agent", "AgentKey", "Config", "ConfigError", "call", "new_payment_id", "tool_definitions"]
