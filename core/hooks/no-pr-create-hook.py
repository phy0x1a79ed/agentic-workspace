"""PreToolUse hook: deny agent-created pull requests and point at the deploy protocol.

Matches `gh pr create` (or a POST to the `pulls` API) only in command position. Quoted
strings and heredoc bodies are text, so a grep pattern, an echo or a commit message that
names the command passes. A `bash -c`, `ssh` or `eval` payload, and a heredoc
fed to a shell, is code, so it is checked too.
"""
import re
import shlex

import hooklib

REASON = (
    "Blocked: Tony does not take PRs from agents. Land the change through the project's deploy "
    "protocol yourself, up to the deploy (global CLAUDE.md, 'Land and deploy your own work'; "
    "precedence 39821f68dda38c17). For awm: FEDERATION.md, section Deploy. If Tony asked for a PR "
    "in this task, ask him to run `! gh pr create ...` himself."
)

HEREDOC = re.compile(r"(?<!<)<<(-?)\s*(['\"]?)([A-Za-z_][A-Za-z0-9_]*)\2")
SHELLS = {"bash", "sh", "zsh", "dash"}
WRAPPERS = {"command", "env", "exec", "time", "nohup", "sudo", "xargs"}
SEPARATOR = set(";&|()")
API_WRITE = {"-f", "-F", "--field", "--raw-field", "--input"}


def split_heredocs(cmd):
    """Return the command with heredoc bodies removed, and the bodies fed to a shell."""
    kept, shell_bodies, pending, body = [], [], [], []
    for line in cmd.split("\n"):
        if pending:
            strip_tabs, delim, to_shell = pending[0]
            if (line.lstrip("\t") if strip_tabs else line).strip() == delim:
                if to_shell:
                    shell_bodies.append("\n".join(body))
                pending.pop(0)
                body = []
            else:
                body.append(line)
            continue
        kept.append(line)
        for m in HEREDOC.finditer(line):
            words = re.findall(r"[\w./-]+", line[: m.start()])
            to_shell = bool(words) and (words[-1].rsplit("/", 1)[-1] in SHELLS or "ssh" in words)
            pending.append((m.group(1) == "-", m.group(3), to_shell))
    if pending and pending[0][2]:
        shell_bodies.append("\n".join(body))
    return "\n".join(kept), shell_bodies


def segments(cmd):
    """Yield the word list of each simple command, split on ; & | ( ) and newlines."""
    lexer = shlex.shlex(cmd.replace("\\\n", " ").replace("\n", " ; "), posix=True, punctuation_chars=True)
    lexer.whitespace_split = True
    lexer.commenters = ""
    words = []
    for token in lexer:
        if token and set(token) <= SEPARATOR:
            if words:
                yield words
            words = []
        else:
            words.append(token)
    if words:
        yield words


def strip_prefix(words):
    """Drop leading VAR=value assignments and wrapper commands such as env or timeout."""
    i = 0
    while i < len(words):
        w = words[i]
        if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*=.*", w) or w in WRAPPERS or w == "$":
            i += 1
        elif w == "timeout" and i + 1 < len(words):
            i += 2
        else:
            break
    return words[i:]


def creates_pr(cmd, depth=0):
    if depth > 3:
        return False
    cmd, shell_bodies = split_heredocs(cmd)
    if any(creates_pr(body, depth + 1) for body in shell_bodies):
        return True
    try:
        segs = list(segments(cmd))
    except ValueError:  # unbalanced quotes: fall back to a command-position regex on the raw text
        return bool(re.search(r"(^|[;&|(\n])\s*gh\s+pr\s+create\b", cmd))
    for words in segs:
        words = strip_prefix(words)
        if not words:
            continue
        head = words[0].rsplit("/", 1)[-1]
        if head == "gh" and words[1:3] == ["pr", "create"]:
            return True
        if head == "gh" and words[1:2] == ["api"]:
            hits_pulls = any(re.search(r"(^|/)pulls/?$", w) for w in words[2:])
            posts = "POST" in (w.upper() for w in words) or API_WRITE & set(words)
            if hits_pulls and posts:
                return True
        payload = []
        if head in SHELLS and "-c" in words:
            payload = words[words.index("-c") + 1 : words.index("-c") + 2]
        elif head in ("ssh", "eval"):  # the remote command starts after options and host, at an unknown word
            payload = words[1:] + [" ".join(words[k:]) for k in range(1, len(words))]
        if any(creates_pr(p, depth + 1) for p in payload):
            return True
    return False


if __name__ == "__main__":
    if creates_pr(hooklib.shell_command(hooklib.read_event())):
        hooklib.deny(REASON)
