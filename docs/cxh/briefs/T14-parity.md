# T14. The parity script

You own `test/parity/` (new). It drives each harness through the same scenario and prints one table. Read the plan's sections *What parity means here*, *Acceptance criteria* and *T14*.

## The script

`test/parity/run.py --gateway <url> --harness cc|cx|ds --model <id> [--row <name>]... [--json <file>]`. Python 3 standard library only. It talks to the gateway as any client does, through `/invoke`.

- It asks for every action through the public tools (`reflection`, `scope`, `journal`, `operations`, `search`), never through a harness's own interface. Reading a harness's own files to check a result is fine.
- One row per *build* row of the plan's table, and one per *use the harness's own feature* row. A row answers `pass`, `fail` with what was seen, or `skip` with the reason. A skip never counts as a pass.
- A row proves the effect and not the answer. Examples: a compact is proven by the follow-up running after it, a rename by the next `list_other`, a block by a hook by the command not having run, an identity by `whoami` called from inside the session.
- `--pair <harness> <model>` runs acceptance criterion 2: a session on one harness starts a session on another, messages it, gets the reply and retires it.
- Two sessions mid-turn in one process: criterion 4, with the attempt to act as the other.
- Criterion 6: `loadout check` on each harness, compared.
- It keeps model use low: short prompts, one session for as many rows as possible.
- It removes every session and scope it made, also after a failure.

## The sandbox

`test/parity/sandbox.sh up|down` on altair: this worktree's gateway and the plugins that the rows need, built there, under `/tmp/scratch/cxh-parity/`, on its own port. Extend `core/plugins/dev/sandbox/run.sh` if that is simpler.

- **WARNING** Live sessions and a live gateway run on altair. The sandbox must not touch `~/.claude`, `~/.codex`, the live `.awm`, the live ports (gateway 7819, the DeepSeek fork 12311, its proxy 12312) or any live session. Give every plugin a scratch home. List in your report each path and port that the sandbox uses, and how you checked that nothing live changed.
- Leave `cch` out of the sandbox, because it needs Claude's own folder and sign-in. The Claude column runs against a live gateway. Run only its read-only rows now. The coordinator runs the others after the release.
- Codex: a scratch `CODEX_HOME` with a copy of altair's own `auth.json`, model `gpt-5.6-luna`. Delete the copy at `down`.
- DeepSeek: the fork build of the T7 worker in `altair:~/agentic_workspace/projects/deepseek-harness/cxh`, run from a copy, since its tree may still change. Use `DSH_OPENROUTER_PROVIDER=coreweave` for tests, because Tony's account blocks DeepSeek's own endpoint. Read the key where the live plugin reads it, and never print it.
- Rows on the local model wait for capella.

## Working with the others

The Codex plugin (`feat/cxh-codex`) and the fork (`feat/cxh` in deepseek-harness) are still getting fixes. Merge `feat/cxh-codex` into your branch now, and again when it changes. When a row fails because of a plugin, report it with the exact evidence and do not change the plugin.

## Done when

The script runs end to end in the sandbox for Codex and for DeepSeek, and the report holds both tables with each failure explained as the plugin's fault, the model's or the script's.
