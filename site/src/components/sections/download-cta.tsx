import Image from "next/image";
import { Container } from "@/components/shared/container";
import { DownloadButtons } from "@/components/shared/download-buttons";

export function DownloadCta() {
  return (
    <section id="download" className="py-24 sm:py-32">
      <Container>
        <div className="border-beam relative overflow-hidden rounded-3xl border bg-card px-6 py-16 sm:py-20">
          <div aria-hidden className="dot-grid absolute inset-0" />
          <div className="relative flex flex-col items-center text-center">
            <Image src="/logo.svg" alt="" width={80} height={80} className="mb-8" />
            <h2 className="max-w-2xl text-4xl font-semibold tracking-tight text-balance sm:text-5xl">
              Light up your next movie night.
            </h2>
            <p className="mt-5 max-w-xl text-lg text-muted-foreground">
              Free for Windows, Linux and Android TV. Install in a minute, no account needed.
            </p>
            <DownloadButtons align="center" className="mt-10" />
          </div>
        </div>
      </Container>
    </section>
  );
}
