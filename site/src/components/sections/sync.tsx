import { ArrowLeftRight, KeyRound, Lock, UserRound } from "lucide-react";
import Link from "next/link";
import { SyncBeam } from "@/components/motion/sync-beam";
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
            . Prefer to run it yourself?{" "}
            <Link href={site.links.selfHost} className="text-ember underline-offset-4 hover:underline">
              Host your own sync server
            </Link>
            .
          </p>
        </div>
        <div className="reveal">
          <SyncBeam />
        </div>
      </Container>
    </section>
  );
}
