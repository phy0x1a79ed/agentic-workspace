import { mount, unmount } from 'svelte';
import type { Module } from '../../lib/types';
import Files from './Files.svelte';

const files: Module = {
  name: 'files',
  slot: 'files',
  mount(target, ctx) {
    const app = mount(Files, { target, props: { ctx } });
    return () => { void unmount(app); };
  },
};

export default files;
