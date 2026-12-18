import { DownloadCta } from "@/components/sections/download-cta";
import { Faq } from "@/components/sections/faq";
import { Hero } from "@/components/sections/hero";
import { Highlights } from "@/components/sections/highlights";
import { MoreFeatures } from "@/components/sections/more-features";
import { OpenSource } from "@/components/sections/open-source";
import { PlayerSection } from "@/components/sections/player";
import { SourcesSection } from "@/components/sections/sources";
import { SyncSection } from "@/components/sections/sync";
import { Tour } from "@/components/sections/tour";

export default function HomePage() {
  return (
    <>
      <Hero />
      <Highlights />
      <Tour />
      <PlayerSection />
      <SourcesSection />
      <SyncSection />
      <MoreFeatures />
      <OpenSource />
      <Faq />
      <DownloadCta />
    </>
  );
}
