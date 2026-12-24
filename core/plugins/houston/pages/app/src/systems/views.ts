export type SystemsView = 'resources' | 'network' | 'models' | 'services' | 'account';
/** In the order of the menu. A phone keeps those with `more` under one tab. Trilium is a page of its own, so it has a link and no view. */
export const views: ({ id: SystemsView; name: string; more?: true } | { id: 'trilium'; name: string; more: true; href: string })[] = [
  { id: 'resources', name: 'Resources' }, { id: 'network', name: 'Network' }, { id: 'models', name: 'Models' },
  { id: 'services', name: 'Services', more: true }, { id: 'trilium', name: 'Trilium', more: true, href: 'https://nexus.tony-xy-liu.com/trilium/' }, { id: 'account', name: 'Account', more: true },
];
export const viewOf = (id: string): SystemsView => views.find((v) => v.id === id && !('href' in v))?.id as SystemsView ?? 'resources';
export const viewName = (id: SystemsView): string => views.find((v) => v.id === id)!.name;
