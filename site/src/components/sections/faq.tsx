import Link from "next/link";
import type { ReactNode } from "react";
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from "@/components/ui/accordion";
import { Container } from "@/components/shared/container";
import { SectionHeading } from "@/components/shared/section-heading";
import { site } from "@/config/site";

const faqs: { q: string; a: ReactNode }[] = [
  {
    q: "Is Nitebox really free?",
    a: "Yes. No ads, no subscription and no paid tier. The optional sync account is free too. Nitebox is open source under the GPL, so anyone can read, build and improve it.",
  },
  {
    q: "Does Nitebox come with movies or shows?",
    a: "No. Nitebox is a media player. It shows a catalog of titles and information, and plays your own files and whatever the add-ons and services you choose to install provide. It doesn't bundle or recommend any content sources.",
  },
  {
    q: "What's an add-on?",
    a: "A small web service that gives Nitebox extra catalogs, details, subtitles or streams. Nitebox speaks the same open add-on protocol as Stremio, so compatible add-ons work. Install one by pasting its manifest URL in Settings > Add-ons.",
  },
  {
    q: "Do I need an account?",
    a: (
      <>
        No. Nitebox starts in Guest mode and keeps everything on your device. A free account is only
        needed if you want to sync between devices, and your synced data is end-to-end encrypted.
        Read exactly what&apos;s stored on our{" "}
        <Link href={site.links.privacy} className="text-ember hover:underline">
          privacy page
        </Link>
        .
      </>
    ),
  },
  {
    q: "Can I host my own sync server?",
    a: (
      <>
        Yes. The server is open source and runs with Docker on a home server, NAS, Raspberry Pi or VPS.
        Follow the{" "}
        <Link href={site.links.selfHost} className="text-ember hover:underline">
          self-hosting guide
        </Link>
        , then choose &ldquo;Use my own server&rdquo; when Nitebox first opens, or later in Settings &gt;
        Accounts &gt; Sync server.
      </>
    ),
  },
  {
    q: "Windows says “Windows protected your PC”. Is that safe?",
    a: "The installer isn't code-signed yet, so SmartScreen warns about any new app. Click More info, then Run anyway. You can check the source code and build it yourself on GitHub.",
  },
  {
    q: "How do I install it on my Android phone or TV?",
    a: "Download the APK and open it to install. On a TV, type nitebox.app/tv into an app like Downloader, or copy the APK over from your PC. Phones and most TVs need the 64-bit build; Fire TV Sticks and older TVs need the 32-bit build (nitebox.app/tv32). Phones get a touch layout. After that, Nitebox updates itself from Settings > About.",
  },
  {
    q: "How do I install it on Linux?",
    a: (
      <div className="space-y-2">
        <p>
          <span className="text-foreground">Ubuntu 24.04+, Debian 13+, Mint 22+:</span> download the .deb, then run{" "}
          <code className="rounded bg-secondary px-1.5 py-0.5 font-mono text-sm text-foreground">
            sudo apt install ./nitebox_*_amd64.deb
          </code>
        </p>
        <p>
          <span className="text-foreground">Fedora, Arch and others:</span> download the AppImage, then run{" "}
          <code className="rounded bg-secondary px-1.5 py-0.5 font-mono text-sm text-foreground">
            chmod +x Nitebox-*.AppImage
          </code>{" "}
          and open it. If it won&apos;t start, install FUSE 2 (libfuse2, fuse-libs or fuse2).
        </p>
      </div>
    ),
  },
  {
    q: "Which debrid services work?",
    a: "TorBox, Real-Debrid, AllDebrid and Premiumize. Sign in from Settings > Accounts. Debrid is optional.",
  },
];

export function Faq() {
  return (
    <section id="faq" className="py-24 sm:py-32">
      <Container className="grid gap-12 lg:grid-cols-[1fr_1.6fr]">
        <SectionHeading eyebrow="FAQ" title="Questions, answered.">
          Something else? Ask on{" "}
          <a href={site.links.issues} className="text-ember hover:underline">
            GitHub
          </a>
          .
        </SectionHeading>
        <Accordion type="single" collapsible className="w-full">
          {faqs.map((f) => (
            <AccordionItem key={f.q} value={f.q}>
              <AccordionTrigger className="py-5 text-base hover:no-underline">{f.q}</AccordionTrigger>
              <AccordionContent className="text-base leading-relaxed text-muted-foreground">{f.a}</AccordionContent>
            </AccordionItem>
          ))}
        </Accordion>
      </Container>
    </section>
  );
}
