//! Model search and downloads from Hugging Face for the chat page of `rustingstrata serve`. `HF_TOKEN`, if set, is sent for gated
//! and private repos.

use crate::serve::{models, shard};
use anyhow::{Context, ensure};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A download as shown in the chat page.
#[derive(Clone, Default, serde::Serialize)]
pub struct Progress {
    pub id: u64,
    pub repo: String,
    pub file: String,
    pub dir: PathBuf,
    pub done: u64,
    pub total: u64,
    pub running: bool,
    pub cancel: bool,
    pub paused: bool,
    pub pausing: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Downloads {
    next_id: u64,
    jobs: Vec<Arc<Mutex<Progress>>>,
}

impl Downloads {
    pub fn running(&self) -> bool { self.jobs.iter().any(|job| job.lock().unwrap().running) }

    pub fn list(&self) -> Vec<Progress> {
        self.jobs.iter().rev().map(|job| job.lock().unwrap().clone()).collect()
    }

    pub fn latest(&self) -> Progress {
        if let Some(job) = self.jobs.iter().find(|job| job.lock().unwrap().running).or_else(|| self.jobs.last()) {
            return job.lock().unwrap().clone();
        }
        Progress::default()
    }

    pub fn start(&mut self, repo: &str, file: &str, dir: PathBuf) -> Progress {
        if let Some(job) = self.jobs.iter().find(|job| {
            let p = job.lock().unwrap();
            p.dir == dir && p.repo == repo && p.file == file
        }).cloned() {
            return run_download(job);
        }
        self.next_id += 1;
        let job = Arc::new(Mutex::new(Progress { id: self.next_id, repo: repo.into(), file: file.into(), dir, ..Default::default() }));
        self.jobs.push(job.clone());
        // Keep paused transfers so they can be resumed even after newer jobs finish.
        if self.jobs.len() > 30 && let Some(i) = self.jobs[..self.jobs.len() - 1].iter().position(|job| !job.lock().unwrap().paused) {
            self.jobs.remove(i);
        }
        run_download(job)
    }

    pub fn change(&self, id: u64, action: &str) -> Result<Progress, &'static str> {
        let job = self.jobs.iter().find(|job| job.lock().unwrap().id == id).ok_or("download not found")?;
        if action == "resume" {
            if self.running() { return Err("another download is already running"); }
            let p = job.lock().unwrap();
            if !p.paused && p.error.is_none() { return Err("download is not paused or failed"); }
            drop(p);
            return Ok(run_download(job.clone()));
        }
        let mut p = job.lock().unwrap();
        match action {
            "pause" if p.running && !p.cancel => p.pausing = true,
            "cancel" if p.running || p.paused => {
                p.cancel = true;
                p.paused = false;
                p.pausing = false;
            }
            _ => return Err("download is not in a state that supports this action"),
        }
        Ok(p.clone())
    }
}

fn run_download(job: Arc<Mutex<Progress>>) -> Progress {
    let started = {
        let mut p = job.lock().unwrap();
        (p.running, p.paused, p.pausing, p.cancel, p.error) = (true, false, false, false, None);
        p.clone()
    };
    let (repo, file, dir) = (started.repo.clone(), started.file.clone(), started.dir.clone());
    std::thread::spawn(move || {
        let result = download(&repo, &file, &dir, &job);
        let mut p = job.lock().unwrap();
        p.running = false;
        p.paused = p.pausing && result.is_err();
        p.cancel = p.cancel && result.is_err();
        p.pausing = false;
        if p.cancel || p.paused { return; }
        p.error = result.err().map(|e| format!("{e:#}"));
        match &p.error {
            Some(e) => eprintln!("download {repo} {file}: {e}"),
            None => eprintln!("downloaded {repo} {file}"),
        }
    });
    started
}

fn check_stopped(p: &Progress) -> anyhow::Result<()> {
    ensure!(!p.pausing && !p.cancel, "download stopped");
    Ok(())
}

