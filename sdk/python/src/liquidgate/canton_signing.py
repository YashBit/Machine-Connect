"""What an organisation signs on Canton, decoded and hashed here rather than taken on
trust (D68): the topology transactions that open its account, and prepared transactions.

- `topology_hash`: the multi-hash of a set of topology transactions.
- `prepared_hash`: a prepared transaction's hash under hashing scheme V2.
- `fingerprint`: an Ed25519 key's fingerprint, the end of its party's id.

The field numbers are those of Canton 3.4's protobufs, and the encodings those of its
"external signing hashing algorithm" page and its published V2 example
(`daml_transaction_hashing_v2.py`). Anything V2 doesn't hash is refused if it is set, and
so is any field we don't know: signing would not cover it.
"""

import base64
import binascii
import hashlib
import struct

from .protobuf import DecodeError, Field, decode

SCHEME_V2 = "HASHING_SCHEME_VERSION_V2"
_PREPARED = struct.pack(">i", 48)
_KEY_FINGERPRINT, _TOPOLOGY, _MULTI_TOPOLOGY = 12, 11, 55
_LF_VERSION = "2.1"


class ContentError(ValueError):
    """What was offered for signing can't be read, or isn't all covered by its hash."""


def _fields(*specs) -> dict:
    return {number: Field(*rest) for number, *rest in specs}


_V = "value"
_VALUES = {
    "Empty": {},
    "Identifier": _fields((1, "package_id", "string"), (2, "module_name", "string"), (3, "entity_name", "string")),
    "Value": _fields(
        (1, "unit", "Empty", False, _V), (2, "bool", "bool", False, _V), (3, "int64", "sint64", False, _V),
        (4, "date", "int32", False, _V), (5, "timestamp", "sfixed64", False, _V), (6, "numeric", "string", False, _V),
        (7, "party", "string", False, _V), (8, "text", "string", False, _V), (9, "contract_id", "string", False, _V),
        (10, "optional", "Optional", False, _V), (11, "list", "List", False, _V), (12, "text_map", "TextMap", False, _V),
        (13, "gen_map", "GenMap", False, _V), (14, "record", "Record", False, _V), (15, "variant", "Variant", False, _V),
        (16, "enum", "Enum", False, _V),
    ),
    "Optional": _fields((1, "value", "Value")),
    "List": _fields((1, "elements", "Value", True)),
    "TextMap": _fields((1, "entries", "TextMapEntry", True)),
    "TextMapEntry": _fields((1, "key", "string"), (2, "value", "Value")),
    "GenMap": _fields((1, "entries", "GenMapEntry", True)),
    "GenMapEntry": _fields((1, "key", "Value"), (2, "value", "Value")),
    "Record": _fields((1, "record_id", "Identifier"), (2, "fields", "RecordField", True)),
    "RecordField": _fields((1, "label", "string"), (2, "value", "Value")),
    "Variant": _fields((1, "variant_id", "Identifier"), (2, "constructor", "string"), (3, "value", "Value")),
    "Enum": _fields((1, "enum_id", "Identifier"), (2, "constructor", "string")),
}  # fmt: skip

# Fields V2 doesn't hash (contract keys, external calls, the record time) are left out on
# purpose, so a message that sets one is refused. Two are kept because participants may
# send them: `event_blob`, which nothing here relies on, and `by_key`, refused when true.
_CONTRACT = ((1, "lf_version", "string"), (2, "contract_id", "string"), (3, "package_name", "string"),
             (4, "template_id", "Identifier"))  # fmt: skip
_PARTIES = ((5, "signatories", "string", True), (6, "stakeholders", "string", True), (7, "acting_parties", "string", True),
            (8, "interface_id", "Identifier"))  # fmt: skip
