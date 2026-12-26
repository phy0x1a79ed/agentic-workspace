/** Native slash commands offered by the composer. Execution stays with the session's harness. */
import type { FileEntry, Platform } from '../lib/types';

export interface Command { name: string; hint: string; disabled?: boolean }

function disabled(names: string, hint: string): Command[] {
  return names.split(' ').map(name => ({ name, hint, disabled: true }));
}

const compact = { name: 'compact', hint: 'Compact conversation history' };
const confirm = 'Requires confirmation';

// Houston's send path has no command discovery. Keep the interactive entries aligned with
// cch/src/guards.rs and the supported Codex set with cxh/src/control.rs.
const commands: Record<Platform, Command[]> = {
  // Claude Code 2.1.353 stream-json init, plus terminal-only commands.
  cc: [
    compact,
    { name: 'context', hint: 'Show context use' },
    { name: 'plan', hint: 'Enter plan mode' },
    { name: 'goal', hint: 'Set a goal' },
    { name: 'rename', hint: 'New session name' },
    { name: 'reload-skills', hint: 'Reload skills' },
    ...('advisor batch claude-api claude-approvals code-review dataviz debug design-sync eval-builder ' +
        'fewer-permission-prompts init insights list-agents loop plugin-authoring recap run run-skill-generator ' +
        'schedule security-review simplify skill-doctor team-onboarding ultrareview update-config verify workflow-authoring')
      .split(' ').map(name => ({ name, hint: '' })),
    ...disabled('clear exit quit', confirm),
    ...disabled('agents auto-mode-setup autocompact bashes color config doctor effort extra-usage fast focus hooks import ' +
      'login logout mcp model output-style permissions rc reload-plugins remote-control resume status statusline theme usage usage-credits vim', 'Terminal only'),
  ],
  // Codex 0.178.0. Only /compact and confirmed /clear reach a running app-server thread.
  cx: [
    compact,
    ...disabled('clear', confirm),
    ...disabled('agent agents apps archive cd config copy delete diff exit experimental export fast feedback fork goal ' +
      'hooks init keymap logout mcp memory mention model new permissions plan plugins ps pwd quit rename resume review ' +
      'skills status statusline stop theme usage voice', 'Unavailable in chat'),
  ],
  // DeepSeek web bundle and plan-mode preset. /export requires its own download listener.
  ds: [
    compact,
    { name: 'plan', hint: 'Enter plan mode or add off to leave' },
    { name: 'goal', hint: 'Set or view a goal' },
    { name: 'feedback', hint: 'Record feedback about this session' },
    { name: 'permission', hint: 'Choose a permission preset' },
    ...disabled('export', 'DeepSeek web only'),
  ],
};

/** Claude Code also accepts skills installed on the session's host. */
export function skills(entries: Pick<FileEntry, 'dir' | 'name'>[]): Command[] {
  return entries.filter(e => e.dir && e.name !== 'synced' && /^[\w-]+$/.test(e.name)
    && !commands.cc.some(c => c.name === e.name)).map(e => ({ name: e.name, hint: 'Skill' }));
}

/** An exact, disabled command must never complete to another command. Arguments go to the harness. */
export function blocked(platform: Platform | undefined, text: string): string | undefined {
  if (!platform) return;
  const line = text.trim();
  return commands[platform].find(c => c.disabled && line === '/' + c.name)?.hint;
}

/** The text becomes the command's argument. A command that already leads it gives way. */
export function withCommand(name: string, text: string): string {
  return `/${name} ${text.replace(/^\/[\w:-]*(\s+|$)/, '')}`;
}

/** Stop completing as soon as the user begins an argument or another line. */
export function suggestions(platform: Platform | undefined, text: string, extra: Command[]): Command[] {
  if (!platform || !/^\/[\w:-]*$/.test(text)) return [];
  const prefix = text.slice(1).toLowerCase();
  const all = platform === 'cc' ? [...commands.cc, ...extra] : commands[platform];
  return all.filter(c => c.name.startsWith(prefix)).sort((a, b) => Number(!!a.disabled) - Number(!!b.disabled));
}
