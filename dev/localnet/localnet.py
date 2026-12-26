#!/usr/bin/env python3
"""A local Canton network for Liquid Gate: Splice's LocalNet, plus C8's DAR.

    python3 dev/localnet/localnet.py up       start it, set it up, write localnet.env
    python3 dev/localnet/localnet.py status   the containers
    python3 dev/localnet/localnet.py logs     follow the ledger's and the apps' logs
    python3 dev/localnet/localnet.py down     stop it and delete its data

`up` is safe to repeat. It needs Docker, curl and Python 3.10, and nothing else. What it
starts and why: dev/localnet/README.md.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
import os
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
UPSTREAM = ROOT / "third_party" / "splice" / "localnet"
DAR = ROOT / "third_party" / "c8" / "transfer-with-fee-v119-0_0_1-d3b94754.dar"
ENV_FILE = HERE / "localnet.env"
CACHE = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "liquid-gate-localnet"

SPLICE = "0.5.18"  # third_party/splice/VERSION
PUBLISHED = "ghcr.io/digital-asset/decentralized-canton-sync/docker/"
BUILT = "liquid-gate/localnet-"
# image: (release archive, sha256, the folder its Dockerfile copies, what to unpack)
RELEASES = {
    "canton": (
        "https://github.com/digital-asset/canton/releases/download/v3.4.11/"
        "canton-open-source-3.4.11.tar.gz",
        "77ed313a738d87bcbd94ca23d9782e79b5365419760986742e352a6e56e38edb",
        "canton",
        ("bin/", "lib/"),
    ),
    "splice-app": (
        "https://github.com/digital-asset/decentralized-canton-sync/releases/download/"
        f"v{SPLICE}/{SPLICE}_splice-node.tar.gz",
        "4639977f854f3c3c032d7dbe93a933f74644bd410a128f1e7d5371bc988653e1",
        "splice-node",
        ("bin/", "lib/", "dars/"),
    ),
}

PARTICIPANT = "http://127.0.0.1:3975"
VALIDATOR = "http://127.0.0.1:3903"
SCAN = "http://127.0.0.1:5012"
# LocalNet's development auth: anyone can sign a token, so its ports stay on this machine.
SECRET = b"unsafe"
AUDIENCE = "https://canton.network.global"
LEDGER_USER = "ledger-api-user"  # the provider's validator operator, a participant admin
WALLET_USER = "app-provider"  # owns the validator's wallet, which can tap Canton Coin


class Failed(Exception):
    """Something the person running this has to know; printed without a traceback."""


def run(*command: str, env: dict[str, str] | None = None) -> None:
    if subprocess.run(command, env=env, check=False).returncode != 0:
        raise Failed(f"this command failed: {' '.join(command)}")


def succeeds(*command: str) -> bool:
    return subprocess.run(command, capture_output=True, check=False).returncode == 0


# --- images ---------------------------------------------------------------------------


def images() -> str:
    """The repository prefix to run from: the published images, or ones built here."""
    for repo in (PUBLISHED, BUILT):
        if all(succeeds("docker", "image", "inspect", f"{repo}{name}:{SPLICE}") for name in RELEASES):
            return repo
    print("Downloading Splice's images…", flush=True)
    if all(succeeds("docker", "pull", "-q", f"{PUBLISHED}{name}:{SPLICE}") for name in RELEASES):
        return PUBLISHED
    print("They can't be downloaded here, so I'm building them from the release files.", flush=True)
    for name in RELEASES:
        build(name)
    return BUILT


def build(name: str) -> None:
    url, sha256, folder, wanted = RELEASES[name]
    CACHE.mkdir(parents=True, exist_ok=True)
    archive = CACHE / f"{name}-{sha256[:12]}.tar.gz"
    if not archive.exists():
        partial = archive.with_suffix(".part")
        run("curl", "--fail", "--location", "--silent", "--show-error", "-o", str(partial), url)
        with partial.open("rb") as file:
            found = hashlib.file_digest(file, "sha256").hexdigest() if hasattr(
                hashlib, "file_digest"
            ) else hashlib.sha256(file.read()).hexdigest()
        if found != sha256:
            partial.unlink()
            raise Failed(f"{url} isn't the file we pinned: its sha256 is {found}")
        partial.rename(archive)
    context = CACHE / f"{name}-context"
    shutil.rmtree(context, ignore_errors=True)
    (context / folder).mkdir(parents=True)
    with tarfile.open(archive) as tar:
        for member in tar:
            # The archive's own top folder becomes `folder`.
            _, _, path = member.name.partition("/")
            if member.isfile() and path.startswith(wanted) and ".." not in Path(path).parts:
                target = context / folder / path
                target.parent.mkdir(parents=True, exist_ok=True)
                with tar.extractfile(member) as source, target.open("wb") as out:  # type: ignore[union-attr]
                    shutil.copyfileobj(source, out)
                target.chmod(0o755 if path.startswith("bin/") else 0o644)
    shutil.copy(HERE / "images" / "extra.conf", context)
    dockerfile = HERE / "images" / f"{name}.Dockerfile"
    run("docker", "build", "-q", "-t", f"{BUILT}{name}:{SPLICE}", "-f", str(dockerfile), str(context))
    shutil.rmtree(context)


# --- containers -----------------------------------------------------------------------


def compose(*arguments: str, repo: str = PUBLISHED) -> None:
    env = {
        **os.environ,
        "LOCALNET_DIR": str(UPSTREAM),
        "IMAGE_REPO": repo,
        "IMAGE_TAG": SPLICE,
        "DOCKER_NETWORK": "lg-localnet",
        "PARTY_HINT": "liquidgate-localnet-1",
        "APP_USER_PROFILE": "off",
    }
    run(
        "docker", "compose", "--project-name", "lg-localnet",
        "--env-file", str(UPSTREAM / "compose.env"),
        "--env-file", str(UPSTREAM / "env" / "common.env"),
        "-f", str(UPSTREAM / "compose.yaml"),
        "-f", str(UPSTREAM / "resource-constraints.yaml"),
        "-f", str(HERE / "compose.yml"),
        "--profile", "sv", "--profile", "app-provider",
        *arguments,
        env=env,
    )  # fmt: skip


# --- the ledger -----------------------------------------------------------------------


def token(user: str) -> str:
    def part(data: bytes) -> str:
        return base64.urlsafe_b64encode(data).rstrip(b"=").decode()

    head = part(json.dumps({"alg": "HS256", "typ": "JWT"}).encode())
    body = part(json.dumps({"sub": user, "aud": AUDIENCE}).encode())
    signature = hmac.new(SECRET, f"{head}.{body}".encode(), hashlib.sha256).digest()
    return f"{head}.{body}.{part(signature)}"


def call(method: str, url: str, body: object = None, *, user: str | None = LEDGER_USER) -> dict:
    """One JSON call. `body` may be bytes, sent as they are."""
    raw = isinstance(body, bytes)
    request = urllib.request.Request(
        url, method=method, data=body if raw or body is None else json.dumps(body).encode()
    )
    request.add_header("Content-Type", "application/octet-stream" if raw else "application/json")
    if user:
        request.add_header("Authorization", f"Bearer {token(user)}")
    # Everything here is on this machine, so never through a proxy.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(request, timeout=120) as answer:
            return json.loads(answer.read() or b"{}")
    except urllib.error.HTTPError as error:
        detail = error.read().decode(errors="replace")[:600]
        raise Failed(f"{method} {url} answered {error.code}: {detail}") from error
    except (OSError, ValueError) as error:
        raise Failed(f"{method} {url} didn't answer: {error}") from error


def eventually(what: str, ask, seconds: int = 180):
    """Asks until the answer isn't empty: the apps finish setting up after they're healthy."""
    deadline = time.monotonic() + seconds
    while True:
        try:
            if answer := ask():
                return answer
            problem = "no answer yet"
        except Failed as error:
            problem = str(error)
        if time.monotonic() > deadline:
            raise Failed(f"gave up waiting for {what}: {problem}")
        time.sleep(2)


def set_up() -> dict[str, str]:
    version = eventually("the ledger", lambda: call("GET", f"{PARTICIPANT}/v2/version")["version"])
    dso = eventually(
        "Scan", lambda: call("GET", f"{SCAN}/api/scan/v0/dso-party-id", user=None)["dso_party_id"]
    )
    provider = eventually(
        "the provider's party",
        lambda: call("GET", f"{PARTICIPANT}/v2/users/{LEDGER_USER}")["user"].get("primaryParty"),
    )
    synchronizers = eventually(
        "the synchronizer",
        lambda: call(
            "GET",
            f"{PARTICIPANT}/v2/state/connected-synchronizers?"
            + urllib.parse.urlencode({"party": provider}),
        ).get("connectedSynchronizers"),
    )
    synchronizer = synchronizers[0]["synchronizerId"]

    # Our backend acts as the provider, and reads and executes for the parties it opens.
    rights = [
        {"kind": {"CanActAs": {"value": {"party": provider}}}},
        {"kind": {"CanReadAsAnyParty": {"value": {}}}},
        {"kind": {"CanExecuteAsAnyParty": {"value": {}}}},
    ]
    call(
        "POST",
        f"{PARTICIPANT}/v2/users/{LEDGER_USER}/rights",
        {"userId": LEDGER_USER, "rights": rights, "identityProviderId": ""},
    )

    vet = urllib.parse.urlencode({"vetAllPackages": "true", "synchronizerId": synchronizer})
    call("POST", f"{PARTICIPANT}/v2/dars?{vet}", DAR.read_bytes())

    print(f"The ledger answers: Canton {version}. C8's DAR is uploaded and vetted.")
    return {
        # What liquid-gate-api and its worker read (dev/README.md).
        "CANTON_PARTICIPANT_URL": PARTICIPANT,
        "CANTON_SYNCHRONIZER_ID": synchronizer,
        "CANTON_PROVIDER_PARTY": provider,
        "CANTON_DSO_PARTY": dso,
        "CANTON_USER_ID": LEDGER_USER,
        "CANTON_TOKEN": token(LEDGER_USER),
        "CANTON_REGISTRY_URL": SCAN,
        # For tests: the validator's own API (tapping Canton Coin, transfer preapprovals).
        "LOCALNET_VALIDATOR_URL": VALIDATOR,
        "LOCALNET_VALIDATOR_TOKEN": token(WALLET_USER),
        # What lnt_01 reads (crates/lg-canton/tests/l4_localnet.rs).
        "LG_LEDGER_URL": PARTICIPANT,
        "LG_LEDGER_TOKEN": token(LEDGER_USER),
    }


def up() -> None:
    compose("up", "--detach", "--wait", "--wait-timeout", "900", "postgres", "canton", "splice", repo=images())
    settings = set_up()
    lines = ["# Written by dev/localnet/localnet.py up. Valid until the next `down`."]
    lines += [f"{name}={value}" for name, value in settings.items()]
    ENV_FILE.write_text("\n".join(lines) + "\n")
    print(f"Its settings are in {ENV_FILE.relative_to(ROOT)}. To use them in this shell:")
    print(f"  set -a && . {ENV_FILE.relative_to(ROOT)} && set +a")


def down() -> None:
    compose("down", "--volumes")
    ENV_FILE.unlink(missing_ok=True)


def main() -> int:
    commands = {
        "up": up,
        "down": down,
        "status": lambda: compose("ps"),
        "logs": lambda: compose("logs", "--follow", "--tail", "100", "canton", "splice"),
    }
    if len(sys.argv) != 2 or sys.argv[1] not in commands:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        commands[sys.argv[1]]()
    except Failed as error:
        print(f"localnet: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
