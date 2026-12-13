# The machines contract, machines@1

## Purpose & Contents

This file defines `machines@1`: the verbs a machine backend serves, what each answers, and the guard. Read it to write a backend, or to change how `gateway` routes the machine verbs. The routing code is in `core/crates/awm-gateway/src/native.rs`. The decision is DECISIONS § tool-review/machines in `docs/mcp-curation/`.

## Backends

A backend is a plugin that knows a set of machines and can start or stop them. It names the contract on its tool, `implements = ["machines@1"]`. It serves no user verbs: agents reach its machines only through `gateway`. A backend calls nothing on `gateway` in return.

The gateway finds every backend through the contract lookup, on its own node and on each peer it links to. `gateway machines` merges their lists, and each row names its `backend` and the `node` that runs it. `gateway start`, `stop` and `destroy` go to the backend whose list holds the named machine. `gateway create` goes to the backend its `backend` argument names.

**CAUTION** A gateway on another node reaches a backend only at the levels the backend's verbs allow it. Mark the verbs `public`, or grant them to each node that calls.

## Verbs

| Verb | Arguments | Answer |
|---|---|---|
| `list` | none | `{"machines": [<machine>, ...]}` |
| `start` | `name`, `confirm?` | the machine row after the change |
| `stop` | `name`, `confirm?` | the machine row after the change |
| `create` | `name`, then the backend's own arguments | the new machine row. Optional |
| `destroy` | `name`, `confirm?` | the machine row, `state` `gone`. Optional |

A backend that offers `create` or `destroy` lists it in its verbs. A backend that lacks one leaves it out, and the call fails as an unknown verb.

A machine row holds:

- `name`: unique across every backend of the fleet.
- `state`: `up`, `down` or `unknown`.
- `guard`: `true` when a start or stop needs Tony's word.
- `can`: the verbs this machine takes, such as `["stop"]` for a laptop with no Wake-on-LAN.
- `note`: optional. One line for the agent, such as why a verb is missing.

The gateway adds `backend`, the backend's tool name, to each row of `gateway machines`.

## Rules

1. Answer `list` from the backend's own state or a cheap probe. **WARNING** `list` never wakes or starts a machine.
2. Refuse a verb a machine lacks with an error that says why, such as "lyra has no Wake-on-LAN".
3. Hold the guard in the backend. A guarded machine refuses every `start`, `stop` and `destroy` without `confirm: true`. The refusal tells the agent to ask Tony first. The gateway passes `confirm` through unchanged and holds no guard of its own.
4. Answer after the change has started. A backend need not wait for a machine to finish booting.
