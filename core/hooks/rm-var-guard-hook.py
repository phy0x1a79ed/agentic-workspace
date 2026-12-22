"""Keep Claude Code's built-in removal check from stopping a bypassPermissions session for a person.

The check asks a person to approve an rm it cannot verify, even under bypassPermissions, and an
unattended session stalls or is denied on that prompt. On PreToolUse this hook denies the common
case first, an rm target that starts with an unguarded variable or command substitution, so the
agent retries with a literal path or ${NAME:?}. The check also flags shapes this parser does not
model, such as a guarded rm inside a loop, so on PermissionRequest it turns any prompt for a Bash
command that runs rm into a denial with instructions, instead of a prompt nobody answers.
"""
import json
import re
import shlex
import sys

REASON = (
    "Blocked before Claude Code's built-in removal check, which would stop this session for a "
    "human approval: an rm target that starts with {target} expands to / or a top-level path when "
    "the value is empty. Rewrite the command and run it again:\n"
    "- variable: guard it, e.g. rm -rf \"${{DIR:?}}/build\" instead of rm -rf \"$DIR/build\"; "
    "$1 becomes \"${{1:?}}\".\n"
    "- command output, e.g. rm -rf $(find ...): use find ... -delete or find ... -exec rm -rf {{}} +, "
    "or assign the value to a variable first and remove \"${{VAR:?}}\".\n"
    "- or use a literal absolute path.\n"
    "If the variable holds a derived path such as $HOME or $PWD, the guard does not help: write "
    "the literal path."
)

PROMPT_REASON = (
    "Denied instead of prompting: Claude Code's built-in removal check flagged an rm or rmdir in this "
    "command that it cannot verify, and this session runs unattended. It flags removals whose target "
    "comes from a variable or command output, including guarded ones inside a for/while loop, a "
    "function, a trap, a subshell or a bash -c / sh -c string. Rewrite and run again:\n"
    "- move the removal out of the loop, subshell or -c string into its own top-level command;\n"
    "- give it a literal absolute path, or a variable guarded as \"${NAME:?}\";\n"
    "- for many paths, use find <literal dir> ... -delete;\n"
    "- for a throwaway dir under /tmp, it is fine to leave it.\n"
    "If the removal truly needs a computed target, skip it and tell the user the exact command to run."
)
RM_WORD = re.compile(r"(?<![\w./-])(rm|rmdir)(?![\w.-])")

SHELLS = {"bash", "sh", "zsh", "dash"}
WRAPPERS = {"command", "env", "exec", "time", "nohup", "sudo", "xargs"}
SEPARATOR = set(";&|()")
GUARDED = re.compile(r"\$\{[A-Za-z_0-9]+:\?")
UNGUARDED = re.compile(r"\$(?:[A-Za-z_0-9@*!#?$-]|\{|\()|`")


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
    i = 0
    while i < len(words):
        w = words[i]
        if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*=.*", w) or w in WRAPPERS:
            i += 1
        elif w == "timeout" and i + 1 < len(words):
            i += 2
        else:
            break
    return words[i:]


def unguarded_target(words):
    """Return the first rm/rmdir operand that starts with an unguarded expansion, else None."""
    end_of_options = False
    for w in words[1:]:
        if not end_of_options and w == "--":
            end_of_options = True
        elif not end_of_options and w.startswith("-"):
            continue
        elif w == "$":  # an unquoted $( splits into "$" and "("
            return "$(...)"
        elif UNGUARDED.match(w) and not GUARDED.match(w):
            return w
    return None


def find_unguarded_rm(cmd, depth=0):
    if depth > 3:
        return None
    try:
        segs = list(segments(cmd))
    except ValueError:  # unbalanced quotes: leave the call to the built-in check
        return None
    for words in segs:
        words = strip_prefix(words)
        if not words:
            continue
        head = words[0].rsplit("/", 1)[-1]
        if head in ("rm", "rmdir"):
            target = unguarded_target(words)
            if target:
                return target
        if head in SHELLS and "-c" in words:
            payload = words[words.index("-c") + 1 : words.index("-c") + 2]
            for p in payload:
                target = find_unguarded_rm(p, depth + 1)
                if target:
                    return target
    return None


if __name__ == "__main__":
    event = json.load(sys.stdin)
    command = event.get("tool_input", {}).get("command", "")
    if event.get("hook_event_name") == "PermissionRequest":
        if event.get("permission_mode") == "bypassPermissions" and RM_WORD.search(command):
            json.dump({"hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": {"behavior": "deny", "message": PROMPT_REASON},
            }}, sys.stdout)
        sys.exit(0)
    target = find_unguarded_rm(command)
    if target:
        json.dump({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": REASON.format(target=target),
        }}, sys.stdout)
