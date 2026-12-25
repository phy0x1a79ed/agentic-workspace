# outsource wire flow and job kinds

## Purpose & Contents

This file is the contract between the outsource entries, providers and callers that the types in `core/crates/outsource-proto` cannot express alone: the order of messages, who answers what, and the `spec` and slots of each job kind. Design reasons are in `DECISIONS.md` here and in `docs/dex-poc/DECISIONS.md`.

## Message flow

Every message is an `Envelope` from `outsource-proto`. `to` names a provider id, an entry or a caller id. Each `ask` gets exactly one reply: `return`, `raise` or `doesNotUnderstand`. A `send` gets no reply. The market replies to an unknown promise with `raise UnknownPromise`.

The market is one, with an entry on every node. Each entry is a market of its own with its own promises and watchers, named by its node. Below, "the market" is the entry a promise was posted at. Each node runs one host process for its providers. Every entry that reaches the node attaches to it: its own entry in process, another node's entry through `outsource attach` over ssh, which joins stdio to `~/.outsource/provider.sock`. A local caller that speaks the wire itself, such as the Nextflow plugin, runs `outsource connect`, which joins stdio to the entry's socket. Both bridges exit when either side closes, so a remote restart drops the link at once.

1. An entry opens each link to a node's providers with a `vocab` send `{properties}`: its whole vocabulary. The first `vocab` on a link names the entry by its `from`. The host merges it, sends the merged vocabulary back, then sends one `register` ask per provider it hosts to that entry, with `routes`: the providers its rsync reaches. The entry returns `null`.
2. A caller sends an `offer` ask with `{set, caller?}`. The market returns `{"promise": <id>}` at once. It keeps `caller` with the promise for the record only.
3. A directed round (`to`) opens at once. Every other round waits in line, and the entry opens the next one only when the open one closes, so each bid sees the awards before it.
4. The market sends `offer` with `{set, promise, inbound}` to each eligible provider. `inbound` names the providers whose registered `routes` reach that provider. A provider is eligible when its link is up, its version range holds the offer envelope's `v`, its registered facts admit the set, it holds the set's `place` and no set of its `omit`, and no award there uses up a scarce consumable the set asks for. A round where every provider is only busy that way stays open and opens again when an award there ends.
5. Each provider answers with a `bid` ask. `values` carries the seconds of the legs `stage`, `exec` and `return`, `utilization` (the share of the allocated cores the job uses), `wait` (the seconds of `exec` before the job runs: for room, for the scheduler or for a result in flight) and `speed` (the speed per core that `exec` was priced at). `values: null` is a decline with a `reason`. The market returns `null`.
6. The round closes `window_ms` after the offers go out, or earlier when every eligible provider answered. A directed round waits up to 300 s for its one provider. A bid after its round closed is logged as late and dropped. With no bid that carries values, the promise fails with `NoBids`. The lowest cost wins (`score.rs` in the market).
7. The market sends `award` with `{promise, set}` to the winner. It sends `event` with phase `awarded` to every other bidder, so they release the capacity they priced in.
8. The winner copies the job's inputs and readies its image at once, even while the job waits for room. It sends a `started` ask once the inputs are staged and the job has its room: the job is handed over. An image that fails to pull or to start `bash` counts as handed over, so its error is the result. Then it sends a `settle` ask. `kept` settles the promise, with `error` when the job ran and failed. `broken` after `started` starts a fresh round that may ask it again. `broken` before `started` starts a fresh round without that provider. A fresh round with no bids fails the promise with `StagingFailed` when an award broke before `started`, else with `NoBids`.
9. A caller's `status` on an awarded or started promise makes the market ask the provider `status` with `{promise}`. The provider returns a `PromiseStatus` as it sees it, with `life` from its backend. The market applies a settled or failed answer as if a `settle` had arrived. It returns its own `PromiseStatus` with the provider's `life`. A provider whose link is down gives `life: "unavailable"`.
10. A caller's `cancel` before award fails the promise with `Cancelled` and awards nothing. After award, the market sends `cancel` to the provider and fails the promise with `Cancelled`. The provider kills the job and sends nothing more for it.
11. A caller's `dispose` with `{ids, holder?}` groups the ids by holder: `holder` when given, else the provider whose settle named the id. The market asks each holder `dispose` with `{ids}` and returns once all holders return. An id with no known holder counts as done.
12. A caller's `review` on a settled promise is sent on to the provider that settled it. The market also learns the bias of each reviewed axis the bid stated.
13. A caller's `watch` makes the market send `event` with the `PromiseStatus` to that link on every phase change of the named promises, or of all promises.
14. A provider that must move data between itself and a provider it has no route to asks the market `transfer` with `{from, to, src, dest, files?}`. The market asks the other end the same `transfer` and relays its reply. That end runs rsync over its own route to the asker: it pushes when it is `from` and pulls when it is `to`. `src` lands in the directory `dest` under its base name, or each path in `files`, relative to `src`, lands at that path under `dest`.
15. A provider sends every message about a promise to the entry that awarded it, and keeps that entry with the promise across restarts. A bid goes to the entry that sent the offer. A reply goes to the `from` of its ask.
16. A `vocab` merges by union: keys, values, consumable marks, and added presets join, a list closes an open key, and the description or preset with the newer `updated` wins. An entry sends its vocabulary to every link with a registered provider after a `property_add` or `preset_add`, or when a received `vocab` changes it. A host sends its vocabulary to every attached entry when a merge changes it. A host keeps its vocabulary in `~/.outsource/vocab.json`, `consumables.json` and `presets.json`. An entry keeps its own vocabulary in memory, and its leg bias and learned speeds in `~/.outsource/market.json`.
17. When a link drops, its providers become ineligible. Their awarded promises stay awarded. When a provider id registers again, the market asks it `status` for each open promise awarded to it and applies each answer. `raise UnknownPromise` starts a fresh round that may ask it again. It also gets `cancel` again for each promise that was cancelled while it held the award. An entry keeps each promise in `~/.outsource/promises/<id>.json` and the holders of settled and imported ids in `~/.outsource/holders.json`, so a restart of the entry is a drop of every link. A restarted entry holds every round, directed ones too, for 30 s while its providers register. It then opens the rounds of its open promises in the order they were posted. An entry forgets a promise 7 days after it ends.
18. A provider deletes a promise and its work dirs 7 days after the promise ends. A work dir that holds a typed output stays.
19. A provider on a shared host holds an award until the cores and memory it granted are free, then starts it, oldest first. A set that runs nothing, such as a move or a stored result, starts at once. The promise stays `awarded` while it is held. A provider on a cluster starts every award at once, because Slurm holds the jobs.
20. When a job leaves a shared host that holds no award, or the host registers, its provider sends `room` with `{provider, cpus, mem_mb}` to every attached entry. The entry sends that provider an `offer` for the awards still waiting at other providers, longest first, as many as fit the room together. It skips an award whose offer named `to`, and an award the provider could not bid on in a round.
21. An award moves only when the new bid has no `wait` and finishes sooner than the holder would. The entry asks the holder `release` with `{promise}`. The holder returns `true` and forgets the award, or returns `false` when the job already started. On `true` the entry sends `award` to the new provider. In every other case the entry sends it an `event`, so it releases the capacity it priced in. An older holder answers `doesNotUnderstand` and keeps its award.

