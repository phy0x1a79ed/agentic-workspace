import { mount, unmount } from 'svelte';
import type { Module } from '../../lib/types';
import Status from './Status.svelte';

const status: Module = {
  name: 'status',
  slot: 'status',
  mount(target, ctx) {
    const app = mount(Status, { target, props: { ctx } });
    return () => { void unmount(app); };
  },
};

export default status;
