# Metadata E2E fixture

`e2e_server.py PORT ROOT` serves a one-catalog add-on plus fake TMDB, OMDb
and MDBList endpoints (fictional titles and people). Images are read from
`ROOT/img/` (any JPEG/PNG names the script references; missing ones 404,
which the app handles).

```sh
python3 crates/meta/fixtures/e2e_server.py 8765 /tmp/e2e/www &
target/debug/devtool --data-dir /tmp/e2e/data addon install http://127.0.0.1:8765/manifest.json
MP_DATA_DIR=/tmp/e2e/data MP_META_ENDPOINT=http://127.0.0.1:8765 \
MP_TMDB_KEY=test MP_OMDB_KEY=test MP_MDBLIST_KEY=test target/debug/app-desktop
```