_PREPARED_SCHEMA = _VALUES | {
    "PreparedTransaction": _fields((1, "transaction", "DamlTransaction"), (2, "metadata", "Metadata")),
    "DamlTransaction": _fields((1, "version", "string"), (2, "roots", "string", True), (3, "nodes", "Node", True),
                               (4, "node_seeds", "NodeSeed", True)),
    "NodeSeed": _fields((1, "node_id", "int32"), (2, "seed", "bytes")),
    "Node": _fields((1, "node_id", "string"), (1000, "v1", "NodeV1")),
    "NodeV1": _fields((1, "create", "Create", False, "node"), (2, "fetch", "Fetch", False, "node"),
                      (3, "exercise", "Exercise", False, "node"), (4, "rollback", "Rollback", False, "node")),
    "Create": _fields(*_CONTRACT, (5, "argument", "Value"), (6, "signatories", "string", True),
                      (7, "stakeholders", "string", True)),
    "Fetch": _fields(*_CONTRACT, *_PARTIES, (10, "by_key", "bool")),
    "Exercise": _fields(*_CONTRACT, *_PARTIES, (9, "choice_id", "string"), (10, "chosen_value", "Value"),
                        (11, "consuming", "bool"), (12, "children", "string", True), (13, "exercise_result", "Value"),
                        (14, "choice_observers", "string", True), (16, "by_key", "bool")),
    "Rollback": _fields((1, "children", "string", True)),
    "Metadata": _fields((2, "submitter_info", "SubmitterInfo"), (3, "synchronizer_id", "string"),
                        (4, "mediator_group", "uint32"), (5, "transaction_uuid", "string"),
                        (6, "preparation_time", "uint64"), (7, "input_contracts", "InputContract", True),
                        (9, "min_ledger_effective_time", "uint64", False, "min_time"),
                        (10, "max_ledger_effective_time", "uint64", False, "max_time")),
    "SubmitterInfo": _fields((1, "act_as", "string", True), (2, "command_id", "string")),
    "InputContract": _fields((1, "v1", "Create"), (1000, "created_at", "uint64"), (1002, "event_blob", "bytes")),
}  # fmt: skip

_KEYS = _fields((2, "format", "enum"), (3, "public_key", "bytes"), (4, "scheme", "enum"), (5, "usage", "enum", True),
                (6, "key_spec", "enum"))  # fmt: skip
_TOPOLOGY_SCHEMA = {
    "Empty": {},
    "UntypedVersionedMessage": _fields((1, "data", "bytes"), (2, "version", "int32")),
    "TopologyTransaction": _fields((1, "operation", "enum"), (2, "serial", "uint32"), (3, "mapping", "TopologyMapping")),
    # Only what opening an account needs; any other mapping is refused.
    "TopologyMapping": _fields((1, "namespace_delegation", "NamespaceDelegation", False, "mapping"),
                               (9, "party_to_participant", "PartyToParticipant", False, "mapping"),
                               (16, "party_to_key_mapping", "PartyToKeyMapping", False, "mapping")),
    "SigningPublicKey": _KEYS,
    "SigningKeysWithThreshold": _fields((1, "keys", "SigningPublicKey", True), (2, "threshold", "uint32")),
    "NamespaceDelegation": _fields((1, "namespace", "string"), (2, "target_key", "SigningPublicKey"),
                                   (3, "is_root_delegation", "bool"), (4, "can_sign_all_mappings", "Empty")),
    "PartyToKeyMapping": _fields((1, "party", "string"), (3, "threshold", "uint32"),
                                 (4, "signing_keys", "SigningPublicKey", True)),
    "PartyToParticipant": _fields((1, "party", "string"), (2, "threshold", "uint32"),
                                  (3, "participants", "HostingParticipant", True),
                                  (6, "party_signing_keys", "SigningKeysWithThreshold")),
    "HostingParticipant": _fields((1, "participant_uid", "string"), (2, "permission", "enum")),
}  # fmt: skip


def from_base64(text: str) -> bytes:
    """Standard base64, strictly."""
    try:
        return base64.b64decode(text, validate=True)
    except (binascii.Error, ValueError, TypeError):
        raise ContentError("not base64") from None


def canton_hash(purpose: int, data: bytes) -> bytes:
    """Canton's SHA-256 for `purpose`, as a multihash."""
    return b"\x12\x20" + hashlib.sha256(struct.pack(">i", purpose) + data).digest()


def fingerprint(public_key: bytes) -> str:
    """The fingerprint of a raw 32-byte Ed25519 public key."""
    return canton_hash(_KEY_FINGERPRINT, public_key).hex()


# Topology


