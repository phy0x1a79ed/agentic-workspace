import { mount, unmount } from 'svelte';
import type { Module } from '../../lib/types';
import NewSession from './NewSession.svelte';

const newSession: Module = {
  name: 'new',
  slot: 'new',
  mount(target, ctx) {
    const app = mount(NewSession, { target, props: { ctx } });
    return () => { void unmount(app); };
  },
};

export default newSession;
