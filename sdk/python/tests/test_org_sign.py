"""SGN-05: the organisation's tool recomputes the hash from a request's content and refuses
to sign when it differs, when the content doesn't do what the purpose says, or when it acts
for another party. The hashes are Digital Asset's own (`tests/golden/canton_signing`)."""

import copy
import json
import os
import stat
from pathlib import Path

import pytest

from liquidgate import canton_signing as canton
from liquidgate.agent import Agent
from liquidgate.cli import main
from liquidgate.org import OrgKey, Refused, review
from liquidgate.protobuf import DecodeError

VECTORS = json.loads(
    (Path(__file__).parents[3] / "tests" / "golden" / "canton_signing" / "vectors.json").read_text("utf-8")
)
REQUESTS, REFUSED = VECTORS["requests"], VECTORS["refused"]
AGENT_KEY = VECTORS["agent_public_key_der_hex"]


@pytest.fixture
def key_file(tmp_path):
    path = tmp_path / "org.key"
    path.write_text(VECTORS["organisation_seed_hex"] + "\n")
    path.chmod(0o600)
    return path


@pytest.fixture
def key(key_file):
    return OrgKey.load(key_file)


def test_sgn_05_every_request_that_does_what_it_says_is_signed_over_the_ledgers_own_hash(key):
    assert VECTORS["party_id"].endswith("::" + key.fingerprint())
    for name, request in REQUESTS.items():
        reviewed = review(request, key, AGENT_KEY)
        assert reviewed.hash.hex() == request["hash_hex"], name
        signature = bytes.fromhex(key.sign(reviewed))
        key._key.public_key().verify(signature, reviewed.hash)
    does = review(REQUESTS["register_agent"], key, AGENT_KEY).does
    assert does["lets this agent key pay from your account"] == AGENT_KEY
    assert does["through"] == VECTORS["provider"]
    assert "participant::" in review(REQUESTS["open_account_in_one"], key).does["hosted by"]


def test_sgn_05_every_kind_of_value_and_node_hashes_as_canton_does(key):
    request = REFUSED["every_kind_of_node"]
    prepared = canton.read_prepared(canton.from_base64(request["prepared_transaction_b64"]))
    assert canton.prepared_hash(prepared).hex() == request["hash_hex"]


@pytest.mark.parametrize(
    "name, why",
    [
        ("every_kind_of_node", "acts for another party"),
        ("another_party_acts_too", "acts for another party"),
        ("a_used_nonce", "first nonce"),
        ("another_package", "isn't the version"),
        ("a_second_thing", "2 things"),
        ("a_participant_that_can_act_alone", "without your signature"),
        ("another_key_too", "another key"),
        ("no_key", "doesn't open an account"),
        ("a_removal", "another way"),
    ],
)
def test_sgn_05_content_that_does_something_else_is_refused_though_its_hash_is_true(key, name, why):
    with pytest.raises(Refused, match=why):
        review(REFUSED[name], key, AGENT_KEY)
    assert name in REFUSED and len(REFUSED) == 9


def test_sgn_05_a_hash_that_isnt_the_contents_is_refused(key):
    for name, request in REQUESTS.items():
        other = {**request, "hash_hex": "00" + request["hash_hex"][2:]}
        with pytest.raises(Refused, match="isn't the hash"):
            review(other, key, AGENT_KEY)
        # Any one byte of what is signed changes the hash, or can't be read.
        field = "topology_transactions_b64" if "open" in name else "prepared_transaction_b64"
        content = request[field] if isinstance(request[field], str) else request[field][0]
        raw = bytearray(canton.from_base64(content))
        for at in range(0, len(raw), 7):
            changed = bytearray(raw)
            changed[at] ^= 1
            text = canton.base64.b64encode(bytes(changed)).decode()
            value = text if isinstance(request[field], str) else [text, *request[field][1:]]
            try:
                review({**request, field: value}, key, AGENT_KEY)
            except Refused:
                continue
            # The contract's own copy (`event_blob`) is the one part no hash covers.
            assert name == "revoke_agent" and b"\x01\x02\x03" != bytes(changed)[at - 2 : at + 1]


