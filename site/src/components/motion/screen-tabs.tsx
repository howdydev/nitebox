"use client";

import { AnimatePresence, motion, useInView, useReducedMotion } from "motion/react";
import Image from "next/image";
import { useEffect, useRef, useState } from "react";
import { cn } from "@/lib/utils";

export type Screen = { id: string; label: string; caption: string; src: string; alt: string; contain?: boolean };

const STEP_MS = 6000;

/** A tabbed tour of real screenshots that moves on by itself while in view. */
export function ScreenTabs({ screens }: { screens: Screen[] }) {
  const [active, setActive] = useState(0);
  const [auto, setAuto] = useState(true);
  const ref = useRef<HTMLDivElement>(null);
  const inView = useInView(ref, { amount: 0.4 });
  const reduce = useReducedMotion();
  const running = auto && inView && !reduce;

  useEffect(() => {
    if (!running) return;
    const id = setTimeout(() => setActive((n) => (n + 1) % screens.length), STEP_MS);
    return () => clearTimeout(id);
  }, [running, active, screens.length]);

  const screen = screens[active];

  return (
    <div ref={ref} className="space-y-6">
      <div role="tablist" aria-label="App screens" className="flex flex-wrap justify-center gap-2">
        {screens.map((s, i) => (
          <button
            key={s.id}
            role="tab"
            aria-selected={i === active}
            onClick={() => {
              setActive(i);
              setAuto(false);
            }}
            className={cn(
              "relative overflow-hidden rounded-full border px-4 py-2 text-sm transition-colors",
              i === active ? "border-ember/40 text-foreground" : "text-muted-foreground hover:text-foreground",
            )}
          >
            {i === active && (
              <motion.span
                layoutId="screen-tab"
                className="absolute inset-0 -z-10 bg-secondary"
                transition={{ type: "spring", stiffness: 380, damping: 32 }}
              />
            )}
            {i === active && running && (
              <motion.span
                key={`bar-${active}`}
                aria-hidden
                className="absolute bottom-0 left-0 h-0.5 bg-ember"
                initial={{ width: "0%" }}
                animate={{ width: "100%" }}
                transition={{ duration: STEP_MS / 1000, ease: "linear" }}
              />
            )}
            {s.label}
          </button>
        ))}
      </div>

      <div className="relative aspect-video overflow-hidden rounded-xl bg-card ember-glow">
        <AnimatePresence mode="popLayout" initial={false}>
          <motion.div
            key={screen.id}
            className="absolute inset-0"
            initial={{ opacity: 0, scale: 1.03 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.98 }}
            transition={{ duration: 0.5, ease: [0.22, 1, 0.36, 1] }}
          >
            <Image
              src={screen.src}
              alt={screen.alt}
              fill
              sizes="(min-width: 1280px) 1200px, 100vw"
              className={screen.contain ? "object-contain p-6 sm:p-10" : "object-cover object-top"}
            />
          </motion.div>
        </AnimatePresence>
      </div>

      <AnimatePresence mode="wait" initial={false}>
        <motion.p
          key={screen.id}
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -6 }}
          transition={{ duration: 0.25 }}
          className="mx-auto max-w-2xl text-center text-muted-foreground"
        >
          {screen.caption}
        </motion.p>
      </AnimatePresence>
    </div>
  );
}
