import asyncio,subprocess; from drv import *
def short(x,n=500): return json.dumps(x)[:n]
async def main():
    c=C("s3-plan-ask-life"); await c.open()
    def auto(m):
        print("SERVER ASKS",m["method"],short(m["params"],420))
        if m["method"]=="item/tool/requestUserInput": return {"answers":{q["id"]:{"answers":[q["options"][0]["label"] if q.get("options") else "yes"]} for q in m["params"]["questions"]}}
        return {"decision":"accept"}
    c.auto=auto
    g=cfg("KEY-C"); g["model_reasoning_effort"]="low"
    r=await c.call("thread/start",cwd=B+"/work",model="gpt-6-luna",approvalPolicy="never",sandbox="danger-full-access",config=g); t=r["thread"]["id"]
    pm={"mode":"plan","settings":{"model":"gpt-6-luna","reasoning_effort":"low","developer_instructions":None}}
    n=len(c.ev); print("plan turn",await c.turn(t,"Ask me one multiple-choice question with your question tool: should the file be called x.txt or y.txt. Then propose a two-line final plan to create that file.",collaborationMode=pm))
    print("item types",[(e["params"]["item"]["type"]) for e in c.ev[n:] if e.get("method")=="item/completed"]); print("statuses",[short(e["params"]["status"]) for e in c.ev[n:] if e.get("method")=="thread/status/changed"])
    print("plan item",[short(e["params"]["item"]) for e in c.ev[n:] if e.get("method")=="item/completed" and e["params"]["item"]["type"]=="plan"])
    dm={"mode":"default","settings":{"model":"gpt-6-luna","reasoning_effort":"low","developer_instructions":None}}
    print("leave plan",await c.turn(t,"Plan approved. Implement it.",collaborationMode=dm))
    n=len(c.ev); print("subagent",await c.turn(t,"Spawn one subagent whose only task is to reply with the word FINCH, wait for it, and tell me its reply.")); print([short(e["params"]["item"],260) for e in c.ev[n:] if e.get("method")=="item/completed" and "gent" in e["params"]["item"]["type"] and e["params"]["item"]["type"]!="agentMessage"])
    r2=await c.call("thread/start",cwd=B+"/work",model="gpt-6-luna",approvalPolicy="untrusted",sandbox="read-only",config=g); t2=r2["thread"]["id"]; n=len(c.ev)
    print("approval turn",await c.turn(t2,"Run in the shell: touch approved.txt")); print("statuses",[short(e["params"]["status"]) for e in c.ev[n:] if e.get("method")=="thread/status/changed"])
    print("archive",await c.call("thread/archive",threadId=t2)); await asyncio.sleep(1); print("loaded",(await c.call("thread/loaded/list"))["data"])
    print("archived list",[x["id"] for x in (await c.call("thread/list",archived=True))["data"]]); print("resume archived",short(await c.call("thread/resume",threadId=t2,excludeTurns=True),250)); print("unarchive",short(await c.call("thread/unarchive",threadId=t2),120)); print("delete",await c.call("thread/delete",threadId=t2))
    print("unsub",await c.call("thread/unsubscribe",threadId=t)); e=await c.wait(lambda e:e.get("method")=="thread/closed" and e["params"]["threadId"]==t,to=90); print("closed after unsub",short(e)); print("mcp procs",subprocess.run("ps -eo pid,args | grep [m]cpstub",shell=True,capture_output=True,text=True).stdout)
    open(B+"/t3.id","w").write(t)
asyncio.run(main())
