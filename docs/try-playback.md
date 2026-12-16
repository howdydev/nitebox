# Trying playback without a source add-on

These films are by the Blender Foundation under Creative Commons (CC BY),
so they are legal to stream and share.

## Play a link or magnet

Open **Settings** (gear icon, top right), then **Play > Play a link or
magnet**, paste one of these and press Enter.

| What | Paste |
| --- | --- |
| Sintel, direct link (720p MKV) | `https://download.blender.org/durian/movies/Sintel.2010.720p.mkv` |
| Big Buck Bunny trailer, direct link | `https://download.blender.org/peach/trailer/trailer_1080p.mov` |
| Sintel, magnet | `magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel&tr=udp%3A%2F%2Fexplodie.org%3A6969&tr=wss%3A%2F%2Ftracker.openwebtorrent.com` |
| Big Buck Bunny, magnet | `magnet:?xt=urn:btih:dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c&dn=Big+Buck+Bunny&tr=udp%3A%2F%2Fexplodie.org%3A6969&tr=wss%3A%2F%2Ftracker.openwebtorrent.com` |

How a magnet plays:

- **Signed in to a debrid service** (TorBox, Real-Debrid, AllDebrid,
  Premiumize): the torrent is added to your account and streamed from the
  service. It then also shows up under My files.
- **No debrid service**: the built-in torrent engine streams it from peers
  (Settings > Playback > Built-in torrent streaming must be on). These
  torrents have few plain-BitTorrent peers, so this can be slow or fail;
  that is the swarm, not the app.

A bare 40-character info hash works too.

## My debrid files

With a debrid service signed in, **Settings > Play > My TorBox files**
(the name follows your service) lists what is already in your account.
Open a torrent to see its video files and pick one to play. Torrents
still downloading on the service show their progress.

## Source add-ons

**Settings > Add-ons > Install an add-on** takes a manifest URL or a
`stremio://` link. Torrent streams from add-ons follow the same rule as
magnets: through your debrid service when signed in, else the built-in
engine, else they are not offered. The source list on a title page shows
the route of each source (TorBox / P2P / Direct).
