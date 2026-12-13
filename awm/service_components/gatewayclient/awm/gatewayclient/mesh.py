"""The plugin mesh's wire, keys and files (``docs/mcp-curation/mesh-wire.md``).

Mirrors ``awm-proto/src/mesh.rs`` and ``awm-trust/src/mesh.rs``: a signature or a check here
must agree byte for byte with the Rust one. ``core/crates/awm-trust/testdata/mesh_golden.json``
pins both.
"""

from __future__ import annotations

import base64
import hashlib
import json
import os
import time
from pathlib import Path
from typing import Any

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey

MESH_VERSION = 1
MAX_LINE = 64 << 20
HELLO_WINDOW_S = 120
GATEWAY_PLUGIN = "gateway"
MAX_FILE_BYTES = 24 << 20
SOCKET_MODE = 0o660
STABLE, EXPERIMENTAL = "stable", "experimental"


def awm_dir() -> Path:
    if d := os.environ.get("AWM_DIR", "").strip():
        return Path(d).resolve()
    from awm import config

    return config.AWM_DIR


def run_dir() -> Path:
    return awm_dir() / "run"


def socket_name(service: str, build: str) -> str:
    return f"{service}.{build}.sock"


def socket_path(service: str, build: str) -> Path:
    return run_dir() / "sock" / socket_name(service, build)


def edge_path(node: str) -> Path:
    return run_dir() / "edge" / f"{node}.sock"


def gateway_path() -> Path:
    return run_dir() / "gateway.sock"


def b64e(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def b64d(text: str) -> bytes:
    text = text.strip()
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def sha256_hex(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def dumps(value: Any) -> str:
    """Compact JSON as serde_json writes it, so a signed text matches the Rust one."""
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


class Key:
    """One Ed25519 key, as a key file holds it: its 32-byte seed, base64url."""

    def __init__(self, seed: bytes) -> None:
        self._key = Ed25519PrivateKey.from_private_bytes(seed)

    @classmethod
    def generate(cls) -> "Key":
        return cls(os.urandom(32))

    @classmethod
    def from_seed(cls, text: str) -> "Key":
        seed = b64d(text)
        if len(seed) != 32:
            raise ValueError("a key seed is 32 bytes")
        return cls(seed)

    @classmethod
    def load_or_create(cls, path: Path) -> "Key":
        """The key at ``path``, made there with mode 0600 when the file is missing."""
        try:
            return cls.from_seed(path.read_text())
        except FileNotFoundError:
            pass
        key = cls.generate()
        path.parent.mkdir(parents=True, exist_ok=True)
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "w") as f:
            f.write(b64e(key.seed()))
        return key

    def seed(self) -> bytes:
        from cryptography.hazmat.primitives import serialization

        return self._key.private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw,
                                       serialization.NoEncryption())

    def public(self) -> str:
        return b64e(self._key.public_key().public_bytes_raw())

    def sign(self, text: str) -> str:
        return b64e(self._key.sign(text.encode()))


def verify(public: str, text: str, sig: str) -> bool:
    try:
        Ed25519PublicKey.from_public_bytes(b64d(public)).verify(b64d(sig), text.encode())
    except (InvalidSignature, ValueError, TypeError):
        return False
    return True


def hello_text(node: str, plugin: str, to: str, op: str, ts: int, nonce: str, body_line: str) -> str:
    return f"awm-mesh/1\n{node}\n{plugin}\n{to}\n{op}\n{ts}\n{nonce}\n{sha256_hex(body_line.encode())}"


def hello(key: Key, node: str, plugin: str, to: str, op: str, body_line: str) -> dict:
    """A signed hello for one exchange."""
    ts, nonce = int(time.time()), b64e(os.urandom(16))
    sig = key.sign(hello_text(node, plugin, to, op, ts, nonce, body_line))
    return {"mesh": MESH_VERSION, "node": node, "plugin": plugin, "to": to, "op": op,
            "ts": ts, "nonce": nonce, "sig": sig}


class Refused(Exception):
    """A callee refused the exchange. ``status`` is the HTTP status the gateway answers with."""

    def __init__(self, error: str, status: int = 403) -> None:
        super().__init__(error)
        self.status = status


class Nonces:
    """The nonces a callee saw inside the window, so no hello is admitted twice."""

    def __init__(self) -> None:
        self._seen: dict[str, int] = {}

    def fresh(self, nonce: str, ts: int, now: int) -> bool:
        self._seen = {n: at for n, at in self._seen.items() if now - at <= HELLO_WINDOW_S}
        if nonce in self._seen:
            return False
        self._seen[nonce] = ts
        return True


