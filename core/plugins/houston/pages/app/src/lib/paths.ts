export const basename = (path: string): string => path.replace(/\/+$/, '').split('/').pop() || path;


export const join = (dir: string, name: string): string => `${dir.replace(/\/+$/, '')}/${name}`;
