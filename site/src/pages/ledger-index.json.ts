import type { APIRoute } from 'astro';
import { data, spell } from '../lib/ledger';

export const prerender = true;

export const GET: APIRoute = () => {
  const entries = [...data.rows]
    .sort((a, b) => spell(a).localeCompare(spell(b)))
    .map((r) => [spell(r), r.group, r.realm, r.verdict, r.reason ?? ''] as const);

  return new Response(JSON.stringify(entries), {
    headers: { 'Content-Type': 'application/json; charset=utf-8' },
  });
};