def topology_hash(transactions: list) -> bytes:
    """The multi-hash that signs all of `transactions` (serialized, as bytes) at once."""
    if not transactions:
        raise ContentError("no topology transactions")
    hashes = sorted({canton_hash(_TOPOLOGY, transaction) for transaction in transactions})
    joined = _int32(len(hashes)) + b"".join(_bytes(one) for one in hashes)
    return canton_hash(_MULTI_TOPOLOGY, joined)


def read_topology(transaction: bytes) -> dict:
    """One topology transaction: its operation, serial and mapping."""
    try:
        wrapper = decode(_TOPOLOGY_SCHEMA, "UntypedVersionedMessage", transaction)
        if wrapper["version"] != 30:
            raise ContentError(f"topology transaction version {wrapper['version']}")
        return decode(_TOPOLOGY_SCHEMA, "TopologyTransaction", wrapper["data"])
    except DecodeError as error:
        raise ContentError(f"topology transaction: {error}") from None


# Prepared transactions


def read_prepared(data: bytes) -> dict:
    """A prepared transaction, with nothing in it that V2 would leave out of the hash."""
    try:
        prepared = decode(_PREPARED_SCHEMA, "PreparedTransaction", data)
    except DecodeError as error:
        raise ContentError(f"prepared transaction: {error}") from None
    for part in ("transaction", "metadata"):
        if part not in prepared:
            raise ContentError(f"prepared transaction: no {part}")
    if "submitter_info" not in prepared["metadata"]:
        raise ContentError("prepared transaction: no submitter")
    return prepared


def prepared_hash(prepared: dict) -> bytes:
    """The V2 hash of `read_prepared`'s answer: what the organisation signs."""
    try:
        transaction = _sha(_PREPARED + _transaction(prepared["transaction"]))
        metadata = _sha(_PREPARED + _metadata(prepared["metadata"]))
    except (KeyError, struct.error, RecursionError) as error:
        raise ContentError(f"prepared transaction: incomplete ({error})") from None
    return _sha(_PREPARED + b"\x02" + transaction + metadata)


def _sha(data: bytes) -> bytes:
    return hashlib.sha256(data).digest()


def _int32(value: int) -> bytes:
    return struct.pack(">i", value)


def _int64(value: int) -> bytes:
    return struct.pack(">q", value)


def _bytes(value: bytes) -> bytes:
    return _int32(len(value)) + value


def _text(value: str) -> bytes:
    return _bytes(value.encode("utf-8"))


def _many(values, encode) -> bytes:
    return _int32(len(values)) + b"".join(encode(value) for value in values)


def _maybe(value, encode) -> bytes:
    return b"\x00" if value is None else b"\x01" + encode(value)


def _contract(value: str) -> bytes:
    try:
        raw = bytes.fromhex(value)
    except ValueError:
        raise ContentError("a contract id that isn't hex") from None
    if raw.hex() != value:
        raise ContentError("a contract id that isn't plain hex")
    return _bytes(raw)


def _identifier(id_: dict) -> bytes:
    return (
        _text(id_["package_id"])
        + _many(id_["module_name"].split("."), _text)
        + _many(id_["entity_name"].split("."), _text)
    )


def _value(value: dict) -> bytes:
    if len(value) != 1:
        raise ContentError("a value of no known kind")
    ((kind, inner),) = value.items()
    return _KINDS[kind](inner)


_KINDS = {
    "unit": lambda _: b"\x00",
    "bool": lambda v: b"\x01" + (b"\x01" if v else b"\x00"),
    "int64": lambda v: b"\x02" + _int64(v),
    "numeric": lambda v: b"\x03" + _text(v),
    "timestamp": lambda v: b"\x04" + _int64(v),
    "date": lambda v: b"\x05" + _int32(v),
    "party": lambda v: b"\x06" + _text(v),
    "text": lambda v: b"\x07" + _text(v),
    "contract_id": lambda v: b"\x08" + _contract(v),
    "optional": lambda v: b"\x09" + _maybe(v.get("value"), _value),
    "list": lambda v: b"\x0a" + _many(v["elements"], _value),
    "text_map": lambda v: b"\x0b" + _many(v["entries"], lambda e: _text(e["key"]) + _value(e["value"])),
    "record": lambda v: b"\x0c"
    + _maybe(v.get("record_id"), _identifier)
    + _many(v["fields"], lambda f: b"\x01" + _text(f["label"]) + _value(f["value"])),
    "variant": lambda v: b"\x0d"
    + _maybe(v.get("variant_id"), _identifier)
    + _text(v["constructor"])
    + _value(v["value"]),
    "enum": lambda v: b"\x0e" + _maybe(v.get("enum_id"), _identifier) + _text(v["constructor"]),
    "gen_map": lambda v: b"\x0f" + _many(v["entries"], lambda e: _value(e["key"]) + _value(e["value"])),
}


