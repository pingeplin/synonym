//! Drive API side of `scripts/e2e.sh` (spec 2611.0006, L1–L6). Writes only inside
//! `/mydrive/hm-test-<16 hex>/`, deletes with `permanent=false`, and logs out on every exit.
//!
//! Reads HM_TEST_ACCOUNT, HM_TEST_PASSWORD, HM_TEST_BASE_URL, HM_TEST_CERT_SHA256 from the environment.
//! With HM_E2E_RELAY_FILE, every connection goes through the HostApp relay that file names (spec 2611.0008).
//! Usage: e2e-drive views | mkdir <dir> | upload <dir> <local> <name> | ls <dir> | cat <dir> <name> <dest> | rmdir <dir>
//!        | time-upload <dir> <local> <name> | time-cat <dir> <name> <dest>
//! The time-* commands also print `elapsed_ms=<n>` for the upload or download call alone.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use drive_model::{
    DriveError, DriveRead, DriveWrite, FileId, Item, Progress, TaskOutcome, UploadJournal, UploadKey, UploadRequest,
    ViewKind,
};
use secrecy::SecretString;
use syn_ffi::ConnectorTransport;
use syno_connect::{RelayPolicy, Target};
use syno_drive::{Credentials, DriveClient, DriveConfig, Session, SystemClock, Transport};

#[derive(Default)]
struct MemJournal(Mutex<HashMap<UploadKey, String>>);

impl UploadJournal for MemJournal {
    fn load(&self, key: &UploadKey) -> Result<Option<String>, DriveError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn save(&self, key: &UploadKey, tmp_id: &str) -> Result<(), DriveError> {
        self.0.lock().unwrap().insert(key.clone(), tmp_id.to_owned());
        Ok(())
    }
    fn remove(&self, key: &UploadKey) -> Result<(), DriveError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

struct Silent;

impl Progress for Silent {
    fn update(&self, _: u64, _: u64) {}
    fn is_cancelled(&self) -> bool {
        false
    }
}

fn var(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("{name} is not set"))
}

/// The only folders this tool writes to.
fn test_folder(name: &str) -> Result<&str, String> {
    let hex = name.strip_prefix("hm-test-").unwrap_or_default();
    if hex.len() == 16 && hex.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
        Ok(name)
    } else {
        Err(format!("refusing a folder that is not hm-test-<16 hex>: {name}"))
    }
}

fn arg(args: &[String], i: usize) -> Result<&str, String> {
    args.get(i).map(String::as_str).ok_or_else(|| "missing argument".to_owned())
}

async fn connect() -> Result<DriveClient, String> {
    let url = url::Url::parse(&var("HM_TEST_BASE_URL")?).map_err(|_| "HM_TEST_BASE_URL is not a URL".to_owned())?;
    let host = url.host_str().ok_or("HM_TEST_BASE_URL has no host")?.to_owned();
    let port = url.port_or_known_default().ok_or("HM_TEST_BASE_URL has no port")?;
    let digits: String = var("HM_TEST_CERT_SHA256")?.chars().filter(char::is_ascii_hexdigit).collect();
    let sha: [u8; 32] =
        hex::decode(digits).ok().and_then(|b| b.try_into().ok()).ok_or("HM_TEST_CERT_SHA256 is not 32 hex bytes")?;
    let target = Target::Direct { host, port, trusted_sha256: Some(sha) };
    let relay_file = std::env::var_os("HM_E2E_RELAY_FILE").map(PathBuf::from);
    let transport: Arc<dyn Transport> = Arc::new(ConnectorTransport::new(target, RelayPolicy::Deny, relay_file));
    let credentials = Credentials {
        account: var("HM_TEST_ACCOUNT")?,
        password: SecretString::from(var("HM_TEST_PASSWORD")?),
        device: None,
    };
    let (session, _) = Session::connect(transport, credentials, None).await.map_err(|e| format!("login: {e}"))?;
    Ok(DriveClient::new(session, DriveConfig::default(), Arc::new(SystemClock)))
}

