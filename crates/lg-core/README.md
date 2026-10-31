# lg-core

**Job:** the pure domain every crate shares: amounts in base units, typed ids, the
signing schemes (Canton v3 first) and signature checks. Later: state machines and
budget rules (milestones 3, 6, 7).

**Must never:** do I/O, read a clock, use floats, or sign payments in a backend build
(agent signing sits behind the `signer` feature, for the SDK and tests).

**Built in:** milestone 1. **Tested at:** L0.
