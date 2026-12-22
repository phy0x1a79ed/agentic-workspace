import asyncio,json,sys,time,os,itertools
import websockets
B="/home/tony/.cache/cxh-probe"
class C:
    def __init__(s,rec): s.rec=open(f"{B}/rec/{rec}.jsonl","w"); s.ids=itertools.count(1); s.fut={}; s.ev=[]; s.cv=asyncio.Condition(); s.auto=None
    def log(s,d,m): s.rec.write(json.dumps({"t":round(time.time(),3),"dir":d,"msg":m})+"\n"); s.rec.flush()
    async def open(s):
        s.ws=await websockets.unix_connect(f"{B}/app.sock",uri="ws://localhost/",max_size=None); s.task=asyncio.create_task(s.rd())
        r=await s.call("initialize",clientInfo={"name":"awm_cxh_probe","title":"awm cxh probe","version":"0"},capabilities={"experimentalApi":True}); await s.send({"method":"initialized"}); return r
    async def send(s,m): s.log(">",m); await s.ws.send(json.dumps(m))
    async def rd(s):
        async for x in s.ws:
            m=json.loads(x); s.log("<",m)
            if "id" in m and "method" not in m: s.fut.pop(m["id"]).set_result(m)
            else:
                if "id" in m and s.auto: await s.send({"id":m["id"],"result":s.auto(m)})
                async with s.cv: s.ev.append(m); s.cv.notify_all()
    async def call(s,method,**p):
        i=next(s.ids); f=s.fut[i]=asyncio.get_running_loop().create_future(); await s.send({"id":i,"method":method,"params":p}); m=await asyncio.wait_for(f,60)
        return m.get("result") if "error" not in m else {"ERROR":m["error"]}
    async def wait(s,pred,to=150,start=0):
        async def w():
            async with s.cv:
                while True:
                    for e in s.ev[start:]:
                        if pred(e): return e
                    await s.cv.wait()
        try: return await asyncio.wait_for(w(),to)
        except asyncio.TimeoutError: return {"TIMEOUT":True}
    def texts(s,tid,start=0): return [e["params"]["item"].get("text") for e in s.ev[start:] if e.get("method")=="item/completed" and e["params"]["threadId"]==tid and e["params"]["item"]["type"]=="agentMessage"]
    async def turn(s,tid,text,**k):
        n=len(s.ev); r=await s.call("turn/start",threadId=tid,input=[{"type":"text","text":text}],**k)
        if "ERROR" in r: return r
        e=await s.wait(lambda e:e.get("method")=="turn/completed" and e["params"]["threadId"]==tid,start=n); return s.texts(tid,n),e.get("params",{}).get("turn",{}).get("status",e)
def cfg(key): return {"mcp_servers":{"probe":{"command":"python3","args":[f"{B}/mcpstub.py"],"env":{"AWM_SESSION_KEY":key}}},"shell_environment_policy":{"inherit":"all","set":{"AWM_SESSION_KEY":key}}}
