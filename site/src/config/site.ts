/** Every outbound link and fact the site shows, in one place. */
const repo = "howdydev/nitebox";

export const site = {
  name: "Nitebox",
  url: "https://nitebox.app",
  tagline: "A fast, beautiful media center for your PC and TV.",
  description:
    "Nitebox is a free, open-source media center for Windows, Linux and Android TV, built in Rust with its own player. Add-ons, debrid support, skip intro and free end-to-end encrypted sync.",
  repo,
  links: {
    github: `https://github.com/${repo}`,
    releases: `https://github.com/${repo}/releases/latest`,
    issues: `https://github.com/${repo}/issues`,
    license: `https://github.com/${repo}/blob/main/LICENSE`,
    // Rolling Android TV build; the APKs keep these names on every release.
    androidTv64: `https://github.com/${repo}/releases/download/android-latest/Nitebox-AndroidTV-64bit.apk`,
    androidTv32: `https://github.com/${repo}/releases/download/android-latest/Nitebox-AndroidTV-32bit.apk`,
    privacy: "/privacy/",
    codeSigning: "/code-signing/",
    contact: "mailto:privacy@nitebox.app",
  },
  releasesApi: `https://api.github.com/repos/${repo}/releases/latest`,
  nav: [
    { label: "Tour", href: "#tour" },
    { label: "Player", href: "#player" },
    { label: "Sources", href: "#sources" },
    { label: "Sync", href: "#sync" },
    { label: "FAQ", href: "#faq" },
  ],
} as const;
