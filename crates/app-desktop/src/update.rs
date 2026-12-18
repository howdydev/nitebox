//! App updates from GitHub Releases, on their own thread.
//!
//! A check asks GitHub for the latest release of the repository and
//! compares its tag (`v0.2.0`) with this build. Installing downloads the
//! release's `Nitebox-Setup-*.exe` (Android: see `latest` and `launch`), checks its size and SHA-256 (GitHub lists
//! one for each asset), and runs it silently; the installer upgrades in
//! place, keeps user data and starts Nitebox again. Nothing about the user is
//! sent: only the request for the latest release.
//!
//! The repository must be public (or the release assets otherwise
//! downloadable without signing in) for this to work.

use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

/// `owner/name` of the repository whose releases are checked. A build can
/// point elsewhere with `NITEBOX_UPDATE_REPO`.
pub const REPO: &str = match option_env!("NITEBOX_UPDATE_REPO") {
    Some(r) => r,
    None => "howdydev/nitebox",
};

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// "0.2.0", without the "v".
    pub version: String,
    /// Release notes (markdown), possibly empty.
    pub notes: String,
    /// The release page.
    pub page: String,
    pub asset_url: String,
    pub asset_name: String,
    pub size: u64,
    /// "sha256:<hex>" when GitHub lists one.
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    /// Bytes so far, and the total.
    Downloading(u64, u64),
    /// The installer is running; the app should close.
    Installing,
    Failed(String),
}

impl Status {
    /// One line for Settings > About.
    pub fn describe(&self) -> String {
        match self {
            Status::Idle => "Updates come from the project's GitHub releases".into(),
            Status::Checking => "Checking for updates…".into(),
            Status::UpToDate => "You have the latest version".into(),
            Status::Available(r) => format!("Nitebox {} is available", r.version),
            Status::Downloading(done, total) if *total > 0 => {
                format!("Downloading the update… {}%", done * 100 / total)
            }
            Status::Downloading(..) => "Downloading the update…".into(),
            Status::Installing => "Installing the update…".into(),
            Status::Failed(e) => format!("Update failed: {e}"),
        }
    }
}

pub enum Request {
    /// Look for a newer release. `quiet`: a failure is logged, not shown
    /// (the check on start).
    Check {
        quiet: bool,
    },
    Install(Release),
}

/// Whether the app can update itself here. Linux builds are updated by the
/// package manager (Flatpak, AUR, .deb) or by a new AppImage instead.
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "android"));

pub fn spawn() -> (std_mpsc::Sender<Request>, std_mpsc::Receiver<Status>) {
    let (req_tx, req_rx) = std_mpsc::channel::<Request>();
    let (ev_tx, ev_rx) = std_mpsc::channel::<Status>();
    std::thread::Builder::new()
        .name("updates".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::warn!("update thread: {e}");
                    return;
                }
            };
            let http = match reqwest::Client::builder()
                .user_agent(concat!("Nitebox/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(10))
                .build()
            {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!("update client: {e}");
                    return;
                }
            };
            while let Ok(r) = req_rx.recv() {
                match r {
                    Request::Check { quiet } => {
                        if !quiet {
                            let _ = ev_tx.send(Status::Checking);
                        }
                        let status = match rt.block_on(latest(&http)) {
                            Ok(Some(rel))
                                if cfg!(target_os = "android")
                                    || is_newer(&rel.version, env!("CARGO_PKG_VERSION")) =>
                            {
                                Status::Available(rel)
                            }
                            Ok(_) => Status::UpToDate,
                            Err(e) => {
                                tracing::info!("update check: {e}");
                                if quiet {
                                    Status::Idle
                                } else {
                                    Status::Failed(e)
                                }
                            }
                        };
                        if !(quiet && status == Status::UpToDate) {
                            let _ = ev_tx.send(status);
                        }
                    }
                    Request::Install(rel) => {
                        let status = match rt.block_on(download(&http, &rel, &ev_tx)) {
                            Ok(path) => match launch(&path) {
                                Ok(()) => Status::Installing,
                                Err(e) => Status::Failed(e),
                            },
                            Err(e) => Status::Failed(e),
                        };
                        if let Status::Failed(e) = &status {
                            tracing::warn!("update install: {e}");
                        }
                        let _ = ev_tx.send(status);
                    }
                }
            }
        })
        .expect("spawn update thread");
    (req_tx, ev_rx)
}

