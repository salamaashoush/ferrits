// @ts-check
import { defineConfig } from 'astro/config';

/** Markdown links between the design documents point at `.md` files in the
 *  repository; on the site each document is a page, so the links are
 *  rewritten at build time. A rehype plugin over the HTML tree, written out
 *  rather than pulled in, because it is a dozen lines. */
function rewriteDocLinks() {
  const map = (href) => {
    if (!href || /^[a-z]+:/.test(href) || href.startsWith('#')) return href;
    const [path, hash = ''] = href.split('#');
    const frag = hash ? `#${hash}` : '';
    if (path.endsWith('/README.md')) return `${SITE.repo}/blob/main/README.md`;
    if (path === 'README.md') return `/docs/`;
    if (path.endsWith('roadmap.md')) return `/roadmap/${frag}`;
    if (path.endsWith('ledger.md')) return `/compatibility/${frag}`;
    const m = path.match(/(?:^|\/)([a-z0-9-]+)\.md$/);
    if (m) return `/docs/${m[1]}/${frag}`;
    return href;
  };
  const walk = (node) => {
    if (node.type === 'element' && node.tagName === 'a' && node.properties?.href) {
      node.properties.href = map(String(node.properties.href));
    }
    for (const child of node.children ?? []) walk(child);
  };
  return () => (tree) => walk(tree);
}

export const SITE = {
  url: 'https://tsllvm.dev',
  repo: 'https://github.com/salamaashoush/tsllvm',
};

export default defineConfig({
  site: SITE.url,
  trailingSlash: 'always',
  build: { format: 'directory' },
  markdown: {
    rehypePlugins: [rewriteDocLinks()],
    shikiConfig: {
      themes: { light: 'github-light', dark: 'github-dark-dimmed' },
      defaultColor: false,
    },
  },
});
