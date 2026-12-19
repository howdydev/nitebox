import { site } from "@/config/site";

export type ReleaseLinks = {
  version: string | null;
  windowsInstaller: string;
  androidTv64: string;
  androidTv32: string;
  linuxAppImage: string;
  linuxDeb: string;
};

/** Used before the GitHub API answers, or if it can't be reached. */
export const fallbackRelease: ReleaseLinks = {
  version: null,
  windowsInstaller: site.links.releases,
  androidTv64: site.links.androidTv64,
  androidTv32: site.links.androidTv32,
  linuxAppImage: site.links.releases,
  linuxDeb: site.links.releases,
};

type GitHubAsset = { name: string; browser_download_url: string };
type GitHubRelease = { tag_name: string; assets: GitHubAsset[] };

/** Direct download links from the latest GitHub release. */
export async function fetchLatestRelease(signal?: AbortSignal): Promise<ReleaseLinks> {
  const res = await fetch(site.releasesApi, {
    signal,
    headers: { Accept: "application/vnd.github+json" },
  });
  if (!res.ok) throw new Error(`GitHub API ${res.status}`);
  const release = (await res.json()) as GitHubRelease;
  const find = (re: RegExp) => release.assets.find((a) => re.test(a.name))?.browser_download_url;

  return {
    version: release.tag_name.replace(/^v/, ""),
    windowsInstaller: find(/^Nitebox-Setup.*\.exe$/i) ?? fallbackRelease.windowsInstaller,
    androidTv64: find(/AndroidTV-64bit\.apk$/i) ?? fallbackRelease.androidTv64,
    androidTv32: find(/AndroidTV-32bit\.apk$/i) ?? fallbackRelease.androidTv32,
    linuxAppImage: find(/x86_64\.AppImage$/i) ?? fallbackRelease.linuxAppImage,
    linuxDeb: find(/amd64\.deb$/i) ?? fallbackRelease.linuxDeb,
  };
}
