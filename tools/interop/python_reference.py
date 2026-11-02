"""Interop vectors for the Canton v3 scheme, made with Python's `cryptography`.

These are NOT the golden vectors (those come from C8's TestSignedBatch.daml).
They prove that lg-core agrees with an independent implementation on:
  - the DER SubjectPublicKeyInfo encoding of a secp256k1 public key;
  - verifying randomised ECDSA/SHA-256 signatures, including high-s ones.

Usage:
  python3 tools/interop/python_reference.py            # rewrite the vectors file
  python3 tools/interop/python_reference.py --verify PUB_HEX MESSAGE SIG_HEX
"""

import json
import sys
from pathlib import Path

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature

# secp256k1 group order
N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
TEST_SECRET = int.from_bytes(bytes([7] * 32), "big")  # same test key as lg-core's unit tests
OUT = Path(__file__).resolve().parents[2] / "tests/golden/canton_v3/python_interop.json"

MESSAGES = [
    "c8/signed-batch/v3|org-1::1220aaaa|c8-validator::1220bbbb|reg-0001|vendor-a::1220cccc"
    "|10.0|dso::1220dddd|Amulet|0.25|3|1761650000000000|Dataset licence | invoice 42",
    "c8/signed-batch/v3|org-1::1220aaaa|c8-validator::1220bbbb|reg-0001|vendor-b::1220eeee"
    "|0.0000000001|dso::1220dddd|Amulet|0.0|4|1761650000000000|unicode memo: café ✓",
]


def public_key_der_hex(key: ec.EllipticCurvePrivateKey) -> str:
    return key.public_key().public_bytes(
        serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo
    ).hex()


def main() -> None:
    key = ec.derive_private_key(TEST_SECRET, ec.SECP256K1())
    pub_hex = public_key_der_hex(key)
    cases = []
    want_high, want_low = 3, 3
    for message in MESSAGES:
        high = low = 0
        while high < want_high or low < want_low:
            sig = key.sign(message.encode("utf-8"), ec.ECDSA(hashes.SHA256()))
            _, s = decode_dss_signature(sig)
            is_high = s > N // 2
            if is_high and high < want_high:
                high += 1
            elif not is_high and low < want_low:
                low += 1
            else:
                continue
            cases.append({"message": message, "signature_der_hex": sig.hex(), "high_s": is_high})
    OUT.write_text(
        json.dumps(
            {
                "about": "Interop vectors from Python cryptography; see tools/interop/python_reference.py",
                "secret_byte": 7,
                "public_key_der_hex": pub_hex,
                "cases": cases,
            },
            indent=2,
            ensure_ascii=False,
        )
        + "\n",
        encoding="utf-8",
    )
    print(f"wrote {len(cases)} cases to {OUT}")


def verify(pub_hex: str, message: str, sig_hex: str) -> None:
    pub = serialization.load_der_public_key(bytes.fromhex(pub_hex))
    pub.verify(bytes.fromhex(sig_hex), message.encode("utf-8"), ec.ECDSA(hashes.SHA256()))
    print("python verifies the rust signature")


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "--verify":
        verify(sys.argv[2], sys.argv[3], sys.argv[4])
    else:
        main()
