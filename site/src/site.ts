export const REPO = 'https://github.com/salamaashoush/ferrits';
export const SITE_URL = 'https://salamaashoush.github.io/ferrits';
export const INSTALL_URL = 'https://raw.githubusercontent.com/salamaashoush/ferrits/main/install.sh';

/** Prefix an internal path with Astro's configured base (`/ferrits/` on GitHub Pages). */
export function url(path: string): string {
  const base = import.meta.env.BASE_URL.replace(/\/+$/, '');
  if (!path || path === '/') return `${base}/`;
  return `${base}${path.startsWith('/') ? path : `/${path}`}`;
}

export const NAV = [
  { href: url('/platform/'), label: 'Platform' },
  { href: url('/benchmarks/'), label: 'Benchmarks' },
  { href: url('/compatibility/'), label: 'Compatibility' },
  { href: url('/how-it-works/'), label: 'How it works' },
  { href: url('/compare/'), label: 'Compare' },
  { href: url('/roadmap/'), label: 'Roadmap' },
];
