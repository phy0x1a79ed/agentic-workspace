// CodeMirror, loaded when a file opens. The colours are the page's own, so both of its themes follow.
import { EditorState, Compartment, type Extension } from '@codemirror/state';
import { EditorView, keymap, lineNumbers, drawSelection, highlightActiveLine } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { HighlightStyle, StreamLanguage, bracketMatching, indentOnInput, syntaxHighlighting } from '@codemirror/language';
import { searchKeymap } from '@codemirror/search';
import { unifiedMergeView } from '@codemirror/merge';
import { tags as t } from '@lezer/highlight';

const theme = EditorView.theme({
  '&': { height: '100%', color: 'var(--tx)', backgroundColor: 'var(--bg)', fontSize: '12.5px' },
  '&.cm-focused': { outline: 'none' },
  '.cm-scroller': { fontFamily: 'var(--mono)', lineHeight: '1.5', overflow: 'auto' },
  '.cm-gutters': { backgroundColor: 'var(--bg)', color: 'var(--tx3)', border: 'none' },
  '.cm-activeLine': { backgroundColor: 'var(--s1)' },
  '.cm-activeLineGutter': { backgroundColor: 'var(--s1)' },
  '.cm-cursor': { borderLeftColor: 'var(--tx)' },
  '.cm-selectionBackground, &.cm-focused .cm-selectionBackground': { backgroundColor: 'var(--s3)' },
  '.cm-matchingBracket': { backgroundColor: 'var(--s3)', outline: '1px solid var(--bd2)' },
  '.cm-changedLine, .cm-insertedLine': { backgroundColor: 'var(--add)' },
  '.cm-deletedChunk': { backgroundColor: 'var(--del)', paddingLeft: '6px' },
  '.cm-deletedChunk .cm-deletedLine, .cm-deletedLine': { backgroundColor: 'var(--del)' },
  '.cm-changedText, .cm-insertedText': { background: 'none', textDecoration: 'underline' },
  '.cm-panels': { backgroundColor: 'var(--s1)', color: 'var(--tx)' },
});

const colours = HighlightStyle.define([
  { tag: [t.keyword, t.modifier, t.controlKeyword, t.operatorKeyword], color: 'var(--agent)' },
  { tag: [t.string, t.special(t.string), t.regexp], color: 'var(--ok)' },
  { tag: [t.number, t.bool, t.null, t.atom], color: 'var(--warn)' },
  { tag: [t.comment, t.lineComment, t.blockComment], color: 'var(--tx3)', fontStyle: 'italic' },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.propertyName, t.attributeName], color: 'var(--ac)' },
  { tag: [t.typeName, t.className, t.tagName], color: 'var(--warn)' },
  { tag: [t.heading, t.strong], fontWeight: '700' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: [t.link, t.url], color: 'var(--ac)', textDecoration: 'underline' },
  { tag: t.invalid, color: 'var(--dng)' },
]);

async function language(path: string): Promise<Extension> {
  const name = path.split('/').pop()?.toLowerCase() ?? '';
  const ext = name.includes('.') ? name.split('.').pop()! : name;
  switch (ext) {
    case 'js': case 'mjs': case 'cjs': case 'jsx': return (await import('@codemirror/lang-javascript')).javascript({ jsx: true });
    case 'ts': case 'tsx': case 'mts': return (await import('@codemirror/lang-javascript')).javascript({ jsx: true, typescript: true });
    case 'py': return (await import('@codemirror/lang-python')).python();
    case 'json': case 'jsonl': return (await import('@codemirror/lang-json')).json();
    case 'md': case 'markdown': return (await import('@codemirror/lang-markdown')).markdown();
    case 'html': case 'htm': case 'svelte': case 'vue': return (await import('@codemirror/lang-html')).html();
    case 'css': return (await import('@codemirror/lang-css')).css();
    case 'rs': return (await import('@codemirror/lang-rust')).rust();
    case 'yaml': case 'yml': return (await import('@codemirror/lang-yaml')).yaml();
    case 'sh': case 'bash': case 'zsh': return StreamLanguage.define((await import('@codemirror/legacy-modes/mode/shell')).shell);
    case 'toml': return StreamLanguage.define((await import('@codemirror/legacy-modes/mode/toml')).toml);
    default: return [];
  }
}

export interface Editor {
  text(): string;
  setEditable(on: boolean): void;
  focus(): void;
  destroy(): void;
}

export interface EditorOpts { text: string; path: string; editable?: boolean; onchange?: () => void }

const base = (): Extension[] => [lineNumbers(), drawSelection(), highlightActiveLine(), syntaxHighlighting(colours), theme, EditorView.lineWrapping];

function wrap(view: EditorView, editable?: Compartment): Editor {
  return {
    text: () => view.state.doc.toString(),
    setEditable: (on) => view.dispatch({ effects: editable?.reconfigure([EditorView.editable.of(on), EditorState.readOnly.of(!on)]) ?? [] }),
    focus: () => view.focus(),
    destroy: () => view.destroy(),
  };
}

/** A file's text, read-only until `setEditable(true)`. */
export async function openEditor(parent: HTMLElement, o: EditorOpts): Promise<Editor> {
  const editable = new Compartment();
  const lang = await language(o.path);
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: o.text,
      extensions: [
        ...base(), lang, history(), indentOnInput(), bracketMatching(),
        keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
        editable.of([EditorView.editable.of(!!o.editable), EditorState.readOnly.of(!o.editable)]),
        EditorView.updateListener.of((u) => { if (u.docChanged) o.onchange?.(); }),
      ],
    }),
  });
  return wrap(view, editable);
}

/** `current` with what differs from `original` marked in place. */
export async function openDiff(parent: HTMLElement, original: string, current: string, path: string): Promise<Editor> {
  const lang = await language(path);
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: current,
      extensions: [...base(), lang, EditorView.editable.of(false), EditorState.readOnly.of(true), unifiedMergeView({ original, mergeControls: false, highlightChanges: true, gutter: true })],
    }),
  });
  return wrap(view);
}
