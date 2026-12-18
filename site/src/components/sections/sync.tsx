import { ArrowLeftRight, KeyRound, Lock, Monitor, Tv, UserRound } from "lucide-react";
import Link from "next/link";
import { Container } from "@/components/shared/container";
import { FeatureList, type Feature } from "@/components/shared/feature-list";
import { SectionHeading } from "@/components/shared/section-heading";
import { site } from "@/config/site";

const features: Feature[] = [
  {
    icon: UserRound,
    title: "Guest mode by default",
    body: "No sign-up. Everything stays on your device until you decide otherwise.",
  },
  {
    icon: Lock,
    title: "End-to-end encrypted",
    body: "Your library, progress, settings and add-ons are encrypted on your device. We can't read them.",
  },
  {
    icon: KeyRound,
    title: "Free, and yours to delete",
    body: "A free account with just an email and password. Delete it from the app at any time.",
  },
  {
    icon: ArrowLeftRight,
    title: "Trakt if you like",
    body: "Optionally scrobble to Trakt as well. Nitebox works fine without it.",
  },
];

function Device({ icon: Icon, label, detail }: { icon: typeof Monitor; label: string; detail: string }) {
  return (
    <div className="flex w-full flex-col items-center gap-3 rounded-2xl border bg-card p-6 text-center sm:w-48">
      <Icon className="size-9 text-cream" strokeWidth={1.4} />
      <div>
        <p className="font-medium">{label}</p>
        <p className="text-sm text-muted-foreground">{detail}</p>
      </div>
    </div>
  );
}

/** PC and TV either side of the encrypted cloud. */
function SyncDiagram() {
  return (
    <div className="relative flex flex-col items-center gap-4 rounded-3xl border bg-[radial-gradient(ellipse_at_center,rgb(255_140_26/0.12),transparent_65%)] p-8 sm:flex-row sm:justify-between sm:p-12">
      <Device icon={Monitor} label="Your PC" detail="Paused at 41:12" />
      <div className="relative flex flex-1 items-center justify-center self-stretch">
        <div aria-hidden className="absolute inset-x-0 top-1/2 hidden h-px bg-gradient-to-r from-transparent via-ember/70 to-transparent sm:block" />
        <div aria-hidden className="absolute inset-y-0 left-1/2 w-px bg-gradient-to-b from-transparent via-ember/70 to-transparent sm:hidden" />
        <div className="relative flex size-20 items-center justify-center rounded-full border border-ember/40 bg-background shadow-[0_0_60px_-10px_rgb(255_140_26/0.6)]">
          <Lock className="size-8 text-ember" />
        </div>
      </div>
      <Device icon={Tv} label="Your TV" detail="Resume from 41:12" />
    </div>
  );
}

export function SyncSection() {
  return (
    <section id="sync" className="py-24 sm:py-32">
      <Container className="grid items-center gap-14 lg:grid-cols-2">
        <div className="reveal space-y-10">
          <SectionHeading eyebrow="Sync" title="Start on the PC. Finish on the sofa.">
            Sign in to a free Nitebox account on both devices and your library, watch progress,
            add-ons and settings follow you. Or don&apos;t: Nitebox works fully offline in Guest mode.
          </SectionHeading>
          <FeatureList items={features} />
          <p className="text-sm text-muted-foreground">
            What the server stores, in plain words:{" "}
            <Link href={site.links.privacy} className="text-ember underline-offset-4 hover:underline">
              our privacy page
            </Link>
            .
          </p>
        </div>
        <div className="reveal">
          <SyncDiagram />
        </div>
      </Container>
    </section>
  );
}
