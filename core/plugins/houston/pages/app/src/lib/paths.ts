export const basename = (path: string): string => path.replace(/\/+$/, '').split('/').pop() || path;

export const dirname = (path: string): string => path.replace(/\/[^/]*\/*$/, '') || '/';

export const join = (dir: string, name: string): string => `${dir.replace(/\/+$/, '')}/${name}`;
