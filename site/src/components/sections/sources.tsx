import { Puzzle, Zap } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { SourcePickerDemo } from "@/components/motion/source-picker-demo";
import { Container } from "@/components/shared/container";
import { SectionHeading } from "@/components/shared/section-heading";

const debrid = ["TorBox", "Real-Debrid", "AllDebrid", "Premiumize"];

export function SourcesSection() {
  return (
    <section id="sources" className="relative py-24 sm:py-32">
      <Container className="grid items-center gap-14 lg:grid-cols-[1.1fr_1fr]">
        <div className="reveal order-last lg:order-first">
          <SourcePickerDemo />
        </div>
        <div className="reveal space-y-8">
          <SectionHeading eyebrow="Source picker" title="See every version. Pick the one you want.">
            Resolution, HDR or Dolby Vision, codec, audio and file size, side by side, so you can
            pick the right one for your screen and your connection in a glance.
          </SectionHeading>

          <div className="space-y-6">
            <div className="flex gap-4">
              <Zap className="mt-1 size-5 shrink-0 text-ember" />
              <div className="space-y-3">
                <p className="text-muted-foreground">
                  <span className="font-medium text-foreground">Debrid built in.</span> Sign in to your
                  debrid service and cached files are marked and start instantly.
                </p>
                <div className="flex flex-wrap gap-2">
                  {debrid.map((d) => (
                    <Badge key={d} variant="secondary" className="rounded-md px-2.5 py-1 text-sm">
                      {d}
                    </Badge>
                  ))}
                </div>
              </div>
            </div>
            <div className="flex gap-4">
              <Puzzle className="mt-1 size-5 shrink-0 text-ember" />
              <p className="text-muted-foreground">
                <span className="font-medium text-foreground">Works with Stremio-compatible add-ons.</span>{" "}
                Nitebox comes with none. Paste a manifest URL in Settings and its catalogs, details and
                subtitles appear across the app.
              </p>
            </div>
          </div>
        </div>
      </Container>
    </section>
  );
}
