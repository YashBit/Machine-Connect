# lg-engine

**Job:** every use case: onboarding, agent registration and revocation, admission
(A2), drain (A3), reconcile (A4), confirmations. Decides *what* happens.

**Must never:** speak HTTP; name a chain or depend on a rail adapter (it sees rails
only through `lg-rail`); hold a DB transaction open across a network call (rule 2).

**Built in:** milestones 4–7. **Tested at:** L1, L2.
