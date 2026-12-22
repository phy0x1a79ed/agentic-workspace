import asyncio; from ddrv import *
from collections import Counter
def short(x,n=600): return json.dumps(x)[:n]
async def main():
    d=D("d1-main"); await d.open(); print("providers",short(await d.rpc("llm.providers",{}),300)); print("models",short(await d.rpc("llm.models",{"provider":"openrouter"}),500)); print("presets",short(await d.rpc("agentPreset.list",{}),300))
    s=(await d.rpc("session.create",{"cwd":B+"/work"})); print("create",s); s=s["sessionId"]; s2=(await d.rpc("session.create",{"cwd":B+"/work2"}))["sessionId"]
    for x in(s,s2): print("model",short(await d.rpc("session.selectModel",{"sessionId":x,"provider":"openrouter","model":"deepseek/deepseek-v4.1-flash-1214"}),200))
    print("rename",await d.rpc("session.rename",{"sessionId":s,"title":"probe/dsh"}))
    P=lambda x,t,m="queue": d.rpc("session.prompt",{"sessionId":x,"mode":m,"content":[{"type":"text","text":t}]})
    T="Do this in order: write a two-item todo list with your todo tool; call the probe whoami tool; run in bash: pwd; printenv | grep -o '^DSH_[A-Z_]*'; touch /home/tony/.cache/cxh-probe/dsh-outside; sleep 5. Then report the results and list any codeword in your folder instructions."
    print(await P(s,T),await P(s2,T)); await asyncio.sleep(4); print("queued",await P(s,"Reply with only QUEUED-OK."))
    print("list busy",short((await d.rpc("session.list",{}))["items"][0],900))
    for i in range(100):
        await asyncio.sleep(1.5); it=(await d.rpc("session.list",{}))["items"]
        if not any(x.get("running") or (x.get("status") not in(None,"idle")) for x in it) and i>3: break
    print("list idle",short(it[0],900)); print("mux",Counter((e.get("method"),(e.get("payload") or {}).get("type"),((e.get("payload") or {}).get("event") or {}).get("type")) for e in d.ev).most_common(60))
    h=await d.rpc("session.history",{"sessionId":s,"maxMessages":200}); rows=h["events"]; print("history keys",list(h),Counter((r.get("event") or r).get("type") for r in rows)); print("last rows",[short(r,400) for r in rows[-4:]])
    n=len(d.ev)
    print("compact via prompt",short(await P(s,"/compact"))); print("compact rpc",short(await d.rpc("commands/execute",{"args":{"agentId":s,"line":"/compact","images":[]}}))); await asyncio.sleep(25); print("events after compact",Counter(((e.get("payload") or {}).get("event") or {}).get("type") or e.get("method") for e in d.ev[n:]))
    open(B+"/dsh.ids","w").write(s+" "+s2)
asyncio.run(main())
