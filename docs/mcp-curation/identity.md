# Identity on request: the shape

## Purpose & Contents

This file fixes the shape of a caller identity in the plugin mesh (DECISIONS § partition/interfaces, "Identity on request", and § mesh/visibility). mesh-sdk publishes it in wave A1, and builds it in A2 (lane T13). channel-chats, channel-buckets and channel-browsers code against it. It holds the token, what a token resolves to, the rules a callee applies, and how a node with no route back to the caller resolves a token. The wire encoding and the signing key are A2's to settle inside this shape.

## The token

A call carries no identity by default. A verb that needs one says so in its manifest, as `identity = true` on its `[tool.verb.<name>]` table (added in A2). The caller's SDK then sends the holder's token in the call envelope.

1. The gateway that admits an agent call mints the token. That gateway resolves the calling pid and checks the session mode, as it does today. No other gateway mints for that session.
2. A token is bound to one holder: the plugin the call was admitted to, named by its plugin key.
3. A token has a lifetime: `call` dies when the admitted call returns, and `session` dies when the session leaves reflection's list.
4. A token is an opaque string `awmid1.<node>.<nonce>`. `<node>` is the minting node. `<nonce>` is 32 random bytes, base64url.
5. A holder that hands work to another plugin asks its gateway for a child token for that plugin. The child carries the same identity with the new holder, appends the parent holder to `via`, and dies no later than its parent.

## What a token resolves to

| Field | Meaning |
|---|---|
| `node` | the minting node, where the session runs |
| `session` | the R9 session id, or null for a CLI call with no session |
| `name`, `kind` | the session's name and row kind, such as `bg`, when it has a row |
| `scope` | the session's own `<project>/<scope>`, or null |
| `trust` | `trusted`, `cooperative` or `untrusted` |
| `mode` | the session's restricted mode, or null |
| `surface` | `mcp`, `cli` or `http` |
| `holder` | the plugin the token is bound to |
| `via` | the earlier holders of a child token, oldest first |
| `expires` | the end of a `call` token, or of the current assertion of a `session` token |

It holds no pid. The token replaces pid forwarding (`_caller_pid`), the door's `_caller_session` and `_caller_session_id`, and the `as_` peer principals.

## The callee's rules

1. Refuse a token whose `holder` is not the plugin on the inbound connection, proved by that plugin's key. A token passed on by another plugin is refused.
2. Refuse an expired token, and a token whose `node` is not the node the inbound connection comes from.
3. Cache each resolved token until its `expires`. The cache is per callee and per token.
4. Read the identity only through the SDK. A plugin never parses a token.

## Resolution on the inbound connection

A singleton host such as alcor or deneb has no route back to every caller. So the caller carries the proof, and the callee resolves it from what arrives on the connection.

1. A local token resolves at the local gateway, in memory.
2. For a call to another node, the caller's gateway signs an assertion with its node key: `{token, node, holder, holder_key, audience, identity, iat, exp}`. `audience` is the callee plugin. The caller's SDK sends the assertion beside the token, on the same connection.
3. The callee's gateway checks the signature against the minting node's key from its edge list, then checks the callee rules. It makes no call back to the minting node.
4. An assertion lives a few minutes at most. A `session` token gets a fresh assertion on each call, and the minting gateway refuses one once the session has ended. So a cross-node identity dies within one assertion lifetime of its session.

**CAUTION** The node key that signs assertions must never leave its node, and the edge list must carry each node's public key. Those two must agree, or every cross-node identity is refused.
