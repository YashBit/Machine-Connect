"""A stub of Liquid Gate's agent routes over real HTTP (L3), written from
`spec/api.openapi.json`. It checks every signature it receives, so a test passes only if
the SDK's wire JSON is exactly what it signed. Scripted answers let a test drop a
connection, answer 503, or refuse."""

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

from liquidgate import amounts, canton_v3, keys, request_v1

DROP = "drop"
DECIMALS = {("DSO::1220dso", "Amulet"): 10, ("DSO::1220dso", "cETH"): 8}


def signed_payment(body: dict) -> canton_v3.Payment:
    """The payment the JSON describes, as Liquid Gate rebuilds it to check the signature."""
    p = body["payment"]

    def instrument(admin, id_):
        return canton_v3.Instrument(admin, id_, DECIMALS[(admin, id_)])

    main = instrument(p["instrument_admin"], p["instrument_id"])
    fees = tuple(
        canton_v3.SignedFee(
            instrument(f["instrument_admin"], f["instrument_id"]),
            amounts.parse(f["amount"], DECIMALS[(f["instrument_admin"], f["instrument_id"])]),
        )
        for f in p["fees"]
    )
    return canton_v3.Payment(
        p["sender"], p["provider"], p["registration_id"], p["receiver"],
        amounts.parse(p["amount"], main.decimals), main, fees, p["nonce"], p["expiry_micros"], p["memo"],
    )


class StubApi:
    def __init__(self, agent_public_key_hex: str) -> None:
        self.public_key = agent_public_key_hex
        self.fees = []
        self.payment_script = []
        self.status_script = []
        self.payments = []
        self.status_requests = []
        self.fee_requests = 0
        stub = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def _answer(self, status, body):
                raw = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def _scripted(self, script, default):
                step = script.pop(0) if script else None
                if step == DROP:
                    self.close_connection = True
                    return
                status, body = step if step else default()
                self._answer(status, body)

            def do_GET(self):
                url = urlparse(self.path)
                if url.path == "/v1/fees":
                    stub.fee_requests += 1
                    rail = parse_qs(url.query).get("rail", [""])[0]
                    return self._answer(200, {"rail": rail, "fees": list(stub.fees)})
                headers = {k: self.headers.get(k) for k in ("lg-registration-id", "lg-timestamp", "lg-nonce", "lg-signature")}
                fields = request_v1.RequestFields.new(
                    headers["lg-registration-id"], int(headers["lg-timestamp"]), headers["lg-nonce"], "GET", url.path, b""
                )
                verified = keys.verify(stub.public_key, request_v1.canonical_message(fields).encode(), headers["lg-signature"])
                stub.status_requests.append({"headers": headers, "verified": verified, "path": url.path})
                if not verified:
                    return self._answer(401, {"error": "unauthenticated", "detail": "bad signature"})
                payment_id = url.path.rsplit("/", 1)[-1]
                self._scripted(stub.status_script, lambda: (404, {"payment_id": payment_id, "status": "refused", "reason": "not_received"}))

            def do_POST(self):
                raw = self.rfile.read(int(self.headers.get("content-length", 0)))
                body = json.loads(raw)
                payment = signed_payment(body)
                verified = keys.verify(stub.public_key, canton_v3.canonical_message(payment).encode(), body["signature"])
                stub.payments.append({"raw": raw, "body": body, "verified": verified})
                if not verified:
                    return self._answer(401, {"error": "unauthenticated", "detail": "the agent's signature did not verify"})
                self._scripted(
                    stub.payment_script,
                    lambda: (200, {"payment_id": body["payment_id"], "status": "pending", "next_nonce": payment.nonce + 1}),
                )

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True).start()

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()
