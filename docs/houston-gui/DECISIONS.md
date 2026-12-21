# Houston GUI redesign: decisions

## Purpose & Contents

One section per closed topic, in the order they closed. Open topics are in `STACK.md`. The mock is `mock/index.html`.

## typing-space, 2026-12-21

**Question.** How does the message box on a phone stop wasting space?

**Tony's words.** "Claude gives full width and uses the input space most efficiently". "As soon as the message doesn't fit 1 line. I want the. Clear button to stay. Can we also cap with scroll?" On the mock: "Chat is excellent."

**Design.**
- At rest the box is one line: share, text, mic. With text it also shows clear and send.
- When the text does not fit one line, the box opens. The text takes the full width, and the buttons go in a row under it. It stays open until the box is empty.
- It grows to six lines and then scrolls.
- The box and its buttons have no outlines.

**Where it landed.** The mock. Not built.

## plus-share, 2026-12-21

**Question.** What does the plus do on a phone?

**Tony's words.** "The plus should function more like a share to a chat like discord and we chat". On the mock: "Chat is excellent."

**Design.**
- The plus swaps the keyboard for a panel of labelled buttons: Photos, Camera, Files, Paste image and Plan mode. The draft stays in view above it.
- While the panel is open, the plus is a keyboard button that swaps back.
- The panel shows no recent photos, because a website cannot list them.

**Where it landed.** The mock. Not built.
