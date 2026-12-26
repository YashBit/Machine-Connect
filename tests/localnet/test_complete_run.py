"""LocalNet (level L4): the complete run, with the programs people run and a real ledger.

An organisation opens its Canton account and accepts deposits, signing with its own key
(`liquidgate org`); it registers its AI agent; the agent pays a vendor through the SDK;
`liquid-gate-worker` sends the payment and settles it. The vendor's money is then read
from the ledger itself, not from Liquid Gate.

Skipped unless LocalNet's settings are there. README.md beside this file says how to run
it. The simulated run, which CI runs, is `tests/scenarios/tests/l2_complete_run.rs`.
"""

import json
import os
import signal
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid
from decimal import Decimal
from pathlib import Path

import pytest

from liquidgate import Agent

ROOT = Path(__file__).resolve().parents[2]
NEEDED = [
    "CANTON_PARTICIPANT_URL", "CANTON_SYNCHRONIZER_ID", "CANTON_PROVIDER_PARTY", "CANTON_DSO_PARTY",
    "CANTON_REGISTRY_URL", "CANTON_TOKEN", "LG_L4_WALLET_URL", "LG_L4_WALLET_TOKEN",
]
HOLDING = "#splice-api-token-holding-v1:Splice.Api.Token.HoldingV1:Holding"

pytestmark = pytest.mark.skipif(
    any(not os.environ.get(name) for name in NEEDED), reason="needs LocalNet: tests/localnet/README.md"
)


def say(line: str) -> None:
    print(line, flush=True)


