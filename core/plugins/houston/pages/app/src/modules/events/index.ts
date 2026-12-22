import { mount, unmount } from 'svelte';
import type { Module } from '../../lib/types';
import Events from './Events.svelte';

const events: Module = {
  name: 'events',
  slot: 'events',
  mount(target, ctx) {
    // The shell fills this slot twice: on the home view for every session, and in a session view for that one.
    const scoped = !!target.closest('#sess');
    const app = mount(Events, { target, props: { ctx, scoped } });
    return () => { void unmount(app); };
  },
};

export default events;
