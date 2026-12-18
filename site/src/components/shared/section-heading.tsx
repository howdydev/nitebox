import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

type Props = {
  eyebrow: string;
  title: ReactNode;
  children?: ReactNode;
  align?: "start" | "center";
  className?: string;
};

export function SectionHeading({ eyebrow, title, children, align = "start", className }: Props) {
  return (
    <div className={cn("space-y-4", align === "center" && "mx-auto max-w-2xl text-center", className)}>
      <p className="text-xs font-semibold tracking-[0.2em] text-ember uppercase">{eyebrow}</p>
      <h2 className="text-3xl font-semibold tracking-tight text-balance sm:text-4xl lg:text-[2.75rem] lg:leading-[1.1]">
        {title}
      </h2>
      {children && <p className="text-lg leading-relaxed text-pretty text-muted-foreground">{children}</p>}
    </div>
  );
}
