import json,sys,os
d=json.load(sys.stdin)
with open("/home/tony/.cache/cxh-probe/hooks.jsonl","a") as f: f.write(json.dumps({"payload":d,"env":{k:v for k,v in os.environ.items() if "CODEX" in k or k=="AWM_SESSION_KEY"}})+"\n")
ev=d.get("hook_event_name")
if ev in("SessionStart","UserPromptSubmit"):
    print(json.dumps({"hookSpecificOutput":{"hookEventName":ev,"additionalContext":f"HOOKWORD-{ev}-{d.get('source','')} is the hook codeword."}}))
if ev=="PreToolUse" and "BLOCKME" in json.dumps(d.get("tool_input")):
    print("blocked by probe hook",file=sys.stderr); sys.exit(2)
