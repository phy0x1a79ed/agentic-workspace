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

/** A comment starts with the spot it is about: the exhibit it links to, or the name of a file, and the words there. */
const SPOT = /^> (?:\[([^\]\n]*)\]\(x:([\w-]+)\)|([^:\n]+))(?:: ([^\n]*))?\n\n([\s\S]+)$/;
export function splitSpot(text: string): { title: string; exhibit?: string; quote: string; text: string } | null {
  const m = SPOT.exec(text);
  return m && { title: m[1] ?? m[3], exhibit: m[2], quote: m[4] ?? '', text: m[5] };
}

export const isPage = (path: string): boolean => /\.(html?|svg)$/i.test(path);
export const isMarkdown = (path: string): boolean => /\.(md|markdown)$/i.test(path);
export const isPicture = (path: string): boolean => /\.(png|jpe?g|gif|webp|avif)$/i.test(path);
