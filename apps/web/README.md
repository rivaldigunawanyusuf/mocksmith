# Mocksmith web

SvelteKit single-page app served by the Rust `api-server` from `apps/web/build`.

Stack: SvelteKit 3 with Svelte 5 runes, Tailwind CSS v4, `@sveltejs/adapter-static` (fallback `index.html`), and `@xyflow/svelte`.

## Scripts

```sh
pnpm install
pnpm check   # svelte-kit sync and svelte-check
pnpm build   # static build in build/
pnpm dev     # Vite dev server on 5173
```
