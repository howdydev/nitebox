import Image from "next/image";
import { cn } from "@/lib/utils";

/** The app icon plus the NITEBOX wordmark, as in the app's nav bar. */
export function Logo({ className }: { className?: string }) {
  return (
    <span className={cn("inline-flex items-center gap-2.5", className)}>
      <Image src="/logo.svg" alt="" width={32} height={32} className="size-8" priority />
      <span className="text-[0.95rem] font-semibold tracking-[0.22em] text-cream">NITEBOX</span>
    </span>
  );
}