## Identity

- A compute step's slot id is `slot_id(step.key(), slot)`. The requester can compute it before the award.
- A provider indexes each result under its expanded set: the step's `props`, the pair `op=<op>`, one pair `input=<id>` per input, and any dependency versions it used. A request hits when its own pairs (the same construction without the provider's extras) are a subset of a stored entry's pairs. A hit settles with the stored instance ids, not the request's slot ids.
- An imported instance's id is `instance_id(props)` of the property set its index YAML declares.
- A material that no outsource step produced is identified without reading its content, with `origin` naming the node that holds it:
  - a file by `{path, mtime_ns, origin}`;
  - a git repo by `{git: HEAD, origin}`, plus a hash of its uncommitted changes when it has any;
  - any other folder by `{path, mtime_ns: <hash of the sorted listing of name, size and mtime>, origin}`.
- **CAUTION** The probe runs as one shell call on the holder. A folder's hash walks the whole tree, so a very large plain folder makes every offer slower. Type it or make it a repo.

## Job kinds

A step's `op` picks the kind. The provider writes each kind as a `run.sh` in a fresh work dir and hands it to its backend.

| op | spec | slots | result |
|---|---|---|---|
| `task` | `{script, stage, outputs}` | `["out"]` | `out` is the work dir after the script exits 0. Its listing holds the relative paths that match `outputs` |
| `cargo` | `{git, rev, bin, target?, features?}` | `["bin"]` | `bin` is the built binary file |
| `place` | `{path, src?}` | none | each input id is copied into `path` at the provider `to`, under the base name of its source. With `files: true`, only the listed relative paths are copied, keeping those paths |
| `prep` | `{}` | none | each input id the provider lacks is fetched into its holdings. The container among them is pulled or converted into the env cache |