def http(method: str, url: str, token: str, body=None, timeout: float = 150, busy: int | None = None):
    """One JSON request. Fails the test with the answer when it isn't a success; answers
    `None` when the status is `busy`."""
    request = urllib.request.Request(
        url,
        method=method,
        data=None if body is None else json.dumps(body).encode(),
        headers={"authorization": f"Bearer {token}", "content-type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            text = response.read()
    except urllib.error.HTTPError as error:
        if error.code == busy:
            return None
        pytest.fail(f"{method} {url}: {error.code} {error.read().decode(errors='replace')[:2000]}")
    return json.loads(text) if text else {}


def until(what: str, check, seconds: float = 90):
    """The first answer of `check` that isn't `None` or `False`."""
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        answer = check()
        if answer is not None and answer is not False:
            return answer
        time.sleep(1)
    pytest.fail(f"not within {seconds:.0f} s: {what}")


def run(*command, env=None) -> str:
    done = subprocess.run([str(word) for word in command], capture_output=True, text=True, cwd=ROOT, env=env)
    if done.returncode != 0:
        pytest.fail(f"{' '.join(map(str, command[:4]))}…: {done.stderr or done.stdout}")
    for line in done.stderr.splitlines():
        say(f"    {line}")
    return done.stdout


def liquidgate(*args) -> str:
    return run(Path(sys.executable).parent / "liquidgate", *args).strip()


class LiquidGate:
    """`liquid-gate-api` and `liquid-gate-worker`, over a new database."""

    def __init__(self, logs: Path) -> None:
        self.logs = logs
        self.programs = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug"
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            listen = f"127.0.0.1:{probe.getsockname()[1]}"
        self.url = f"http://{listen}"
        server = os.environ["DATABASE_URL"].rsplit("/", 1)[0]
        database = f"{server}/liquid_gate_l4_{uuid.uuid4().hex[:8]}"
        self.env = {**os.environ, "DATABASE_URL": database, "LG_LISTEN": listen}
        self.running = {}
        run("sqlx", "database", "create", "--database-url", database)

    def admin(self, *args) -> dict:
        out = run(self.programs / "liquid-gate-api", "admin", *args, env=self.env)
        return dict(line.split(" ", 1) for line in out.splitlines())

    def start(self, name: str) -> None:
        log = (self.logs / f"{name}.log").open("a")
        self.running[name] = subprocess.Popen([self.programs / name], env=self.env, stdout=log, stderr=log)

    def kill(self, name: str) -> None:
        """At once, as a crash would."""
        program = self.running.pop(name)
        program.kill()
        program.wait()

    def close(self) -> None:
        for program in self.running.values():
            program.send_signal(signal.SIGTERM)
        for program in self.running.values():
            program.wait(timeout=30)
        run("sqlx", "database", "drop", "-y", "--database-url", self.env["DATABASE_URL"])


@pytest.fixture
def gate(tmp_path):
    run("cargo", "build", "-q", "-p", "liquid-gate-api", "-p", "liquid-gate-worker")
    gate = LiquidGate(tmp_path)
    try:
        yield gate
    finally:
        gate.close()
        for name in ("liquid-gate-api", "liquid-gate-worker"):
            log = tmp_path / f"{name}.log"
            say(f"--- {name}\n{log.read_text() if log.exists() else ''}")


class Organisation:
    """One organisation: its API key, and the account key only it has."""

    def __init__(self, gate: LiquidGate, home: Path, name: str) -> None:
        self.gate, self.home = gate, home
        home.mkdir()
        self.api_key = gate.admin("create-organisation", name, "ops@example.test", "--test")["api_key"]
        self.key = home / "org.key"
        public_key = liquidgate("org", "init", "--key-file", self.key)
        opened = self.ask("POST", "/v1/rail-accounts", {"rail": "canton", "public_key_hex": public_key})
        self.path = f"/v1/rail-accounts/{opened['rail_account_id']}"
        self.sign(opened)
        account = until("the account opens", lambda: self.account("status", "active"))
        self.party = account["party_id"]
        self.sign(self.ask("POST", f"{self.path}/accept-deposits"))
        until("deposits are accepted", lambda: self.account("accepts_deposits", True))
        say(f"{name}: {self.party}, open and accepting deposits")

    def ask(self, method: str, path: str, body=None) -> dict:
        return http(method, self.gate.url + path, self.api_key, body)

    def account(self, field: str, value) -> dict | None:
        account = self.ask("GET", self.path)
        assert account["status"] != "failed", account
        return account if account[field] == value else None

    def sign(self, answer: dict, *args) -> Path:
        """Reviews and signs the request `answer` carries, with the organisation's tool."""
        request = answer.get("signing_request", answer)
        file = self.home / f"{request['purpose']}.json"
        file.write_text(json.dumps(answer))
        signature = liquidgate("org", "sign", "--key-file", self.key, "--request", file, *args)
        path = f"/v1/signing-requests/{request['signing_request_id']}"
        self.ask("POST", path, {"signature_hex": signature})

        def confirmed() -> bool:
            status = self.ask("GET", path)["status"]
            assert status in ("submitted", "confirmed"), f"{request['purpose']}: {status}"
            return status == "confirmed"

        until(f"the ledger confirms {request['purpose']}", confirmed)
        return file

    def register_agent(self, name: str, receiver: str) -> tuple[str, Agent]:
        """Registers an agent that may pay `receiver`, and gives the agent its config."""
        agent_key = self.home / f"{name}.key"
        public_key = liquidgate("agent", "init", "--key-file", agent_key)
        registered = self.ask("POST", "/v1/agents", {
            "name": name,
            "rail": "canton",
            "agent_public_key_der_hex": public_key,
            "budgets": [{"instrument": "CC", "per_payment": "50", "daily": "500", "max_fee": "1"}],
            "receivers": [{"label": "vendor_a", "rail": "canton", "address": receiver}],
        })
        request = self.sign(registered, "--agent-public-key", public_key)
        path = f"/v1/agents/{registered['agent_id']}"
        until("the agent is active", lambda: self.ask("GET", path)["status"] == "active")
        config = self.home / f"{name}.json"
        liquidgate(
            "org", "agent-config", "--key-file", self.key, "--request", request, "--agent-public-key", public_key,
            "--base-url", self.gate.url, "--agent-key-file", agent_key.name,
            "--instrument", f"CC={os.environ['CANTON_DSO_PARTY']}/Amulet/10",
            "--receiver", f"vendor_a={receiver}/CC", "--out", config,
        )
        return path, Agent.from_config_file(config)


def wallet(path: str, body: dict) -> dict:
    """The provider's own wallet, in its validator app: where test money comes from. On a
    network just started it refuses (429) for a minute, until its first traffic arrives."""
    url, token = os.environ["LG_L4_WALLET_URL"] + path, os.environ["LG_L4_WALLET_TOKEN"]
    return until(f"the wallet takes {path}", lambda: http("POST", url, token, body, busy=429), 180)


def holdings(party: str) -> list[Decimal]:
    """What `party` holds in Canton Coin, from the ledger."""
    ledger, token = os.environ["CANTON_PARTICIPANT_URL"], os.environ["CANTON_TOKEN"]
    offset = http("GET", f"{ledger}/v2/state/ledger-end", token)["offset"]
    interface = {"interfaceId": HOLDING, "includeInterfaceView": True, "includeCreatedEventBlob": False}
    found = http("POST", f"{ledger}/v2/state/active-contracts", token, {
        "activeAtOffset": offset,
        "verbose": False,
        "eventFormat": {"verbose": False, "filtersByParty": {
            party: {"cumulative": [{"identifierFilter": {"InterfaceFilter": {"value": interface}}}]},
        }},
    })
    views = [
        view["viewValue"]
        for entry in found
        for view in entry["contractEntry"]["JsActiveContract"]["createdEvent"]["interfaceViews"]
    ]
    return [Decimal(view["amount"]) for view in views if view["owner"] == party]


def fund(party: str, amounts: list[str]) -> None:
    """Sends `party` test money from the provider's wallet, one holding per amount."""
    for amount in amounts:
        wallet("/v0/wallet/transfer-preapproval/send", {
            "receiver_party_id": party, "amount": amount, "deduplication_id": str(uuid.uuid4()),
        })
    until("the money arrives", lambda: sum(holdings(party)) == sum(map(Decimal, amounts)))


def settled(agent: Agent, payment_id: str) -> dict:
    def look():
        answer = agent.payment_status(payment_id)
        return None if answer["status"] in ("pending", "unconfirmed") else answer

    # A dead worker's payments wait for its lease to run out: 150 s (ADR 0010).
    answer = until("the payment settles", look, 240)
    say(f"payment {payment_id}: {answer['status']} {answer.get('reason', '')}")
    return answer


def start(gate: LiquidGate) -> None:
    """Liquid Gate up on this network, and the provider's wallet with the money that each
    preapproval costs it."""
    say("")
    say(str(gate.admin("setup-canton")))
    gate.start("liquid-gate-api")
    gate.start("liquid-gate-worker")
    until("the API answers", lambda: _up(gate.url))
    wallet("/v0/wallet/tap", {"amount": "10000.0"})


def test_lnt_02_an_organisation_registers_its_agent_and_the_agent_pays_a_vendor_on_localnet(gate, tmp_path):
    start(gate)
    vendor = Organisation(gate, tmp_path / "vendor", "Vendor A")
    payer = Organisation(gate, tmp_path / "payer", "Research Ltd")
    fund(payer.party, ["60.0", "60.0", "60.0"])
    say(f"Research Ltd holds {sum(holdings(payer.party))} CC")

    agent_path, agent = payer.register_agent("research-llm", vendor.party)
    say(f"agent registered: {agent.config.registration_id}")

    # 1. A payment.
    paid = agent.pay("vendor_a", "10", "invoice 1")
    assert paid["status"] == "pending", paid
    assert settled(agent, paid["payment_id"])["status"] == "settled"
    assert sum(holdings(vendor.party)) == 10

    # 2. Two at once, and the worker dies while they are on their way: each is still paid
    #    once.
    both = [agent.pay("vendor_a", "20", "invoice 2"), agent.pay("vendor_a", "5.5", "invoice 3")]
    assert [paid["status"] for paid in both] == ["pending", "pending"], both
    time.sleep(1.2)
    gate.kill("liquid-gate-worker")
    gate.start("liquid-gate-worker")
    assert [settled(agent, paid["payment_id"])["status"] for paid in both] == ["settled", "settled"]
    assert sum(holdings(vendor.party)) == Decimal("35.5")

    # 3. More than the agent may pay: refused, and nothing moves.
    refused = agent.pay("vendor_a", "50.1", "invoice 4")
    assert (refused["status"], refused["reason"]) == ("refused", "over_payment_limit"), refused

    # 4. Revoked: it stops at once, and the ledger's own authority goes when the
    #    organisation signs.
    revoked = payer.ask("POST", f"{agent_path}/revoke")
    assert agent.pay("vendor_a", "1", "invoice 5")["status"] == "refused"
    payer.sign(revoked)
    assert sum(holdings(vendor.party)) == Decimal("35.5")
    assert sum(holdings(payer.party)) == Decimal("144.5")
    say(f"Vendor A holds {sum(holdings(vendor.party))} CC, Research Ltd {sum(holdings(payer.party))} CC")


def test_lnt_03_a_payments_fee_reaches_the_provider(gate, tmp_path):
    provider = os.environ["CANTON_PROVIDER_PARTY"]
    gate.env["LG_CANTON_FEES"] = f"{os.environ['CANTON_DSO_PARTY']}:Amulet:0.1"
    start(gate)
    # A fee is a deposit too: the provider needs its own preapproval (409: it has one).
    url, token = os.environ["LG_L4_WALLET_URL"], os.environ["LG_L4_WALLET_TOKEN"]
    http("POST", f"{url}/v0/wallet/transfer-preapproval", token, {}, busy=409)
    vendor = Organisation(gate, tmp_path / "vendor", "Vendor A")
    payer = Organisation(gate, tmp_path / "payer", "Research Ltd")
    fund(payer.party, ["30.0"])
    _, agent = payer.register_agent("research-llm", vendor.party)

    paid = agent.pay("vendor_a", "10", "invoice 1")
    assert paid["status"] == "pending", paid
    assert settled(agent, paid["payment_id"])["status"] == "settled"
    # First, before the provider's wallet merges its holdings.
    assert Decimal("0.1") in holdings(provider)
    assert sum(holdings(vendor.party)) == 10
    assert sum(holdings(payer.party)) == Decimal("19.9")


def _up(url: str) -> bool:
    try:
        with urllib.request.urlopen(f"{url}/healthz", timeout=2) as response:
            return response.status == 200
    except OSError:
        return False
