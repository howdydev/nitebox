import Link from "next/link";
import { Logo } from "@/components/brand/logo";
import { site } from "@/config/site";

const links = [
  { label: "GitHub", href: site.links.github },
  { label: "Releases", href: site.links.releases },
  { label: "Report a bug", href: site.links.issues },
  { label: "Host your own server", href: site.links.selfHost },
  { label: "Privacy", href: site.links.privacy },
  { label: "Code signing policy", href: site.links.codeSigning },
  { label: "Licence (GPL-3.0)", href: site.links.license },
];

export function SiteFooter() {
  return (
    <footer className="border-t border-border/60">
      <div className="mx-auto grid max-w-7xl gap-10 px-5 py-14 sm:px-8 md:grid-cols-[1fr_auto]">
        <div className="max-w-xl space-y-4">
          <Logo />
          <p className="text-sm leading-relaxed text-muted-foreground">
            Nitebox is a media player. It ships no content and no content sources: no add-ons,
            catalogs or links are bundled or recommended. You choose which add-ons and services to
            use, and you&apos;re responsible for following the laws and terms that apply to you.
            Nitebox is not affiliated with Stremio or with any add-on, debrid or metadata service.
          </p>
        </div>
        <nav className="flex flex-col gap-2.5 text-sm text-muted-foreground md:items-end">
          {links.map((l) =>
            l.href.startsWith("/") ? (
              <Link key={l.label} href={l.href} className="hover:text-foreground">
                {l.label}
              </Link>
            ) : (
              <a key={l.label} href={l.href} className="hover:text-foreground">
                {l.label}
              </a>
            ),
          )}
        </nav>
      </div>
      <div className="border-t border-border/60 py-6 text-center text-xs text-muted-foreground">
        © {new Date().getFullYear()} Nitebox · Free and open source under the GPL-3.0-or-later
      </div>
    </footer>
  );
}
