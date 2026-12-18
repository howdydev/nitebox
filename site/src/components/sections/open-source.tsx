import { Code2, Heart, Scale } from "lucide-react";
import { GitHubIcon } from "@/components/brand/brand-icons";
import { Button } from "@/components/ui/button";
import { Container } from "@/components/shared/container";
import { site } from "@/config/site";

const points = [
  { icon: Scale, text: "GPL-3.0 licensed, free forever" },
  { icon: Code2, text: "Every line, including the sync server, is public" },
  { icon: Heart, text: "Issues and pull requests welcome" },
];

export function OpenSource() {
  return (
    <section className="py-12">
      <Container>
        <div className="reveal relative overflow-hidden rounded-3xl border bg-card p-8 sm:p-12">
          <div
            aria-hidden
            className="pointer-events-none absolute -top-24 -right-24 size-80 rounded-full bg-ember/20 blur-3xl"
          />
          <div className="relative grid items-center gap-8 lg:grid-cols-[1fr_auto]">
            <div className="space-y-5">
              <h2 className="text-3xl font-semibold tracking-tight sm:text-4xl">Open source, for real.</h2>
              <ul className="flex flex-col gap-3 sm:flex-row sm:flex-wrap sm:gap-x-8">
                {points.map(({ icon: Icon, text }) => (
                  <li key={text} className="flex items-center gap-2.5 text-muted-foreground">
                    <Icon className="size-4 text-ember" />
                    {text}
                  </li>
                ))}
              </ul>
            </div>
            <Button asChild variant="outline" size="xl">
              <a href={site.links.github}>
                <GitHubIcon />
                View on GitHub
              </a>
            </Button>
          </div>
        </div>
      </Container>
    </section>
  );
}