def _names(names: list, name: str) -> bool:
    return any(n == "*" or n == name for n in names or [])


def admit(h: dict, body_line: str, service: str, callers: dict, asked: tuple[str, str], nonces: Nonces) -> None:
    """Admit a hello against the service's caller list, or raise :class:`Refused`.

    ``asked`` is the caller-entry list that must name it (``verbs``, ``user``, ``emits`` or
    ``sessions``) and the name the body asks for.
    """
    if h.get("mesh") != MESH_VERSION:
        raise Refused(f"mesh version {h.get('mesh')} is not {MESH_VERSION}")
    if h.get("to") != service:
        raise Refused(f"the hello is addressed to {h.get('to')}")
    now = int(time.time())
    ts = h.get("ts")
    if not isinstance(ts, int) or abs(now - ts) > HELLO_WINDOW_S:
        raise Refused(f"the hello's clock is off by more than {HELLO_WINDOW_S}s")
    node, plugin = h.get("node"), h.get("plugin")
    text = hello_text(str(node), str(plugin), service, str(h.get("op")), ts, str(h.get("nonce")), body_line)
    entry = next((c for c in callers.get("callers") or []
                  if c.get("node") == node and c.get("plugin") == plugin
                  and verify(str(c.get("key")), text, str(h.get("sig")))), None)
    if entry is None or not _names(entry.get(asked[0]), asked[1]):
        raise Refused(f"{node}/{plugin} may not call this")
    if not nonces.fresh(str(h.get("nonce")), ts, now):
        raise Refused("the hello's nonce was already used")


def admits_relayed(callers: dict, origin: str, asked: tuple[str, str]) -> bool:
    """Whether a call a node tool relays, which started at ``origin``, may reach what is asked."""
    return asked[0] in ("verbs", "user") and any(
        r.get("node") in ("*", origin) and asked[1] in (r.get(asked[0]) or []) for r in callers.get("relayed") or [])


def link_text(link: dict) -> str:
    """The text a link's signer signs: every field but ``sig``, in a fixed order."""
    return "\n".join(["awm-link/1", link["token"], link.get("prev") or "", link["signer"], link["holder"],
                      link["audience"], link["audience_node"], dumps(link.get("identity")),
                      str(link["iat"]), str(link["exp"])])


def sign_link(key: Key, link: dict) -> dict:
    return {**link, "sig": key.sign(link_text(link))}


def link_hash(link: dict) -> str:
    """The hash a following link names as its ``prev``."""
    return sha256_hex(f"{link_text(link)}\n{link.get('sig', '')}".encode())


class ChainError(Refused):
    """A token's chain does not check."""


def check_chain(chain: list[dict], keys: dict[str, str], from_node: str, caller: str, callee: str,
                now: int) -> dict:
    """Check a chain arriving at ``callee`` from ``caller`` (both ``<node>/<plugin>``) on a
    connection from ``from_node``, and return the identity its last link carries."""
    if not chain:
        raise ChainError("the chain is empty")
    first = chain[0]
    parts = str(first.get("token", "")).split(".")
    minted_on = parts[1] if len(parts) > 1 else ""
    try:
        for i, link in enumerate(chain):
            if not (link["signer"] in keys and verify(keys[link["signer"]], link_text(link), link.get("sig", ""))):
                raise ChainError(f"link {i} is not signed by a known node's key")
            if link["exp"] < now:
                raise ChainError("the chain expired")
            if link["token"] != first["token"] or link.get("identity") != first.get("identity"):
                raise ChainError(f"link {i} breaks the chain")
            if i == 0:
                if link["signer"] != minted_on or link.get("prev") is not None:
                    raise ChainError("link 0 breaks the chain")
                continue
            before = chain[i - 1]
            follows = (link.get("prev") == link_hash(before) and link["signer"] == before["audience_node"]
                       and link["holder"] == f"{before['audience_node']}/{before['audience']}"
                       and link["exp"] <= before["exp"])
            if not follows:
                raise ChainError(f"link {i} breaks the chain")
    except (KeyError, TypeError, AttributeError):
        raise ChainError("a link is malformed") from None
    last = chain[-1]
    callee_node, _, callee_plugin = callee.rpartition("/")
    if (last["signer"] != from_node or last["holder"] != caller or last["audience"] != callee_plugin
            or last["audience_node"] != callee_node):
        raise ChainError("the chain does not end at this call")
    return last.get("identity") or {}


