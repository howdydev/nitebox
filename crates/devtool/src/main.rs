//! Developer CLI for poking at add-ons.
//!
//! Single add-on (by URL):
//!   devtool manifest <manifest-url>
//!   devtool catalog  <manifest-url> <type> <catalog-id>
//!
//! Installed add-ons (stored in the data dir):
//!   devtool addon install <manifest-url> [--reject-duplicate]
//!   devtool addon list
//!   devtool addon remove|enable|disable <id>
//!   devtool addon move <id> <position>
//!
//! Aggregated across enabled add-ons:
//!   devtool catalog <type> [<catalog-id>] [--search <text>]
//!   devtool meta <type> <id>
//!   devtool streams <type> <id> [--cached <hash,..>] [--codecs hevc,av1,h264]
//!   devtool subtitles <type> <id>
//!
//! Global options: --data-dir <dir>, --no-cache, --timeout <seconds>.

use anyhow::{Context, bail};
use mp_addons::ranking::VideoCodec;
use mp_addons::{
    AddonClient, AddonManager, Aggregated, Aggregator, CachePolicy, InstallOutcome, MetaPreview,
    OnDuplicate, RankingConfig, ResponseCache, StreamSource, rank_by,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

const USAGE: &str = "\
usage: devtool [--data-dir <dir>] [--no-cache] [--timeout <secs>] <command>

single add-on:
  manifest <manifest-url>
  catalog <manifest-url> <type> <catalog-id>

installed add-ons:
  addon install <manifest-url> [--reject-duplicate]
  addon list
  addon remove|enable|disable <id>
  addon move <id> <position>

aggregated over enabled add-ons:
  catalog <type> [<catalog-id>] [--search <text>]
  meta <type> <id>
  streams <type> <id> [--cached <hash,..>] [--codecs hevc,av1,h264]
  subtitles <type> <id>

data dir defaults to the user's local app data folder (media-player).";

/// Options pulled out of the positional arguments.
#[derive(Default)]
struct Opts {
    data_dir: Option<PathBuf>,
    no_cache: bool,
    timeout: Option<Duration>,
    reject_duplicate: bool,
    search: Option<String>,
    cached: HashSet<String>,
    codecs: Option<Vec<VideoCodec>>,
}

fn parse_args(args: Vec<String>) -> anyhow::Result<(Opts, Vec<String>)> {
    let mut opts = Opts::default();
    let mut pos = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().with_context(|| format!("{name} needs a value"));
        match a.as_str() {
            "--data-dir" => opts.data_dir = Some(value("--data-dir")?.into()),
            "--no-cache" => opts.no_cache = true,
            "--reject-duplicate" => opts.reject_duplicate = true,
            "--timeout" => {
                let secs: f64 = value("--timeout")?
                    .parse()
                    .context("--timeout takes seconds")?;
                opts.timeout =
                    Some(Duration::try_from_secs_f64(secs).context("--timeout takes seconds")?);
            }
            "--search" => opts.search = Some(value("--search")?),
            "--cached" => opts.cached.extend(
                value("--cached")?
                    .split(',')
                    .map(|h| h.trim().to_ascii_lowercase()),
            ),
            "--codecs" => {
                let list = value("--codecs")?;
                let codecs = list
                    .split(',')
                    .map(|c| VideoCodec::parse(c).with_context(|| format!("unknown codec `{c}`")))
                    .collect::<anyhow::Result<_>>()?;
                opts.codecs = Some(codecs);
            }
            "-h" | "--help" => bail!("{USAGE}"),
            s if s.starts_with("--") => bail!("unknown option {s}\n\n{USAGE}"),
            _ => pos.push(a),
        }
    }
    Ok((opts, pos))
}

/// `%LOCALAPPDATA%\media-player` on Windows, the XDG data dir elsewhere.
fn default_data_dir() -> anyhow::Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("no local data directory; pass --data-dir")?
        .join("media-player"))
}

fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let (opts, args) = parse_args(std::env::args().skip(1).collect())?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    // Commands that talk to one add-on directly and need no data dir.
    match args.as_slice() {
        ["manifest", url] => {
            let manifest = AddonClient::new(url)?
                .manifest()
                .await
                .context("fetching manifest")?;
            println!("{}", serde_json::to_string_pretty(&manifest)?);
            return Ok(());
        }
        ["catalog", url, type_, id] if is_url(url) => {
            let catalog = AddonClient::new(url)?
                .catalog(type_, id)
                .await
                .context("fetching catalog")?;
            for m in &catalog.metas {
                print_meta_preview(m);
            }
            eprintln!("{} items", catalog.metas.len());
            return Ok(());
        }
        [] => bail!("{USAGE}"),
        _ => {}
    }

    let data_dir = match &opts.data_dir {
        Some(d) => d.clone(),
        None => default_data_dir()?,
    };
    let http = reqwest::Client::new();
    let mut mgr = AddonManager::open(&data_dir, http.clone())
        .with_context(|| format!("opening add-on list in {}", data_dir.display()))?;
    let mut agg = Aggregator::new(http);
    if let Some(t) = opts.timeout {
        agg = agg.with_timeout(t);
    }
    if !opts.no_cache {
        agg = agg.with_cache(ResponseCache::new(
            data_dir.join("cache"),
            CachePolicy::default(),
        ));
    }

    match args.as_slice() {
        ["addon", "install", url] => {
            let policy = if opts.reject_duplicate {
                OnDuplicate::Reject
            } else {
                OnDuplicate::Update
            };
            let (id, outcome) = mgr.install(url, policy).await?;
            let m = &mgr.get(&id).expect("just installed").manifest;
            let label = format!("{} {} ({})", m.name, m.version, m.id);
            match outcome {
                InstallOutcome::Installed => println!("installed {label}"),
                InstallOutcome::Updated { previous_version } => {
                    println!("updated {label} (was {previous_version})")
                }
            }
        }
        ["addon", "list"] => {
            if mgr.addons().is_empty() {
                println!("no add-ons installed (data dir: {})", data_dir.display());
            }
            for (i, a) in mgr.addons().iter().enumerate() {
                let m = &a.manifest;
                let resources: Vec<_> = m.resources.iter().map(|r| r.name()).collect();
                println!(
                    "{:>2}. [{}] {} {} ({})\n      {}\n      resources: {}  types: {}  catalogs: {}",
                    i + 1,
                    if a.enabled { "on " } else { "off" },
                    m.name,
                    m.version,
                    m.id,
                    a.transport_url,
                    resources.join(","),
                    m.types.join(","),
                    m.catalogs.len()
                );
            }
        }
        ["addon", "remove", id] => {
            let a = mgr.uninstall(id)?;
            println!("removed {} ({})", a.manifest.name, a.id());
        }
        ["addon", "enable", id] => {
            mgr.set_enabled(id, true)?;
            println!("enabled {id}");
        }
        ["addon", "disable", id] => {
            mgr.set_enabled(id, false)?;
            println!("disabled {id}");
        }
        ["addon", "move", id, pos] => {
            let pos: usize = pos.parse().context("position is a number starting at 1")?;
            mgr.move_to(id, pos.saturating_sub(1))?;
            println!("moved {id} to position {}", pos.max(1));
        }
        ["catalog", type_, rest @ ..] if rest.len() <= 1 => {
            let extra: Vec<(&str, &str)> = opts
                .search
                .as_deref()
                .map(|s| ("search", s))
                .into_iter()
                .collect();
            let r = agg
                .catalogs(mgr.addons(), type_, rest.first().copied(), &extra)
                .await;
            for t in &r.results {
                let page = &t.value;
                let name = page.catalog_name.as_deref().unwrap_or(&page.catalog_id);
                println!(
                    "== {} / {} [{}] ({} items)",
                    t.addon_name,
                    name,
                    page.catalog_id,
                    page.metas.len()
                );
                for m in &page.metas {
                    print!("   ");
                    print_meta_preview(m);
                }
            }
            report(&r);
        }
        ["meta", type_, id] => {
            let r = agg.meta(mgr.addons(), type_, id).await;
            for t in &r.results {
                let m = &t.value;
                println!("== {} ({})", t.addon_name, t.addon_id);
                println!("{} [{}]", m.name, m.id);
                for (k, v) in [
                    ("released", &m.release_info),
                    ("runtime", &m.runtime),
                    ("description", &m.description),
                ] {
                    if let Some(v) = v {
                        println!("  {k}: {v}");
                    }
                }
                if !m.genres.is_empty() {
                    println!("  genres: {}", m.genres.join(", "));
                }
                if !m.videos.is_empty() {
                    println!("  videos: {}", m.videos.len());
                    for v in m.videos.iter().take(5) {
                        let se = match (v.season, v.episode) {
                            (Some(s), Some(e)) => format!("S{s:02}E{e:02} "),
                            _ => String::new(),
                        };
                        println!("    {se}{} [{}]", v.title.as_deref().unwrap_or("-"), v.id);
                    }
                }
            }
            report(&r);
        }
        ["streams", type_, id] => {
            let r = agg.streams(mgr.addons(), type_, id).await;
            let config = match &opts.codecs {
                Some(c) => RankingConfig {
                    codec_preference: c.clone(),
                },
                None => RankingConfig::default(),
            };
            let ranked = rank_by(r.flatten_streams(), |s| &s.stream, &opts.cached, &config);
            for (i, rs) in ranked.iter().enumerate() {
                let s = &rs.item.stream;
                let label = [&s.name, &s.title, &s.description]
                    .into_iter()
                    .flatten()
                    .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect::<Vec<_>>()
                    .join(" | ");
                let kind = match &s.source {
                    StreamSource::Url { .. } => "url",
                    StreamSource::Torrent { .. } => "torrent",
                    StreamSource::YouTube { .. } => "youtube",
                    StreamSource::External { .. } => "external",
                };
                let badges = rs.attrs.badges();
                let badges = if badges.is_empty() {
                    String::new()
                } else {
                    format!("[{}] ", badges.join("] ["))
                };
                println!("{:>3}. {badges}{kind} via {}", i + 1, rs.item.addon_id);
                println!("       {label}");
            }
            if ranked.is_empty() {
                println!("no streams");
            }
            report(&r);
        }
        ["subtitles", type_, id] => {
            let r = agg.subtitles(mgr.addons(), type_, id, &[]).await;
            for t in &r.results {
                for s in &t.value {
                    println!("{:<4} {}  ({})", s.lang, s.url, t.addon_id);
                }
            }
            report(&r);
        }
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

fn print_meta_preview(m: &MetaPreview) {
    match &m.release_info {
        Some(year) => println!("{}  ({year})  [{}]", m.name, m.id),
        None => println!("{}  [{}]", m.name, m.id),
    }
}

/// Print per-add-on errors and a summary line to stderr.
fn report<T>(r: &Aggregated<T>) {
    for e in &r.errors {
        eprintln!("error: {e}");
    }
    eprintln!(
        "{} add-on response(s), {} error(s)",
        r.results.len(),
        r.errors.len()
    );
    if r.results.is_empty() && r.errors.is_empty() {
        eprintln!("no enabled add-on supports this request (see `devtool addon list`)");
    }
}
