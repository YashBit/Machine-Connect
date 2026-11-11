"""`liquidgate agent init`: the agent's key (D110).

    liquidgate agent init --key-file agent.key      # makes the key, prints its public key
    liquidgate agent public-key --key-file agent.key

The secret goes to a new file readable only by its owner and is never printed. The
public key is what the organisation registers for the agent.
"""

import argparse
import sys

from .keys import AgentKey, AgentKeyError


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog="liquidgate", description="The Liquid Gate agent SDK.")
    commands = parser.add_subparsers(dest="group", required=True)
    agent = commands.add_parser("agent", help="the agent's key").add_subparsers(dest="command", required=True)
    for command, about in [("init", "make the agent's key"), ("public-key", "print the agent's public key")]:
        sub = agent.add_parser(command, help=about)
        sub.add_argument("--key-file", required=True, help="where the secret is kept (mode 0600)")
    args = parser.parse_args(argv)

    try:
        if args.command == "init":
            key = AgentKey.generate()
            key.save(args.key_file)
        else:
            key = AgentKey.load(args.key_file)
    except FileExistsError:
        print(f"{args.key_file} exists; not overwriting an agent's key", file=sys.stderr)
        return 1
    except (AgentKeyError, OSError) as error:
        print(str(error), file=sys.stderr)
        return 1
    print(key.public_key_der_hex())
    return 0