async fn my_drive(client: &DriveClient) -> Result<FileId, String> {
    let views = client.list_views().await.map_err(|e| e.to_string())?;
    views.into_iter().find(|v| v.kind == ViewKind::MyDrive).map(|v| v.root).ok_or_else(|| "no My Drive".to_owned())
}

async fn child(client: &DriveClient, parent: &FileId, name: &str) -> Result<Item, String> {
    let children = client.list(parent).await.map_err(|e| e.to_string())?;
    children.into_iter().find(|c| c.name == name).ok_or_else(|| format!("{name} not found"))
}

async fn test_dir(client: &DriveClient, name: &str) -> Result<FileId, String> {
    let root = my_drive(client).await?;
    Ok(child(client, &root, test_folder(name)?).await?.file_id)
}

/// `<dir> <local> <name>`; finds the folder.
async fn upload_request(client: &DriveClient, args: &[String]) -> Result<UploadRequest, String> {
    Ok(UploadRequest {
        local_path: PathBuf::from(arg(args, 2)?),
        parent: test_dir(client, arg(args, 1)?).await?,
        name: arg(args, 3)?.to_owned(),
        modified_time: 1_700_000_000,
    })
}

/// `<dir> <name> <dest>`; finds the file.
async fn download_target(client: &DriveClient, args: &[String]) -> Result<(Item, PathBuf), String> {
    let dir = test_dir(client, arg(args, 1)?).await?;
    let item = child(client, &dir, arg(args, 2)?).await?;
    Ok((item, PathBuf::from(arg(args, 3)?)))
}

async fn command(client: &DriveClient, args: &[String]) -> Result<(), String> {
    match arg(args, 0)? {
        "views" => {
            for view in client.list_views().await.map_err(|e| e.to_string())? {
                println!("{}", view.name);
            }
        }
        "mkdir" => {
            let name = test_folder(arg(args, 1)?)?;
            let root = my_drive(client).await?;
            client.create_folder(&root, name).await.map_err(|e| e.to_string())?;
        }
        "upload" => {
            let request = upload_request(client, args).await?;
            let item = client.upload(request, &MemJournal::default(), &Silent).await.map_err(|e| e.to_string())?;
            println!("{}", item.file_id);
        }
        "time-upload" => {
            let request = upload_request(client, args).await?;
            let started = Instant::now();
            let result = client.upload(request, &MemJournal::default(), &Silent).await;
            println!("elapsed_ms={}", started.elapsed().as_millis());
            println!("{}", result.map_err(|e| e.to_string())?.file_id);
        }
        "ls" => {
            let dir = test_dir(client, arg(args, 1)?).await?;
            for item in client.list(&dir).await.map_err(|e| e.to_string())? {
                println!("{}\t{}\t{}", item.file_id, item.name, item.size);
            }
        }
        "cat" => {
            let (item, dest) = download_target(client, args).await?;
            client.download(&item.file_id, &dest, &Silent).await.map_err(|e| e.to_string())?;
        }
        "time-cat" => {
            let (item, dest) = download_target(client, args).await?;
            let started = Instant::now();
            let result = client.download(&item.file_id, &dest, &Silent).await;
            println!("elapsed_ms={}", started.elapsed().as_millis());
            result.map_err(|e| e.to_string())?;
        }
        "rmdir" => {
            let dir = test_dir(client, arg(args, 1)?).await?;
            match client.delete(&dir).await.map_err(|e| e.to_string())? {
                TaskOutcome::Failed { errors } => return Err(format!("delete failed: {errors:?}")),
                TaskOutcome::Succeeded { .. } | TaskOutcome::Unknown => {}
            }
        }
        other => return Err(format!("unknown command {other}")),
    }
    Ok(())
}

async fn run(args: Vec<String>) -> Result<(), String> {
    let client = connect().await?;
    let result = command(&client, &args).await;
    if let Err(e) = client.logout().await {
        eprintln!("e2e-drive: logout failed: {e}");
    }
    result
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("e2e-drive: {e}");
            ExitCode::FAILURE
        }
    }
}
