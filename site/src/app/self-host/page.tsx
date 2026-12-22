import type { Metadata } from "next";
import { Container } from "@/components/shared/container";

export const metadata: Metadata = {
  title: "Host your own sync server",
  description: "Run your own Nitebox sync server with Docker and connect the app to it.",
};

const RAW = "https://raw.githubusercontent.com/howdydev/nitebox/main/selfhost";

// Keep in step with docs/self-hosting.md and selfhost/.
export default function SelfHostPage() {
  return (
    <Container className="py-16 sm:py-24">
      <article className="prose prose-invert prose-lg mx-auto max-w-3xl prose-headings:font-semibold prose-h2:text-ember-hi prose-a:text-ember-hi prose-li:my-1.5">
        <h1>Host your own sync server</h1>
        <p>
          Nitebox uses its free server by default. You can run your own instead: it&apos;s the same
          open-source server, and your synced data is end-to-end encrypted either way.
        </p>

        <h2>What you need</h2>
        <ul>
          <li>A machine that stays on (home server, NAS, Raspberry Pi 4 or 5, or a VPS) with Docker.</li>
          <li>
            Optional: a free <a href="https://www.themoviedb.org/settings/api">TMDB API key</a> for the
            built-in movie and series catalog.
          </li>
        </ul>

        <h2>1. Start the server</h2>
        <pre>
          <code>{`mkdir nitebox-sync && cd nitebox-sync
curl -O ${RAW}/docker-compose.yml
curl -o .env ${RAW}/.env.example`}</code>
        </pre>
        <p>
          Open <code>.env</code>, set <code>POSTGRES_PASSWORD</code> and an access code in{" "}
          <code>NITEBOX_ACCESS_CODE</code>, then run:
        </p>
        <pre>
          <code>docker compose up -d</code>
        </pre>
        <p>
          <code>http://&lt;server address&gt;:8080/healthz</code> should say <code>ok</code>.
        </p>

        <h2>2. Connect Nitebox</h2>
        <ul>
          <li>
            <strong>First launch:</strong> choose <strong>Use my own server</strong>.
          </li>
          <li>
            <strong>Already set up:</strong> open <strong>Settings &gt; Accounts &gt; Sync server</strong>{" "}
            (sign out of cloud sync first).
          </li>
        </ul>
        <p>
          Type the address with its port, for example <code>http://192.168.1.20:8080</code> or{" "}
          <code>https://sync.example.com</code>, then the access code, and create an account on your
          server. Set the same server on your other devices, TV included, and sign in with the same
          account.
        </p>

        <h2>Settings</h2>
        <table>
          <thead>
            <tr>
              <th>In .env</th>
              <th>What it does</th>
            </tr>
          </thead>
          <tbody>
            <tr>
              <td><code>POSTGRES_PASSWORD</code></td>
              <td>Database password. Required.</td>
            </tr>
            <tr>
              <td><code>NITEBOX_ACCESS_CODE</code></td>
              <td>Only apps with this code can use the server.</td>
            </tr>
            <tr>
              <td><code>NITEBOX_SIGNUPS</code></td>
              <td><code>open</code> (default), or <code>closed</code> to stop new accounts.</td>
            </tr>
            <tr>
              <td><code>PORT</code></td>
              <td>Port on the machine (default 8080).</td>
            </tr>
            <tr>
              <td><code>TMDB_API_KEY</code></td>
              <td>Turns on the built-in catalog, and TMDB reviews.</td>
            </tr>
            <tr>
              <td><code>TRAKT_CLIENT_ID</code></td>
              <td>Adds Trakt comments to the reviews. The Client ID of your own Trakt app.</td>
            </tr>
            <tr>
              <td><code>RESEND_API_KEY</code>, <code>MAIL_FROM</code></td>
              <td>
                Email password reset codes through <a href="https://resend.com">Resend</a>. Without them,
                codes show in <code>docker compose logs nitebox</code>.
              </td>
            </tr>
          </tbody>
        </table>

        <h2>Outside your home</h2>
        <p>
          Put the server behind HTTPS (Caddy, Nginx Proxy Manager, Cloudflare Tunnel or Tailscale), set an
          access code, and close sign-ups once your accounts exist.
        </p>

        <h2>Update and back up</h2>
        <pre>
          <code>{`docker compose pull && docker compose up -d
docker compose exec db pg_dump -U nitebox nitebox > nitebox-backup.sql`}</code>
        </pre>

        <h2>Without Docker</h2>
        <p>
          Build <code>crates/sync-server</code> from the{" "}
          <a href="https://github.com/howdydev/nitebox">source</a> with <code>cargo build --release</code>{" "}
          and run <code>nitebox-sync</code> with <code>DATABASE_URL</code> pointing at Postgres 14 or newer.
          The settings above are environment variables.
        </p>
      </article>
    </Container>
  );
}
