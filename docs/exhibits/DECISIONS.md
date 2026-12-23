# Houston Exhibits decisions

## Purpose & Contents

Record each topic Tony closes, the question it answers, his words, the design and where it landed. Keep open questions in `docs/exhibits/STACK.md`.

## bug-fix — 2026-12-23

**Question.** How does Houston collect the information for a bug fix's symptom, diagnosis, plan and fix?

**Tony's words.** “there should be a protocol, and maybe a lot of that already exists now. And then the protocol should probably be sufficient to build the data structure.” On the record written when investigation ends: “this is basically plan mode... I guess that works. if no plan mode we get a debrief at the end. if nothing, then well, nothing is recorded except for the transcript”

**Design.** Houston builds the exhibit from records the existing protocol already writes. Three levels:

1. Plan mode ran: the plan file is the decision record at the end of investigation (symptom as issues, diagnosis, the chosen action), and the debrief journal records what was done. The plan is a node that opens the plan doc.
2. No plan mode: the debrief journal alone.
3. Neither: only the transcript exists.

The layout question (one document or objects on a canvas) moves to the **layout** topic. The mock shows the document form: the Exhibit row of the Houston mock, card Bug fix.

**Landed.** Design only. Mock in https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp, version 1798063637-b924.
