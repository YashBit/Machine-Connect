"""The organisation's side: its account key, and the tool that decides whether a signing
request may be signed (SGN-05, D68, D111).

Liquid Gate asks the organisation to sign four things (`purpose`): opening its account,
accepting deposits, registering an agent and revoking one. A compromised Liquid Gate could
ask for anything else under the same words, so `review` never trusts the request's own
hash or summary. It decodes what would be signed, recomputes the hash over exactly that,
and refuses unless it does the one thing its purpose names, for this key's own party.

The account's key is Ed25519 and moves the organisation's money: it stays in a file
readable only by its owner, on the organisation's own machine.
"""

from dataclasses import dataclass

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from . import canton_signing as canton
from .keys import AgentKeyError, read_secret, write_secret

DELEGATION = (
    # C8's grant, by the package id of the DAR in `third_party/c8`: a name alone could be
    # another package's.
    "d3b947540d39a7bbf75fbd0879ab860464b34434c5092e59405b9a7277a617fc",
    "transfer-with-fee-v119",
    "Cantor8.SignedBatch",
    "SignedTransferDelegation",
)
PREAPPROVAL_PROPOSAL = (
    None,  # Splice's own package, whose id changes with every network upgrade.
    "splice-wallet",
    "Splice.Wallet.TransferPreapproval",
    "TransferPreapprovalProposal",
)
_REVOKE = "SignedTransferDelegation_Revoke"
_ADD, _SUBMISSION, _CONFIRMATION, _OBSERVATION = 1, 1, 2, 3
_DER_SPKI, _RAW, _CURVE25519 = 4, 3, 1


class Refused(ValueError):
    """Why this request must not be signed."""


class OrgKey:
    """The organisation's account key: Ed25519."""

    __slots__ = ("_key",)

    def __init__(self, key: Ed25519PrivateKey) -> None:
        self._key = key

    @classmethod
    def generate(cls) -> "OrgKey":
        """A new key from the operating system's randomness."""
        return cls(Ed25519PrivateKey.generate())

    @classmethod
    def load(cls, path) -> "OrgKey":
        """The key in `path`. Refuses a file others can read."""
        try:
            secret = bytes.fromhex(read_secret(path).strip())
            return cls(Ed25519PrivateKey.from_private_bytes(secret))
        except AgentKeyError:
            raise
        except ValueError:
            raise AgentKeyError("an account key's secret is 64 hex characters") from None

    def save(self, path) -> None:
        """Writes the secret to a new file `path`, mode 0600. Never overwrites a file."""
        write_secret(path, self._key.private_bytes_raw())

    def public_bytes(self) -> bytes:
        """The raw public key, 32 bytes."""
        return self._key.public_key().public_bytes_raw()

    def public_key_hex(self) -> str:
        """The public key as `POST /v1/rail-accounts` takes it."""
        return self.public_bytes().hex()

    def fingerprint(self) -> str:
        """What this key's party id ends with."""
        return canton.fingerprint(self.public_bytes())

    def is_signing_key(self, key: dict) -> bool:
        """True if a topology transaction's key is this one."""
        spki = self._key.public_key().public_bytes(
            serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo
        )
        same = {_DER_SPKI: spki, _RAW: self.public_bytes()}.get(key["format"])
        return key["key_spec"] == _CURVE25519 and key["public_key"] == same

    def sign(self, reviewed: "Reviewed") -> str:
        """Hex of the signature over a hash `review` computed. There is no way to sign a
        bare hash here."""
        return self._key.sign(reviewed.hash).hex()

    def __repr__(self) -> str:
        return "OrgKey(<redacted>)"

    __str__ = __repr__


@dataclass(frozen=True)
class Reviewed:
    """A signing request that does what it says: the hash recomputed from its content, and
    what the content does. Every fact in `does` was read from what is signed."""

    purpose: str
    party_id: str
    hash: bytes
    does: dict


def review(request: dict, key: OrgKey, agent_public_key: str | None = None) -> Reviewed:
    """Checks `request` (a `SigningRequest` of the API) for `key`, or raises `Refused`.

    Registering an agent needs `agent_public_key`, as the agent's own `liquidgate agent
    init` printed it: only the organisation knows which key it means. When revoking, it is
    checked if given."""
    try:
        purpose, party, hash_hex = request["purpose"], request["party_id"], request["hash_hex"]
        if request.get("algorithm") != "ed25519":
            raise Refused(f"it asks for a {request.get('algorithm')!r} signature, not ed25519")
        if party.rpartition("::")[2] != key.fingerprint():
            raise Refused(f"it acts for {party}, which isn't this key's party")
        if purpose == "open_account":
            hash_, does = _open_account(request["topology_transactions_b64"], party, key)
        else:
            if request["hashing_scheme_version"] != canton.SCHEME_V2:
                raise Refused(f"it is hashed as {request['hashing_scheme_version']}, which this tool can't check")
            prepared = canton.read_prepared(canton.from_base64(request["prepared_transaction_b64"]))
            hash_ = canton.prepared_hash(prepared)
            does = _transaction(purpose, prepared, party, agent_public_key)
    except canton.ContentError as error:
        raise Refused(str(error)) from None
    except (KeyError, TypeError, AttributeError) as error:
        raise Refused(f"it isn't a complete signing request ({error!r})") from None
    if hash_.hex() != hash_hex:
        raise Refused("its hash isn't the hash of its content")
    return Reviewed(purpose, party, hash_, does)


