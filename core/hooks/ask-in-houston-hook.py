"""PreToolUse hook for a harness's own question dialog: deny it and point at `basic ask`.

The dialog opens only in the session's terminal, so Houston neither shows it nor can answer it.
"""
import hooklib

if __name__ == "__main__":
    hooklib.deny(
        "Blocked: Tony cannot see or answer this dialog in Houston. Ask each question with "
        'basic(verb="ask", args={title: <the question>, text: <the detail, in markdown>, options: [<short answers>]}). '
        "His answer arrives in this session as a message and wakes you. Go on with work that does not depend on it, "
        "and end your turn when nothing is left. Do not answer for him. Where the `basic` tool is missing, "
        "ask in plain text in your reply and end your turn."
    )
