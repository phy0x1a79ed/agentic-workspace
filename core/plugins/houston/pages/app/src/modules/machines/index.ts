import { mount, unmount } from 'svelte';
import type { Module } from '../../lib/types';
import Machines from './Machines.svelte';

const machines: Module = {
  name: 'machines',
  slot: 'machines',
  mount(target, ctx) {
    const app = mount(Machines, { target, props: { ctx } });
    return () => { void unmount(app); };
  },
};

export default machines;
