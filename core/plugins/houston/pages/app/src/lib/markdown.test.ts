import { test } from 'node:test';
import assert from 'node:assert/strict';
import { slug } from './markdown.ts';

/** parts.rs gives its headings these ids too. */
test('a heading is named by its words', () => {
  for (const [words, id] of [['The *Garden*, 2.0', 'the-garden-20'], ['Methods', 'methods'], ['Été  chaud', 'été-chaud'], ['See [Figure 2a](x:Figures/Yield#a)', 'see-figure-2a']]) assert.equal(slug(words), id);
});
