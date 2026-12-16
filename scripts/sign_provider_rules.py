"""Sign providers.toml offline with Python 3.11+ and cryptography.

Generate a publisher key once with openssl genpkey -algorithm ED25519 -out KEY.pem
and keep it offline. Run this script with --key KEY.pem --version N providers.toml
and redirect stdout to providers.feed.json. Distribute the public key printed on
stderr separately to administrators for pinning as providers.pub.
"""

import argparse
import base64
import json
import sys
import tomllib
from pathlib import Path

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


def encode(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--key", type=Path, required=True)
    parser.add_argument("--version", type=int, required=True)
    parser.add_argument("rules", type=Path)
    args = parser.parse_args()
    if not 0 < args.version < 2**64:
        parser.error("version must be a positive unsigned 64-bit integer")
    payload = args.rules.read_bytes()
    if len(payload) > 65536:
        parser.error("rules exceed 64 KiB")
    text = payload.decode()
    if not tomllib.loads(text).get("provider"):
        parser.error("expected a nonempty provider list")
    key = serialization.load_pem_private_key(args.key.read_bytes(), password=None)
    if not isinstance(key, Ed25519PrivateKey):
        parser.error("expected an Ed25519 key")
    message = b"daedalus-providers-v1\0" + args.version.to_bytes(8, "big") + payload
    envelope = (
        json.dumps(
            dict(version=args.version, rules=text, signature=encode(key.sign(message))),
            ensure_ascii=False,
        ).encode()
        + b"\n"
    )
    if len(envelope) > 131072:
        parser.error("signed envelope exceeds 128 KiB")
    public = key.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw
    )
    print(encode(public), file=sys.stderr)
    sys.stdout.buffer.write(envelope)


if __name__ == "__main__":
    main()
