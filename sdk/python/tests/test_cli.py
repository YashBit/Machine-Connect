"""SDK-10: `liquidgate agent init` makes a key readable only by its owner, prints the
public key as Liquid Gate registers it, never prints the secret, and never overwrites a
key."""

import os
import stat

import pytest

from liquidgate import AgentKey
from liquidgate.cli import main
from liquidgate.keys import AgentKeyError


def test_sdk_10_agent_init_makes_an_owner_only_key_and_prints_its_public_key(tmp_path, capsys):
    path = tmp_path / "agent.key"
    assert main(["agent", "init", "--key-file", str(path)]) == 0
    printed = capsys.readouterr().out.strip()
    secret = path.read_text().strip()
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert len(secret) == 64 and secret not in printed
    assert printed == AgentKey.load(path).public_key_der_hex()
    assert len(printed) == 176 and printed.startswith("3056301006072a8648ce3d0201")

    assert main(["agent", "public-key", "--key-file", str(path)]) == 0
    assert capsys.readouterr().out.strip() == printed

    assert main(["agent", "init", "--key-file", str(path)]) == 1, "never overwrites"
    assert path.read_text().strip() == secret


def test_sdk_10_a_key_others_can_read_is_refused(tmp_path):
    path = tmp_path / "agent.key"
    AgentKey.generate().save(path)
    os.chmod(path, 0o644)
    with pytest.raises(AgentKeyError):
        AgentKey.load(path)
