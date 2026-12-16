//! Developer CLI.
//!
//!   devtool manifest <manifest-url>
//!   devtool catalog  <manifest-url> <type> <catalog-id>

use anyhow::{Context, bail};
use mp_addons::AddonClient;

const USAGE: &str = "usage:\n  devtool manifest <manifest-url>\n  devtool catalog <manifest-url> <type> <catalog-id>";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["manifest", url] => {
            let manifest = AddonClient::new(url)?.manifest().await.context("fetching manifest")?;
            println!("{}", serde_json::to_string_pretty(&manifest)?);
        }
        ["catalog", url, type_, id] => {
            let catalog = AddonClient::new(url)?.catalog(type_, id).await.context("fetching catalog")?;
            for m in &catalog.metas {
                match &m.release_info {
                    Some(year) => println!("{}  ({year})  [{}]", m.name, m.id),
                    None => println!("{}  [{}]", m.name, m.id),
                }
            }
            eprintln!("{} items", catalog.metas.len());
        }
        _ => bail!("{USAGE}"),
    }
    Ok(())
}