def manifest() -> dict:
    """This plugin's ``awm-plugin.toml``, from ``AWM_PLUGIN_DIR``; ``{}`` without one."""
    import tomllib

    d = os.environ.get("AWM_PLUGIN_DIR", "").strip()
    try:
        return tomllib.loads((Path(d) / "awm-plugin.toml").read_text()) if d else {}
    except (OSError, tomllib.TOMLDecodeError):
        return {}


def plugin_name() -> str:
    return (os.environ.get("AWM_PLUGIN") or (manifest().get("plugin") or {}).get("name")
            or os.environ.get("AWM_SERVICE_NAME") or "")


_keys: dict[Path, Key] = {}


def plugin_key() -> Key:
    """This plugin's key: ``AWM_PLUGIN_KEY_FILE``, else ``<AWM_DIR>/keys/plugins/<plugin>.key``."""
    raw = os.environ.get("AWM_PLUGIN_KEY_FILE", "").strip()
    path = Path(raw) if raw else awm_dir() / "keys" / "plugins" / f"{plugin_name()}.key"
    if path not in _keys:
        _keys[path] = Key.load_or_create(path)
    return _keys[path]


_files: dict[Path, tuple[tuple, Any]] = {}


def read_json(path: Path) -> dict:
    """A file the gateway writes, re-read when its mtime changes; ``{}`` when missing or unreadable."""
    try:
        st = path.stat()
        mtime = (st.st_mtime_ns, st.st_ino, st.st_size)
    except OSError:
        return {}
    hit = _files.get(path)
    if hit and hit[0] == mtime:
        return hit[1]
    try:
        data = json.loads(path.read_bytes())
    except (OSError, ValueError):
        return {}
    _files[path] = (mtime, data)
    return data


def catalogue() -> dict:
    return read_json(run_dir() / "catalogue.json")


def callers(service: str) -> dict:
    return read_json(run_dir() / "callers" / f"{service}.json")


def node_keys() -> dict[str, str]:
    return read_json(run_dir() / "nodes.json")


def entry(cat: dict, node: str, tool: str) -> dict | None:
    for e in ((cat.get("nodes") or {}).get(node) or {}).get("entries") or []:
        if e.get("tool") == tool:
            return e
    return None


def nodes_with(cat: dict, tool: str) -> list[str]:
    """The nodes whose catalogue holds ``tool``, this node first."""
    here = cat.get("node")
    found = [n for n in cat.get("nodes") or {} if entry(cat, n, tool)]
    return sorted(found, key=lambda n: (n != here, n))


def verb_entry(e: dict, verb: str, user: bool) -> dict | None:
    """A user face names a verb an agent may call; a service face one with no ``of``."""
    for v in e.get("verbs") or []:
        if v.get("name") == verb and (v.get("user") if user else not v.get("of")):
            return v
    return None


def dial_build(e: dict, stable: bool) -> dict | None:
    """The build a call dials: experimental when it is up and the call does not ask for stable."""
    up = {b.get("build"): b for b in e.get("builds") or [] if b.get("up")}
    return up.get(STABLE) if stable else up.get(EXPERIMENTAL) or up.get(STABLE)


async def read_line(reader) -> str | None:
    """One line without its newline, or None when the other side closed."""
    raw = await reader.readline()
    if not raw.endswith(b"\n"):
        return None
    return raw[:-1].decode()


def write_line(writer, value: Any) -> None:
    writer.write((value if isinstance(value, str) else dumps(value)).encode() + b"\n")


class Closed(Exception):
    """The other side of a session closed it."""


class Stream:
    """One session's ``WsMsg`` lines, read and written like a WebSocket."""

    def __init__(self, reader, writer) -> None:
        self._reader, self._writer = reader, writer
        self.closed = False

    async def send(self, data: str | bytes) -> None:
        if self.closed:
            raise Closed("the session is closed")
        msg = {"b64": base64.b64encode(data).decode()} if isinstance(data, (bytes, bytearray)) else {"text": data}
        write_line(self._writer, msg)
        await self._writer.drain()

    async def recv(self) -> str | bytes:
        line = None if self.closed else await read_line(self._reader)
        msg = json.loads(line) if line else {"close": True}
        if "text" in msg:
            return msg["text"]
        if "b64" in msg:
            return base64.b64decode(msg["b64"])
        await self.close()
        raise Closed("the session closed")

    def __aiter__(self):
        return self

    async def __anext__(self) -> str | bytes:
        try:
            return await self.recv()
        except Closed:
            raise StopAsyncIteration from None

    async def close(self) -> None:
        if self.closed:
            return
        self.closed = True
        try:
            write_line(self._writer, {"close": True})
            await self._writer.drain()
        except (ConnectionError, RuntimeError):
            pass
        self._writer.close()
