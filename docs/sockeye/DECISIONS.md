# sockeye direct: Decisions

## path (2026-12-10)

**Question.** How does mizar send a job to a provider that cannot reach it back, such as altair's sockeye cluster provider?

**Tony.** "this is not the market's issue. the sockeye provider lives on altair and uses the infrastructure there to connect. mizar needs to be able to send stuff somehow, and it is the provider's job to make sure it ends up on sockeye, preferably without first having to do disk writes on altair"

**Design.** A cluster provider registers an ingress: the node it runs on and its ssh host (altair, `sockeye`), with no new config. A holder with a route to the ingress node can push to it, streaming through that node's ssh master with no disk write there: `rsync -e 'ssh altair ssh' <src> sockeye:<dest>`, reversed for results. The market only counts a route to the ingress node as inbound and passes the ingress with the transfer. Quote remote paths for the extra shell layer. The same change opens fir, nibi and trillium to mizar.

**Landed.** Not built yet.

## gate (2026-12-10)

**Question.** How does the market keep jobs off sockeye and the other shared research machines unless the job may use them?

**Tony.** "offers have criteria, we just add an axis there that can disqualify fir, sockeye, nibi, etc. kind of like GPU or other resource requirements"; "academic resource use clearance with my machines at 0 and just integer values going up"; "let's combine 2 and 3. hard to separate."; "lets remove shogun from the list of providers".

**Design.** An offer carries `resources.clearance`, an integer, default 0. A provider's config carries `clearance = N`, default 0. A provider declines an offer whose clearance is below its own ("needs clearance N"). A directed `to` does not bypass it. Levels:

| level | providers | description |
|---|---|---|
| 0 | mizar, capella, lyra, alcor, deneb | Any job, research or not, on Tony's own machines. |
| 1 | altair, sockeye | Research, including chasing ideas, on general research accelerators (lab and UBC). |
| 2 | fir, nibi, trillium | The lab's academic research on DRAC HPCs, allocated or opportunistic. |

The descriptions go in the offer verb's schema and the outsource skill. shogun stops hosting a provider.

**Landed.** Not built yet.
