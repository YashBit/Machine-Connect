"""SDK-04: the tools and reasons the SDK ships are byte-identical to `spec/` (D107, P3).
Edit `spec/`, then copy into `src/liquidgate/spec/`."""

from importlib import resources

from conftest import SPEC


def test_sdk_04_the_bundled_tools_and_reasons_are_the_specs_byte_for_byte():
    bundled = resources.files("liquidgate").joinpath("spec")
    for name in ["agent-tools.json", "reasons.json"]:
        assert bundled.joinpath(name).read_bytes() == (SPEC / name).read_bytes(), name
