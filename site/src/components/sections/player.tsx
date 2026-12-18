import { AudioLines, Cast, FastForward, Gauge, Images, SkipForward } from "lucide-react";
import { Container } from "@/components/shared/container";
import { FeatureList, type Feature } from "@/components/shared/feature-list";
import { Screenshot } from "@/components/shared/screenshot";
import { SectionHeading } from "@/components/shared/section-heading";

const features: Feature[] = [
  {
    icon: FastForward,
    title: "Skip intro and recap",
    body: "From chapter markers, AniSkip for anime, or by comparing episodes, so it works on shows nobody has tagged.",
  },
  {
    icon: SkipForward,
    title: "Next episode, on cue",
    body: "An Up next card when the credits roll, and autoplay if you want it.",
  },
  {
    icon: Images,
    title: "Seek previews",
    body: "See where you're jumping to before you let go.",
  },
  {
    icon: AudioLines,
    title: "Your languages",
    body: "Preferred audio and subtitle tracks picked for you, with OpenSubtitles built in.",
  },
  {
    icon: Gauge,
    title: "Smooth on big files",
    body: "Hardware decoding for 4K HEVC and HDR, with a stats overlay when you're curious.",
  },
  {
    icon: Cast,
    title: "Continue anywhere",
    body: "Progress is saved as you watch and synced to your other devices.",
  },
];

export function PlayerSection() {
  return (
    <section id="player" className="py-24 sm:py-32">
      <Container className="space-y-14">
        <div className="grid items-end gap-8 lg:grid-cols-2">
          <SectionHeading eyebrow="The player" title="Made for watching, not for fiddling." className="reveal" />
          <p className="reveal text-lg leading-relaxed text-muted-foreground lg:pb-2">
            Nitebox has its own player instead of handing you off to another app. The controls fade
            away when you&apos;re watching and come back with a nudge of the mouse or remote.
          </p>
        </div>
        <Screenshot
          src="/shots/player.webp"
          alt="The Nitebox player with the seek bar, playback controls and a Skip intro button"
          width={1600}
          height={900}
          className="reveal"
        />
        <FeatureList items={features} className="reveal lg:grid-cols-3" />
      </Container>
    </section>
  );
}
