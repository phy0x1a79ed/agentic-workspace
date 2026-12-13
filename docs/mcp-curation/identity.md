# Identity on request: the shape

## Purpose & Contents

This file fixes the shape of a caller identity in the plugin mesh (DECISIONS § partition/interfaces, "Identity on request", and § mesh/visibility). mesh-sdk publishes it in wave A1, and builds it in A2 (lane T13). channel-chats, channel-buckets and channel-browsers code against it. It holds the token, what a token resolves to, the rules a callee applies, and how a node with no route back to the caller resolves a token through a chain of links signed by the nodes it passed through. The wire encoding and the signing key are A2's to settle inside this shape.

## The token

A call carries no identity by default. A verb that needs one says so in its manifest, as `identity = true` on its `[tool.verb.<name>]` table (added in A2). The caller's SDK then sends the holder's token in the call envelope.

1. The gateway that admits an agent call mints the token: the gateway of the node where the session runs. That gateway resolves the calling pid and checks the session mode, as it does today. No other gateway mints a token, and no other gateway can resolve one. Another gateway only extends a token's chain (item 5).
2. A token is bound to one holder: the plugin the call was admitted to, named by its plugin key.
3. A token has a lifetime: `call` dies when the admitted call returns, or two minutes after it was minted if the call is still running, and `session` dies when the session leaves reflection's list.
4. A token is an opaque string `awmid1.<node>.<nonce>`. `<node>` is the minting node. `<nonce>` is 32 random bytes, base64url.
5. A holder that hands work to another plugin asks its own gateway for a child for that plugin. The child carries the same identity with the new holder, appends the parent holder to `via`, and dies no later than its parent. On the minting node the gateway makes the child in memory. On any other node the gateway adds a signed link to the token's chain (§ Resolution on the inbound connection). The token string stays the minting node's.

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
| `expires` | the end of a `call` token, or of the newest link of a `session` token |

It holds no pid. The token replaces pid forwarding (`_caller_pid`), the door's `_caller_session` and `_caller_session_id`, and the `as_` peer principals.

## The callee's rules

1. Refuse a token whose `holder` is not the plugin on the inbound connection, proved by that plugin's key. A token passed on by another plugin is refused.
2. Refuse an expired token. Refuse a token that arrives from another node unless its chain checks (§ Resolution on the inbound connection).
3. Cache each resolved token until its `expires`. The cache is per callee and per token.
4. Read the identity only through the SDK. A plugin never parses a token.

## Resolution on the inbound connection

A singleton host such as alcor or deneb has no route back to every caller. So the caller carries the proof, and the callee resolves it from what arrives on the connection.

1. A local token resolves at the local gateway, in memory.
2. A token that leaves the minting node travels as a chain of signed links. Each link is `{token, prev, signer, holder, audience, audience_node, identity, iat, exp}`. `prev` is the hash of the link before it, or null. `audience` is the plugin the link hands the token to, and `audience_node` is the node that runs it. The caller's SDK sends the chain beside the token, on the same connection.
3. The minting gateway signs the first link, for a call from a holder on its node to a plugin on another node. Only it can sign a first link, because only it resolves the token.
4. A gateway on another node signs a later link when a plugin there that holds the token hands work on (§ The token item 5). It signs only if the previous link's `audience` is that plugin and its `audience_node` is this node. The new link names that plugin as `holder`, and its `exp` is no later than the previous link's.
5. The callee's gateway checks the chain with the node keys from its edge list and makes no call back. The first link is signed by the token's `<node>`. Each later link is signed by the previous link's `audience_node`, names the previous `audience` as its `holder`, carries the first link's `identity` unchanged, and expires no later than the previous link. The last link is signed by the node the inbound connection comes from, its `holder` is the plugin on that connection, and its `audience` is the callee. Then the gateway applies the callee's rules.
6. A link lives as long as the call it is linked for. A first link ends with its `call` token, at the verb's own timeout. A later link ends with the link before it. So a slow verb hands its token on at any point before its own timeout, and a cross-node identity dies with the call that carried it, however long its chain. A `session` token and its links live five minutes, so a session that hands work on after that is refused.

**CAUTION** The node key that signs links must never leave its node, and the edge list must carry each node's public key. Those two must agree, or every cross-node identity is refused. A callee needs the key of every node in a chain, not only the minting node's, so a chain through a node the callee has no edge to is refused.
