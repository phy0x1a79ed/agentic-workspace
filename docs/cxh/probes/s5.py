import asyncio,subprocess; from drv import *
def short(x,n=700): return json.dumps(x)[:n]
async def main():
    c=C("s5-ask-approve-tui"); await c.open(); seen=[]
    def auto(m):
        seen.append(m); print("SERVER ASKS",m["method"],short(m["params"]))
        if m["method"]=="item/tool/requestUserInput": return {"answers":{q["id"]:{"answers":[q["options"][0]["label"] if q.get("options") else "yes"]} for q in m["params"]["questions"]}}
        return {"decision":"accept"}
    c.auto=auto; g=cfg("KEY-D"); g["model_reasoning_effort"]="medium"
    r=await c.call("thread/start",cwd=B+"/work",model="gpt-6-luna",approvalPolicy="never",sandbox="danger-full-access",config=g); t=r["thread"]["id"]; n=len(c.ev)
    print(await c.turn(t,"We need a greeting file in this folder. First call the request_user_input tool to ask me whether it is named x1.txt or y1.txt. After my answer, produce the complete final plan in a proposed_plan block.",collaborationMode={"mode":"plan","settings":{"model":"gpt-6-luna","reasoning_effort":"medium","developer_instructions":None}}))
    print("flags",[e["params"]["status"].get("activeFlags") for e in c.ev[n:] if e.get("method")=="thread/status/changed"]); print("plan item",[short(e["params"]["item"]) for e in c.ev[n:] if e.get("method")=="item/completed" and e["params"]["item"]["type"]=="plan"])
    r=await c.call("thread/start",cwd=B+"/work",model="gpt-6-luna",approvalPolicy="untrusted",sandbox="workspace-write",config=g); t2=r["thread"]["id"]; n=len(c.ev)
    print(await c.turn(t2,"Run in the shell: curl -sI https://example.com | head -1   If the sandbox blocks it, request escalated permissions for the command.")); print("flags",[e["params"]["status"].get("activeFlags") for e in c.ev[n:] if e.get("method")=="thread/status/changed"])
    # terminal attached to the same server and thread
    C_="/home/tony/.local/lib/codex/0.178.0/bin/codex"; s="cxhprobe"
    subprocess.run(["tmux","new-session","-d","-s",s,"-x","150","-y","45",f"CODEX_HOME={B}/home {C_} resume {t} --remote unix://{B}/app.sock"]); await asyncio.sleep(8)
    print("TUI\n",subprocess.run(["tmux","capture-pane","-pt",s],capture_output=True,text=True).stdout[-1800:])
    n=len(c.ev); print("turn while attached",await c.turn(t,"Reply with only: SHARED-OK")); await asyncio.sleep(1); print("seen in TUI:", "SHARED-OK" in subprocess.run(["tmux","capture-pane","-pt",s],capture_output=True,text=True).stdout)
    subprocess.run(["tmux","kill-session","-t",s]); print("limits",short((await c.call("account/rateLimits/read"))["rateLimits"]["primary"]))
asyncio.run(main())
