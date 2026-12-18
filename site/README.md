# nitebox.app

The Nitebox website. Next.js (App Router, static export), TypeScript,
Tailwind CSS v4 and shadcn/ui components.

```sh
cd site
npm install
npm run dev     # http://localhost:3000
npm run build   # static site in out/
```

## Layout

| path | what |
|---|---|
| `src/config/site.ts` | every link and fact the site shows (repo, downloads, nav) |
| `src/app/` | routes: `/` and `/privacy/` |
| `src/components/sections/` | one file per section of the home page |
| `src/components/shared/` | building blocks used by several sections |
| `src/components/ui/` | shadcn/ui components (button, badge, accordion) |
| `src/lib/github-release.ts` | finds the latest installer and APK links on GitHub |
| `public/shots/` | app screenshots (WebP) |
| `public/_redirects` | Cloudflare short links: `/tv`, `/tv32`, `/download`, `/github` |

The privacy page mirrors `crates/sync-server/src/privacy.rs`; change both together.

## Hosting (Cloudflare Workers static assets)

`wrangler.jsonc` serves `out/` as static assets (free, no Worker code).
Cloudflare project settings: root directory `site`, build command
`npm run build`, deploy command `npx wrangler deploy`. Pushes to `main`
redeploy it. `public/_redirects` works the same as on Pages.
