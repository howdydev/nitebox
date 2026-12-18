"use client";

import { motion } from "motion/react";

const lines = [
  { cmd: true, text: "git clone https://github.com/howdydev/nitebox" },
  { cmd: true, text: "cd nitebox && cargo run --release -p app-desktop" },
  { cmd: false, text: "   Compiling app-desktop v0.4.0" },
  { cmd: false, text: "    Finished release profile [optimized]" },
];

/** A terminal whose lines type in one after another when scrolled into view. */
export function Terminal() {
  return (
    <div className="overflow-hidden rounded-xl border bg-background font-mono text-xs sm:text-sm">
      <div className="flex gap-1.5 border-b px-4 py-3">
        {[0, 1, 2].map((i) => (
          <span key={i} className="size-2.5 rounded-full bg-secondary" />
        ))}
      </div>
      <div className="space-y-1.5 overflow-x-auto p-5">
        {lines.map((l, i) => (
          <motion.p
            key={l.text}
            className="whitespace-nowrap"
            initial={{ opacity: 0, clipPath: "inset(0 100% 0 0)" }}
            whileInView={{ opacity: 1, clipPath: "inset(0 0% 0 0)" }}
            viewport={{ once: true, amount: 0.8 }}
            transition={{ delay: i * 0.7, duration: l.cmd ? 0.6 : 0.2, ease: "linear" }}
          >
            {l.cmd ? <span className="text-ember">$ </span> : null}
            <span className={l.cmd ? "text-foreground" : "text-muted-foreground"}>{l.text}</span>
          </motion.p>
        ))}
      </div>
    </div>
  );
}
