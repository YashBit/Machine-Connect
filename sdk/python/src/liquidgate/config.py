"""The SDK's config: a JSON file the organisation writes when it registers the agent
(D106). Liquid Gate never supplies a receiver, so a compromised Liquid Gate can't redirect
a payment (BUILD_README §2 "SDK").

    {
      "base_url": "https://api.liquidgate.example",
      "rail": "canton",
      "registration_id": "…",
      "sender": "org-party::1220…",
      "provider": "c8-validator::1220…",
      "key_file": "agent.key",
      "expiry_seconds": 300,
      "state_file": "agent-state.json",
      "instruments": {"CC": {"admin": "DSO::1220…", "id": "Amulet", "decimals": 10}},
      "receivers": {"Vendor A": {"address": "vendor-a::1220…", "instrument": "CC"}}
    }

`key_file` and `state_file` are relative to the config file. `state_file` is optional
(D104).
"""

import json
from dataclasses import dataclass
from pathlib import Path

from . import canton_v3

CANTON = "canton"
DEFAULT_EXPIRY_SECONDS = 300


class ConfigError(ValueError):
    """What is wrong with the config."""


@dataclass(frozen=True)
class Receiver:
    """An approved receiver: its label for the model, its address, its instrument."""

    label: str
    address: str
    instrument: canton_v3.Instrument
    currency: str


@dataclass(frozen=True)
class Config:
    """Everything the SDK needs except the key itself."""

    base_url: str
    rail: str
    registration_id: str
    sender: str
    provider: str
    instruments: dict
    receivers: dict
    expiry_seconds: int = DEFAULT_EXPIRY_SECONDS
    key_file: Path | None = None
    state_file: Path | None = None

    @classmethod
    def from_dict(cls, data: dict, base_dir: Path | None = None) -> "Config":
        try:
            rail = data.get("rail", CANTON)
            if rail != CANTON:
                raise ConfigError(f"rail {rail!r}: this SDK signs for Canton only")
            instruments = {
                name: canton_v3.Instrument(spec["admin"], spec["id"], spec["decimals"])
                for name, spec in data["instruments"].items()
            }
            receivers = {}
            for label, spec in data["receivers"].items():
                if not label or label != label.strip():
                    raise ConfigError(f"receiver label {label!r}")
                if spec["instrument"] not in instruments:
                    raise ConfigError(f"receiver {label!r}: no instrument {spec['instrument']!r}")
                receivers[label] = Receiver(
                    label, canton_v3.party_id(spec["address"]), instruments[spec["instrument"]], spec["instrument"]
                )
            if not receivers:
                raise ConfigError("no receivers")
            expiry = int(data.get("expiry_seconds", DEFAULT_EXPIRY_SECONDS))
            if not 90 <= expiry <= 3600:
                raise ConfigError("expiry_seconds must be 90 to 3600")
            base = Path(base_dir) if base_dir else Path(".")
            return cls(
                base_url=str(data["base_url"]).rstrip("/"),
                rail=rail,
                registration_id=canton_v3.registration_id(data["registration_id"]),
                sender=canton_v3.party_id(data["sender"]),
                provider=canton_v3.party_id(data["provider"]),
                instruments=instruments,
                receivers=receivers,
                expiry_seconds=expiry,
                key_file=base / data["key_file"] if data.get("key_file") else None,
                state_file=base / data["state_file"] if data.get("state_file") else None,
            )
        except KeyError as missing:
            raise ConfigError(f"missing {missing}") from None
        except canton_v3.FieldError as error:
            raise ConfigError(str(error)) from None

    @classmethod
    def load(cls, path) -> "Config":
        path = Path(path)
        return cls.from_dict(json.loads(path.read_text("utf-8")), path.parent)

    def instrument_named(self, admin: str, id_: str) -> canton_v3.Instrument | None:
        """The configured instrument with this admin and id, if any."""
        for instrument in self.instruments.values():
            if instrument.admin == admin and instrument.id == id_:
                return instrument
        return None

    def label_of(self, address: str) -> str | None:
        """The label of the receiver at `address`, if it is one of ours."""
        for receiver in self.receivers.values():
            if receiver.address == address:
                return receiver.label
        return None
