import { Cpu, EyeOff, Gamepad2, Sparkles } from "lucide-react";
import { Container } from "@/components/shared/container";

const items = [
  { icon: Cpu, title: "Built in Rust", body: "Starts fast and stays light, even on modest PCs." },
  { icon: Sparkles, title: "4K and HDR", body: "libmpv and FFmpeg with hardware decoding." },
  { icon: Gamepad2, title: "Any input", body: "Mouse, keyboard, TV remote or gamepad." },
  { icon: EyeOff, title: "No ads, no tracking", body: "No telemetry. Crash reports stay on your PC." },
];

export function Highlights() {
  return (
    <section aria-label="Highlights" className="relative mt-6 pb-8 lg:-mt-8">
      <Container>
        <ul className="grid gap-px overflow-hidden rounded-2xl border bg-border sm:grid-cols-2 lg:grid-cols-4">
          {items.map(({ icon: Icon, title, body }) => (
            <li key={title} className="flex items-start gap-4 bg-card p-6">
              <Icon className="mt-0.5 size-5 shrink-0 text-ember" />
              <div>
                <p className="font-medium">{title}</p>
                <p className="mt-1 text-sm text-muted-foreground">{body}</p>
              </div>
            </li>
          ))}
        </ul>
      </Container>
    </section>
  );
}
