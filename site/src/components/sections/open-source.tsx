import { Code2, Heart, Scale } from "lucide-react";
import { GitHubIcon } from "@/components/brand/brand-icons";
import { Terminal } from "@/components/motion/terminal";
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
        <div className="reveal grid items-center gap-10 rounded-3xl border bg-card p-8 sm:p-12 lg:grid-cols-2">
          <div className="space-y-6">
            <h2 className="text-3xl font-semibold tracking-tight sm:text-4xl">Open source, for real.</h2>
            <ul className="space-y-3">
              {points.map(({ icon: Icon, text }) => (
                <li key={text} className="flex items-center gap-2.5 text-muted-foreground">
                  <Icon className="size-4 text-ember" />
                  {text}
                </li>
              ))}
            </ul>
            <Button asChild variant="outline" size="xl">
              <a href={site.links.github}>
                <GitHubIcon />
                View on GitHub
              </a>
            </Button>
          </div>
          <Terminal />
        </div>
      </Container>
    </section>
  );
}