/// Android: the newest build of main, on the "android-latest" pre-release,
/// if it isn't this build (one APK per ABI). Builds are told apart by commit: CI compiles
/// `GITHUB_SHA` in; a local build never offers updates.
#[cfg(target_os = "android")]
async fn latest(http: &reqwest::Client) -> Result<Option<Release>, String> {
    let Some(mine) = option_env!("GITHUB_SHA") else {
        return Ok(None);
    };
    let get = |path: String| {
        http.get(format!("https://api.github.com/repos/{REPO}/{path}"))
            .header("Accept", "application/vnd.github+json")
            .timeout(Duration::from_secs(20))
            .send()
    };
    let r = get("git/ref/tags/android-latest".into())
        .await
        .map_err(|e| format!("couldn't reach GitHub ({e})"))?;
    if !r.status().is_success() {
        return Err(format!("GitHub answered {}", r.status().as_u16()));
    }
    let v: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
    let Some(sha) = v["object"]["sha"].as_str() else {
        return Ok(None);
    };
    if sha.eq_ignore_ascii_case(mine) {
        return Ok(None);
    }
    let r = get("releases/tags/android-latest".into())
        .await
        .map_err(|e| format!("couldn't reach GitHub ({e})"))?;
    if !r.status().is_success() {
        return Err(format!("GitHub answered {}", r.status().as_u16()));
    }
    let v: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
    // The APK for the ABI this build runs as (what the device installed).
    // Older builds published nitebox-android-<abi>.apk; accept both.
    let names: [&str; 2] = if cfg!(target_arch = "aarch64") {
        [
            "Nitebox-AndroidTV-64bit.apk",
            "nitebox-android-arm64-v8a.apk",
        ]
    } else {
        [
            "Nitebox-AndroidTV-32bit.apk",
            "nitebox-android-armeabi-v7a.apk",
        ]
    };
    let assets = v["assets"].as_array();
    let Some(asset) = names
        .iter()
        .find_map(|n| assets.and_then(|a| a.iter().find(|a| a["name"].as_str() == Some(*n))))
    else {
        return Ok(None);
    };
    let want = asset["name"].as_str().unwrap_or(names[0]);
    Ok(Some(Release {
        version: format!("build {}", &sha[..7.min(sha.len())]),
        notes: v["body"].as_str().unwrap_or_default().to_owned(),
        page: v["html_url"].as_str().unwrap_or_default().to_owned(),
        asset_url: asset["browser_download_url"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        asset_name: want.to_owned(),
        size: asset["size"].as_u64().unwrap_or(0),
        digest: asset["digest"].as_str().map(str::to_owned),
    }))
}

/// The latest published release, if it has a Windows installer.
#[cfg(not(target_os = "android"))]
async fn latest(http: &reqwest::Client) -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let resp = http
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("couldn't reach GitHub ({e})"))?;
    match resp.status().as_u16() {
        200 => {}
        // No release yet, or the repository isn't public.
        404 => return Err("no published release found".into()),
        403 | 429 => return Err("GitHub is limiting requests, try again later".into()),
        s => return Err(format!("GitHub answered {s}")),
    }
    let v: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("unexpected answer from GitHub ({e})"))?;
    Ok(parse_release(&v))
}

fn parse_release(v: &serde_json::Value) -> Option<Release> {
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let tag = v["tag_name"].as_str()?;
    let version = tag.trim_start_matches(['v', 'V']).to_owned();
    let asset = v["assets"].as_array()?.iter().find(|a| {
        a["name"].as_str().is_some_and(|n| {
            let n = n.to_ascii_lowercase();
            n.starts_with("nitebox-setup") && n.ends_with(".exe")
        })
    })?;
    Some(Release {
        version,
        notes: v["body"].as_str().unwrap_or_default().to_owned(),
        page: v["html_url"].as_str().unwrap_or_default().to_owned(),
        asset_url: asset["browser_download_url"].as_str()?.to_owned(),
        asset_name: asset["name"].as_str()?.to_owned(),
        size: asset["size"].as_u64().unwrap_or(0),
        digest: asset["digest"].as_str().map(str::to_owned),
    })
}

