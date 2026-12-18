import type { NextConfig } from "next";

// Static export: `next build` writes plain HTML/CSS/JS to out/, which
// Cloudflare Pages serves at nitebox.app. No server runtime is needed.
const nextConfig: NextConfig = {
  output: "export",
  trailingSlash: true,
  images: { unoptimized: true },
  turbopack: {
    rules: {
      "*.css": {
        loaders: ["@tailwindcss/turbopack"],
        as: "*.css",
      },
    },
  },
};

export default nextConfig;
