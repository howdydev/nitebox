import type { Metadata } from "next";
import { Container } from "@/components/shared/container";

export const metadata: Metadata = {
  title: "Privacy",
  description: "What the optional Nitebox sync service stores, and how to delete it.",
};

// Keep in step with crates/sync-server/src/privacy.rs (also served at api.nitebox.app/privacy).
export default function PrivacyPage() {
  return (
    <Container className="py-16 sm:py-24">
      <article className="prose prose-invert prose-lg mx-auto max-w-3xl prose-headings:font-semibold prose-h2:text-ember-hi prose-a:text-ember-hi prose-li:my-1.5">
        <h1>Nitebox privacy</h1>
        <p className="text-sm text-muted-foreground">Last updated 18 December 2026</p>

        <p>Nitebox is a free, open-source media app made by one developer as a hobby project. This page explains, in plain terms, what the optional Nitebox cloud sync service stores and how to delete it. The app&apos;s source code, including this server, is public on <a href="https://github.com/howdydev/nitebox">GitHub</a>, so you can check everything said here.</p>

        <h2>If you don&apos;t sign in</h2>
        <p>Guest mode is the default. In Guest mode Nitebox sends nothing to our server about you. Your library, watch progress, settings, add-ons and sign-ins stay on your device.</p>

        <h2>What the sync server stores when you have an account</h2>
        <ul>
          <li><strong>Your email address.</strong> It is your sign-in name and is used only to send password reset codes. We don&apos;t check it at sign-up, don&apos;t send newsletters and don&apos;t share it.</li>
          <li><strong>A hash of a key made from your password.</strong> Your password never leaves your device. The app turns it into a key on your device, and the server stores only a salted hash of that key, so it can check your sign-in.</li>
          <li><strong>Your signed-in devices.</strong> The device name (for example your computer&apos;s name), when it was added and when it was last seen, plus a public key used to sign in a TV.</li>
          <li><strong>Your synced data, end-to-end encrypted.</strong> Library, watch progress, settings, add-ons and (only if you turn on &ldquo;Sync sign-ins&rdquo;) your service sign-ins are encrypted on your device before upload. The key never reaches the server, so we can&apos;t read this data. That is also why we can&apos;t recover it if you lose both your password and your recovery key.</li>
          <li><strong>Short-lived security records.</strong> Password reset codes and TV sign-in codes are stored hashed and expire after a few minutes. To slow down guessing, the server keeps a count of wrong TV codes per IP address for about 10 minutes, then deletes it.</li>
        </ul>

        <h2>The built-in movie and series catalog</h2>
        <p>The server fetches movie and series information from <a href="https://www.themoviedb.org/">TMDB</a> and caches it. The cache holds only TMDB&apos;s public data, nothing about you, and the server doesn&apos;t attach your account to these requests. Posters and pictures load straight from TMDB&apos;s image servers, so TMDB sees your IP address when they load. This product uses the TMDB API but is not endorsed or certified by TMDB.</p>

        <h2>Services we use</h2>
        <ul>
          <li><strong>Railway</strong> hosts the server and its database. Like most hosts, it keeps short technical logs (such as request IP addresses) for a limited time under its own policy.</li>
          <li><strong>Resend</strong> sends password reset emails, so it sees your email address and the email it sends.</li>
          <li><strong>Cloudflare</strong> runs DNS for nitebox.app.</li>
        </ul>
        <p>We don&apos;t use analytics, advertising or tracking, and we don&apos;t sell or share your data.</p>

        <h2>Things that don&apos;t go through us</h2>
        <p>Add-ons, debrid services, Trakt, subtitle sites and any other service you connect in Nitebox talk to your device directly, under their own privacy policies. App update checks go to GitHub. Crash reports stay on your computer unless you choose to post one. If you turn on Send crash reports, new crash details (no name, email or file names) go to Sentry.</p>

        <h2>This website</h2>
        <p>nitebox.app is hosted on Cloudflare Pages. It uses no cookies, analytics or trackers. To show the latest version, the download buttons ask GitHub&apos;s public API, and downloads come straight from GitHub, so GitHub sees your IP address when that happens.</p>

        <h2>How long we keep it</h2>
        <p>Your account data stays until you delete your account. Signing out of a device removes that device from the list. Expired codes are cleared automatically.</p>

        <h2>Delete your account</h2>
        <p>In Nitebox, open <strong>Settings &gt; Accounts &gt; Cloud sync</strong> and choose <strong>Delete my account</strong>. This deletes your email, devices and all synced data from the server straight away, and signs you out. Everything already on your devices stays there, in Guest mode. Database backups kept by our host may hold a copy for a short time until they roll over.</p>

        <h2>Your rights and contact</h2>
        <p>Under data protection laws such as the GDPR, you can ask to see, correct or delete your data, or object to how it&apos;s used. Most of this you can do yourself in the app. For anything else, or a question about this page, email <a href="mailto:privacy@nitebox.app">privacy@nitebox.app</a>. If you&apos;re unhappy with the answer, you can complain to your local data protection authority.</p>

        <h2>Changes</h2>
        <p>If what we store changes, we&apos;ll update this page and the date at the top.</p>
      </article>
    </Container>
  );
}
