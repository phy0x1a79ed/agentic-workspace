export const IMAGE = /\.(png|jpe?g|gif|webp|avif)$/i;

export const dirname = (path: string): string => path.replace(/\/[^/]*\/*$/, '') || '/';

export const join = (dir: string, name: string): string => `${dir.replace(/\/+$/, '')}/${name}`;

/** The folders of an absolute path, each with the path that opens it. */
export function crumbs(path: string): { name: string; path: string }[] {
  const out = [{ name: '/', path: '/' }];
  let at = '';
  for (const part of path.split('/').filter(Boolean)) out.push({ name: part, path: (at += `/${part}`) });
  return out;
}

export function size(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${Math.round(n / 102.4) / 10} KB`;
  return `${Math.round(n / 104857.6) / 10} MB`;
}
