import {
  AudioLines,
  Cpu,
  EyeOff,
  FastForward,
  FolderOpen,
  Gamepad2,
  Lock,
  RefreshCw,
  Sparkles,
  Subtitles,
  Users,
  Zap,
} from "lucide-react";
import { Marquee } from "@/components/motion/marquee";

const items = [
  { icon: Cpu, label: "Built in Rust" },
  { icon: Sparkles, label: "4K, HDR and Dolby Vision" },
  { icon: FastForward, label: "Skip intro and recap" },
  { icon: Zap, label: "Debrid built in" },
  { icon: Gamepad2, label: "Mouse, remote or gamepad" },
  { icon: Lock, label: "Encrypted sync" },
  { icon: FolderOpen, label: "Your own files" },
  { icon: Subtitles, label: "Subtitles in your language" },
  { icon: Users, label: "Profiles and kids mode" },
  { icon: AudioLines, label: "Night mode audio" },
  { icon: RefreshCw, label: "Updates itself" },
  { icon: EyeOff, label: "No ads, no tracking" },
];

export function Highlights() {
  return (
    <section aria-label="Highlights" className="py-10">
      <Marquee>
        {items.map(({ icon: Icon, label }) => (
          <span
            key={label}
            className="flex items-center gap-2.5 rounded-full border bg-card px-4 py-2 text-sm whitespace-nowrap text-muted-foreground"
          >
            <Icon className="size-4 text-ember" />
            {label}
          </span>
        ))}
      </Marquee>
    </section>
  );
}