- `task.env` is `{container, bytes?}` for an address, or `{image, archive?}` for a container file, where `image` is its name in `stage`. `stage` beside them names a `.env` input. The market writes `image` and `archive` when it takes the offer: a material is a container when its name, or its path at a holder, ends in `.sif` or `.oci`. That changes the step's slot ids, so it renames them in the later steps' inputs. It refuses a second container.
- The provider runs `script` inside the container with apptainer. A provider without apptainer declines.
- The provider keeps one image per address, whoever asks for it, and one per archive id. It converts an archive the way it pulls an address. A `.sif` runs as it is. A container file always goes to the provider's holdings, so later jobs find it there. It is deleted 14 days after its last job. One that a `prep` staged stays until it is disposed of, because holder records name it.
- The pull runs on the provider's host (a cluster's login node) as soon as the job is awarded, one pull per image at a time under a lock. Compute nodes may have no route to a registry. The pull keeps apptainer's layer cache off, because it holds a second copy of every image. An image is kept only after `bash` starts in it, and is deleted 14 days after its last job.
- `bytes` is the image's size, which the caller's node reads from the registry. A bid divides it by the provider's past pull speed, and a held image adds nothing.
- `APPTAINER_TMPDIR` sits beside the images, because a compute node may not write `/tmp` or `$HOME`. A provider's `apptainer_tmp` moves the pull's to a local disk.
  - **CAUTION** On sockeye, a pull with its temp on Lustre `/scratch` can write a truncated image that exits 0. Keep `apptainer_tmp` on the login node's local disk there.
- A provider's `apptainer_flags` adds options to `apptainer exec` for a job that counts a consumable, such as `gpu = "--nv"`.
- `task.script` is the shell body to run. `task.stage` maps a name in the work dir to `{id, path?, src?}`. `path` selects a file inside a directory instance. `task.outputs` is a list of globs.
- `src` (per stage item, or `place.src` keyed by id) is the absolute path at the input's place. Give it only when the input's `start` fact names no `path`.
- A settled `at` fact names the holder's path in `o.path`. Copy settled facts into a later set's `start`, and the next provider fetches without `src`.
- A provider runs `place` as one shell script on the host that holds its instances, never through its backend. A cluster provider therefore moves data from the login node over one ssh call and queues nothing for it.
- A provider copies an input into `held/` once. A job that needs an input in flight waits for that copy, and one waiting job takes the copy over when the copying job ends without it. An input the provider pulls over its own route goes straight into each job's work dir, so each job makes its own copy.
- A host process opens at most 4 ssh sessions per destination, and at most 2 long scripts there: copies and image pulls. The other sessions stay free for the scheduler's short calls.
- A cluster job ends when the kernel kills any of its processes for memory. Its `error` starts with Slurm's reason, such as `OUT_OF_MEMORY` or `TIMEOUT`, and the `mem_mb` asked for. A shared host counts `mem_mb` when it decides whether a job fits, and does not enforce it.
- A provider declines a set with a compute step whose `resources` exceed its `cpus` or `mem_mb`. A compute step with no `est` takes `default_secs` at its declared `cpus` and less on a provider with more, by Amdahl's law with a serial share of `1/cpus`.
- A provider without cargo declines `cargo`. A placement-only provider declines every set that holds a non-placement step.
- A placement step's inputs are slot ids of earlier steps in the same set, or ids the provider holds. A provider resolves a slot id that a cache hit replaced to the stored id.
- A step whose input the provider does not hold is fetched from the nearest place in the set's `start` facts. The fetch time goes into the bid. A holder the provider has no route to, but that is `inbound`, prices and moves like a pull: at run time the provider asks a `transfer` into `held/<id>/` and holds the result before the step runs.
- A `place` whose `to` the provider has no route to, but that is `inbound`, asks a `transfer`, so `to` pulls.