def _open_account(transactions: list, party: str, key: OrgKey) -> tuple:
    """Opening an account: `party` is made, hosted by the participants shown, and only
    `key` can ever sign for it."""
    raw = [canton.from_base64(transaction) for transaction in transactions]
    hosts, keyed = None, False
    for transaction in map(canton.read_topology, raw):
        mapping = transaction.get("mapping") or {}
        if transaction["operation"] != _ADD or len(mapping) != 1:
            raise Refused("it changes the network's topology in another way than opening an account")
        ((kind, body),) = mapping.items()
        if kind == "namespace_delegation":
            if body["namespace"] != key.fingerprint() or not key.is_signing_key(body["target_key"]):
                raise Refused("it lets another key control the account")
            continue
        if body["party"] != party:
            raise Refused(f"it changes another party, {body['party']}")
        if kind == "party_to_key_mapping":
            keyed = _only(key, body["signing_keys"], body["threshold"])
            continue
        if hosts is not None:
            raise Refused("it hosts the account twice")
        if "party_signing_keys" in body:
            keyed = _only(key, body["party_signing_keys"]["keys"], body["party_signing_keys"]["threshold"])
        hosts = [host["participant_uid"] for host in body["participants"]]
        permissions = {host["permission"] for host in body["participants"]}
        if _SUBMISSION in permissions:
            raise Refused("it lets a participant act for the account without your signature")
        if not permissions <= {_CONFIRMATION, _OBSERVATION} or _CONFIRMATION not in permissions:
            raise Refused("it hosts the account with permissions this tool doesn't know")
    if not hosts or not keyed:
        raise Refused("it doesn't open an account that this key controls")
    return canton.topology_hash(raw), {"opens the account": party, "hosted by": ", ".join(hosts)}


def _only(key: OrgKey, keys: list, threshold: int) -> bool:
    if threshold != 1 or len(keys) != 1 or not key.is_signing_key(keys[0]):
        raise Refused("it lets another key sign for the account")
    return True


def _transaction(purpose: str, prepared: dict, party: str, agent_public_key: str | None) -> dict:
    """What a prepared transaction does: exactly one thing, by `party` alone."""
    metadata = prepared["metadata"]
    if metadata["submitter_info"]["act_as"] != [party]:
        raise Refused("it acts for another party")
    nodes = prepared["transaction"]["nodes"]
    if len(nodes) != 1:
        raise Refused(f"it does {len(nodes)} things, not one")
    ((kind, node),) = nodes[0]["v1"].items()
    if purpose == "accept_deposits":
        made = _created(kind, node, PREAPPROVAL_PROPOSAL, party)
        _same("receiver", made["receiver"], party)
        return {"lets Canton Coin arrive in": party, "accepted and renewed by": made["provider"]}
    if purpose == "register_agent":
        if agent_public_key is None:
            raise Refused("say which agent you mean: give the public key its `liquidgate agent init` printed")
        made = _created(kind, node, DELEGATION, party)
        _same("account", made["user"], party)
        _same("agent's key", made["publicKey"], agent_public_key.strip())
        _same("first nonce", made["nonce"], 0)
        return {
            "lets this agent key pay from your account": made["publicKey"],
            "through": made["provider"],
            "registration id": made["registrationId"],
        }
    if purpose == "revoke_agent":
        if kind != "exercise" or node["choice_id"] != _REVOKE or not node["consuming"] or node["children"]:
            raise Refused("it doesn't revoke an agent")
        _template(node, DELEGATION)
        _same("acting party", node["acting_parties"], [party])
        inputs = [contract["v1"] for contract in metadata["input_contracts"]]
        if [contract["contract_id"] for contract in inputs] != [node["contract_id"]]:
            raise Refused("it doesn't show the agent it revokes")
        revoked = _created("create", inputs[0], DELEGATION, party)
        if agent_public_key is not None:
            _same("agent's key", revoked["publicKey"], agent_public_key.strip())
        return {"removes this agent key": revoked["publicKey"], "registration id": revoked["registrationId"]}
    raise Refused(f"this tool doesn't know the purpose {purpose!r}")


def _created(kind: str, node: dict, template: tuple, party: str) -> dict:
    """The arguments of the contract a node makes, by name, once it is `template`'s and
    `party` alone signs it."""
    if kind != "create":
        raise Refused("it doesn't make the contract its purpose needs")
    _template(node, template)
    _same("signatory", node["signatories"], [party])
    fields = node["argument"]["record"]["fields"]
    values = {}
    for field in fields:
        ((_, value),) = field["value"].items()
        values[field["label"]] = value
    if len(values) != len(fields):
        raise Refused("two arguments have one name")
    return values


def _template(node: dict, template: tuple) -> None:
    package_id, package, module, entity = template
    id_ = node["template_id"]
    if (node["package_name"], id_["module_name"], id_["entity_name"]) != (package, module, entity):
        raise Refused(f"it uses {node['package_name']}:{id_['module_name']}:{id_['entity_name']}, not {package}:{module}:{entity}")
    if package_id is not None and id_["package_id"] != package_id:
        raise Refused(f"its {package} isn't the version this tool knows")
    if "interface_id" in node:
        raise Refused("it goes through an interface")


def _same(what: str, found, wanted) -> None:
    if found != wanted:
        raise Refused(f"its {what} is {found}, not {wanted}")
