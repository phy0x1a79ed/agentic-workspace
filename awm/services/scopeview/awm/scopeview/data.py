"""The scope's data view: dvc's pins, cache and transfers for one scope, asked of the dvc backend
on this node (tool-review/dvc-scope)."""
from __future__ import annotations

from awm.gatewayclient import call

#: Each data-view verb, its dvc timeout in seconds, and whether dvc names the scope by its path.
VERBS = {"status": (300, True), "resolve": (300, True), "pull": (600, True), "push": (600, True),
         "scope_status": (300, False), "mount": (900, False)}


def dvc_args(verb: str, args: dict) -> dict:
    """scopeview's project and scope, as the dvc verb takes them."""
    out = {k: v for k, v in args.items() if k not in ("project", "scope")}
    if VERBS[verb][1]:
        out["scope"] = f"projects/{args['project']}/{args['scope']}"
    else:
        out.update(project=args["project"], scope=args["scope"])
    return out


async def ask(verb: str, args: dict):
    return await call("dvc", verb, dvc_args(verb, args), timeout=VERBS[verb][0] + 30)
