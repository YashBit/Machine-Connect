"""A small, strict protobuf reader: enough for the two Canton messages an organisation signs
(`canton_signing`), without a protobuf runtime.

Strict, because what it reads is about to be signed: an unknown field, a repeat of a field
that isn't repeated, a second member of a oneof or a wrong wire type is refused, never
skipped. A hash computed over what we understood would not cover what we skipped.
"""

import struct
from dataclasses import dataclass


class DecodeError(ValueError):
    """The bytes aren't the message they should be, or hold something we don't know."""


@dataclass(frozen=True)
class Field:
    """A field: its name, its type (a scalar's name, or a `Message`'s), and whether it is
    repeated. Members of one oneof share its name in `oneof`."""

    name: str
    type: str
    repeated: bool = False
    oneof: str | None = None


_WIRE = {
    "string": 2, "bytes": 2,
    "int32": 0, "int64": 0, "uint32": 0, "uint64": 0, "sint64": 0, "bool": 0, "enum": 0,
    "sfixed64": 1,
}  # fmt: skip
_DEFAULTS = {"string": "", "bytes": b"", "bool": False}


def decode(schema: dict, message: str, data: bytes, max_depth: int = 400) -> dict:
    """`data` as `message` of `schema`: message name to field number to `Field`. Scalars not
    on the wire get their default; messages and oneof members not on the wire are absent."""
    if max_depth <= 0:
        raise DecodeError("nested too deeply")
    fields = schema[message]
    out, seen = {}, set()
    for field in fields.values():
        if field.repeated:
            out[field.name] = []
        elif field.oneof is None and field.type not in schema:
            out[field.name] = _DEFAULTS.get(field.type, 0)
    at = 0
    while at < len(data):
        tag, at = _varint(data, at)
        number, wire = tag >> 3, tag & 7
        field = fields.get(number)
        if field is None:
            raise DecodeError(f"{message}: unknown field {number}")
        if field.repeated and wire == 2 and _WIRE.get(field.type, 2) == 0:
            packed, at = _chunk(data, at)  # Repeated numbers may be packed together.
            inner = 0
            while inner < len(packed):
                raw, inner = _varint(packed, inner)
                out[field.name].append(_number(field.type, raw))
            continue
        if wire != _WIRE.get(field.type, 2):
            raise DecodeError(f"{message}.{field.name}: wire type {wire}")
        if wire == 0:
            raw, at = _varint(data, at)
            value = _number(field.type, raw)
        elif wire == 1:
            if at + 8 > len(data):
                raise DecodeError(f"{message}.{field.name}: cut short")
            (value,) = struct.unpack_from("<q", data, at)
            at += 8
        else:
            raw, at = _chunk(data, at)
            value = _bytes(schema, field, raw, max_depth)
        if field.repeated:
            out[field.name].append(value)
            continue
        slot = field.oneof or field.name
        if slot in seen:
            raise DecodeError(f"{message}.{slot}: set twice")
        seen.add(slot)
        out[field.name] = value
    return out


def _bytes(schema: dict, field: Field, raw: bytes, max_depth: int):
    if field.type == "bytes":
        return raw
    if field.type == "string":
        try:
            return raw.decode("utf-8")
        except UnicodeDecodeError:
            raise DecodeError(f"{field.name}: not UTF-8") from None
    return decode(schema, field.type, raw, max_depth - 1)


def _chunk(data: bytes, at: int):
    length, at = _varint(data, at)
    if at + length > len(data):
        raise DecodeError("cut short")
    return data[at : at + length], at + length


def _varint(data: bytes, at: int):
    value = shift = 0
    while True:
        if at >= len(data) or shift > 63:
            raise DecodeError("bad varint")
        byte = data[at]
        at += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if not byte & 0x80:
            if value >= 1 << 64:
                raise DecodeError("bad varint")
            return value, at


def _number(type_: str, raw: int):
    if type_ == "bool":
        return raw != 0
    if type_ == "sint64":
        return (raw >> 1) ^ -(raw & 1)
    if type_ in ("int32", "int64", "enum"):
        value = raw - (1 << 64) if raw >= 1 << 63 else raw
        if type_ != "int64" and not -(1 << 31) <= value < 1 << 31:
            raise DecodeError(f"{value} is not an int32")
        return value
    if type_ == "uint32" and raw >= 1 << 32:
        raise DecodeError(f"{raw} is not a uint32")
    return raw