def _create(create: dict, seed: bytes | None) -> bytes:
    _check_lf(create["lf_version"])
    return (
        b"\x01"
        + _text(create["lf_version"])
        + b"\x00"
        + _maybe(seed, bytes)
        + _contract(create["contract_id"])
        + _text(create["package_name"])
        + _identifier(create["template_id"])
        + _value(create["argument"])
        + _many(create["signatories"], _text)
        + _many(create["stakeholders"], _text)
    )


def _check_lf(version: str) -> None:
    if version != _LF_VERSION:
        raise ContentError(f"LF version {version!r}, which V2 doesn't hash")


def _transaction(transaction: dict) -> bytes:
    nodes, seeds = {}, {}
    for node in transaction["nodes"]:
        if node["node_id"] in nodes or "v1" not in node or len(node["v1"]) != 1:
            raise ContentError("a node that is repeated or of no known kind")
        nodes[node["node_id"]] = node["v1"]
    for seed in transaction["node_seeds"]:
        id_ = str(seed["node_id"])
        if id_ in seeds or id_ not in nodes or len(seed["seed"]) != 32 or not {"create", "exercise"} & set(nodes[id_]):
            raise ContentError("a seed that doesn't belong to one node")
        seeds[id_] = seed["seed"]
    left = set(nodes)

    def hashed(id_: str) -> bytes:
        # Each node belongs to one parent: a node shared, missing or left over would make
        # what is shown differ from what is hashed.
        if id_ not in left:
            raise ContentError(f"node {id_!r} is missing or used twice")
        left.remove(id_)
        return _sha(node(id_, nodes[id_]))

    def node(id_: str, v1: dict) -> bytes:
        ((kind, body),) = v1.items()
        if kind == "rollback":
            return b"\x01\x03" + _many(body["children"], hashed)
        if kind == "create":
            return _create(body, seeds[id_])
        _check_lf(body["lf_version"])
        if body["by_key"]:
            raise ContentError("a contract key, which V2 doesn't hash")
        head = b"\x01" + _text(body["lf_version"])
        contract = _contract(body["contract_id"]) + _text(body["package_name"]) + _identifier(body["template_id"])
        parties = _many(body["signatories"], _text) + _many(body["stakeholders"], _text)
        acting = _many(body["acting_parties"], _text)
        interface = _maybe(body.get("interface_id"), _identifier)
        if kind == "fetch":
            return head + b"\x02" + contract + parties + interface + acting
        return (
            head + b"\x01" + seeds[id_] + contract + parties + acting + interface
            + _text(body["choice_id"])
            + _value(body["chosen_value"])
            + (b"\x01" if body["consuming"] else b"\x00")
            + _maybe(body.get("exercise_result"), _value)
            + _many(body["choice_observers"], _text)
            + _many(body["children"], hashed)
        )  # fmt: skip

    _check_lf(transaction["version"])
    encoded = _text(transaction["version"]) + _many(transaction["roots"], hashed)
    if left:
        raise ContentError(f"node {min(left)!r} belongs to nothing")
    return encoded


def _metadata(metadata: dict) -> bytes:
    submitter = metadata["submitter_info"]
    return (
        b"\x01"
        + _many(submitter["act_as"], _text)
        + _text(submitter["command_id"])
        + _text(metadata["transaction_uuid"])
        + _int32(metadata["mediator_group"])
        + _text(metadata["synchronizer_id"])
        + _maybe(metadata.get("min_ledger_effective_time"), _time)
        + _maybe(metadata.get("max_ledger_effective_time"), _time)
        + _time(metadata["preparation_time"])
        + _many(
            metadata["input_contracts"],
            lambda contract: _time(contract["created_at"]) + _sha(_create(contract["v1"], None)),
        )
    )


def _time(micros: int) -> bytes:
    # A uint64 field that carries signed microseconds.
    return struct.pack(">Q", micros)
