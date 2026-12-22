import asyncio,sys; from ddrv import *
from collections import Counter
def short(x,n=600): return json.dumps(x)[:n]
ans=[]
async def main():
    d=D("d2-approve-compact-plan"); await d.open(); await asyncio.sleep(1); s,s2=open(B+"/dsh.ids").read().split()
    P=lambda x,t,m="queue": d.rpc("session.prompt",{"sessionId":x,"mode":m,"content":[{"type":"text","text":t}]})
    X=lambda x,l: d.rpc("commands/execute",{"args":{"agentId":x,"line":l,"images":[]}})
    async def idle(x,to=90):
        t=time.time()
        while time.time()-t<to:
            it={i["sessionId"]:i for i in (await d.rpc("session.list",{}))["items"]}
            if not it[x]["running"]: return it[x]
            await asyncio.sleep(1)
        return {"TIMEOUT":1}
    for e in [e for e in d.ev if e.get("method") in("approval/requested","question/requested")]:
        print("PENDING",short(e,700)); b={"type":"client-response","rpcId":e["rpcId"],"result":{"ok":True,"value":{"outcome":"approve"}}}; d.log(">",b)
        for path in ("respond",): print("answer",path,short(await asyncio.to_thread(d._post,path,b),300))
    r=await idle(s,40); print("after answer idle:", "TIMEOUT" not in r); 
    if "TIMEOUT" in r: print("cancel",await d.rpc("session.cancel",{"sessionId":s}),await d.rpc("session.cancel",{"sessionId":s2})); await idle(s)
    print("permission",short(await X(s,"/permission danger-full-access")),short(await X(s,"/nosuch")))
    await P(s,"Run in bash: touch /home/tony/.cache/cxh-probe/dsh-outside && echo DONE. Reply with the output only."); await asyncio.sleep(3); print("full access idle", "TIMEOUT" not in await idle(s)); 
    n=len(d.ev); print("compact",short(await X(s,"/compact"))); await asyncio.sleep(2); print("idle",short((await idle(s)).get("updatedAt"))); print("compact events",Counter(((e.get("payload") or {}).get("event") or {}).get("type") or e.get("method") for e in d.ev[n:]).most_common(20))
    for e in d.ev[n:]:
        ty=((e.get("payload") or {}).get("event") or {}).get("type") or ""
        if "compact" in ty or ty=="command/done": print(short(e["payload"]["event"],500))
    n=len(d.ev); print("plan on",short(await X(s,"/plan on"))); await P(s,"Make a one-line plan to create z.txt and present it through exit_plan_mode."); e=await d.until(lambda e:e.get("method")=="question/requested",60,n); print("plan question",short(e,900)); row=[i for i in (await d.rpc("session.list",{}))["items"] if i["sessionId"]==s][0]; print("row keys",list(row),list(row["projections"]["values"])); print("pending shown", {k:row["projections"]["values"].get(k) for k in row["projections"]["values"] if k in("plan","todo","todos","approvals","jobs","model","modelSelection")})
    print("cancel",await d.rpc("session.cancel",{"sessionId":s})); await idle(s)
    print("archive",short(await d.rpc("workspace.archiveSession",{"sessionId":s2}))); print("still listed",s2 in [i["sessionId"] for i in (await d.rpc("session.list",{}))["items"]]); print("prompt archived",short(await P(s2,"hi")))
    ml=await d.rpc("session.models",{"sessionId":s}); print("selected",short(ml.get("selected") or ml.get("current") or list(ml),300))
asyncio.run(main())
