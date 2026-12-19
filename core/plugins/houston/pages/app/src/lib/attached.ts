/** A message names each file sent with it on a line of its own, which the agent reads and the chat shows as the file. */
const LINE = /^Attached: (\/.+)$/;

export const withFiles = (text: string, paths: string[]): string => [text, ...paths.map((p) => `Attached: ${p}`)].filter(Boolean).join('\n');

export function splitFiles(message: string): { text: string; paths: string[] } {
  const paths: string[] = [];
  const rest = message.split('\n').filter((line) => {
    const path = LINE.exec(line)?.[1];
    if (path) paths.push(path);
    return !path;
  });
  return { text: paths.length ? rest.join('\n').trim() : message, paths };
}

export const isPicture = (path: string): boolean => /\.(png|jpe?g|gif|webp|avif)$/i.test(path);
