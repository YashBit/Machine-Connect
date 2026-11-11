"""SDK-02: the SDK signs deterministically (RFC 6979) and low-s, verifies high-s, and
its key reads and writes as Liquid Gate expects."""

from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature, encode_dss_signature

from liquidgate import keys

# The test key lg-core's unit tests and tools/interop use: 32 bytes of 7.
TEST_SECRET = "07" * 32


def test_sdk_02_signing_is_deterministic_and_low_s_and_verifies():
    key = keys.AgentKey.from_secret_hex(TEST_SECRET)
    for message in [b"c8/signed-batch/v3|one", b"c8/signed-batch/v3|two", b"lg/request/v1|three"]:
        first, second = key.sign(message), key.sign(message)
        assert first == second
        assert keys.is_low_s(first)
        assert keys.verify(key.public_key_der_hex(), message, first)
        assert not keys.verify(key.public_key_der_hex(), message + b"!", first)


def test_sdk_02_a_high_s_signature_verifies():
    key = keys.AgentKey.from_secret_hex(TEST_SECRET)
    message = b"c8/signed-batch/v3|high"
    r, s = decode_dss_signature(bytes.fromhex(key.sign(message)))
    high = encode_dss_signature(r, keys.N - s).hex()
    assert not keys.is_low_s(high)
    assert keys.verify(key.public_key_der_hex(), message, high)


def test_sdk_02_the_public_key_is_der_spki_uncompressed_like_lg_core():
    # SIG-05: the same bytes Python's cryptography and lg-core produce for this key.
    public = keys.AgentKey.from_secret_hex(TEST_SECRET).public_key_der_hex()
    assert public.startswith("3056301006072a8648ce3d020106052b8104000a034200")
    assert len(public) == 176


def test_sdk_02_malformed_keys_and_signatures_never_verify():
    key = keys.AgentKey.from_secret_hex(TEST_SECRET)
    good = key.sign(b"m")
    for public, signature in [("zz", good), ("", good), (key.public_key_der_hex(), "zz"), (key.public_key_der_hex(), "")]:
        assert not keys.verify(public, b"m", signature)
    for secret in ["", "07" * 31, "zz" * 32, "00" * 32, "ff" * 32]:
        try:
            keys.AgentKey.from_secret_hex(secret)
        except keys.AgentKeyError:
            continue
        raise AssertionError(f"accepted {secret!r}")


def test_sdk_02_the_secret_is_never_printed():
    key = keys.AgentKey.from_secret_hex(TEST_SECRET)
    assert repr(key) == str(key) == "AgentKey(<redacted>)"
    assert TEST_SECRET not in repr(key)
