// @ts-check
import { defineConfig } from 'astro/config';

export const SITE = {
  url: 'https://salamaashoush.github.io',
  base: '/ferrits',
  repo: 'https://github.com/salamaashoush/ferrits',
};

export default defineConfig({
  site: SITE.url,
  base: SITE.base,
  trailingSlash: 'always',
  build: { format: 'directory' },
  markdown: {
    shikiConfig: {
      themes: { light: 'github-light', dark: 'github-dark-dimmed' },
      defaultColor: false,
    },
  },
});
