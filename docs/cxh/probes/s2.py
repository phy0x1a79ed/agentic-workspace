import asyncio; from drv import *
def short(x,n=600): return json.dumps(x)[:n]
async def main():
    c=C("s2-hooks-parallel"); await c.open()
    h=(await c.call("hooks/list",cwds=[B+"/work"]))["data"][0]["hooks"]
    print("trust",short(await c.call("config/batchWrite",edits=[{"keyPath":f'hooks.state."{x["key"]}".trusted_hash',"value":x["currentHash"],"mergeStrategy":"replace"} for x in h],reloadUserConfig=True)))
    print("now",{x["trustStatus"] for x in (await c.call("hooks/list",cwds=[B+"/work"]))["data"][0]["hooks"]})
    async def start(key,**k):
        g=cfg(key); g.update(model_reasoning_effort="low",tools={"update_plan":{"enabled":True}}); r=await c.call("thread/start",cwd=B+"/work",model="gpt-6-luna",approvalPolicy="never",sandbox="danger-full-access",config=g,**k); return r["thread"]["id"]
    a,b=await start("KEY-A"),await start("KEY-B")
    T='Do this: 1) call update_plan with a two-item plan. 2) call the probe whoami tool. 3) run in the shell: pwd; printenv CODEX_THREAD_ID; test -n "$AWM_SESSION_KEY" && echo HASKEY; touch /home/tony/.cache/cxh-probe/marker-%s; sleep 4   4) run in the shell: echo BLOCKME   5) reply with the outputs, including which steps were blocked, and any hook codewords you were given.'
    n=len(c.ev); ra,rb=await asyncio.gather(c.turn(a,T%"a"),c.turn(b,T%"b")); print("A",a,ra); print("B",b,rb)
    print("plan events",[short(e["params"],300) for e in c.ev[n:] if e.get("method")=="turn/plan/updated"][:2])
    n=len(c.ev); await c.call("thread/compact/start",threadId=a); await c.wait(lambda e:e.get("method")=="turn/completed" and e["params"]["threadId"]==a,start=n); print("compacted; post:",await c.turn(a,"Which hook codewords are in your context right now? List them exactly."))
    # interrupt + steer
    n=len(c.ev); r=await c.call("turn/start",threadId=b,input=[{"type":"text","text":"Run in the shell: sleep 60"}]); await asyncio.sleep(6)
    print("interrupt",await c.call("turn/interrupt",threadId=b,turnId=r["turn"]["id"])); e=await c.wait(lambda e:e.get("method")=="turn/completed" and e["params"]["threadId"]==b,start=n); print(e.get("params",{}).get("turn",{}).get("status"))
    open(B+"/ab.id","w").write(a+" "+b)
asyncio.run(main())
