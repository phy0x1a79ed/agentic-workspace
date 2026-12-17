import asyncio,json,time,uuid,urllib.request,websockets
B="/home/tony/.cache/cxh-probe"
class D:
    def __init__(s,rec): s.rec=open(f"{B}/rec/{rec}.jsonl","w"); s.ev=[]; s.auto=None
    def log(s,d,m): s.rec.write(json.dumps({"t":round(time.time(),3),"dir":d,"msg":m})+"\n"); s.rec.flush()
    def _post(s,method,body):
        r=urllib.request.Request(f"http://127.0.0.1:12399/api/{method}",json.dumps(body).encode(),{"Content-Type":"application/json"})
        try: return json.loads(urllib.request.urlopen(r,timeout=60).read())
        except urllib.error.HTTPError as e: return {"http":e.code,"body":e.read().decode()[:500]}
    async def rpc(s,method,payload):
        b={"type":"client-request","rpcId":uuid.uuid4().hex,"method":method,"payload":payload}; s.log(">",b); r=await asyncio.to_thread(s._post,method,b); s.log("<",r)
        x=r.get("result",r); return x.get("value") if x.get("ok") else {"ERROR":x}
    async def open(s): s.ws=await websockets.connect("ws://127.0.0.1:12399/api/events.mux",max_size=None); s.task=asyncio.create_task(s.rd())
    async def rd(s):
        async for x in s.ws: m=json.loads(x); s.log("~",m); s.ev.append(m)
    async def until(s,pred,to=120,start=0):
        t=time.time()
        while time.time()-t<to:
            for e in s.ev[start:]:
                if pred(e): return e
            await asyncio.sleep(.2)
        return {"TIMEOUT":1}
