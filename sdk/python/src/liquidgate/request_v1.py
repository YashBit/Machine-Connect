"""`lg/request/v1`: how an agent signs its requests that are not payments (milestone 5,
`crates/lg-core/src/request_v1.rs`):

    lg/request/v1|registration_id|timestamp|nonce|METHOD|path|hex(sha256(body))

A different prefix from payments, so a request can never verify as a payment.
"""

import hashlib
from dataclasses import dataclass

from .canton_v3 import FieldError, registration_id as _registration_id

PREFIX = "lg/request/v1"
MIN_NONCE_LEN = 16
MAX_NONCE_LEN = 128
MAX_PATH_LEN = 1024
_U64_MAX = 2**64 - 1


class RequestError(ValueError):
    """Why a request can't be signed."""


@dataclass(frozen=True)
class RequestFields:
    """A request's fields, each checked, and its body's SHA-256."""

    registration_id: str
    timestamp: int
    nonce: str
    method: str
    path: str
    body_sha256: str

    @classmethod
    def new(cls, registration_id: str, timestamp: int, nonce: str, method: str, path: str, body: bytes = b"") -> "RequestFields":
        try:
            _registration_id(registration_id)
        except FieldError as error:
            raise RequestError(f"registration id: {error}") from None
        if not isinstance(timestamp, int) or not 0 < timestamp <= _U64_MAX:
            raise RequestError("the timestamp must be above zero")
        if not (MIN_NONCE_LEN <= len(nonce) <= MAX_NONCE_LEN) or not all(
            c.isascii() and (c.isalnum() or c in "-_") for c in nonce
        ):
            raise RequestError("the nonce must be 16 to 128 of A-Z, a-z, 0-9, - and _")
        if not (1 <= len(method) <= 10) or not all("A" <= c <= "Z" for c in method):
            raise RequestError("the method must be upper-case letters")
        if not path.startswith("/") or len(path) > MAX_PATH_LEN or not all("!" <= c <= "~" and c != "|" for c in path):
            raise RequestError("the path must start with / and be visible ASCII without |")
        return cls(registration_id, timestamp, nonce, method, path, hashlib.sha256(body).hexdigest())


def canonical_message(fields: RequestFields) -> str:
    """The exact text an agent signs for this request."""
    return "|".join(
        [PREFIX, fields.registration_id, str(fields.timestamp), fields.nonce, fields.method, fields.path, fields.body_sha256]
    )
