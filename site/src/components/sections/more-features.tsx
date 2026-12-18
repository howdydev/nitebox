import { FolderOpen, Moon, RefreshCw, Search, Timer, Users } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";
import { SpotlightCard } from "@/components/motion/spotlight-card";
import { Container } from "@/components/shared/container";
import { SectionHeading } from "@/components/shared/section-heading";
import { cn } from "@/lib/utils";

function Tile({
  icon: Icon,
  title,
  body,
  className,
  children,
}: {
  icon: LucideIcon;
  title: string;
  body: string;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <SpotlightCard className={cn("reveal", className)}>
      <div className="space-y-3 p-7">
        <Icon className="size-5 text-ember" />
        <h3 className="text-lg font-medium">{title}</h3>
        <p className="text-sm leading-relaxed text-muted-foreground">{body}</p>
      </div>
      {children}
    </SpotlightCard>
  );
}

const folders = [
  { path: "D:\\Movies", count: "412 movies" },
  { path: "\\\\nas\\TV Shows", count: "38 series" },
  { path: "E:\\Concerts", count: "27 videos" },
];

const profiles = [
  { name: "Sam", tone: "bg-cream text-[#1c1206]" },
  { name: "Alex", tone: "bg-secondary text-foreground" },
  { name: "Kids", tone: "bg-ember text-primary-foreground" },
];

export function MoreFeatures() {
  return (
    <section id="more" className="py-24 sm:py-32">
      <Container className="space-y-14">
        <SectionHeading eyebrow="And the rest" title="The details are where it glows." align="center" />
        <div className="grid gap-5 md:grid-cols-2 lg:grid-cols-3">
          <Tile
            icon={FolderOpen}
            title="Your own files"
            body="Point Nitebox at folders on your PC or NAS. It matches your movies and shows to proper artwork and details."
            className="lg:col-span-2"
          >
            <ul className="mt-auto grid gap-2 p-7 pt-0 sm:grid-cols-3">
              {folders.map((f) => (
                <li key={f.path} className="flex flex-col gap-1 rounded-lg border bg-background/60 px-4 py-3">
                  <span className="font-mono text-xs text-foreground">{f.path}</span>
                  <span className="text-xs text-muted-foreground">{f.count}</span>
                </li>
              ))}
            </ul>
          </Tile>
          <Tile
            icon={Users}
            title="Profiles and kids mode"
            body="Everyone gets their own Continue watching. Kids profiles only show family titles."
          >
            <div className="mt-auto flex gap-3 p-7 pt-0">
              {profiles.map((p) => (
                <div key={p.name} className="flex flex-col items-center gap-1.5">
                  <span className={cn("flex size-12 items-center justify-center rounded-xl text-lg font-semibold", p.tone)}>
                    {p.name[0]}
                  </span>
                  <span className="text-xs text-muted-foreground">{p.name}</span>
                </div>
              ))}
            </div>
          </Tile>
          <Tile
            icon={Search}
            title="Search everything at once"
            body="One search across the built-in catalog and all your add-ons, with an on-screen keyboard for the remote."
          />
          <Tile
            icon={Moon}
            title="Night mode"
            body="Evens out loud explosions and quiet dialogue, so you can watch late without waking the house."
          />
          <Tile
            icon={Timer}
            title="Subtitle timing"
            body="Subtitles a little early or late? Nudge them into place while you watch."
          />
          <Tile
            icon={RefreshCw}
            title="Updates itself"
            body="New versions install from inside the app, on Windows and on the TV. Nothing to hunt for."
            className="md:col-span-2 lg:col-span-3"
          />
        </div>
      </Container>
    </section>
  );
}
