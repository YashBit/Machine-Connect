"""Golden vectors for lg/request/v1, the agent's signed non-payment requests (milestone 5).

This is the reference implementation in Python, independent of lg-core: it builds each
message from the rule below and signs it with Python's `cryptography`. lg-core must
build the same bytes and verify these signatures (scenario REQ-02); the Python SDK
(milestone 10) must pass the same vectors.

    lg/request/v1|registration_id|timestamp|nonce|METHOD|path|hex(sha256(body))

Usage:
  python3 tools/interop/request_v1_vectors.py      # rewrite the vectors file
Signatures are randomised, so a rewrite changes their bytes, never whether they verify.
"""

import hashlib
import json
from pathlib import Path

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

TEST_SECRET = int.from_bytes(bytes([7] * 32), "big")  # same test key as lg-core's unit tests
OTHER_SECRET = int.from_bytes(bytes([9] * 32), "big")
OUT = Path(__file__).resolve().parents[2] / "tests/golden/lg_request_v1/vectors.json"

STATUS_PATH = "/v1/payments/pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b"
NONCE = "n0190b1a27c3d7e4f"


def message(registration_id: str, timestamp: int, nonce: str, method: str, path: str, body: bytes) -> str:
    digest = hashlib.sha256(body).hexdigest()
    return f"lg/request/v1|{registration_id}|{timestamp}|{nonce}|{method}|{path}|{digest}"


def sign(key: ec.EllipticCurvePrivateKey, text: str) -> str:
    return key.sign(text.encode("utf-8"), ec.ECDSA(hashes.SHA256())).hex()


def case(name, registration_id, timestamp, nonce, method, path, body, signature, must_verify):
    return {
        "name": name,
        "registration_id": registration_id,
        "timestamp": timestamp,
        "nonce": nonce,
        "method": method,
        "path": path,
        "body_hex": body.hex(),
        "expected_message": message(registration_id, timestamp, nonce, method, path, body),
        "signature_der_hex": signature,
        "must_verify": must_verify,
    }


def refused(name, registration_id, timestamp, nonce, method, path):
    return {"name": name, "registration_id": registration_id, "timestamp": timestamp,
            "nonce": nonce, "method": method, "path": path, "body_hex": ""}


def main() -> None:
    key = ec.derive_private_key(TEST_SECRET, ec.SECP256K1())
    other = ec.derive_private_key(OTHER_SECRET, ec.SECP256K1())
    status = ("reg-0001", 1900000000, NONCE, "GET", STATUS_PATH, b"")
    body = b'{"note":"caf\xc3\xa9 | 42"}'
    with_body = ("reg-0001", 1900000060, "n-2_" + "a" * 28, "POST", "/v1/example", body)
    payment = ("c8/signed-batch/v3|org-1::1220aaaa|c8-validator::1220bbbb|reg-0001|vendor-a::1220cccc"
               "|10.0|dso::1220dddd|Amulet||3|1761650000000000|invoice 42")

    vectors = {
        "about": "lg/request/v1 vectors from tools/interop/request_v1_vectors.py (Python cryptography). "
                 "Compare messages exactly; verify signatures; never compare signature bytes.",
        "public_key_der_hex": key.public_key().public_bytes(
            serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo).hex(),
        "cases": [
            case("a status read", *status, sign(key, message(*status)), True),
            case("a request with a body", *with_body, sign(key, message(*with_body)), True),
            case("signed for another path", *status,
                 sign(key, message(*status[:4], "/v1/payments/pay_other", b"")), False),
            case("signed for another body", *with_body,
                 sign(key, message(*with_body[:5], b'{"note":"other"}')), False),
            case("a payment message signed by the same key", *status, sign(key, payment), False),
            case("signed by another key", *status, sign(other, message(*status)), False),
        ],
        "refused": [
            refused("an empty registration id", "", 1900000000, NONCE, "GET", STATUS_PATH),
            refused("a registration id with a bar", "reg|1", 1900000000, NONCE, "GET", STATUS_PATH),
            refused("a zero timestamp", "reg-0001", 0, NONCE, "GET", STATUS_PATH),
            refused("a nonce too short", "reg-0001", 1900000000, "abc", "GET", STATUS_PATH),
            refused("a nonce with a bar", "reg-0001", 1900000000, NONCE + "|x", "GET", STATUS_PATH),
            refused("a lowercase method", "reg-0001", 1900000000, NONCE, "get", STATUS_PATH),
            refused("a path without a leading slash", "reg-0001", 1900000000, NONCE, "GET", "v1/x"),
            refused("a path with a bar", "reg-0001", 1900000000, NONCE, "GET", "/v1/a|b"),
            refused("a path with a space", "reg-0001", 1900000000, NONCE, "GET", "/v1/a b"),
        ],
    }
    OUT.write_text(json.dumps(vectors, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"wrote {OUT.relative_to(OUT.parents[3])}: {len(vectors['cases'])} cases, "
          f"{len(vectors['refused'])} refusals")


if __name__ == "__main__":
    main()
