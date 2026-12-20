"use client";

import { Tv } from "lucide-react";
import { WindowsIcon } from "@/components/brand/brand-icons";
import { Button } from "@/components/ui/button";
import { useLatestRelease } from "@/hooks/use-latest-release";
import { cn } from "@/lib/utils";

type Props = { className?: string; align?: "start" | "center" };

/** The two primary downloads, with direct links from the latest release. */
export function DownloadButtons({ className, align = "start" }: Props) {
  const release = useLatestRelease();

  return (
    <div className={cn("flex flex-col gap-3", align === "center" && "items-center", className)}>
      <div className={cn("flex flex-wrap gap-3", align === "center" && "justify-center")}>
        <Button asChild variant="ember" size="xl">
          <a href={release.windowsInstaller}>
            <WindowsIcon />
            Download for Windows
          </a>
        </Button>
        <Button asChild variant="outline" size="xl" className="rounded-xl">
          <a href={release.androidTv64}>
            <Tv />
            Android (64-bit)
          </a>
        </Button>
      </div>
      <p className="text-sm text-muted-foreground">
        {release.version ? `Version ${release.version} · ` : ""}Free, no account needed · Windows 10 and 11
      </p>
      <p className="text-sm text-muted-foreground">
        Fire TV Stick and older TVs:{" "}
        <a href={release.androidTv32} className="text-foreground underline underline-offset-4 hover:text-primary">
          get the 32-bit Android app
        </a>
      </p>
      <p className="text-sm text-muted-foreground">
        Linux:{" "}
        <a href={release.linuxAppImage} className="text-foreground underline underline-offset-4 hover:text-primary">
          AppImage
        </a>{" "}
        or{" "}
        <a href={release.linuxDeb} className="text-foreground underline underline-offset-4 hover:text-primary">
          .deb
        </a>
      </p>
    </div>
  );
}
