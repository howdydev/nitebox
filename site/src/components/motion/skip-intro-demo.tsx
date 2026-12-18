"use client";

import { FastForward, Pause, Play, Subtitles, Volume2 } from "lucide-react";
import { AnimatePresence, motion, useInView } from "motion/react";
import Image from "next/image";
import { useEffect, useRef, useState } from "react";

// The bar shows the first few minutes of the episode, zoomed in.
const BAR = 320;
const INTRO = { from: 55, to: 140 };
const LOOP = { from: 40, to: 200 };
const SPEED = 4; // simulated seconds per real second

function clock(s: number) {
  const m = Math.floor(s / 60);
  return `${m}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
}

/** A small working mock of the Nitebox player: the Skip intro button shows up during the intro. */
export function SkipIntroDemo() {
  const ref = useRef<HTMLDivElement>(null);
  const inView = useInView(ref, { amount: 0.5 });
  const [t, setT] = useState(LOOP.from);
  const [playing, setPlaying] = useState(true);
  const [toast, setToast] = useState(false);

  useEffect(() => {
    if (!playing || !inView) return;
    const id = setInterval(() => {
      setT((s) => (s + SPEED / 10 >= LOOP.to ? LOOP.from : s + SPEED / 10));
    }, 100);
    return () => clearInterval(id);
  }, [playing, inView]);

  useEffect(() => {
    if (!toast) return;
    const id = setTimeout(() => setToast(false), 1800);
    return () => clearTimeout(id);
  }, [toast]);

  const inIntro = t >= INTRO.from && t < INTRO.to;

  function skip() {
    setT(INTRO.to);
    setToast(true);
  }

  return (
    <div ref={ref} className="relative aspect-video overflow-hidden rounded-xl bg-black ember-glow select-none">
      <Image
        src="/shots/detail.webp"
        alt=""
        fill
        sizes="(min-width: 1024px) 700px, 100vw"
        className="scale-110 object-cover opacity-60 blur-xl"
      />
      <div aria-hidden className="absolute inset-x-0 bottom-0 h-2/5 bg-gradient-to-t from-black/90 to-transparent" />

      <div className="absolute top-4 left-5 text-xs text-white/70 sm:top-6 sm:left-7 sm:text-sm">
        <p className="font-medium text-white">Episode 3</p>
        <p>Season 1</p>
      </div>

      <AnimatePresence>
        {toast && (
          <motion.div
            initial={{ opacity: 0, y: -8 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            className="absolute top-4 left-1/2 -translate-x-1/2 rounded-full bg-black/70 px-3 py-1.5 text-xs text-white backdrop-blur sm:top-6 sm:text-sm"
          >
            Intro skipped
          </motion.div>
        )}
      </AnimatePresence>

      <AnimatePresence>
        {inIntro && (
          <motion.button
            type="button"
            onClick={skip}
            initial={{ opacity: 0, x: 16 }}
            animate={{ opacity: 1, x: 0 }}
            exit={{ opacity: 0, x: 16 }}
            transition={{ type: "spring", stiffness: 300, damping: 26 }}
            className="absolute right-5 bottom-20 flex items-center gap-2 rounded-lg bg-cream px-4 py-2.5 text-sm font-semibold text-[#1c1206] shadow-lg hover:bg-white sm:right-7 sm:bottom-24"
          >
            <FastForward className="size-4" />
            Skip intro
          </motion.button>
        )}
      </AnimatePresence>

      <div className="absolute inset-x-5 bottom-4 space-y-3 sm:inset-x-7 sm:bottom-6">
        <div className="relative h-1.5 rounded-full bg-white/20">
          {/* The intro's place on the timeline */}
          <div
            className="absolute inset-y-0 rounded-full bg-white/25"
            style={{ left: `${(INTRO.from / BAR) * 100}%`, width: `${((INTRO.to - INTRO.from) / BAR) * 100}%` }}
          />
          <motion.div
            className="absolute inset-y-0 left-0 rounded-full bg-ember"
            animate={{ width: `${(t / BAR) * 100}%` }}
            transition={{ duration: 0.1, ease: "linear" }}
          />
        </div>
        <div className="flex items-center gap-4 text-white">
          <button
            type="button"
            aria-label={playing ? "Pause" : "Play"}
            onClick={() => setPlaying((p) => !p)}
            className="rounded-full p-1 hover:bg-white/10"
          >
            {playing ? <Pause className="size-5 fill-current" /> : <Play className="size-5 fill-current" />}
          </button>
          <Volume2 className="size-5 opacity-80" />
          <span className="font-mono text-xs tabular-nums text-white/80 sm:text-sm">
            {clock(t)}
          </span>
          <Subtitles className="ml-auto size-5 opacity-80" />
        </div>
      </div>
    </div>
  );
}
