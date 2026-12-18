import Link from "next/link";
import { GitHubIcon } from "@/components/brand/brand-icons";
import { Logo } from "@/components/brand/logo";
import { Button } from "@/components/ui/button";
import { site } from "@/config/site";

export function SiteHeader() {
  return (
    <header className="sticky top-0 z-50 border-b border-border/60 bg-background/70 backdrop-blur-xl">
      <div className="mx-auto flex h-16 max-w-7xl items-center gap-8 px-5 sm:px-8">
        <Link href="/" aria-label="Nitebox home">
          <Logo />
        </Link>
        <nav className="hidden items-center gap-6 text-sm text-muted-foreground md:flex">
          {site.nav.map((item) => (
            <Link key={item.href} href={`/${item.href}`} className="transition-colors hover:text-foreground">
              {item.label}
            </Link>
          ))}
        </nav>
        <div className="ml-auto flex items-center gap-2">
          <Button asChild variant="ghost" size="sm" className="text-muted-foreground">
            <a href={site.links.github}>
              <GitHubIcon />
              <span className="hidden sm:inline">GitHub</span>
            </a>
          </Button>
          <Button asChild variant="ember" size="sm" className="rounded-lg px-4">
            <Link href="/#download">Download</Link>
          </Button>
        </div>
      </div>
    </header>
  );
}
