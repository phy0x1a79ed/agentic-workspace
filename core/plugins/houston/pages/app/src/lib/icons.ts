const paths = {
  back: '<path d="M15 5l-7 7 7 7"/>',
  settings: '<path d="M4 6h4m4 0h8M4 12h10m4 0h2M4 18h2m4 0h10"/><circle cx="10" cy="6" r="2"/><circle cx="16" cy="12" r="2"/><circle cx="8" cy="18" r="2"/>',
  send: '<path d="M5 12l14-7-5 14-2-6z"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  tree: '<circle cx="12" cy="12" r="2"/><circle cx="12" cy="12" r="6"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3"/>',
  events: '<path d="M5 4h14v12H9l-4 4z"/>',
  machines: '<rect x="3" y="4" width="18" height="6" rx="1"/><rect x="3" y="14" width="18" height="6" rx="1"/><path d="M7 7h.01M7 17h.01"/>',
  wide: '<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M3 12h18"/>',
  chevron: '<path d="M9 5l7 7-7 7"/>',
  x: '<path d="M6 6l12 12M18 6L6 18"/>',
  file: '<path d="M6 3h8l4 4v14H6zM14 3v4h4"/>',
  list: '<path d="M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01"/>',
  image: '<rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="9" cy="10" r="1.5"/><path d="M4 18l5-5 4 4 3-3 4 4"/>',
  folder: '<path d="M3 6h6l2 2h10v11H3z"/>',
  up: '<path d="M12 19V5M6 11l6-6 6 6"/>',
  clip: '<path d="M20 11l-8 8a5 5 0 01-7-7l8-8a3.5 3.5 0 015 5l-8 8a2 2 0 01-3-3l7-7"/>',
  more: '<path d="M12 5h.01M12 12h.01M12 19h.01"/>',
  download: '<path d="M12 4v11M7 11l5 5 5-5M5 20h14"/>',
  mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0014 0M12 18v3"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="2"/>',
  down: '<path d="M6 9l6 6 6-6"/>',
} as const;

export type IconName = keyof typeof paths;

export const icon = (name: IconName): string => paths[name];
