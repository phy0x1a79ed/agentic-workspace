# sockeye direct: Decisions

## path (2026-12-10)

**Question.** How does mizar send a job to a provider that cannot reach it back, such as altair's sockeye cluster provider?

**Tony.** "this is not the market's issue. the sockeye provider lives on altair and uses the infrastructure there to connect. mizar needs to be able to send stuff somehow, and it is the provider's job to make sure it ends up on sockeye, preferably without first having to do disk writes on altair"

**Design.** A cluster provider registers an ingress: the node it runs on and its ssh host (altair, `sockeye`), with no new config. A holder with a route to the ingress node can push to it, streaming through that node's ssh master with no disk write there: `rsync -e 'ssh altair ssh' <src> sockeye:<dest>`, reversed for results. The market only counts a route to the ingress node as inbound and passes the ingress with the transfer. Quote remote paths for the extra shell layer. The same change opens fir, nibi and trillium to mizar.

**Landed.** Not built yet.