/// Whether `candidate` ("1.2.10") is newer than `current` ("1.2.9").
/// Pre-release suffixes ("-beta.1") are ignored.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.split(['-', '+'])
            .next()
            .unwrap_or_default()
            .split('.')
            .map(|p| p.trim().parse().unwrap_or(0))
            .collect()
    }
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// Download the installer to the temp folder and check it.
async fn download(
    http: &reqwest::Client,
    rel: &Release,
    ev: &std_mpsc::Sender<Status>,
) -> Result<PathBuf, String> {
    // Only ever a plain file name in the temp folder.
    let name: String = rel
        .asset_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let dir = if cfg!(target_os = "android") {
        std::env::var_os("MP_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    } else {
        std::env::temp_dir()
    };
    let path = dir.join(if name.is_empty() {
        "Nitebox-Setup.exe".to_owned()
    } else {
        name
    });
    let _ = ev.send(Status::Downloading(0, rel.size));
    let mut resp = http
        .get(&rel.asset_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("download failed ({e})"))?;
    let total = resp.content_length().unwrap_or(rel.size);
    let mut data = Vec::with_capacity(total as usize);
    let mut last = Instant::now();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("download failed ({e})"))?
    {
        data.extend_from_slice(&chunk);
        if last.elapsed() > Duration::from_millis(250) {
            last = Instant::now();
            let _ = ev.send(Status::Downloading(data.len() as u64, total));
        }
    }
    if rel.size > 0 && data.len() as u64 != rel.size {
        return Err("the download was incomplete".into());
    }
    if let Some(want) = rel
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
    {
        let got = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        if !got.eq_ignore_ascii_case(want) {
            return Err("the download didn't match its checksum".into());
        }
    }
    std::fs::write(&path, &data).map_err(|e| format!("saving the installer: {e}"))?;
    Ok(path)
}

/// Run the installer silently. It closes Nitebox if needed, upgrades in
/// place and starts it again (`/RELAUNCH=1`, see installer/nitebox.iss).
#[cfg(windows)]
fn launch(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let verb = wide("open".as_ref());
    let file = wide(path.as_os_str());
    let params =
        wide("/SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /RELAUNCH=1".as_ref());
    // ShellExecute (not CreateProcess) so Windows can ask for elevation:
    // the installer writes to Program Files.
    // SAFETY: all strings are NUL-terminated and live across the call.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if r as usize > 32 {
        Ok(())
    } else {
        Err(format!(
            "couldn't start the installer (error {})",
            r as usize
        ))
    }
}

/// Android: copy the APK into Downloads (MediaStore, so the installer may
/// read it without a FileProvider) and open the system installer; the user
/// presses Install. The first time, Android asks to allow installs from
/// Nitebox instead.
#[cfg(target_os = "android")]
fn launch(path: &std::path::Path) -> Result<(), String> {
    android_install(path).map_err(|e| e.to_string())
}

