# liquidgate (Python SDK)

**Job:** the agent's side of Liquid Gate. It holds the agent's key, signs every payment
inside the SDK, and gives the model two tools, `pay` and `payment_status`. The model
never sees a key, a rail, a fee, a nonce or an address.

**Must never:** take a receiver from Liquid Gate, print the agent's secret, or send a
payment twice under two ids (rule 1; ADR 0009).

**Built in:** milestone 10 (ADR 0009). **Tested at:** L0 (signing, golden vectors), L3
(a stub of the agent routes over HTTP). **Scenarios:** SDK-01..11 in `docs/scenarios.md`.

## Use

```bash
liquidgate agent init --key-file agent.key    # prints the public key to register
```

```python
from liquidgate import Agent, call, tool_definitions

agent = Agent.from_config_file("liquidgate.json")
tools = tool_definitions(agent, style="openai")       # or "anthropic"; Ollama uses "openai"
# ... the model calls a tool ...
result = call(agent, tool_name, tool_arguments)       # hand `result` back to the model
```

The config is JSON, written by the organisation at registration (D106): `base_url`,
`registration_id`, `sender`, `provider`, `key_file`, `instruments` and `receivers`; see
`src/liquidgate/config.py`.

| Module | Gives you |
|---|---|
| `agent` | `Agent.pay`, `Agent.payment_status`: retries under the same id (D102), re-signs what `sdk_retries` marks (D103) |
| `tools` | `tool_definitions` (OpenAI/Ollama, Anthropic), `call` |
| `canton_v3`, `request_v1`, `amounts` | the signed messages and amounts, byte for byte as `lg-core` |
| `keys` | `AgentKey`: RFC 6979, low-s; `verify` accepts high-s |
| `config`, `http`, `spec` | the config file, HTTP over the standard library, the bundled `spec/` copies |
| `cli` | `liquidgate agent init`, `liquidgate agent public-key` |

## Test

```bash
python3 -m venv sdk/python/.venv \
&& sdk/python/.venv/bin/pip install -e 'sdk/python[test]' \
&& sdk/python/.venv/bin/pytest sdk/python
```
