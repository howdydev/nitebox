import Image from "next/image";
import { cn } from "@/lib/utils";

type Props = {
  src: string;
  alt: string;
  width: number;
  height: number;
  className?: string;
  priority?: boolean;
  sizes?: string;
};

/** A real app screenshot in a thin bezel with the amber glow. */
export function Screenshot({ src, alt, width, height, className, priority, sizes }: Props) {
  return (
    <figure className={cn("overflow-hidden rounded-xl bg-card ember-glow", className)}>
      <Image
        src={src}
        alt={alt}
        width={width}
        height={height}
        priority={priority}
        sizes={sizes ?? "(min-width: 1280px) 1200px, 100vw"}
        className="h-auto w-full"
      />
    </figure>
  );
}