#[cfg(target_os = "android")]
fn android_install(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use jni::objects::{JObject, JValue};
    use std::io::Read;
    const MIME: &str = "application/vnd.android.package-archive";
    let ctx = ndk_context::android_context();
    // SAFETY: the VM and activity pointers come from the NativeActivity glue
    // and stay valid for the life of the process.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let sdk = env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
            .i()?;
        let new_task = 0x1000_0000;
        // Below Android 8, "unknown sources" is one system setting.
        if sdk >= 26 {
            install_permission(&mut env, &activity, new_task)?;
        }
        if sdk < 29 {
            // Android 8-9 (Fire TV): no MediaStore Downloads.
            let err = crate::android::exo::install_legacy(&path.to_string_lossy());
            return if err.is_empty() {
                Ok(())
            } else {
                Err(err.into())
            };
        }
        // Downloads/nitebox-update.apk through MediaStore.
        let resolver = env
            .call_method(
                &activity,
                "getContentResolver",
                "()Landroid/content/ContentResolver;",
                &[],
            )?
            .l()?;
        let values = env.new_object("android/content/ContentValues", "()V", &[])?;
        for (k, v) in [("_display_name", "nitebox-update.apk"), ("mime_type", MIME)] {
            let (k, v) = (env.new_string(k)?, env.new_string(v)?);
            env.call_method(
                &values,
                "put",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&k), JValue::Object(&v)],
            )?;
        }
        let downloads = env
            .get_static_field(
                "android/provider/MediaStore$Downloads",
                "EXTERNAL_CONTENT_URI",
                "Landroid/net/Uri;",
            )?
            .l()?;
        let uri = env
            .call_method(
                &resolver,
                "insert",
                "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
                &[JValue::Object(&downloads), JValue::Object(&values)],
            )?
            .l()?;
        if uri.is_null() {
            return Err("couldn't save the update to Downloads".into());
        }
        let out = env
            .call_method(
                &resolver,
                "openOutputStream",
                "(Landroid/net/Uri;)Ljava/io/OutputStream;",
                &[JValue::Object(&uri)],
            )?
            .l()?;
        let mut file = std::fs::File::open(path)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let arr = env.byte_array_from_slice(&buf[..n])?;
            env.call_method(
                &out,
                "write",
                "([BII)V",
                &[JValue::Object(&arr), JValue::Int(0), JValue::Int(n as i32)],
            )?;
            env.delete_local_ref(arr)?;
        }
        env.call_method(&out, "close", "()V", &[])?;
        let _ = std::fs::remove_file(path);
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&action)],
        )?;
        let mime = env.new_string(MIME)?;
        env.call_method(
            &intent,
            "setDataAndType",
            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&uri), JValue::Object(&mime)],
        )?;
        // FLAG_GRANT_READ_URI_PERMISSION | FLAG_ACTIVITY_NEW_TASK
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(1 | new_task)],
        )?;
        env.call_method(
            &activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )?;
        Ok(())
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    result
}

/// Android 8+: send the user to "install unknown apps" for Nitebox first.
#[cfg(target_os = "android")]
fn install_permission(
    env: &mut jni::JNIEnv,
    activity: &jni::objects::JObject,
    new_task: i32,
) -> Result<(), Box<dyn std::error::Error>> {
    use jni::objects::JValue;
    let pm = env
        .call_method(
            activity,
            "getPackageManager",
            "()Landroid/content/pm/PackageManager;",
            &[],
        )?
        .l()?;
    let allowed = env
        .call_method(&pm, "canRequestPackageInstalls", "()Z", &[])?
        .z()?;
    if !allowed {
        let pkg = env
            .call_method(activity, "getPackageName", "()Ljava/lang/String;", &[])?
            .l()?;
        let pkg = jni::objects::JString::from(pkg);
        let pkg: String = env.get_string(&pkg)?.into();
        let uri_s = env.new_string(format!("package:{pkg}"))?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&uri_s)],
            )?
            .l()?;
        let action = env.new_string("android.settings.MANAGE_UNKNOWN_APP_SOURCES")?;
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;Landroid/net/Uri;)V",
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(new_task)],
        )?;
        env.call_method(
            activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )?;
        return Err(
            "allow Nitebox to install apps (the setting just opened), then press Update again"
                .into(),
        );
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "android")))]
fn launch(path: &std::path::Path) -> Result<(), String> {
    Err(format!(
        "updates install on Windows only; the installer is at {}",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-beta.1", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn release_needs_an_installer() {
        let v = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/x/y/releases/tag/v0.2.0",
            "body": "Notes",
            "assets": [
                {"name": "nitebox-windows.zip", "browser_download_url": "https://a/zip", "size": 1},
                {"name": "Nitebox-Setup-0.2.0.exe", "browser_download_url": "https://a/exe", "size": 5, "digest": "sha256:ab"}
            ]
        });
        let r = parse_release(&v).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.asset_url, "https://a/exe");
        assert_eq!(r.digest.as_deref(), Some("sha256:ab"));
        let none = serde_json::json!({"tag_name": "v1", "assets": []});
        assert!(parse_release(&none).is_none());
    }
}
