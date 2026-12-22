/** The composer must keep both a newer draft and a message that failed to send. */
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Draft, Sent } from '../../lib/api';
import { ChatDraft, type DraftIssue } from './draft.ts';

function page() {
  const view = { text: '', issue: '' as DraftIssue };
  let saved = { text: '', version: 0 };
  const api = {
    async draft() { return saved; },
    async saveDraft(_node: string, _id: string, d: Draft) {
      if (d.version !== saved.version) throw { status: 409 };
      return saved = { text: d.text, version: d.version + 1 };
    },
    async send(_node: string, _id: string, _text: string, version?: number): Promise<Sent> {
      if (version !== saved.version) return { submitted: true, confirmed: true };
      saved = { text: '', version: version + 1 };
      return { submitted: true, confirmed: true, draft_version: saved.version };
    },
  };
  const draft = new ChatDraft(api, 'host', 'session', text => view.text = text, issue => view.issue = issue);
  function type(text: string) {
    view.text = text;
    draft.change(text);
  }
  return { view, draft, api, type, saved: () => saved.text };
}

test('late load keeps the text typed here until the writer chooses a version', async () => {
  const { api, draft, view, type, saved } = page();
  await api.saveDraft('', '', { version: 0, text: 'remote' });
  const restoring = draft.flush();
  type('mine');
  await restoring;
  assert.deepEqual(view, { text: 'mine', issue: 'conflict' });
  draft.resolve(false);
  await draft.flush();
  assert.equal(saved(), 'mine');
  await api.saveDraft('', '', { version: 2, text: 'another page' });
  type('different');
  await draft.flush();
  draft.resolve(true);
  assert.deepEqual(view, { text: 'another page', issue: '' });
});

test('failed send restores text, and retry clears only the sent draft', async () => {
  const { api, draft, view, type, saved } = page();
  const send = api.send;
  api.send = async () => { throw new Error('offline'); };
  type('try');
  const retry = draft.delivery('try');
  await assert.rejects(retry(), /offline/);
  assert.equal(saved(), 'try');
  assert.equal(view.text, 'try');
  api.send = send;
  await retry();
  assert.equal(saved(), '');
  assert.equal(view.text, '');
});

test('retrying a failure after a device switch leaves the new draft untouched', async () => {
  const { api, draft, view, type, saved } = page();
  const send = api.send;
  api.send = async () => { throw new Error('offline'); };
  type('old');
  const retry = draft.delivery('old');
  await assert.rejects(retry(), /offline/);
  await api.saveDraft('', '', { version: 1, text: 'new' });
  await draft.flush(true);
  api.send = send;
  await retry();
  assert.equal(saved(), 'new');
  assert.equal(view.text, 'new');
});

test('the clear of a sent message may arrive before the save of the next draft', async () => {
  const { api, draft, view, type, saved } = page();
  let accept!: () => void;
  let respond!: () => void;
  const accepted = new Promise<void>(resolve => accept = resolve);
  const response = new Promise<void>(resolve => respond = resolve);
  const send = api.send;
  api.send = async (...args) => {
    const result = await send(...args);
    accept();
    await response;
    return result;
  };
  type('first');
  const delivered = draft.delivery('first')();
  await accepted;
  type('next');
  const writing = draft.flush();
  respond();
  await Promise.all([delivered, writing]);
  assert.equal(saved(), 'next');
  assert.deepEqual(view, { text: 'next', issue: '' });
});
