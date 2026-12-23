"""Write ``tests/conformance/remote_channel/vectors.json``: the bytes of the remote channel.

This is a second implementation of the channel (``docs/specs/2026-12-22-phase4-remote-protocol-
design.md`` §4), written from the Noise specification (revision 34) and not from the Rust code. So
the expected bytes in ``crates/zycode-remote`` do not come from the code that they test. Before it
writes a file, it makes the messages of two published vectors (the ``cacophony`` set) and compares
them.

The script needs ``cryptography`` (the repository's ``.venv`` has it through ``mcp``):

    .venv/bin/python scripts/gen_remote_channel_vectors.py          # write the file
    .venv/bin/python scripts/gen_remote_channel_vectors.py --check  # exit 1 if it is not current
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import json
import struct
import sys
from pathlib import Path
from typing import Any

from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

OUT = Path(__file__).resolve().parents[1] / "tests" / "conformance" / "remote_channel/vectors.json"

# The tokens of the two handshake patterns (Noise §7.5 and §9.4). The first message is the
# initiator's; the initiator knows the responder's static key before it (``<- s``).
PATTERNS = {
    "Noise_XK_25519_ChaChaPoly_BLAKE2s": [["e", "es"], ["e", "ee"], ["s", "se"]],
    "Noise_XKpsk3_25519_ChaChaPoly_BLAKE2s": [["e", "es"], ["e", "ee"], ["s", "se", "psk"]],
}


def _hash(data: bytes) -> bytes:
    return hashlib.blake2s(data).digest()


def _hmac(key: bytes, data: bytes) -> bytes:
    return hmac.new(key, data, hashlib.blake2s).digest()


def _hkdf(chaining_key: bytes, material: bytes, outputs: int) -> list[bytes]:
    temp = _hmac(chaining_key, material)
    out: list[bytes] = []
    last = b""
    for i in range(1, outputs + 1):
        last = _hmac(temp, last + bytes([i]))
        out.append(last)
    return out


def _public(private: bytes) -> bytes:
    key = X25519PrivateKey.from_private_bytes(private).public_key()
    return key.public_bytes(Encoding.Raw, PublicFormat.Raw)


def _dh(private: bytes, public: bytes) -> bytes:
    return X25519PrivateKey.from_private_bytes(private).exchange(
        X25519PublicKey.from_public_bytes(public)
    )


class _Cipher:
    """``CipherState`` (Noise §5.1)."""

    def __init__(self, key: bytes) -> None:
        self.aead = ChaCha20Poly1305(key)
        self.nonce = 0

    def seal(self, ad: bytes, plaintext: bytes) -> bytes:
        nonce = bytes(4) + struct.pack("<Q", self.nonce)
        self.nonce += 1
        return self.aead.encrypt(nonce, plaintext, ad)


class _Symmetric:
    """``SymmetricState`` (Noise §5.2), the sender's side of each message."""

    def __init__(self, name: str, prologue: bytes) -> None:
        raw = name.encode()
        self.h = raw.ljust(32, b"\0") if len(raw) <= 32 else _hash(raw)
        self.ck = self.h
        self.cipher: _Cipher | None = None
        self.mix_hash(prologue)

    def mix_hash(self, data: bytes) -> None:
        self.h = _hash(self.h + data)

    def mix_key(self, material: bytes) -> None:
        self.ck, key = _hkdf(self.ck, material, 2)
        self.cipher = _Cipher(key)

    def mix_key_and_hash(self, material: bytes) -> None:
        self.ck, mixed, key = _hkdf(self.ck, material, 3)
        self.mix_hash(mixed)
        self.cipher = _Cipher(key)

    def encrypt_and_hash(self, plaintext: bytes) -> bytes:
        sealed = self.cipher.seal(self.h, plaintext) if self.cipher else plaintext
        self.mix_hash(sealed)
        return sealed

    def split(self) -> tuple[_Cipher, _Cipher]:
        first, second = _hkdf(self.ck, b"", 2)
        return _Cipher(first), _Cipher(second)


