import Image from "next/image";
import { Container } from "@/components/shared/container";
import { DownloadButtons } from "@/components/shared/download-buttons";

export function DownloadCta() {
  return (
    <section id="download" className="relative overflow-hidden py-28 sm:py-36">
      <div
        aria-hidden
        className="pointer-events-none absolute inset-0 -z-10 bg-[radial-gradient(ellipse_45%_60%_at_50%_100%,rgb(255_140_26/0.25),transparent_70%)]"
      />
      <Container className="flex flex-col items-center text-center">
        <Image src="/logo.svg" alt="" width={88} height={88} className="mb-8 drop-shadow-[0_0_40px_rgb(255_140_26/0.5)]" />
        <h2 className="max-w-2xl text-4xl font-semibold tracking-tight text-balance sm:text-5xl">
          Light up your next movie night.
        </h2>
        <p className="mt-5 max-w-xl text-lg text-muted-foreground">
          Free for Windows and Android TV. Install in a minute, no account needed.
        </p>
        <DownloadButtons align="center" className="mt-10" />
      </Container>
    </section>
  );
}
