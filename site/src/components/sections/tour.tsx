import { ScreenTabs, type Screen } from "@/components/motion/screen-tabs";
import { Container } from "@/components/shared/container";
import { SectionHeading } from "@/components/shared/section-heading";

const screens: Screen[] = [
  {
    id: "home",
    label: "Home",
    caption: "Continue watching, your add-ons' catalogs and new releases, all on one page.",
    src: "/shots/home.webp",
    alt: "The Nitebox home screen",
  },
  {
    id: "detail",
    label: "Title page",
    caption: "Cast, trailers and every episode at a glance.",
    src: "/shots/detail.webp",
    alt: "A series page with seasons and episodes",
  },
  {
    id: "ratings",
    label: "Ratings",
    caption: "Add a free MDBList or OMDb key for IMDb, Rotten Tomatoes, Metacritic and Letterboxd scores.",
    src: "/shots/ratings.webp",
    alt: "A film's title page with ratings from several sites",
  },
  {
    id: "sources",
    label: "Sources",
    caption: "Every version side by side: resolution, HDR, codec, audio and size.",
    src: "/shots/sources.webp",
    alt: "The Choose a source dialog",
    contain: true,
  },
  {
    id: "search",
    label: "Search",
    caption: "One search across the built-in catalog and all your add-ons.",
    src: "/shots/search.webp",
    alt: "Search results for movies and series",
  },
  {
    id: "settings",
    label: "Settings",
    caption: "Every option says what it does, in plain words.",
    src: "/shots/settings.webp",
    alt: "Playback settings",
  },
];

export function Tour() {
  return (
    <section id="tour" className="py-24 sm:py-32">
      <Container className="space-y-12">
        <SectionHeading eyebrow="Take a look" title="Real screens from the app." align="center" />
        <ScreenTabs screens={screens} />
      </Container>
    </section>
  );
}
