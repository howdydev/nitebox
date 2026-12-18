"use client";

import { motion, useMotionTemplate, useMotionValue } from "motion/react";
import type { MouseEvent, ReactNode } from "react";
import { cn } from "@/lib/utils";

/** A card whose border and surface catch a soft light where the pointer is (after Magic UI's Magic Card). */
export function SpotlightCard({ children, className }: { children: ReactNode; className?: string }) {
  const x = useMotionValue(-400);
  const y = useMotionValue(-400);
  const border = useMotionTemplate`radial-gradient(260px circle at ${x}px ${y}px, rgb(255 140 26 / 0.55), transparent 70%)`;
  const surface = useMotionTemplate`radial-gradient(360px circle at ${x}px ${y}px, rgb(255 244 230 / 0.045), transparent 70%)`;

  function onMove(e: MouseEvent<HTMLElement>) {
    const r = e.currentTarget.getBoundingClientRect();
    x.set(e.clientX - r.left);
    y.set(e.clientY - r.top);
  }

  function onLeave() {
    x.set(-400);
    y.set(-400);
  }

  return (
    <article
      onMouseMove={onMove}
      onMouseLeave={onLeave}
      className={cn("group relative overflow-hidden rounded-2xl border bg-card", className)}
    >
      <motion.div
        aria-hidden
        className="pointer-events-none absolute inset-0 rounded-[inherit] p-px [mask:linear-gradient(#000_0_0)_content-box_exclude,linear-gradient(#000_0_0)]"
        style={{ background: border }}
      />
      <motion.div aria-hidden className="pointer-events-none absolute inset-0" style={{ background: surface }} />
      <div className="relative flex h-full flex-col">{children}</div>
    </article>
  );
}
