export const basename = (path: string): string => path.replace(/\/+$/, '').split('/').pop() || path;
