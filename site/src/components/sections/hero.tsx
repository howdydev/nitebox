import { Badge } from "@/components/ui/badge";
import { Container } from "@/components/shared/container";
import { DownloadButtons } from "@/components/shared/download-buttons";
import { Screenshot } from "@/components/shared/screenshot";

export function Hero() {
  return (
    <section className="relative overflow-hidden pt-16 sm:pt-24">
      {/* Ember glow behind the headline and screenshot */}
      <div
        aria-hidden
        className="pointer-events-none absolute inset-x-0 top-0 -z-10 h-[900px] bg-[radial-gradient(ellipse_60%_50%_at_50%_0%,rgb(255_140_26/0.22),transparent_70%)]"
      />
      <Container className="flex flex-col items-center text-center">
        <Badge variant="outline" className="mb-6 gap-2 rounded-full border-ember/30 bg-ember/10 px-3 py-1 text-ember">
          Free and open source · Windows and Android TV
        </Badge>
        <h1 className="max-w-4xl text-5xl font-semibold tracking-tight text-balance sm:text-6xl lg:text-7xl lg:leading-[1.02]">
          Everything you watch, in one <span className="ember-text">glowing box</span>.
        </h1>
        <p className="mt-6 max-w-2xl text-lg leading-relaxed text-pretty text-muted-foreground sm:text-xl">
          Nitebox is a fast media center for your PC and TV, built in Rust with its own player. Bring
          your add-ons and debrid service, skip the intros, and pick up on the TV where you left off
          on the PC.
        </p>
        <DownloadButtons align="center" className="mt-10" />
      </Container>

      <Container className="relative mt-16 sm:mt-20">
        <Screenshot
          src="/shots/home.webp"
          alt="The Nitebox home screen, with a featured series and a Continue watching row"
          width={1920}
          height={1080}
          priority
        />
        {/* Let the shot sink into the page */}
        <div
          aria-hidden
          className="pointer-events-none absolute inset-x-0 bottom-0 h-1/3 bg-gradient-to-t from-background to-transparent"
        />
      </Container>
    </section>
  );
}
