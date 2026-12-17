-- Cached TMDB answers for the built-in Nitebox catalog (public metadata
-- only: titles, artwork, episodes). Keyed by request path and parameters,
-- never by an API key or a user.
CREATE TABLE tmdb_cache (
    key TEXT PRIMARY KEY,
    body TEXT NOT NULL,
    fetched_at BIGINT NOT NULL
);
CREATE INDEX tmdb_cache_fetched ON tmdb_cache(fetched_at);
