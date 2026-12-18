"use client";

import { Lock, Monitor, Tv } from "lucide-react";
import { motion, useInView } from "motion/react";
import { useEffect, useRef, useState } from "react";

function clock(s: number) {
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function Device({ icon: Icon, label, detail }: { icon: typeof Monitor; label: string; detail: string }) {
  return (
    <div className="relative z-10 flex w-40 flex-col items-center gap-3 rounded-2xl border bg-card p-5 text-center sm:w-44">
      <Icon className="size-9 text-cream" strokeWidth={1.4} />
      <div>
        <p className="font-medium">{label}</p>
        <p className="font-mono text-xs text-muted-foreground tabular-nums">{detail}</p>
      </div>
    </div>
  );
}

/** A light travels PC -> lock -> TV, and the TV's resume point follows the PC (after Magic UI's Animated Beam). */
export function SyncBeam() {
  const ref = useRef<HTMLDivElement>(null);
  const inView = useInView(ref, { amount: 0.5 });
  const [elapsed, setElapsed] = useState(0);

  useEffect(() => {
    if (!inView) return;
    const tick = setInterval(() => setElapsed((s) => s + 1), 1000);
    return () => clearInterval(tick);
  }, [inView]);

  const start = 41 * 60 + 12;
  const pc = start + elapsed;
  // The TV catches up each time a beam lands (every 3 s).
  const tv = start + elapsed - (elapsed % 3);

  return (
    <div ref={ref} className="relative overflow-hidden rounded-3xl border bg-card/40 p-8 sm:p-12">
      <div aria-hidden className="dot-grid absolute inset-0" />
      <div className="relative flex flex-col items-center justify-between gap-10 sm:flex-row sm:gap-4">
        <Device icon={Monitor} label="Your PC" detail={`Watching ${clock(pc)}`} />

        <div className="relative flex flex-1 items-center justify-center self-stretch">
          {/* The track and its travelling light */}
          <div aria-hidden className="absolute inset-x-[-1rem] top-1/2 hidden h-px bg-border sm:block">
            <motion.div
              className="absolute top-1/2 h-px w-24 -translate-y-1/2 bg-[linear-gradient(90deg,transparent,var(--primary),transparent)]"
              animate={inView ? { left: ["-20%", "100%"] } : undefined}
              transition={{ duration: 3, repeat: Infinity, ease: "easeInOut" }}
            />
          </div>
          <div aria-hidden className="absolute inset-y-[-1.5rem] left-1/2 w-px bg-border sm:hidden">
            <motion.div
              className="absolute left-1/2 h-16 w-px -translate-x-1/2 bg-[linear-gradient(180deg,transparent,var(--primary),transparent)]"
              animate={inView ? { top: ["-20%", "100%"] } : undefined}
              transition={{ duration: 3, repeat: Infinity, ease: "easeInOut" }}
            />
          </div>
          <div className="relative z-10 flex size-16 items-center justify-center rounded-full border bg-background">
            <Lock className="size-6 text-ember" />
          </div>
        </div>

        <Device icon={Tv} label="Your TV" detail={`Resume at ${clock(tv)}`} />
      </div>
      <p className="relative mt-8 text-center text-xs text-muted-foreground">Encrypted on your device before it leaves.</p>
    </div>
  );
}