/// A GET with timeouts for a stalled connection: 30 s to connect, 60 s for the response and for each read of the
/// body (so a stalled download fails and can be cancelled), and `whole` for everything.
fn get(url: &str, whole: Option<Duration>) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    let s = Some(Duration::from_secs(60));
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(s).timeout_per_read(s).timeout_global(whole).build().into();
    let r = agent.get(url);
    match std::env::var("HF_TOKEN") { Ok(t) if !t.is_empty() => r.header("Authorization", format!("Bearer {t}")), _ => r }
}

/// "owner/name" with the characters Hugging Face allows, so it cannot change the URL it goes into.
pub fn valid_repo(r: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    r.split_once('/').is_some_and(|(a, b)| ok(a) && ok(b))
}

/// The name a repo file is saved under: its last path component, if that is a plain .gguf file name. The name comes
/// from the repo, so `\` (a separator on Windows), `:` (a drive or stream on Windows) and control characters are
/// refused.
pub fn local_name(f: &str) -> Option<&str> {
    let n = f.rsplit('/').next()?;
    (n.ends_with(".gguf") && !n.starts_with('.') && !n.chars().any(|c| c == '\\' || c == ':' || c.is_control()))
        .then_some(n)
}

/// FNV-1a: a hash that stays the same across builds, for file names.
fn fnv(s: &str) -> u64 { s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }

fn info(repo: &str) -> anyhow::Result<serde_json::Value> {
    ensure!(valid_repo(repo), "{repo:?} is not a Hugging Face repo name (owner/name)");
    let mut r = get(&format!("https://huggingface.co/api/models/{repo}?blobs=true"), Some(Duration::from_secs(60))).call()
        .with_context(|| format!("Hugging Face repo {repo} (check the name; a private or gated repo needs HF_TOKEN)"))?;
    Ok(serde_json::from_str(&r.body_mut().read_to_string()?)?)
}