def test_sgn_05_a_request_for_another_purpose_party_agent_or_scheme_is_refused(key, tmp_path):
    register, revoke = REQUESTS["register_agent"], REQUESTS["revoke_agent"]
    swaps = {("register_agent", "revoke_agent"), ("revoke_agent", "register_agent"), ("accept_deposits", "register_agent")}
    for name, purpose in swaps:
        with pytest.raises(Refused):
            review({**REQUESTS[name], "purpose": purpose}, key, AGENT_KEY)
    with pytest.raises(Refused, match="purpose"):
        review({**register, "purpose": "withdraw"}, key, AGENT_KEY)
    for purpose_request in (register, revoke):
        with pytest.raises(Refused, match="agent's key"):
            review(purpose_request, key, AGENT_KEY[:-2] + "00")
    with pytest.raises(Refused, match="which agent"):
        review(register, key)
    assert review(revoke, key).does["removes this agent key"] == AGENT_KEY

    with pytest.raises(Refused, match="isn't this key's party"):
        review(register, OrgKey.generate(), AGENT_KEY)
    with pytest.raises(Refused, match="another party"):
        other = register["party_id"].replace("lg-research", "lg-other")
        review({**register, "party_id": other}, key, AGENT_KEY)
    with pytest.raises(Refused, match="can't check"):
        review({**register, "hashing_scheme_version": "HASHING_SCHEME_VERSION_V9"}, key, AGENT_KEY)
    for missing in ("purpose", "party_id", "hash_hex", "prepared_transaction_b64", "hashing_scheme_version", "algorithm"):
        with pytest.raises(Refused):
            review({name: value for name, value in register.items() if name != missing}, key, AGENT_KEY)


def test_sgn_05_a_field_the_hash_doesnt_cover_is_refused_not_skipped():
    raw = canton.from_base64(REQUESTS["register_agent"]["prepared_transaction_b64"])
    canton.read_prepared(raw)
    for extra in (b"\xfa\x01\x00", b"\x18\x01"):  # Fields 31 and 3, which don't exist.
        with pytest.raises(canton.ContentError, match="unknown field"):
            canton.read_prepared(raw + extra)
    with pytest.raises(canton.ContentError):
        canton.read_prepared(raw + raw)  # A second transaction in the same message.
    for cut in range(0, len(raw), 11):
        with pytest.raises((canton.ContentError, DecodeError)):
            canton.prepared_hash(canton.read_prepared(raw[:cut]))


def test_sgn_05_the_commands_make_a_key_sign_a_request_and_write_the_agents_config(key_file, tmp_path, capsys):
    made = tmp_path / "made.key"
    assert main(["org", "init", "--key-file", str(made)]) == 0
    printed = capsys.readouterr().out.strip()
    assert stat.S_IMODE(made.stat().st_mode) == 0o600
    assert printed == OrgKey.load(made).public_key_hex() and len(printed) == 64
    assert made.read_text().strip() not in printed
    assert main(["org", "init", "--key-file", str(made)]) == 1, "never overwrites"
    capsys.readouterr()

    # As the API answers `POST /v1/agents`: the agent, with its request inside.
    answer = tmp_path / "agent.json"
    answer.write_text(json.dumps({"agent_id": "a", "signing_request": REQUESTS["register_agent"]}))
    sign = ["org", "sign", "--key-file", str(key_file), "--request", str(answer)]
    assert main(sign) == 1
    out, err = capsys.readouterr()
    assert out == "" and "which agent" in err
    assert main([*sign, "--agent-public-key", AGENT_KEY]) == 0
    out, err = capsys.readouterr()
    reviewed = review(REQUESTS["register_agent"], OrgKey.load(key_file), AGENT_KEY)
    assert out.strip() == OrgKey.load(key_file).sign(reviewed)
    assert AGENT_KEY in err and VECTORS["provider"] in err
    forged = copy.deepcopy(REQUESTS["accept_deposits"])
    forged["purpose"] = "register_agent"
    answer.write_text(json.dumps(forged))
    assert main([*sign, "--agent-public-key", AGENT_KEY]) == 1
    assert capsys.readouterr().out == "", "nothing signed"

    # The agent's config: its party, provider and registration come from what was signed.
    answer.write_text(json.dumps(REQUESTS["register_agent"]))
    agent_key = tmp_path / "agent.key"
    assert main(["agent", "init", "--key-file", str(agent_key)]) == 0
    capsys.readouterr()
    config = tmp_path / "liquidgate.json"
    write = [
        "org", "agent-config", "--key-file", str(key_file), "--request", str(answer),
        "--agent-public-key", AGENT_KEY, "--base-url", "http://127.0.0.1:8080", "--agent-key-file", "agent.key",
        "--instrument", "CC=DSO::1220d5/Amulet/10", "--receiver", "Vendor A=vendor-a::1220aa/CC", "--out", str(config),
    ]  # fmt: skip
    assert main(write) == 0
    data = json.loads(config.read_text())
    assert data["sender"] == VECTORS["party_id"] and data["provider"] == VECTORS["provider"]
    assert data["registration_id"].startswith("reg-")
    assert os.path.exists(config) and Agent.from_config_file(config)
    assert main(write) == 1, "never overwrites a config"
