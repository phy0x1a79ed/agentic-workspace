export type SystemsView = 'resources' | 'network' | 'services' | 'models';
export const views: { id: SystemsView; name: string }[] = [
  { id: 'resources', name: 'Resources' }, { id: 'network', name: 'Network' }, { id: 'services', name: 'Services' }, { id: 'models', name: 'Models' },
];