class Conversation:
    """The messages of one handshake, and then the two directions of the transport.

    One object plays both sides: it holds all the private keys, so it can make each message as
    its sender does.
    """

    def __init__(
        self,
        name: str,
        *,
        prologue: bytes,
        initiator: tuple[bytes, bytes],
        responder: tuple[bytes, bytes],
        psk: bytes | None = None,
    ) -> None:
        self.pattern = PATTERNS[name]
        self.has_psk = "psk" in name
        assert self.has_psk == (psk is not None)
        self.psk = psk
        # (static, ephemeral) private keys: index 0 is the initiator, 1 the responder.
        self.static = (initiator[0], responder[0])
        self.ephemeral = (initiator[1], responder[1])
        self.state = _Symmetric(name, prologue)
        self.state.mix_hash(_public(responder[0]))
        self.ciphers: tuple[_Cipher, _Cipher] | None = None
        self.sent = 0

    def handshake_message(self, payload: bytes) -> bytes:
        sender = self.sent % 2
        out = b""
        for token in self.pattern[self.sent]:
            if token == "e":
                public = _public(self.ephemeral[sender])
                out += public
                self.state.mix_hash(public)
                if self.has_psk:  # §9.2
                    self.state.mix_key(public)
            elif token == "s":
                out += self.state.encrypt_and_hash(_public(self.static[sender]))
            elif token == "psk":
                assert self.psk is not None
                self.state.mix_key_and_hash(self.psk)
            else:  # the first letter is the initiator's key, the second the responder's
                mine = self.ephemeral[0] if token[0] == "e" else self.static[0]
                theirs = self.ephemeral[1] if token[1] == "e" else self.static[1]
                self.state.mix_key(_dh(mine, _public(theirs)))
        out += self.state.encrypt_and_hash(payload)
        self.sent += 1
        if self.sent == len(self.pattern):
            self.ciphers = self.state.split()
        return out

    def transport_message(self, sender: int, plaintext: bytes) -> bytes:
        assert self.ciphers is not None
        return self.ciphers[sender].seal(b"", plaintext)


# The published vectors: https://github.com/haskell-cryptography/cacophony (vectors/cacophony.txt).
_PROLOGUE = b"John Galt"
_PSK = b"This is my Austrian perspective!"
_PAYLOADS = [b"Ludwig von Mises", b"Murray Rothbard", b"F. A. Hayek", b"Carl Menger"]
# (static, ephemeral) private keys of the test parties.
_INITIATOR = (
    bytes.fromhex("e61ef9919cde45dd5f82166404bd08e38bceb5dfdfded0a34c8df7ed542214d1"),
    bytes.fromhex("893e28b9dc6ca8d611ab664754b8ceb7bac5117349a4439a6b0569da977c464a"),
)
_RESPONDER = (
    bytes.fromhex("4a3acbfdb163dec651dfa3194dece676d437029c62a408b4c5ea9114246e4893"),
    bytes.fromhex("bbdb4cdbd309f1a1f2e1456967fe288cadd6f712d65dc7b7793d5e63da6b375b"),
)
_CACOPHONY_MESSAGES = {
    "Noise_XK_25519_ChaChaPoly_BLAKE2s": [
        "ca35def5ae56cec33dc2036731ab14896bc4c75dbb07a61f879f8e3afa4c7944"
        "e953bb4cd3450eecab157a8ce632f74fcac39a3fcd5be08267d5923ca353d4f0",
        "95ebc60d2b1fa672c1f46a8aa265ef51bfe38e7ccb39ec5be34069f144808843"
        "82521c3ea09af48bfa39627819b007e7c0e179dad4a9a7482841bae32ec8eb",
        "f032de86c8d3c2099478fefb9b2e6a1fef904d3b2470949858ae9f497ff068db"
        "b6ff7cb43fa51946bcd8a87863849aa7f0e663cd83961c752ce3be41384de8a8"
        "49e4d130d9a2d717a5c7e8",
        "cb54ca2168a55a150760c409e2157b9e57ceab823d897bff36eeab",
    ],
    "Noise_XKpsk3_25519_ChaChaPoly_BLAKE2s": [
        "ca35def5ae56cec33dc2036731ab14896bc4c75dbb07a61f879f8e3afa4c7944"
        "6f78efab3dd17dddf573d7f399c41a491e3d4a8c643e419bdf51d1933b652b3a",
        "95ebc60d2b1fa672c1f46a8aa265ef51bfe38e7ccb39ec5be34069f144808843"
        "63bbc83fb0e2a44b36feb19c5ce545adb9cc59b96cc6b987ec62c8bb0db6e6",
        "285922ecd27adc8258a798d4f85ad5fcc86e7862210ea3dfa3cb23659a19630c"
        "6c2ff6890a0485e793a3620d87a652e527a394ac202551878895c866e86c74ab"
        "489720317c7dea72d8e652",
        "fc97959e232b766114c282617cda61c902ed282468130ec94e0efa",
    ],
}


