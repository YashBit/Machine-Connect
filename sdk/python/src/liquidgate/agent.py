"""The agent: what `pay` and `payment_status` do behind the model's two tools
(ADR 0009).

`pay` makes the payment id first (D48, D101), checks the model's input (D109), asks
Liquid Gate for the current fee, signs, and submits. A lost answer is retried with the
same signed bytes under the same id (D102); a refusal the SDK can fix (`sdk_retries` in
`spec/reasons.json`) is re-signed under a new id (D57, D103). The model gets back only
what `spec/agent-tools.json` allows (D108).
"""

import json
import os
import re
import secrets
import time
import unicodedata
import uuid
from pathlib import Path

from . import amounts, canton_v3, request_v1, spec
from .config import Config, Receiver
from .http import Http, Unreachable
from .keys import AgentKey

MAX_RESIGNS = 2
"""At most this many re-signs after the first payment (D103)."""

RETRY_WAITS = (0.5, 1.0)
"""Waits between the three attempts of one request (D102)."""

MAX_MEMO_CHARS = 256
"""The longest memo the model may write (`spec/agent-tools.json`)."""

PAYMENT_ID = re.compile(r"pay_[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
"""A payment id, as `spec/agent-tools.json` and `lg-core` define it."""


def new_payment_id() -> str:
    """`pay_` and a UUIDv7: 48 bits of Unix milliseconds, version 7, the rest random."""
    millis = int(time.time() * 1000) & ((1 << 48) - 1)
    value = (millis << 80) | int.from_bytes(os.urandom(10), "big")
    value = (value & ~(0xF << 76)) | (0x7 << 76)
    value = (value & ~(0x3 << 62)) | (0x2 << 62)
    return f"pay_{uuid.UUID(int=value)}"


class Agent:
    """One agent: its config, its key, and a way to reach Liquid Gate."""

    def __init__(self, config: Config, key: AgentKey, http=None, sleep=time.sleep, clock=time.time) -> None:
        self.config = config
        self._key = key
        self._http = http or Http(config.base_url)
        self._sleep = sleep
        self._clock = clock
        self._next_nonce = self._read_state()

    @classmethod
    def from_config_file(cls, path) -> "Agent":
        """The agent described by the config file at `path` (D106)."""
        config = Config.load(path)
        if config.key_file is None:
            raise ValueError("the config names no key_file")
        return cls(config, AgentKey.load(config.key_file))

    # The model's two tools.

    def pay(self, receiver: str, amount: str, memo: str) -> dict:
        """Pay `amount` to the receiver labelled `receiver`, for `memo`."""
        payment_id = new_payment_id()
        answer = {"payment_id": payment_id, "receiver": receiver, "amount": amount, "memo": memo}
        target = self.config.receivers.get(receiver)
        if target is None:
            return _with(answer, "refused", "receiver_not_allowed")
        units = _units(amount, target)
        if units is None or not _memo_ok(memo):
            return _with(answer, "refused", "invalid_request")

        resigns = 0
        while True:
            fees = self._fee_quote()
            if fees is None:
                return _with(answer, "unconfirmed")
            if isinstance(fees, str):
                return _with(answer, "refused", fees)
            body = self._signed_payment(payment_id, target, units, memo, fees)
            if body is None:
                return _with(answer, "refused", "invalid_request")
            reply = self._send_with_retries("POST", "/v1/payments", lambda: (body, {}))
            if reply is None:
                return _with(answer, "unconfirmed")
            status, result = reply
            result = result if isinstance(result, dict) else {}
            if isinstance(result.get("next_nonce"), int):
                self._remember_nonce(result["next_nonce"])
            if status == 200:
                return _with(answer, result.get("status", "pending"), result.get("reason"))
            reason = result.get("reason") or "invalid_request"
            if status == 422 and spec.sdk_retries(reason) and resigns < MAX_RESIGNS:
                resigns += 1
                payment_id = new_payment_id()
                answer["payment_id"] = payment_id
                continue
            if status in (400, 401, 422):
                return _with(answer, "refused", reason if status == 422 else "invalid_request")
            return _with(answer, "unconfirmed")

    def payment_status(self, payment_id: str) -> dict:
        """What has become of the payment `pay` returned as `payment_id`."""
        answer = {"payment_id": payment_id}
        if not isinstance(payment_id, str) or not PAYMENT_ID.fullmatch(payment_id):
            return _with(answer, "refused", "not_received")
        path = f"/v1/payments/{payment_id}"
        reply = self._send_with_retries("GET", path, lambda: (None, self._signed_headers("GET", path)))
        if reply is None:
            return _with(answer, "unconfirmed")
        status, result = reply
        result = result if isinstance(result, dict) else {}
        if status == 404:
            return _with(answer, "refused", "not_received")
        # 200 for a payment that is pending, settled or failed; 422 for a refused one.
        if status not in (200, 422) or "status" not in result:
            return _with(answer, "unconfirmed")
        label = self.config.label_of(result.get("receiver", ""))
        if label is not None:
            answer["receiver"] = label
        for field in ("amount", "memo"):
            if field in result:
                answer[field] = result[field]
        return _with(answer, result["status"], result.get("reason"))

    # Signing and sending.

    def _fee_quote(self):
        """The fee legs to sign, as `SignedFee`s; `None` when Liquid Gate can't be reached;
        a reason code when the quote can't be signed."""
        reply = self._send_with_retries("GET", f"/v1/fees?rail={self.config.rail}", lambda: (None, {}))
        if reply is None or reply[0] != 200 or not isinstance(reply[1], dict):
            return None
        fees = []
        for leg in reply[1].get("fees", []):
            instrument = self.config.instrument_named(leg.get("instrument_admin"), leg.get("instrument_id"))
            if instrument is None:
                return "invalid_request"
            try:
                fees.append(canton_v3.SignedFee(instrument, amounts.parse(leg["amount"], instrument.decimals)))
            except (amounts.AmountError, canton_v3.FieldError, KeyError):
                return "invalid_request"
        return tuple(fees)

    def _signed_payment(self, payment_id: str, target: Receiver, units: int, memo: str, fees: tuple) -> bytes | None:
        """The JSON body of `POST /v1/payments`, signed (D100). `None` if a field can't be signed."""
        expiry = int(self._clock() * 1_000_000) + self.config.expiry_seconds * 1_000_000
        try:
            payment = canton_v3.Payment(
                sender=self.config.sender,
                provider=self.config.provider,
                registration_id=self.config.registration_id,
                receiver=target.address,
                units=units,
                instrument=target.instrument,
                fees=fees,
                nonce=self._next_nonce,
                expiry_micros=expiry,
                memo=memo,
            )
        except canton_v3.FieldError:
            return None
        signature = self._key.sign(canton_v3.canonical_message(payment).encode("utf-8"))
        body = {
            "payment_id": payment_id,
            "rail": self.config.rail,
            "payment": {
                "sender": payment.sender,
                "provider": payment.provider,
                "registration_id": payment.registration_id,
                "receiver": payment.receiver,
                "amount": amounts.to_plain(units, target.instrument.decimals),
                "instrument_admin": target.instrument.admin,
                "instrument_id": target.instrument.id,
                "fees": [
                    {
                        "instrument_admin": fee.instrument.admin,
                        "instrument_id": fee.instrument.id,
                        "amount": amounts.to_plain(fee.units, fee.instrument.decimals),
                    }
                    for fee in fees
                ],
                "nonce": payment.nonce,
                "expiry_micros": payment.expiry_micros,
                "memo": payment.memo,
            },
            "signature": signature,
        }
        return json.dumps(body, separators=(",", ":"), ensure_ascii=False).encode("utf-8")

    def _signed_headers(self, method: str, path: str) -> dict:
        """`lg/request/v1` headers, with a fresh timestamp and nonce for every attempt."""
        fields = request_v1.RequestFields.new(
            self.config.registration_id, int(self._clock()), secrets.token_hex(12), method, path, b""
        )
        return {
            "lg-registration-id": fields.registration_id,
            "lg-timestamp": str(fields.timestamp),
            "lg-nonce": fields.nonce,
            "lg-signature": self._key.sign(request_v1.canonical_message(fields).encode("utf-8")),
        }

    def _send_with_retries(self, method: str, path: str, make):
        """Up to three attempts (D102); `make()` gives each attempt's body and headers. A
        payment's body is the same bytes every time. `None` when there was never a final
        answer."""
        for attempt in range(len(RETRY_WAITS) + 1):
            if attempt:
                self._sleep(RETRY_WAITS[attempt - 1])
            body, headers = make()
            try:
                status, result = self._http.request(method, path, body, headers)
            except Unreachable:
                continue
            if status in (500, 502, 503, 504):
                continue
            return status, result
        return None

    # The next nonce (D104).

    def _read_state(self) -> int:
        path = self.config.state_file
        if path is None or not Path(path).exists():
            return 0
        try:
            return max(0, int(json.loads(Path(path).read_text("utf-8"))["next_nonce"]))
        except (ValueError, KeyError, TypeError):
            return 0

    def _remember_nonce(self, next_nonce: int) -> None:
        self._next_nonce = next_nonce
        if self.config.state_file is not None:
            Path(self.config.state_file).write_text(json.dumps({"next_nonce": next_nonce}), "utf-8")


def _units(amount: str, target: Receiver) -> int | None:
    """The model's amount in base units of the receiver's instrument, if it is one."""
    if not isinstance(amount, str):
        return None
    try:
        units = amounts.parse(amount, target.instrument.decimals)
    except amounts.AmountError:
        return None
    return units if units > 0 else None


def _memo_ok(memo) -> bool:
    """The model's memo rules (`spec/agent-tools.json`): 1 to 256 characters, none a
    control character."""
    return (
        isinstance(memo, str)
        and 1 <= len(memo) <= MAX_MEMO_CHARS
        and all(unicodedata.category(c) != "Cc" for c in memo)
    )


def _with(answer: dict, status: str, reason: str | None = None) -> dict:
    """The tool result: the status, the reason if any, and what it means to the model."""
    result = dict(answer)
    result["status"] = status
    if reason:
        result["reason"] = reason
        result["message"] = spec.reason_message(reason)
    else:
        result["message"] = spec.status_message(status)
    return result
