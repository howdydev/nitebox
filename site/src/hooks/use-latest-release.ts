"use client";

import { useEffect, useState } from "react";
import { fallbackRelease, fetchLatestRelease, type ReleaseLinks } from "@/lib/github-release";

let cached: Promise<ReleaseLinks> | null = null;

/** Latest release links, fetched once per page load and shared. */
export function useLatestRelease(): ReleaseLinks {
  const [links, setLinks] = useState<ReleaseLinks>(fallbackRelease);

  useEffect(() => {
    let alive = true;
    cached ??= fetchLatestRelease().catch(() => fallbackRelease);
    cached.then((r) => alive && setLinks(r));
    return () => {
      alive = false;
    };
  }, []);

  return links;
}
