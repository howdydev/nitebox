"use client";

import { Zap } from "lucide-react";
import { motion } from "motion/react";
import { useState } from "react";
import { cn } from "@/lib/utils";

const sources = [
  { res: "4K", tags: ["Dolby Vision", "HEVC", "Atmos"], size: "18.4 GB", cached: true },
  { res: "4K", tags: ["HDR10", "HEVC", "5.1"], size: "14.9 GB", cached: true },
  { res: "1080p", tags: ["SDR", "AV1", "5.1"], size: "4.2 GB", cached: true },
  { res: "1080p", tags: ["SDR", "H.264", "Stereo"], size: "2.6 GB", cached: false },
  { res: "720p", tags: ["SDR", "H.264", "Stereo"], size: "1.1 GB", cached: false },
];

/** A clickable sketch of the Choose a source dialog. */
export function SourcePickerDemo() {
  const [picked, setPicked] = useState(0);

  return (
    <div className="rounded-2xl border bg-card p-3 sm:p-4">
      <p className="px-2 pt-1 pb-3 text-sm font-medium">Choose a source</p>
      <ul className="space-y-1.5" role="listbox" aria-label="Sources">
        {sources.map((s, i) => (
          <motion.li
            key={i}
            role="option"
            aria-selected={picked === i}
            initial={{ opacity: 0, y: 14 }}
            whileInView={{ opacity: 1, y: 0 }}
            viewport={{ once: true, amount: 0.6 }}
            transition={{ delay: i * 0.08, type: "spring", stiffness: 260, damping: 24 }}
          >
            <button
              type="button"
              onClick={() => setPicked(i)}
              className="relative flex w-full items-center gap-3 rounded-xl px-3 py-3 text-left text-sm"
            >
              {picked === i && (
                <motion.span
                  layoutId="source-pick"
                  className="absolute inset-0 rounded-xl border border-ember/50 bg-ember/[0.07]"
                  transition={{ type: "spring", stiffness: 400, damping: 34 }}
                />
              )}
              <span
                className={cn(
                  "relative w-14 shrink-0 rounded-md py-1 text-center text-xs font-semibold",
                  s.res === "4K" ? "bg-cream text-[#1c1206]" : "bg-secondary text-foreground",
                )}
              >
                {s.res}
              </span>
              <span className="relative flex min-w-0 flex-1 flex-wrap gap-x-2 gap-y-1 text-muted-foreground">
                {s.tags.map((t) => (
                  <span key={t}>{t}</span>
                ))}
              </span>
              <span className="relative hidden font-mono text-xs text-muted-foreground tabular-nums sm:block">{s.size}</span>
              <span className="relative w-5">
                {s.cached && <Zap aria-label="Cached, starts instantly" className="size-4 fill-ember text-ember" />}
              </span>
            </button>
          </motion.li>
        ))}
      </ul>
    </div>
  );
}
