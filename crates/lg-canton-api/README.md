# lg-canton-api

**Job:** Rust types generated from `third_party/canton/openapi.yaml`.

**Must never:** be edited by hand. Regenerate with `tools/codegen/` when Canton's
openapi changes, and update `third_party/canton/VERSION` in the same commit.

**Status:** a placeholder. ADR 0003 chose hand-written types in `lg-canton`, checked
against the pinned spec; this crate is used only if generated types become worth it.
