import { FolderOpen, RefreshCw } from "lucide-react";
import Image from "next/image";
import type { ReactNode } from "react";
import { Container } from "@/components/shared/container";
import { SectionHeading } from "@/components/shared/section-heading";
import { cn } from "@/lib/utils";

function Tile({
  title,
  body,
  className,
  children,
}: {
  title: string;
  body: string;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <article className={cn("reveal flex flex-col overflow-hidden rounded-2xl border bg-card", className)}>
      <div className="space-y-2 p-7">
        <h3 className="text-lg font-medium">{title}</h3>
        <p className="text-sm leading-relaxed text-muted-foreground">{body}</p>
      </div>
      {children}
    </article>
  );
}

function ShotFill({ src, alt, position = "object-left-top" }: { src: string; alt: string; position?: string }) {
  return (
    <div className="relative mt-auto ml-7 aspect-[16/8] overflow-hidden rounded-tl-xl border-t border-l lg:aspect-auto lg:min-h-80 lg:flex-1">
      <Image src={src} alt={alt} fill sizes="(min-width: 1024px) 800px, 100vw" className={cn("object-cover", position)} />
    </div>
  );
}

const folders = [
  { path: "D:\\Movies", count: "412 movies" },
  { path: "\\\\nas\\TV Shows", count: "38 series" },
  { path: "E:\\Concerts", count: "27 videos" },
];

/** A small sketch of the My files list in Settings. */
function FolderList() {
  return (
    <ul className="mt-auto space-y-2 p-7 pt-0">
      {folders.map((f) => (
        <li key={f.path} className="flex items-center gap-3 rounded-lg border bg-background/60 px-4 py-3 text-sm">
          <FolderOpen className="size-4 shrink-0 text-ember" />
          <span className="font-mono text-xs text-foreground">{f.path}</span>
          <span className="ml-auto text-xs text-muted-foreground">{f.count}</span>
        </li>
      ))}
    </ul>
  );
}

export function MoreFeatures() {
  return (
    <section id="more" className="py-24 sm:py-32">
      <Container className="space-y-14">
        <SectionHeading eyebrow="And the rest" title="The details are where it glows." align="center" />
        <div className="grid gap-5 lg:grid-cols-3">
          <Tile
            title="Rich title pages"
            body="Cast, trailers and every episode at a glance. Add a free MDBList or OMDb key and see ratings from IMDb, Rotten Tomatoes, Metacritic, Letterboxd and more."
            className="lg:col-span-2"
          >
            <ShotFill src="/shots/ratings.webp" alt="A film's title page with ratings from several sites" />
          </Tile>
          <Tile
            title="Your own files"
            body="Point Nitebox at folders on your PC or NAS. It matches your movies and shows to proper artwork and details."
          >
            <FolderList />
          </Tile>
          <Tile
            title="Search everything at once"
            body="One search across the built-in catalog and all your add-ons, with an on-screen keyboard for the remote."
          >
            <ShotFill src="/shots/search.webp" alt="Search results for movies and series" />
          </Tile>
          <Tile
            title="Settings in plain words"
            body="Every option says what it does. Choose how skipping, next episode, audio and subtitles behave."
            className="lg:col-span-2"
          >
            <ShotFill src="/shots/settings.webp" alt="Playback settings with options for skipping intros and the next episode" />
          </Tile>
          <Tile
            title="Updates itself"
            body="New versions install from inside the app, on Windows and on the TV. Nothing to hunt for."
            className="lg:col-span-3 lg:flex-row lg:items-center"
          >
            <div className="flex items-center px-7 pb-7 lg:ml-auto lg:pb-0">
              <RefreshCw className="size-8 text-ember" strokeWidth={1.5} />
            </div>
          </Tile>
        </div>
      </Container>
    </section>
  );
}
