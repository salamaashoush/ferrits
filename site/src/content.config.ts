import { defineCollection, z } from 'astro:content';
import { glob } from 'astro/loaders';

// The design documents and the roadmap are the repository's own markdown under
// `docs/`, read in place: the site renders them and adds nothing to them.
const design = defineCollection({
  loader: glob({ pattern: '*.md', base: '../docs/design' }),
  schema: z.object({}).passthrough(),
});

const docs = defineCollection({
  loader: glob({ pattern: ['roadmap.md', 'README.md'], base: '../docs' }),
  schema: z.object({}).passthrough(),
});

export const collections = { design, docs };
