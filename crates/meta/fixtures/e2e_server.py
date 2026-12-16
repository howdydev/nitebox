"""Fixture: a tiny add-on plus fake TMDB / OMDb / MDBList endpoints."""
import json, os, sys
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler
from urllib.parse import urlparse

PORT = int(sys.argv[1])
ROOT = sys.argv[2]
B = f"http://127.0.0.1:{PORT}"

MOVIE = "tt7770001"
SIM = "tt7770002"

manifest = {"id": "test.fixture", "version": "1.0.0", "name": "Fixture", "types": ["movie"],
            "resources": ["catalog", "meta", "stream"], "idPrefixes": ["tt"],
            "catalogs": [{"type": "movie", "id": "top", "name": "Fixture films"}]}
def preview(i, n):
    return {"id": i, "type": "movie", "name": n, "poster": f"{B}/img/poster.jpg", "background": f"{B}/img/bd.jpg",
            "releaseInfo": "2024", "genres": ["Drama", "Mystery"], "description": "A short add-on description."}
catalog = {"metas": [preview(MOVIE, "Driftwood"), preview(SIM, "Low Tide")]}

people = ["Ada Lindqvist", "Marco Bellini", "Priya Raman", "Tomás Ortega", "Hana Sato", "Owen Clarke", "Lea Novak", "Sam Okafor"]
roles = ["Mara", "Jonah", "Dr. Iyer", "The Ferryman", "Yui", "Constable Reed", "Ilse", "Kofi"]
tmdb_movie = {
    "id": 501, "imdb_id": MOVIE, "title": "Driftwood", "tagline": "Every tide brings something back.",
    "overview": "When a lighthouse keeper finds a sealed letter washed ashore addressed to her late brother, she follows its trail across three islands and uncovers a secret the village has kept for forty years.",
    "genres": [{"name": "Drama"}, {"name": "Mystery"}], "runtime": 118, "release_date": "2024-09-12",
    "status": "Released", "vote_average": 7.6, "vote_count": 1840,
    "production_companies": [{"name": "Northlight Films"}, {"name": "Saltwater Pictures"}],
    "credits": {"cast": [{"id": 10 + i, "name": n, "character": roles[i], "profile_path": f"/p{i+1}.jpg" if i != 5 else None} for i, n in enumerate(people)],
                "crew": [{"id": 1, "name": "Ingrid Halvorsen", "job": "Director"}, {"id": 2, "name": "Ingrid Halvorsen", "job": "Screenplay"}, {"id": 3, "name": "Felix Ward", "job": "Screenplay"}]},
    "videos": {"results": [
        {"site": "YouTube", "key": "aaa", "type": "Trailer", "official": True, "iso_639_1": "en", "name": "Official Trailer", "published_at": "2024-07-01"},
        {"site": "YouTube", "key": "bbb", "type": "Teaser", "official": True, "iso_639_1": "en", "name": "Teaser", "published_at": "2024-03-01"},
        {"site": "YouTube", "key": "ccc", "type": "Trailer", "official": True, "iso_639_1": "en", "name": "Final Trailer", "published_at": "2024-08-20"}]},
    "images": {"logos": [{"file_path": "/logo.png", "iso_639_1": "en", "vote_average": 5}], "backdrops": [{"file_path": "/bd.jpg", "iso_639_1": None}]},
    "recommendations": {"results": [{"id": 600 + i, "title": t, "release_date": f"20{10+i}-01-01", "poster_path": f"/s{i+1}.jpg"} for i, t in enumerate(["Low Tide", "The Keeper", "North Light", "Salt", "Undertow", "Harbour"])]},
    "external_ids": {"imdb_id": MOVIE},
    "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [{"certification": "PG-13", "type": 3}]}]},
}
mdb = {"ratings": [{"source": "imdb", "value": 7.9, "score": 79, "votes": 48211}, {"source": "tomatoes", "value": 91, "score": 91},
                   {"source": "popcorn", "value": 84, "score": 84}, {"source": "metacritic", "value": 78, "score": 78},
                   {"source": "letterboxd", "value": 3.8, "score": 76}]}
omdb = {"Response": "True", "imdbID": MOVIE, "imdbRating": "7.9", "Awards": "Won 2 BAFTA awards. 14 wins & 31 nominations total"}

class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def j(self, obj, code=200):
        b = json.dumps(obj).encode(); self.send_response(code)
        self.send_header("content-type", "application/json"); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self):
        p = urlparse(self.path).path
        if p.startswith("/img/"):
            name = p.rsplit("/", 1)[1]
            f = os.path.join(ROOT, "img", name)
            if not os.path.exists(f): return self.j({}, 404)
            b = open(f, "rb").read(); self.send_response(200)
            self.send_header("content-type", "image/png" if f.endswith("png") else "image/jpeg"); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b); return
        routes = {
            "/manifest.json": manifest, "/catalog/movie/top.json": catalog,
            f"/meta/movie/{MOVIE}.json": {"meta": preview(MOVIE, "Driftwood")},
            f"/meta/movie/{SIM}.json": {"meta": preview(SIM, "Low Tide")},
            f"/stream/movie/{MOVIE}.json": {"streams": [{"name": "Fixture\n1080p", "title": "Driftwood.2024.1080p.WEB.mkv", "url": f"{B}/img/bd.jpg"}]},
            f"/stream/movie/{SIM}.json": {"streams": []},
            f"/tmdb/find/{MOVIE}": {"movie_results": [{"id": 501}], "tv_results": []},
            "/tmdb/movie/501": tmdb_movie,
            "/tmdb/movie/600/external_ids": {"imdb_id": SIM},
            f"/tmdb/find/{SIM}": {"movie_results": [], "tv_results": []},
            f"/mdb/imdb/movie/{MOVIE}": mdb, "/omdb/": omdb,
        }
        if p in routes: return self.j(routes[p])
        return self.j({"error": "not found"}, 404)

ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
