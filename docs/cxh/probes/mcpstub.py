"""Stdio MCP stub: one tool, whoami, that logs its env key, parent pid and the call's _meta."""
import json,os,sys
LOG=os.environ.get("PROBE_LOG","/home/tony/.cache/cxh-probe/mcp.jsonl")
def log(o):
    with open(LOG,"a") as f: f.write(json.dumps(o)+"\n")
def out(i,r): sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":i,"result":r})+"\n"); sys.stdout.flush()
log({"spawn":os.getpid(),"ppid":os.getppid(),"key":os.environ.get("AWM_SESSION_KEY"),"env":sorted(k for k in os.environ if "CODEX" in k or "AWM" in k)})
for line in sys.stdin:
    m=json.loads(line); k=m.get("method"); i=m.get("id")
    if k=="initialize": log({"init":m["params"]}); out(i,{"protocolVersion":m["params"]["protocolVersion"],"capabilities":{"tools":{"listChanged":True}},"serverInfo":{"name":"probe","version":"1"}})
    elif k=="tools/list": out(i,{"tools":[{"name":"whoami","description":"Returns the caller's session key.","inputSchema":{"type":"object","properties":{}}}]})
    elif k=="tools/call":
        log({"call":m["params"],"key":os.environ.get("AWM_SESSION_KEY"),"pid":os.getpid()})
        out(i,{"content":[{"type":"text","text":"key="+str(os.environ.get("AWM_SESSION_KEY"))}]})
    elif i is not None: out(i,{})
