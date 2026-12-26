"""The agent's key: secp256k1, held by the SDK and never by the model or Liquid Gate
(rule 5). Signatures are deterministic (RFC 6979) and low-s, the kind `lg-core` makes
(D100); verification accepts high-s too (D4).

The secret lives in a file readable only by its owner (D110). `AgentKey` never prints it.
"""

import os
from pathlib import Path

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature, encode_dss_signature

N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
"""The order of secp256k1's group."""


class AgentKeyError(ValueError):
    """Why a key or a key file can't be used."""


def read_secret(path) -> str:
    """The secret in `path`, as hex. Refuses a file others can read."""
    path = Path(path)
    if os.name == "posix" and path.stat().st_mode & 0o077:
        raise AgentKeyError(f"{path} must be readable only by its owner (chmod 600)")
    return path.read_text(encoding="ascii")


def write_secret(path, secret: bytes) -> None:
    """Writes `secret` as hex to a new file `path`, mode 0600. Never overwrites a file."""
    fd = os.open(Path(path), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w", encoding="ascii") as file:
        file.write(secret.hex() + "\n")


class AgentKey:
    """An agent's private key."""

    __slots__ = ("_key",)

    def __init__(self, key: ec.EllipticCurvePrivateKey) -> None:
        if not isinstance(key.curve, ec.SECP256K1):
            raise AgentKeyError("an agent key is secp256k1")
        self._key = key

    @classmethod
    def generate(cls) -> "AgentKey":
        """A new key from the operating system's randomness."""
        return cls(ec.generate_private_key(ec.SECP256K1()))

    @classmethod
    def from_secret_hex(cls, text: str) -> "AgentKey":
        """The key whose secret is these 64 hex characters."""
        text = text.strip()
        if len(text) != 64:
            raise AgentKeyError("an agent key's secret is 64 hex characters")
        try:
            secret = int(text, 16)
        except ValueError:
            raise AgentKeyError("an agent key's secret is 64 hex characters") from None
        if not 0 < secret < N:
            raise AgentKeyError("the secret is not a valid secp256k1 key")
        return cls(ec.derive_private_key(secret, ec.SECP256K1()))

    @classmethod
    def load(cls, path) -> "AgentKey":
        """The key in `path`. Refuses a file others can read."""
        return cls.from_secret_hex(read_secret(path))

    def save(self, path) -> None:
        """Writes the secret to a new file `path`, mode 0600. Never overwrites a file."""
        write_secret(path, self._key.private_numbers().private_value.to_bytes(32, "big"))

    def public_key_der_hex(self) -> str:
        """The public key as Liquid Gate registers it: hex of a DER SubjectPublicKeyInfo,
        uncompressed point."""
        return (
            self._key.public_key()
            .public_bytes(serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo)
            .hex()
        )

    def sign(self, message: bytes) -> str:
        """Hex of a DER ECDSA signature over SHA-256 of `message`: RFC 6979, low-s."""
        der = self._key.sign(message, ec.ECDSA(hashes.SHA256(), deterministic_signing=True))
        r, s = decode_dss_signature(der)
        if s > N // 2:
            s = N - s
        return encode_dss_signature(r, s).hex()

    def __repr__(self) -> str:
        return "AgentKey(<redacted>)"

    __str__ = __repr__


def is_low_s(signature_der_hex: str) -> bool:
    """True if `s` is in the lower half of the group order."""
    _, s = decode_dss_signature(bytes.fromhex(signature_der_hex))
    return s <= N // 2


def verify(public_key_der_hex: str, message: bytes, signature_der_hex: str) -> bool:
    """True if this key signed `message`. Accepts high-s; anything malformed is False."""
    try:
        key = serialization.load_der_public_key(bytes.fromhex(public_key_der_hex))
        if not isinstance(key, ec.EllipticCurvePublicKey) or not isinstance(key.curve, ec.SECP256K1):
            return False
        key.verify(bytes.fromhex(signature_der_hex), message, ec.ECDSA(hashes.SHA256()))
        return True
    except (InvalidSignature, ValueError, TypeError):
        return False
