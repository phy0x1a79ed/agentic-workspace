import assert from 'node:assert/strict';
import { test } from 'node:test';
import { splitFiles, withFiles } from './attached.ts';

test('a message gives back its text and the files sent with it', () => {
  const paths = ['/h/Downloads/houston/Screenshot 2026.png', '/h/a.pdf'];
  assert.deepEqual(splitFiles(withFiles('look\n\nhere', paths)), { text: 'look\n\nhere', paths });
  assert.deepEqual(splitFiles(withFiles('', paths)), { text: '', paths });
  for (const plain of ['see /h/a.png', ' a\nAttached: nothing ']) assert.deepEqual(splitFiles(plain), { text: plain, paths: [] });
});
