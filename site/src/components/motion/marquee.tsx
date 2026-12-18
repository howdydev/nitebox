import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** An endless horizontal ticker that pauses on hover (after Magic UI's Marquee). */
export function Marquee({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <div
      className={cn(
        "group flex overflow-hidden [mask-image:linear-gradient(90deg,transparent,#000_10%,#000_90%,transparent)]",
        className,
      )}
    >
      {[0, 1].map((n) => (
        <div
          key={n}
          aria-hidden={n === 1}
          className="flex shrink-0 animate-marquee items-center gap-4 pr-4 group-hover:[animation-play-state:paused]"
        >
          {children}
        </div>
      ))}
    </div>
  );
}
