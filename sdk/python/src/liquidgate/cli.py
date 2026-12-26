"""The command line, for the two who hold a key.

The agent's (D110):

    liquidgate agent init --key-file agent.key      # makes the key, prints its public key
    liquidgate agent public-key --key-file agent.key

The organisation's, whose key moves its money (SGN-05):

    liquidgate org init --key-file org.key          # makes the key, prints its public key
    liquidgate org public-key --key-file org.key
    liquidgate org sign --key-file org.key --request request.json [--agent-public-key HEX]
    liquidgate org agent-config --key-file org.key --request request.json ... --out liquidgate.json

A secret goes to a new file readable only by its owner and is never printed. `org sign`
says on stderr what the request does, read from what is signed, and prints the signature
alone on stdout; a request that does anything else is refused. `--request` takes what the
API answered: a signing request, or the account or agent that carries one (`-`: stdin).
"""

import argparse
import json
import sys
from pathlib import Path

from .config import Config, ConfigError
from .keys import AgentKey, AgentKeyError
from .org import OrgKey, Refused, Reviewed, review


def main(argv=None) -> int:
    args = _parser().parse_args(argv)
    try:
        args.run(args)
    except FileExistsError as error:
        print(f"{error.filename} exists; not overwriting it", file=sys.stderr)
        return 1
    except Refused as error:
        print(f"not signed: {error}", file=sys.stderr)
        return 1
    except (AgentKeyError, ConfigError, OSError) as error:
        print(str(error), file=sys.stderr)
        return 1
    return 0


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="liquidgate", description="The Liquid Gate agent SDK.")
    groups = parser.add_subparsers(dest="group", required=True)
    agent = groups.add_parser("agent", help="the agent's key").add_subparsers(dest="command", required=True)
    org = groups.add_parser("org", help="the organisation's key").add_subparsers(dest="command", required=True)

    def command(group, name: str, about: str, run) -> argparse.ArgumentParser:
        sub = group.add_parser(name, help=about)
        sub.add_argument("--key-file", required=True, help="where the secret is kept (mode 0600)")
        sub.set_defaults(run=run)
        return sub

    command(agent, "init", "make the agent's key", lambda args: _init(AgentKey.generate(), args))
    command(agent, "public-key", "print the agent's public key", lambda args: _show(AgentKey.load(args.key_file)))
    command(org, "init", "make the organisation's account key", lambda args: _init(OrgKey.generate(), args))
    command(org, "public-key", "print the account key's public key", lambda args: _show(OrgKey.load(args.key_file)))
    sign = command(org, "sign", "check a signing request and sign it", _sign)
    config = command(org, "agent-config", "write the agent's config from its signed registration", _agent_config)
    for sub in (sign, config):
        sub.add_argument("--request", required=True, help="the API's answer, as a JSON file (-: stdin)")
        sub.add_argument("--agent-public-key", help="the agent you mean, as its `agent init` printed it")
    config.add_argument("--base-url", required=True, help="where Liquid Gate's API is")
    config.add_argument("--agent-key-file", required=True, help="the agent's key file, relative to the config")
    config.add_argument("--instrument", action="append", required=True, metavar="NAME=ADMIN/ID/DECIMALS")
    config.add_argument("--receiver", action="append", required=True, metavar="LABEL=ADDRESS/INSTRUMENT")
    config.add_argument("--out", required=True, help="the config file to write")
    return parser


def _init(key, args) -> None:
    key.save(args.key_file)
    _show(key)


def _show(key) -> None:
    print(key.public_key_der_hex() if isinstance(key, AgentKey) else key.public_key_hex())


def _reviewed(args, key: OrgKey) -> Reviewed:
    text = sys.stdin.read() if args.request == "-" else Path(args.request).read_text("utf-8")
    try:
        request = json.loads(text)
    except ValueError:
        raise Refused("the request isn't JSON") from None
    if isinstance(request, dict):
        request = request.get("signing_request", request)
    return review(request, key, args.agent_public_key)


def _sign(args) -> None:
    key = OrgKey.load(args.key_file)
    reviewed = _reviewed(args, key)
    print(f"{reviewed.purpose}, as {reviewed.party_id}", file=sys.stderr)
    for what, value in reviewed.does.items():
        print(f"  {what}: {value}", file=sys.stderr)
    print(key.sign(reviewed))


def _agent_config(args) -> None:
    reviewed = _reviewed(args, OrgKey.load(args.key_file))
    if reviewed.purpose != "register_agent":
        raise Refused("only an agent's registration has what its config needs")
    data = {
        "base_url": args.base_url,
        "rail": "canton",
        "registration_id": reviewed.does["registration id"],
        "sender": reviewed.party_id,
        "provider": reviewed.does["through"],
        "key_file": args.agent_key_file,
        "instruments": {
            name: {"admin": admin, "id": id_, "decimals": int(decimals) if decimals.isdigit() else decimals}
            for name, (admin, id_, decimals) in (_pair(text, 3) for text in args.instrument)
        },
        "receivers": {
            label: {"address": address, "instrument": instrument}
            for label, (address, instrument) in (_pair(text, 2) for text in args.receiver)
        },
    }
    out = Path(args.out)
    Config.from_dict(data, out.parent)  # What the agent's SDK would refuse isn't written.
    with out.open("x", encoding="utf-8") as file:
        file.write(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


def _pair(text: str, parts: int) -> tuple:
    name, _, rest = text.partition("=")
    values = rest.split("/")
    if not name or len(values) != parts:
        raise ConfigError(f"{text!r} doesn't have the parts it needs")
    return name, values
