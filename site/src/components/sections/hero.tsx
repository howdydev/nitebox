import { Badge } from "@/components/ui/badge";
import { ScrollTilt } from "@/components/motion/scroll-tilt";
import { WordRotate } from "@/components/motion/word-rotate";
import { Container } from "@/components/shared/container";
import { DownloadButtons } from "@/components/shared/download-buttons";
import { Screenshot } from "@/components/shared/screenshot";

export function Hero() {
  return (
    <section className="relative overflow-hidden pt-16 sm:pt-24">
      <div aria-hidden className="dot-grid pointer-events-none absolute inset-x-0 top-0 -z-10 h-[760px]" />
      <Container className="flex flex-col items-center text-center">
        <Badge variant="outline" className="mb-6 gap-2 rounded-full px-3 py-1 text-muted-foreground">
          <span className="size-1.5 rounded-full bg-ember" />
          Free and open source · Windows, Linux and Android
        </Badge>
        <h1 className="max-w-4xl text-5xl font-semibold tracking-tight text-balance sm:text-6xl lg:text-7xl lg:leading-[1.05]">
          One glowing box for your
          <WordRotate
            words={["movies.", "shows.", "anime.", "own files."]}
            className="grid text-ember"
          />
        </h1>
        <p className="mt-6 max-w-2xl text-lg leading-relaxed text-pretty text-muted-foreground sm:text-xl">
          Nitebox is a fast media center for your PC, phone and TV, built in Rust with its own player. Bring
          your add-ons and debrid service, skip the intros, and pick up on the TV where you left off
          on the PC.
        </p>
        <DownloadButtons align="center" className="mt-10" />
      </Container>

      <Container className="relative mt-14 sm:mt-20">
        <ScrollTilt>
          <Screenshot
            src="/shots/home.webp"
            alt="The Nitebox home screen, with a featured series and a Continue watching row"
            width={1920}
            height={1080}
            priority
          />
        </ScrollTilt>
        <div
          aria-hidden
          className="pointer-events-none absolute inset-x-0 bottom-0 h-1/4 bg-gradient-to-t from-background to-transparent"
        />
      </Container>
    </section>
  );
}