def check_against_the_published_vectors() -> None:
    for name, expected in _CACOPHONY_MESSAGES.items():
        talk = Conversation(
            name,
            prologue=_PROLOGUE,
            initiator=_INITIATOR,
            responder=_RESPONDER,
            psk=_PSK if "psk" in name else None,
        )
        got = [talk.handshake_message(p).hex() for p in _PAYLOADS[:3]]
        got.append(talk.transport_message(1, _PAYLOADS[3]).hex())  # the responder speaks next
        assert got == expected, f"{name}: this script does not make the published messages"


def _frame(message: bytes) -> bytes:
    return struct.pack(">H", len(message)) + message


def _key(label: str) -> bytes:
    return hashlib.sha256(f"zycode remote channel vector: {label}".encode()).digest()


def _case(mode: str, name: str, device_name: str | None) -> dict[str, Any]:
    preamble = b"ZYR\x01" + mode.encode()
    keys = {k: _key(k) for k in ("device", "device ephemeral", "daemon", "daemon ephemeral")}
    secret = _key("pairing secret") if mode == "P" else None
    talk = Conversation(
        name,
        prologue=preamble,
        initiator=(keys["device"], keys["device ephemeral"]),
        responder=(keys["daemon"], keys["daemon ephemeral"]),
        psk=secret,
    )
    to_daemon = preamble + _frame(talk.handshake_message(b""))
    to_device = _frame(talk.handshake_message(b""))
    to_daemon += _frame(talk.handshake_message((device_name or "").encode()))
    # Two writes each way, so that the second nonce of both directions is in the vector.
    device_says = ['{"hello":"daemon"}\n', "second\n"]
    daemon_says = ['{"hello":"device"}\n', "zweite Zeile: ü\n"]
    for text in device_says:
        to_daemon += _frame(talk.transport_message(0, text.encode()))
    for text in daemon_says:
        to_device += _frame(talk.transport_message(1, text.encode()))
    # The Rust writer sends no empty frame, but its reader must accept one.
    device_adds = "after an empty frame\n"
    empty_first = _frame(talk.transport_message(0, b""))
    empty_first += _frame(talk.transport_message(0, device_adds.encode()))
    return {
        "mode": mode,
        "device_private": keys["device"].hex(),
        "device_public": _public(keys["device"]).hex(),
        "device_ephemeral": keys["device ephemeral"].hex(),
        "daemon_private": keys["daemon"].hex(),
        "daemon_public": _public(keys["daemon"]).hex(),
        "daemon_ephemeral": keys["daemon ephemeral"].hex(),
        "secret": secret.hex() if secret else None,
        "device_name": device_name,
        "device_says": device_says,
        "daemon_says": daemon_says,
        "to_daemon": to_daemon.hex(),
        "to_device": to_device.hex(),
        "device_adds": device_adds,
        "to_daemon_with_an_empty_frame": empty_first.hex(),
    }


def render() -> str:
    check_against_the_published_vectors()
    document = {
        "comment": "Written by scripts/gen_remote_channel_vectors.py; do not edit by hand.",
        "cases": [
            _case("P", "Noise_XKpsk3_25519_ChaChaPoly_BLAKE2s", "Pixel 测试"),
            _case("C", "Noise_XK_25519_ChaChaPoly_BLAKE2s", None),
        ],
    }
    return json.dumps(document, indent=2, ensure_ascii=False) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare, and write nothing")
    args = parser.parse_args()
    text = render()
    if args.check:
        if not OUT.is_file() or OUT.read_text(encoding="utf-8") != text:
            print(f"{OUT} is not current: run this script without --check", file=sys.stderr)
            return 1
        return 0
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(text, encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
