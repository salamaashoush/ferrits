// @ts-check
import { defineConfig } from 'astro/config';

export const SITE = {
  url: 'https://tsllvm.dev',
  repo: 'https://github.com/salamaashoush/tsllvm',
};

export default defineConfig({
  site: SITE.url,
  trailingSlash: 'always',
  build: { format: 'directory' },
  markdown: {
    shikiConfig: {
      themes: { light: 'github-light', dark: 'github-dark-dimmed' },
      defaultColor: false,
    },
  },
});
