import type { LucideIcon } from "lucide-react";
import { cn } from "@/lib/utils";

export type Feature = { icon: LucideIcon; title: string; body: string };

export function FeatureList({ items, className }: { items: Feature[]; className?: string }) {
  return (
    <ul className={cn("grid gap-6 sm:grid-cols-2", className)}>
      {items.map(({ icon: Icon, title, body }) => (
        <li key={title} className="flex gap-4">
          <span className="mt-0.5 flex size-10 shrink-0 items-center justify-center rounded-lg border border-ember/25 bg-ember/10 text-ember">
            <Icon className="size-5" />
          </span>
          <div className="space-y-1">
            <h3 className="font-medium">{title}</h3>
            <p className="text-sm leading-relaxed text-muted-foreground">{body}</p>
          </div>
        </li>
      ))}
    </ul>
  );
}
