Copies of `spec/agent-tools.json` and `spec/reasons.json`, shipped with the SDK so the
model's tools never come from the network (ADR 0009, D107). `tests/test_spec.py` fails
if they differ from `spec/` by a byte: edit `spec/`, then copy.
