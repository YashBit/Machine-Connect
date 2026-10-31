# Daml (ours)

Daml we write ourselves: for example Daml Script tests that exercise C8's
`SignedTransferDelegation` on LocalNet. Empty in v0.1 so far.

`daml.yaml` arrives with the first Daml file; it must use the same Daml SDK version
as C8's DAR (`third_party/c8/VERSION`). C8's own DAR and Daml source are upstream,
not ours, so they live in `third_party/c8/`.
