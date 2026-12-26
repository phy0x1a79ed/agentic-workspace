/** Run with node --test slash.test.ts. */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { blocked, skills, suggestions, withCommand } from './slash.ts';

test('the menu follows the current harness and ends at the first argument', () => {
  for (const platform of ['cc', 'cx', 'ds'] as const) {
    assert.equal(suggestions(platform, '/comp', [])[0].name, 'compact');
    for (const text of ['message /', '/compact ', '/compact keep this', '/compact\n', '/tmp/log']) {
      assert.deepEqual(suggestions(platform, text, []), []);
    }
  }
  assert.equal(suggestions('ds', '/plan', [])[0].disabled, undefined);
  assert.equal(suggestions('cx', '/plan', [])[0].disabled, true);
  assert.deepEqual(suggestions('ds', '/clear', []), []);
});

test('bare disabled commands cannot submit, even after dismissal or a trailing space', () => {
  for (const platform of ['cc', 'cx'] as const) {
    assert.ok(blocked(platform, '/clear '));
    assert.ok(blocked(platform, '/model'));
    assert.equal(blocked(platform, '/compact'), undefined);
  }
  assert.equal(blocked('cc', '/model opus'), undefined);
  assert.ok(blocked('cc', '/config'));
});

test('host skills cannot shadow a disabled command or leak into other harnesses', () => {
  const extra = skills(['config', 'synced', '.trash', 'write-docs'].map(name => ({ name, dir: true })));
  assert.deepEqual(extra.map(c => c.name), ['write-docs']);
  assert.equal(suggestions('cc', '/write', extra)[0].name, 'write-docs');
  assert.deepEqual(suggestions('cx', '/write', extra), []);
});

test('a chosen command keeps the words already written', () => {
  for (const [text, want] of [['', '/goal '], ['/go', '/goal '], ['ship it', '/goal ship it'], ['/plan ship it', '/goal ship it'], ['/tmp/log is full', '/goal /tmp/log is full']]) {
    assert.equal(withCommand('goal', text), want);
  }
});
