# lg-canton

**Job:** the Canton adapter. Participant JSON Ledger API v2 client, the retry and error
contract (BUILD_README §3.1), Keycloak token cache, party allocation, delegation
create and archive, the grouped transfer. Implements `Rail`.

**Must never:** touch the database, make business decisions, or invent a third failure
class. Nothing but `lg-runtime` may depend on it.

**Built in:** milestone 2 (client), 4, 5, 7 (commands). **Tested at:** L3, L4.
