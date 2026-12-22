import { mount, unmount } from 'svelte';
import type { Module } from '../../lib/types';
import Chat from './Chat.svelte';

const chat: Module = {
  name: 'chat',
  slot: 'chat',
  mount(target, ctx) {
    const app = mount(Chat, { target, props: { ctx } });
    return () => { void unmount(app); };
  },
};

export default chat;