/// Every repo file with its size in bytes.
fn files(v: &serde_json::Value) -> anyhow::Result<Vec<(String, u64)>> {
    Ok(v["siblings"].as_array().context("no file list")?.iter()
        .filter_map(|s| Some((s["rfilename"].as_str()?.to_string(), s["size"].as_u64().unwrap_or(0)))).collect())
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Repo {
    id: String,
    downloads: Option<u64>,
    likes: Option<u64>,
    #[serde(rename(deserialize = "lastModified"))]
    updated: Option<String>,
}

impl Repo {
    pub fn id(&self) -> &str { &self.id }
}

/// The repo's metadata and model files with sizes summed across shards.
pub fn list(repo: &str) -> anyhow::Result<(Repo, Vec<(String, u64)>)> {
    let info = info(repo)?;
    let list = models(&files(&info)?);
    Ok((serde_json::from_value(info)?, list))
}

/// Up to 50 GGUF repos whose IDs match the search text.
pub fn search(query: &str, sort: &str) -> anyhow::Result<Vec<Repo>> {
    let request = get("https://huggingface.co/api/models", Some(Duration::from_secs(30)))
        .query("filter", "gguf").query("sort", sort).query("limit", "50")
        .query("expand", "downloads").query("expand", "likes").query("expand", "lastModified");
    let request = if query.is_empty() { request } else { request.query("search", query) };
    let mut r = request.call().context("Hugging Face model search")?;
    let mut results: Vec<Repo> = serde_json::from_str(&r.body_mut().read_to_string()?)?;
    results.retain(|repo| valid_repo(&repo.id));
    Ok(results)
}

/// Return a bounded preview of the model card, if the repo has one.
pub fn readme(repo: &str) -> anyhow::Result<Option<String>> {
    ensure!(valid_repo(repo), "{repo:?} is not a Hugging Face repo name (owner/name)");
    let url = format!("https://huggingface.co/{repo}/raw/main/README.md");
    let response = match get(&url, Some(Duration::from_secs(15))).call() {
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        result => result.context("Hugging Face model card")?,
    };
    const LIMIT: usize = 96 * 1024;
    let mut bytes = Vec::new();
    response.into_body().into_reader().take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > LIMIT;
    if truncated { bytes.truncate(LIMIT); }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if truncated {
        text.push_str(&format!("\n\n[Read the full model card on Hugging Face](https://huggingface.co/{repo})"));
    }
    Ok(Some(text))
}

/// Downloads `file` of `repo` (with the other shards of a split model) into `dir/<owner>`, without the repo's
/// folders, so the model list shows where it came from. A file already in `dir` itself (saved there before) stays.
/// Each file goes through a `.part` file that a later attempt resumes.
pub fn download(repo: &str, file: &str, dir: &Path, p: &Mutex<Progress>) -> anyhow::Result<()> {
    check_stopped(&p.lock().unwrap())?;
    let all = files(&info(repo)?)?;
    let want: Vec<_> = all.into_iter().filter(|(f, _)| f.ends_with(".gguf") && match shard(file) {
        Some((stem, _)) => shard(f).is_some_and(|(s, _)| s == stem),
        None => f == file,
    }).collect();
    ensure!(!want.is_empty(), "{repo} has no model file {file}");
    // `files` checked the repo name, so the owner is a plain folder name.
    let kept = want.iter().any(|(f, _)| local_name(f).is_some_and(|n| dir.join(n).is_file()));
    let dir = &if kept { dir.to_path_buf() } else { dir.join(repo.split('/').next().unwrap_or_default()) };
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    p.lock().unwrap().total = want.iter().map(|x| x.1).sum();
    let mut before = 0;
    for (f, size) in &want {
        check_stopped(&p.lock().unwrap())?;
        let name = local_name(f).with_context(|| format!("{repo} has a file name strata does not save: {f:?}"))?;
        // The .part name carries the repo and path, so a same-named file of another repo or folder is not resumed.
        let (dst, part) = (dir.join(name), dir.join(format!("{name}.{:016x}.part", fnv(&format!("{repo}/{f}")))));
        if let Ok(m) = std::fs::metadata(&dst) {
            ensure!(*size == 0 || m.len() == *size, "{} already exists with another size; move it away to download {f}", dst.display());
        } else {
            let mut have = std::fs::metadata(&part).map_or(0, |m| m.len());
            if have > *size && *size > 0 { have = 0; }  // not this file: start over
            if have < *size || *size == 0 {
                let url = format!("https://huggingface.co/{repo}/resolve/main/{f}");
                let r = get(&url, None).header("Range", format!("bytes={have}-")).call().with_context(|| format!("download {f}"))?;
                if r.status() == 206 {
                    let range_start = r.headers().get("Content-Range").and_then(|v| v.to_str().ok())
                        .and_then(|v| v.strip_prefix("bytes ")).and_then(|v| v.split_once('-'))
                        .and_then(|(start, _)| start.parse().ok());
                    ensure!(range_start == Some(have), "{f}: server returned a different byte range");
                } else { have = 0; }  // the range was ignored: start over
                let mut out = std::fs::OpenOptions::new().create(true).write(true).append(have > 0).truncate(have == 0).open(&part)?;
                let (mut rd, mut buf) = (r.into_body().into_reader(), vec![0; 1 << 20]);
                loop {
                    check_stopped(&p.lock().unwrap())?;
                    let n = rd.read(&mut buf).with_context(|| format!("download {f}"))?;
                    if n == 0 { break; }
                    out.write_all(&buf[..n]).with_context(|| format!("write {}", part.display()))?;
                    have += n as u64;
                    let mut g = p.lock().unwrap();
                    g.done = before + have;
                    check_stopped(&g)?;
                }
            }
            ensure!(*size == 0 || have == *size, "{f}: received {have} of {size} bytes");
            std::fs::rename(&part, &dst)?;
        }
        before += size;
        p.lock().unwrap().done = before;
    }
    Ok(())
}
