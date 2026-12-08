//! Shared application state and the download job runner.
//!
//! Every user has a personal queue (up to `USER_QUEUE_SIZE` links) that is
//! worked through `RATE_LIMIT_PER_USER` at a time; those heads then compete
//! fairly (FIFO) for the global `MAX_PARALLEL_DOWNLOADS` slots.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{watch, Semaphore};
use tokio::task::AbortHandle;

use crate::cachekey::{self, delivered_key, request_key};
use crate::config::Config;
use crate::i18n::{self, Strings};
use crate::media::{self, Ready};
use crate::photos::{self, PhotoPack};
use crate::plugins::Plugins;
use crate::state::{CacheEntry, SavedJob, Store};
use crate::sys;
use crate::telegram::{Bot, Media, MediaKind, Message, Source, TgError};
use crate::types::{Kind, Quality, Stage};
use crate::ui;
use crate::util::{self, html_escape};
use crate::ytdlp::{self, DlError, Hint, Outcome, Probed, Reject};

const FLOOD_RETRIES: u32 = 3;
const FLOOD_MAX_WAIT: u64 = 300;
const PENDING_TTL: Duration = Duration::from_secs(24 * 3600);
const PENDING_MAX: usize = 2000;
const MEMBERSHIP_CACHE_TTL: Duration = Duration::from_secs(120);

pub struct Job {
    pub id: String,
    pub seq: u64,
    pub user_id: i64,
    pub chat_id: i64,
    pub thread_id: Option<i64>,
    pub url: String,
    pub quality: Quality,
    pub user_msg_id: Option<i64>,
    pub video_key: String,
    pub key: String,
    pub stage: watch::Sender<Stage>,
    pub sent: Arc<AtomicU64>,
    pub title: Mutex<Option<String>>,
    pub thumb_url: Mutex<Option<String>>,
    pub is_photo_status: AtomicBool,
}

impl Job {
    pub fn title(&self) -> Option<String> {
        lock(&self.title).clone()
    }

    pub fn set_title(&self, title: impl Into<String>) {
        let s = title.into();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            *lock(&self.title) = Some(trimmed.to_string());
        }
    }

    pub fn thumb_url(&self) -> Option<String> {
        lock(&self.thumb_url).clone()
    }

    pub fn set_thumb_url(&self, thumb_url: impl Into<String>) {
        let s = thumb_url.into();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            *lock(&self.thumb_url) = Some(trimmed.to_string());
        }
    }
}

struct Entry {
    job: Arc<Job>,
    abort: Option<AbortHandle>,
    status_msg: Option<i64>,
}

pub struct Request {
    pub chat_id: i64,
    pub thread_id: Option<i64>,
    pub user_id: i64,
    pub url: String,
    pub quality: Quality,
    pub status_msg: Option<i64>,
    pub user_msg_id: Option<i64>,
}

#[derive(Debug, PartialEq)]
pub enum Refusal {
    InvalidUrl,
    PrivateUrl,
    UserQueueFull,
    QueueFull,
    Duplicate,
}

impl Refusal {
    pub fn text(&self, t: &Strings) -> String {
        match self {
            Refusal::InvalidUrl => t.invalid_url.to_string(),
            Refusal::PrivateUrl => t.private_url.to_string(),
            Refusal::UserQueueFull => t.user_queue_full.to_string(),
            Refusal::QueueFull => t.queue_full.to_string(),
            Refusal::Duplicate => t.duplicate.to_string(),
        }
    }
}

pub enum Cancel {
    Done,
    NotFound,
    Denied,
}

struct Pending {
    user_id: i64,
    urls: Vec<String>,
    user_msg_id: Option<i64>,
    created: Instant,
}

pub struct App {
    pub cfg: Config,
    pub bot: Bot,
    pub store: Store,
    pub plugins: Plugins,
    pub meta: Arc<crate::meta::TitleResolver>,
    pub slots: Semaphore,
    pub upload_slots: Semaphore,
    user_slots: Mutex<HashMap<i64, Arc<Semaphore>>>,
    jobs: Mutex<HashMap<String, Entry>>,
    pending: Mutex<HashMap<String, Pending>>,
    edit_block: Mutex<HashMap<i64, Instant>>,
    membership_cache: Mutex<HashMap<i64, Instant>>,
    seq: AtomicU64,
    pub started_at: Instant,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct JobGuard {
    app: Arc<App>,
    id: String,
    user_id: i64,
    dir: PathBuf,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        {
            let mut jobs = lock(&self.app.jobs);
            jobs.remove(&self.id);
            if !jobs.values().any(|e| e.job.user_id == self.user_id) {
                lock(&self.app.user_slots).remove(&self.user_id);
            }
        }
        self.app.store.remove_active_job(&self.id);
        let dir = self.dir.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(move || {
                if dir.exists() {
                    if let Err(e) = std::fs::remove_dir_all(&dir) {
                        log::warn!("could not remove {}: {e}", dir.display());
                    }
                }
            });
        } else if dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                log::warn!("could not remove {}: {e}", dir.display());
            }
        }
    }
}

enum JobError {
    Dl(DlError),
    NoSpace,
    TooBigToSend(u64),
    Upload { size: u64, err: TgError },
}

pub fn cancel_markup(id: &str) -> Value {
    let t = i18n::t();
    json!({ "inline_keyboard": [[ui::btn(t.btn_cancel, &format!("c:{id}"), Some("danger"))]] })
}

pub fn stage_label(t: &Strings, stage: &Stage) -> &'static str {
    match stage {
        Stage::Queued => t.st_queued,
        Stage::Waiting => t.st_waiting,
        Stage::Probing => t.st_probing,
        Stage::Downloading { .. } => t.st_downloading,
        Stage::Processing => t.st_processing,
        Stage::Transcoding { .. } => t.st_transcoding,
        Stage::Photos => t.st_photos,
        Stage::Uploading { .. } => t.st_uploading,
    }
}

pub fn render_status(job: &Job, local_api_files: bool) -> String {
    let t = i18n::t();
    let stage = job.stage.borrow().clone();
    let heading = stage_label(t, &stage);
    let title = job
        .title()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| util::truncate_chars(&job.url, 48).to_string());

    match stage {
        Stage::Downloading { pct, speed, eta } => {
            let mut meta = Vec::new();
            if let Some(s) = speed {
                meta.push(format!("⚡ {}/s", util::fmt_size(s as u64)));
            }
            if let Some(e) = eta.filter(|e| *e > 0) {
                meta.push(format!("~{}", util::fmt_duration(e)));
            }
            ui::status_card(heading, pct, &meta.join(" · "), &title, t.st_working)
        }
        Stage::Transcoding { pct } => ui::status_card(heading, pct, "", &title, t.st_working),
        Stage::Uploading { total } if total > 0 => {
            if local_api_files {
                let detail = format!("📦 <b>{}</b> · <i>{}</i>", util::fmt_size(total), t.st_local_uploading);
                ui::status_card(heading, None, &detail, &title, t.st_working)
            } else {
                let sent = job.sent.load(Ordering::Relaxed).min(total);
                let pct = sent as f32 * 100.0 / total as f32;
                let detail = format!("📦 {} / {}", util::fmt_size(sent), util::fmt_size(total));
                ui::status_card(heading, Some(pct), &detail, &title, t.st_working)
            }
        }
        _ => ui::status_card(heading, None, "", &title, t.st_working),
    }
}

fn error_text(t: &Strings, cfg: &Config, err: &JobError, url: &str) -> String {
    let body = match err {
        JobError::Dl(DlError::Rejected(r)) => match r {
            Reject::Live => t.e_live.to_string(),
            Reject::NoMedia => t.e_no_media.to_string(),
            Reject::TooLong { secs } => format!(
                "{}\n<code>{} / {}</code>",
                t.e_too_long,
                util::fmt_duration(*secs),
                util::fmt_duration(cfg.max_duration)
            ),
            Reject::TooLarge { bytes } => format!(
                "{}\n<code>{} / {}</code>",
                t.e_too_large,
                util::fmt_size(*bytes),
                util::fmt_size(cfg.max_file_bytes)
            ),
        },
        JobError::Dl(DlError::Failed(raw)) => match ytdlp::classify(raw) {
            Some(hint) => hint_text(t, hint).to_string(),
            None => format!("<code>{}</code>", html_escape(util::truncate_chars(raw, 280))),
        },
        JobError::Dl(DlError::DownloadTimeout) => t.e_timeout.to_string(),
        JobError::Dl(DlError::ProbeTimeout) => t.e_probe_timeout.to_string(),
        JobError::Dl(DlError::Internal(_)) => t.e_internal.to_string(),
        JobError::NoSpace => t.e_no_space.to_string(),
        JobError::TooBigToSend(size) => format!(
            "{}\n<code>{} / {}</code>",
            t.e_upload_big,
            util::fmt_size(*size),
            util::fmt_size(cfg.upload_limit_bytes())
        ),
        JobError::Upload { size, .. } => format!("{} (<code>{}</code>)", t.e_upload, util::fmt_size(*size)),
    };
    ui::frame(&format!(
        "◈ ↷ <b>{}</b>\n\n{body}\n\n🔗 <code>{}</code>",
        t.err_title,
        html_escape(util::truncate_chars(url, 120))
    ))
}

fn hint_text(t: &Strings, hint: Hint) -> &'static str {
    match hint {
        Hint::Age => t.e_age,
        Hint::Bot => t.e_bot,
        Hint::Private => t.e_private,
        Hint::Members => t.e_members,
        Hint::Login => t.e_login,
        Hint::Format => t.e_format,
        Hint::Unavailable => t.e_unavailable,
        Hint::Unsupported => t.e_unsupported,
        Hint::NoMedia => t.e_no_media,
        Hint::NotFound => t.e_404,
        Hint::Forbidden => t.e_403,
        Hint::RateLimited => t.e_rate,
        Hint::Network => t.e_network,
        Hint::Geo => t.e_geo,
        Hint::Drm => t.e_drm,
        Hint::Live => t.e_live,
    }
}

fn cache_entry(msg: &Message, ready: &Ready) -> Option<CacheEntry> {
    let (kind, file) = if let Some(v) = &msg.video {
        ("video", v)
    } else if let Some(v) = &msg.voice {
        ("voice", v)
    } else if let Some(a) = &msg.audio {
        ("audio", a)
    } else {
        ("document", msg.document.as_ref()?)
    };
    Some(CacheEntry {
        kind: kind.to_string(),
        file_id: file.file_id.clone(),
        title: ready.title.clone(),
        performer: ready.performer.clone(),
        duration: ready.duration,
        ts: 0,
    })
}

fn probe_keys(job: &Job, p: &Probed) -> Vec<String> {
    let mut keys = Vec::with_capacity(4);
    if let Some(v) = &p.video_key {
        keys.push(request_key(v, job.quality));
        keys.push(delivered_key(v, p.kind, p.height));
    }
    keys.push(delivered_key(&job.video_key, p.kind, p.height));
    keys.dedup();
    keys
}

fn store_keys(job: &Job, p: &Probed) -> Vec<String> {
    let mut keys = vec![job.key.clone()];
    keys.extend(probe_keys(job, p));
    keys.sort();
    keys.dedup();
    keys
}

fn derive_channel_url(channel: &str, explicit: Option<String>) -> String {
    if let Some(u) = explicit.filter(|s| !s.trim().is_empty()) {
        return u;
    }
    if let Some(handle) = channel.strip_prefix('@') {
        format!("https://t.me/{handle}")
    } else {
        "https://t.me".to_string()
    }
}

impl App {
    pub fn new(cfg: Config, bot: Bot, store: Store, plugins: Plugins) -> App {
        let slots = Semaphore::new(cfg.max_parallel);
        let upload_slots = Semaphore::new(cfg.max_parallel.max(1));
        App {
            cfg,
            bot,
            store,
            plugins,
            meta: Arc::new(crate::meta::TitleResolver::new()),
            slots,
            upload_slots,
            user_slots: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            edit_block: Mutex::new(HashMap::new()),
            membership_cache: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(0),
            started_at: Instant::now(),
        }
    }

    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn is_admin(&self, user_id: i64) -> bool {
        if !self.cfg.admin_users.is_empty() {
            self.cfg.admin_users.contains(&user_id)
        } else {
            !self.cfg.allowed_users.is_empty() && self.cfg.allowed_users.contains(&user_id)
        }
    }

    /// Returns `(channel_id_or_handle, join_url, display_name)` if mandatory channel is enabled.
    pub fn effective_required_channel(&self) -> Option<(String, String, String)> {
        if self.store.is_required_channel_overridden() {
            let (ch, url, name) = self.store.required_channel_override()?;
            let join_url = derive_channel_url(&ch, url);
            let display = name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| self.cfg.required_channel_name.clone());
            return Some((ch, join_url, display));
        }
        let ch = self.cfg.required_channel.clone()?;
        let join_url = derive_channel_url(&ch, self.cfg.required_channel_url.clone());
        Some((ch, join_url, self.cfg.required_channel_name.clone()))
    }

    pub async fn check_subscription(&self, user_id: i64, bypass_cache: bool) -> bool {
        if self.is_admin(user_id) {
            return true;
        }
        let Some((channel, _, _)) = self.effective_required_channel() else {
            return true;
        };
        if !bypass_cache {
            let now = Instant::now();
            if lock(&self.membership_cache).get(&user_id).is_some_and(|until| now < *until) {
                return true;
            }
        }
        match self.bot.get_chat_member(&channel, user_id).await {
            Ok(true) => {
                lock(&self.membership_cache).insert(user_id, Instant::now() + MEMBERSHIP_CACHE_TTL);
                true
            }
            Ok(false) => {
                lock(&self.membership_cache).remove(&user_id);
                false
            }
            Err(e) => {
                log::error!("mandatory channel check failed (ensure bot is admin in {channel}): {e}");
                // Fail closed: an unavailable Bot API check must never grant access.
                false
            }
        }
    }

    pub fn clear_all_membership_cache(&self) {
        lock(&self.membership_cache).clear();
    }

    pub async fn say(&self, chat_id: i64, thread_id: Option<i64>, text: &str, markup: Option<Value>) {
        if let Err(e) = self.bot.send_message(chat_id, thread_id, text, markup, None).await {
            log::warn!("sendMessage to {chat_id} failed: {e}");
        }
    }

    pub fn active_jobs(&self) -> usize {
        lock(&self.jobs).len()
    }

    pub fn user_jobs(&self, user_id: i64) -> Vec<Arc<Job>> {
        let mut list: Vec<Arc<Job>> =
            lock(&self.jobs).values().filter(|e| e.job.user_id == user_id).map(|e| e.job.clone()).collect();
        list.sort_by_key(|j| j.seq);
        list
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn new_id(&self, n: u64) -> String {
        let mix = (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ crate::state::now_secs()) & 0xFF_FFFF;
        format!("{:06x}{}", mix, if n > 0xFF_FFFF { format!("{n:x}") } else { String::new() })
    }

    pub fn stash_urls(&self, user_id: i64, urls: Vec<String>, user_msg_id: Option<i64>) -> String {
        let mut pending = lock(&self.pending);
        pending.retain(|_, p| p.created.elapsed() < PENDING_TTL);
        if pending.len() >= PENDING_MAX {
            if let Some(oldest) = pending.iter().min_by_key(|(_, p)| p.created).map(|(k, _)| k.clone()) {
                pending.remove(&oldest);
            }
        }
        let token = self.new_id(self.next_seq());
        pending.insert(token.clone(), Pending { user_id, urls, user_msg_id, created: Instant::now() });
        token
    }

    /// Non-destructive lookup so users can tap multiple buttons on the same card/video.
    pub fn peek_urls(&self, token: &str, user_id: i64) -> Result<(Vec<String>, Option<i64>), bool> {
        let mut pending = lock(&self.pending);
        match pending.get(token) {
            None => Err(false),
            Some(p) if p.created.elapsed() >= PENDING_TTL => {
                pending.remove(token);
                Err(false)
            }
            Some(p) if p.user_id != user_id => Err(true),
            Some(p) => Ok((p.urls.clone(), p.user_msg_id)),
        }
    }

    pub fn user_room(&self, user_id: i64) -> usize {
        let mine = lock(&self.jobs).values().filter(|e| e.job.user_id == user_id).count();
        self.cfg.user_queue.saturating_sub(mine)
    }

    pub fn enqueue(self: &Arc<Self>, req: Request) -> Result<Arc<Job>, Refusal> {
        if !util::is_valid_url(&req.url) {
            return Err(Refusal::InvalidUrl);
        }
        if self.cfg.block_private && util::is_private_url(&req.url) {
            return Err(Refusal::PrivateUrl);
        }
        let video_key = cachekey::video_key(&req.url);
        let key = request_key(&video_key, req.quality);

        let mut jobs = lock(&self.jobs);
        if jobs.values().filter(|e| e.job.user_id == req.user_id).count() >= self.cfg.user_queue {
            return Err(Refusal::UserQueueFull);
        }
        if jobs.len() >= self.cfg.max_queue {
            return Err(Refusal::QueueFull);
        }
        if jobs.values().any(|e| e.job.chat_id == req.chat_id && e.job.key == key) {
            return Err(Refusal::Duplicate);
        }
        let seq = self.next_seq();
        let mut id = self.new_id(seq);
        while jobs.contains_key(&id) {
            id = self.new_id(self.next_seq());
        }
        let (stage, _) = watch::channel(Stage::Queued);
        let cached_meta = self.store.find_cached_meta(&[key.clone(), video_key.clone()]);
        let cached_title = cached_meta.as_ref().map(|(t, _)| t.clone()).filter(|t| !t.trim().is_empty());
        let mut cached_thumb = cached_meta.and_then(|(_, th)| th);
        if cached_thumb.is_none() {
            cached_thumb = crate::meta::quick_thumb(&req.url);
        }
        let job = Arc::new(Job {
            id: id.clone(),
            seq,
            user_id: req.user_id,
            chat_id: req.chat_id,
            thread_id: req.thread_id,
            url: req.url.clone(),
            quality: req.quality,
            user_msg_id: req.user_msg_id,
            video_key: video_key.clone(),
            key,
            stage,
            sent: Arc::new(AtomicU64::new(0)),
            title: Mutex::new(cached_title.clone()),
            thumb_url: Mutex::new(cached_thumb),
            is_photo_status: AtomicBool::new(false),
        });
        log::info!(
            "job {} queued: user={} chat={} quality={} url={}",
            job.id,
            job.user_id,
            job.chat_id,
            job.quality.code(),
            job.url
        );
        self.store.save_active_job(SavedJob {
            id: id.clone(),
            user_id: req.user_id,
            chat_id: req.chat_id,
            thread_id: req.thread_id,
            url: req.url.clone(),
            quality: req.quality.code().to_string(),
            _legacy_lang: None,
            status_msg: req.status_msg,
            user_msg_id: req.user_msg_id,
            created_at: crate::state::now_secs(),
        });
        jobs.insert(id.clone(), Entry { job: job.clone(), abort: None, status_msg: req.status_msg });
        let handle = tokio::spawn(run_job(self.clone(), job.clone()));
        if let Some(entry) = jobs.get_mut(&id) {
            entry.abort = Some(handle.abort_handle());
        }
        if cached_title.is_none() || job.thumb_url().is_none() {
            let app = self.clone();
            let job_arc = job.clone();
            let url = req.url.clone();
            let vkey = video_key.clone();
            tokio::spawn(async move {
                let meta = app.meta.resolve_meta(&url).await;
                let mut changed = false;
                if let Some(title) = meta.title {
                    job_arc.set_title(&title);
                    changed = true;
                }
                if let Some(thumb) = meta.thumb_url {
                    if job_arc.thumb_url().is_none() {
                        job_arc.set_thumb_url(&thumb);
                    }
                }
                if let Some(title) = job_arc.title() {
                    app.store.meta_put(&vkey, &title, job_arc.thumb_url().as_deref());
                }
                if changed {
                    if let Some(msg_id) = app.status_msg(&job_arc.id) {
                        let markup = cancel_markup(&job_arc.id);
                        let text = render_status(&job_arc, app.cfg.local_api_files);
                        app.edit_status(&job_arc, msg_id, &text, Some(markup)).await;
                    }
                }
            });
        }
        Ok(job)
    }

    fn status_msg(&self, id: &str) -> Option<i64> {
        lock(&self.jobs).get(id).and_then(|e| e.status_msg)
    }

    pub(crate) fn set_status_msg(&self, id: &str, msg: i64) {
        if let Some(e) = lock(&self.jobs).get_mut(id) {
            e.status_msg = Some(msg);
        }
        self.store.update_active_job_status_msg(id, msg);
    }

    fn may_cancel(&self, job: &Job, user_id: i64) -> bool {
        job.user_id == user_id || self.is_admin(user_id) || self.cfg.allowed_users.contains(&user_id)
    }

    pub async fn recover_jobs(self: &Arc<Self>, jobs: Vec<SavedJob>) -> (usize, usize) {
        if jobs.is_empty() {
            return (0, 0);
        }
        log::info!("recovering {} interrupted job(s)...", jobs.len());
        let t = i18n::t();
        let now = crate::state::now_secs();
        let max_age = 3600u64;

        let free_mb = sys::free_space_mb(&self.cfg.temp_dir).unwrap_or(u64::MAX);
        if free_mb < self.cfg.min_free_mb {
            log::warn!("low disk space ({} MB < {} MB): cannot recover jobs", free_mb, self.cfg.min_free_mb);
            for saved in &jobs {
                if let Some(msg_id) = saved.status_msg {
                    let _ = self.bot.edit_message(saved.chat_id, msg_id, &ui::frame(t.e_no_space), None).await;
                }
            }
            return (0, jobs.len());
        }

        let mut resumed = 0;
        let mut dropped = 0;

        for saved in jobs {
            let is_expired = now.saturating_sub(saved.created_at) > max_age;
            let has_room = self.user_room(saved.user_id) > 0;
            let quality = Quality::parse(&saved.quality).unwrap_or(Quality::Hd);

            if is_expired || !has_room {
                dropped += 1;
                if let Some(msg_id) = saved.status_msg {
                    let _ = self.bot.edit_message(saved.chat_id, msg_id, &ui::frame(t.restarted_notice), None).await;
                }
                continue;
            }

            if let Some(msg_id) = saved.status_msg {
                let _ = self.bot.edit_message(saved.chat_id, msg_id, &ui::frame(t.st_resuming), None).await;
            }

            let req = Request {
                chat_id: saved.chat_id,
                thread_id: saved.thread_id,
                user_id: saved.user_id,
                url: saved.url,
                quality,
                status_msg: saved.status_msg,
                user_msg_id: saved.user_msg_id,
            };

            match self.enqueue(req) {
                Ok(_) => resumed += 1,
                Err(r) => {
                    log::warn!("failed to re-enqueue job {}: {r:?}", saved.id);
                    dropped += 1;
                    if let Some(msg_id) = saved.status_msg {
                        let _ = self.bot.edit_message(saved.chat_id, msg_id, &ui::frame(t.restarted_notice), None).await;
                    }
                }
            }
        }
        (resumed, dropped)
    }

    pub async fn cancel(&self, id: &str, user_id: i64) -> Cancel {
        let removed = {
            let mut jobs = lock(&self.jobs);
            match jobs.get(id) {
                None => return Cancel::NotFound,
                Some(e) if !self.may_cancel(&e.job, user_id) => return Cancel::Denied,
                Some(_) => jobs.remove(id),
            }
        };
        let Some(entry) = removed else { return Cancel::NotFound };
        if let Some(abort) = entry.abort {
            abort.abort();
        }
        log::info!("job {id} cancelled by {user_id}");
        let msg_text = ui::frame(i18n::t().cancelled);
        if let Some(msg) = entry.status_msg {
            self.edit_status(&entry.job, msg, &msg_text, None).await;
        } else {
            self.say(entry.job.chat_id, entry.job.thread_id, &msg_text, None).await;
        }
        Cancel::Done
    }

    pub async fn cancel_all(&self, user_id: i64) -> usize {
        let removed: Vec<Entry> = {
            let mut jobs = lock(&self.jobs);
            let ids: Vec<String> =
                jobs.iter().filter(|(_, e)| e.job.user_id == user_id).map(|(id, _)| id.clone()).collect();
            ids.iter().filter_map(|id| jobs.remove(id)).collect()
        };
        for entry in &removed {
            if let Some(abort) = &entry.abort {
                abort.abort();
            }
        }
        let msg_text = ui::frame(i18n::t().cancelled);
        for entry in &removed {
            if let Some(msg) = entry.status_msg {
                self.edit_status(&entry.job, msg, &msg_text, None).await;
            }
        }
        removed.len()
    }

    pub fn abort_all(&self) {
        for entry in lock(&self.jobs).values() {
            if let Some(a) = &entry.abort {
                a.abort();
            }
        }
    }

    fn user_slot(&self, user_id: i64) -> Arc<Semaphore> {
        lock(&self.user_slots).entry(user_id).or_insert_with(|| Arc::new(Semaphore::new(self.cfg.per_user))).clone()
    }

    async fn edit_status(&self, job: &Job, msg_id: i64, text: &str, markup: Option<Value>) {
        if lock(&self.edit_block).get(&job.chat_id).is_some_and(|until| Instant::now() < *until) {
            return;
        }
        let is_photo = job.is_photo_status.load(Ordering::Relaxed);
        let res = if is_photo {
            self.bot.edit_message_caption(job.chat_id, msg_id, text, markup.clone()).await
        } else {
            self.bot.edit_message(job.chat_id, msg_id, text, markup.clone()).await
        };
        if res.is_err() {
            let fallback = if is_photo {
                self.bot.edit_message(job.chat_id, msg_id, text, markup).await
            } else {
                self.bot.edit_message_caption(job.chat_id, msg_id, text, markup).await
            };
            match fallback {
                Ok(_) => job.is_photo_status.store(!is_photo, Ordering::Relaxed),
                Err(e2) => {
                    if let Some(secs) = e2.retry_after() {
                        lock(&self.edit_block).insert(job.chat_id, Instant::now() + Duration::from_secs(secs));
                    }
                    log::debug!("status edit failed: {e2}");
                }
            }
        }
    }

    /// Post a sleek text status card (fast: zero extra thumbnail download latency).
    pub async fn deliver_status(&self, job: &Job, markup: Option<Value>) -> Option<i64> {
        let text = render_status(job, self.cfg.local_api_files);
        let reply_to = job.user_msg_id;
        for _ in 0..=FLOOD_RETRIES {
            match self.bot.send_message(job.chat_id, job.thread_id, &text, markup.clone(), reply_to).await {
                Ok(m) => {
                    job.is_photo_status.store(false, Ordering::Relaxed);
                    return Some(m.message_id);
                }
                Err(e) if e.retry_after().is_some_and(|s| s <= FLOOD_MAX_WAIT) => {
                    tokio::time::sleep(Duration::from_secs(e.retry_after().unwrap_or(1) + 1)).await;
                }
                Err(e) => {
                    log::warn!("could not post status of job {}: {e}", job.id);
                    return None;
                }
            }
        }
        None
    }

    async fn deliver(
        &self,
        job: &Job,
        msg_id: Option<i64>,
        text: &str,
        markup: Option<Value>,
        reply_to: Option<i64>,
    ) -> Option<i64> {
        for _ in 0..=FLOOD_RETRIES {
            let result = match msg_id {
                Some(id) => self.bot.edit_message(job.chat_id, id, text, markup.clone()).await.map(|_| id),
                None => self
                    .bot
                    .send_message(job.chat_id, job.thread_id, text, markup.clone(), reply_to)
                    .await
                    .map(|m| m.message_id),
            };
            match result {
                Err(e) if e.retry_after().is_some_and(|s| s <= FLOOD_MAX_WAIT) => {
                    tokio::time::sleep(Duration::from_secs(e.retry_after().unwrap_or(1) + 1)).await;
                }
                Err(e) => {
                    log::warn!("could not post message of job {}: {e}", job.id);
                    return None;
                }
                Ok(id) => return Some(id),
            }
        }
        None
    }

    async fn status_loop(&self, job: &Job, msg_id: i64) {
        let interval = Duration::from_secs(self.cfg.progress_interval);
        let markup = cancel_markup(&job.id);
        let mut rx = job.stage.subscribe();
        let mut last_text = String::new();
        let mut last_pct: Option<f32> = None;
        let mut last_stage_name = "";
        let mut last_edit = Instant::now().checked_sub(interval).unwrap_or_else(Instant::now);
        loop {
            let stage = job.stage.borrow().clone();
            let current_stage_name = match &stage {
                Stage::Queued => "queued",
                Stage::Waiting => "waiting",
                Stage::Probing => "probing",
                Stage::Downloading { .. } => "downloading",
                Stage::Processing => "processing",
                Stage::Transcoding { .. } => "transcoding",
                Stage::Photos => "photos",
                Stage::Uploading { .. } => "uploading",
            };
            let current_pct = match &stage {
                Stage::Downloading { pct, .. } | Stage::Transcoding { pct } => *pct,
                Stage::Uploading { total } if *total > 0 && !self.cfg.local_api_files => {
                    let sent = job.sent.load(Ordering::Relaxed).min(*total);
                    Some(sent as f32 * 100.0 / *total as f32)
                }
                _ => None,
            };

            let stage_changed = current_stage_name != last_stage_name;
            let significant_progress = match (current_pct, last_pct) {
                (Some(curr), Some(prev)) => (curr - prev).abs() >= 5.0,
                (Some(_), None) | (None, Some(_)) => true,
                _ => false,
            };
            let time_elapsed = last_edit.elapsed() >= interval;

            if stage_changed || (time_elapsed && significant_progress) {
                let text = render_status(job, self.cfg.local_api_files);
                if text != last_text {
                    self.edit_status(job, msg_id, &text, Some(markup.clone())).await;
                    last_text = text;
                    last_pct = current_pct;
                    last_stage_name = current_stage_name;
                    last_edit = Instant::now();
                }
            }

            tokio::time::sleep(interval).await;
            let uploading = matches!(*rx.borrow_and_update(), Stage::Uploading { .. }) && !self.cfg.local_api_files;
            if !uploading && rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    async fn chat_action_loop(&self, job: &Job) {
        let interval = Duration::from_secs(4);
        loop {
            let stage = job.stage.borrow().clone();
            let action = match stage {
                Stage::Photos => "upload_photo",
                Stage::Uploading { .. } => match job.quality.kind() {
                    Kind::Audio | Kind::Voice => "upload_voice",
                    Kind::Video => "upload_video",
                },
                _ => "typing",
            };
            let _ = self.bot.send_chat_action(job.chat_id, action, job.thread_id).await;
            tokio::time::sleep(interval).await;
        }
    }

    fn video_buttons(&self, job: &Job, max_available_height: Option<u32>) -> Value {
        let t = i18n::t();
        let token = self.stash_urls(job.user_id, vec![job.url.clone()], job.user_msg_id);
        let mut rows = vec![vec![ui::btn(t.btn_dl_audio, &format!("aud:{token}"), None)]];
        let can_upgrade = job.quality == Quality::Hd
            && max_available_height.is_none_or(|h| h > self.cfg.hd_height);
        if can_upgrade {
            rows.push(vec![ui::btn(t.btn_dl_hd, &format!("hq:{token}"), Some("primary"))]);
        }
        json!({ "inline_keyboard": rows })
    }

    async fn send_with_retry(&self, media: &Media<'_>, sent: &Arc<AtomicU64>) -> Result<Message, TgError> {
        let mut attempt = 0;
        loop {
            sent.store(0, Ordering::Relaxed);
            match self.bot.send_media(media, Some(sent.clone())).await {
                Err(e) if attempt < FLOOD_RETRIES && e.retry_after().is_some_and(|s| s <= FLOOD_MAX_WAIT) => {
                    attempt += 1;
                    let wait = e.retry_after().unwrap_or(1) + 1;
                    log::warn!("flood control: retrying upload in {wait}s");
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                }
                other => return other,
            }
        }
    }

    async fn send_cached(&self, job: &Job, entry: &CacheEntry, max_height: Option<u32>) -> bool {
        let kind = match entry.kind.as_str() {
            "video" => MediaKind::Video,
            "audio" => MediaKind::Audio,
            "voice" => MediaKind::Voice,
            _ => MediaKind::Document,
        };
        let caption = ui::media_caption(&self.bot.username, None);
        let reply_markup = (kind == MediaKind::Video).then(|| self.video_buttons(job, max_height));
        let media = Media {
            kind,
            chat_id: job.chat_id,
            thread_id: job.thread_id,
            source: Source::FileId(&entry.file_id),
            file_name: "",
            caption: Some(&caption),
            duration: (entry.duration > 0).then_some(entry.duration),
            width: None,
            height: None,
            title: (!entry.title.is_empty()).then_some(entry.title.as_str()),
            performer: (!entry.performer.is_empty()).then_some(entry.performer.as_str()),
            thumb: None,
            reply_markup,
        };
        match self.send_with_retry(&media, &job.sent).await {
            Ok(_) => true,
            Err(e) => {
                log::info!("cached file_id unusable ({e}); dropping it");
                self.store.cache_evict_file(&entry.file_id);
                false
            }
        }
    }

    async fn upload(&self, job: &Job, ready: &Ready) -> Result<Message, TgError> {
        let caption = ui::media_caption(&self.bot.username, None);
        let source = if self.cfg.local_api_files { Source::LocalUri(&ready.path) } else { Source::Upload(&ready.path) };
        let reply_markup =
            (ready.kind == MediaKind::Video).then(|| self.video_buttons(job, ready.probed.max_available_height));
        let mut media = Media {
            kind: ready.kind,
            chat_id: job.chat_id,
            thread_id: job.thread_id,
            source,
            file_name: &ready.file_name,
            caption: Some(&caption),
            duration: (ready.duration > 0).then_some(ready.duration),
            width: ready.width,
            height: ready.height,
            title: (!ready.title.is_empty()).then_some(ready.title.as_str()),
            performer: (!ready.performer.is_empty()).then_some(ready.performer.as_str()),
            thumb: ready.thumb.as_deref(),
            reply_markup,
        };
        job.stage.send_replace(Stage::Uploading { total: ready.size });
        match self.send_with_retry(&media, &job.sent).await {
            Err(e) if media.kind != MediaKind::Document && e.code() == Some(400) => {
                log::warn!("sending as {:?} failed ({e}); retrying as a document", media.kind);
                media.kind = MediaKind::Document;
                media.reply_markup = None;
                self.send_with_retry(&media, &job.sent).await
            }
            other => other,
        }
    }

    async fn deliver_photo_pack(&self, job: &Job, pack: &PhotoPack) -> Result<(), JobError> {
        job.stage.send_replace(Stage::Photos);
        let _up_slot = self
            .upload_slots
            .acquire()
            .await
            .map_err(|_| JobError::Dl(DlError::Internal("shutting down".into())))?;

        if let Some(audio) = &pack.audio {
            let size = audio.path.metadata().map(|m| m.len()).unwrap_or(0);
            let caption = ui::media_caption(&self.bot.username, None);
            let source =
                if self.cfg.local_api_files { Source::LocalUri(&audio.path) } else { Source::Upload(&audio.path) };
            let media = Media {
                kind: MediaKind::Audio,
                chat_id: job.chat_id,
                thread_id: job.thread_id,
                source,
                file_name: "audio.mp3",
                caption: Some(&caption),
                duration: None,
                width: None,
                height: None,
                title: (!audio.title.is_empty()).then_some(audio.title.as_str()),
                performer: (!audio.performer.is_empty()).then_some(audio.performer.as_str()),
                thumb: None,
                reply_markup: None,
            };
            if let Err(e) = self.send_with_retry(&media, &job.sent).await {
                log::warn!("slideshow audio upload failed ({size} bytes): {e}");
            }
        }

        let total = pack.images.len();
        if total == 1 {
            let path = &pack.images[0];
            let size = path.metadata().map(|m| m.len()).unwrap_or(0);
            let source = if self.cfg.local_api_files { Source::LocalUri(path) } else { Source::Upload(path) };
            let caption = ui::media_caption(&self.bot.username, Some("1 / 1"));
            self.bot
                .send_photo_file(job.chat_id, job.thread_id, source, Some(&caption), None, job.user_msg_id)
                .await
                .map_err(|err| JobError::Upload { size, err })?;
            return Ok(());
        }

        let mut offset = 0usize;
        for chunk in pack.images.chunks(10) {
            let start = offset + 1;
            let end = offset + chunk.len();
            let reply_to = if offset == 0 { job.user_msg_id } else { None };
            if chunk.len() == 1 {
                let path = &chunk[0];
                let size = path.metadata().map(|m| m.len()).unwrap_or(0);
                let source = if self.cfg.local_api_files { Source::LocalUri(path) } else { Source::Upload(path) };
                let counter = format!("{start} / {total}");
                let caption = ui::media_caption(&self.bot.username, Some(&counter));
                self.bot
                    .send_photo_file(job.chat_id, job.thread_id, source, Some(&caption), None, reply_to)
                    .await
                    .map_err(|err| JobError::Upload { size, err })?;
            } else {
                let refs: Vec<&Path> = chunk.iter().map(PathBuf::as_path).collect();
                let counter = format!("{start}–{end} / {total}");
                let caption = ui::media_caption(&self.bot.username, Some(&counter));
                let chunk_size: u64 = chunk.iter().filter_map(|p| p.metadata().ok().map(|m| m.len())).sum();
                let mut sent_ok = false;
                for attempt in 0..=FLOOD_RETRIES {
                    match self
                        .bot
                        .send_media_group(
                            job.chat_id,
                            job.thread_id,
                            &refs,
                            self.cfg.local_api_files,
                            Some(&caption),
                            reply_to,
                        )
                        .await
                    {
                        Ok(_) => {
                            sent_ok = true;
                            break;
                        }
                        Err(e) if attempt < FLOOD_RETRIES && e.retry_after().is_some_and(|s| s <= FLOOD_MAX_WAIT) => {
                            let wait = e.retry_after().unwrap_or(1) + 1;
                            tokio::time::sleep(Duration::from_secs(wait)).await;
                        }
                        Err(err) => return Err(JobError::Upload { size: chunk_size, err }),
                    }
                }
                if !sent_ok {
                    return Err(JobError::Dl(DlError::Internal("media group upload failed".into())));
                }
            }
            offset = end;
        }
        Ok(())
    }

    async fn pipeline(&self, job: &Job, dir: &Path) -> Result<(), JobError> {
        let mut dl_slot = Some(match self.slots.try_acquire() {
            Ok(p) => p,
            Err(_) => {
                job.stage.send_replace(Stage::Waiting);
                self.slots.acquire().await.map_err(|_| JobError::Dl(DlError::Internal("shutting down".into())))?
            }
        });

        if let Some(free) = sys::free_space_mb(&self.cfg.temp_dir) {
            if free < self.cfg.min_free_mb {
                log::warn!("only {free} MB free in {}", self.cfg.temp_dir.display());
                return Err(JobError::NoSpace);
            }
        }
        tokio::fs::create_dir_all(dir).await.map_err(|e| JobError::Dl(DlError::Internal(e.to_string())))?;

        let (kind, cap) = (job.quality.kind(), job.quality.cap(&self.cfg));

        // TikTok photo slideshow fast path
        if kind == Kind::Video && cachekey::is_tiktok_url(&job.url) {
            job.stage.send_replace(Stage::Probing);
            if let Some(pack) = photos::try_tiktok_slideshow(&job.url, dir).await {
                drop(dl_slot.take());
                return self.deliver_photo_pack(job, &pack).await;
            }
        }

        let lookup = |p: &Probed| self.store.cache_find(&probe_keys(job, p));
        for round in 0..2 {
            if dl_slot.is_none() {
                job.stage.send_replace(Stage::Waiting);
                dl_slot = Some(
                    self.slots.acquire().await.map_err(|_| JobError::Dl(DlError::Internal("shutting down".into())))?,
                );
            }
            let no_lookup = |_: &Probed| None;
            let lookup: ytdlp::Lookup<'_> = if round == 0 { &lookup } else { &no_lookup };
            let on_title = |t: &str| {
                job.set_title(t);
                self.store.title_put(&job.video_key, t);
            };
            let dl_start = Instant::now();
            let fetched_res =
                ytdlp::fetch(&self.cfg, &self.plugins, &job.url, kind, cap, dir, &job.stage, lookup, &on_title).await;
            let outcome = match fetched_res {
                Ok(o) => o,
                Err(err) => {
                    let photo_eligible = kind == Kind::Video
                        && matches!(
                            &err,
                            DlError::Rejected(Reject::NoMedia)
                                | DlError::Failed(_)
                        )
                        && match &err {
                            DlError::Rejected(Reject::NoMedia) => true,
                            DlError::Failed(raw) => {
                                matches!(ytdlp::classify(raw), Some(Hint::NoMedia | Hint::Unsupported))
                            }
                            _ => false,
                        };
                    if photo_eligible {
                        job.stage.send_replace(Stage::Photos);
                        if let Some(pack) = photos::try_gallery_dl(&self.cfg, &job.url, dir).await {
                            drop(dl_slot.take());
                            return self.deliver_photo_pack(job, &pack).await;
                        }
                    }
                    return Err(JobError::Dl(err));
                }
            };
            let dl_secs = dl_start.elapsed().as_secs_f64();

            match outcome {
                Outcome::Cached(entry, probed) => {
                    job.set_title(&entry.title);
                    self.store.title_put(&job.video_key, &entry.title);
                    drop(dl_slot.take());
                    if self.send_cached(job, &entry, probed.max_available_height).await {
                        log::info!("job {} served from cache after probe ({:?})", job.id, probed.video_key);
                        self.store.cache_put(&store_keys(job, &probed), entry);
                        return Ok(());
                    }
                }
                Outcome::Downloaded(fetched) => {
                    job.set_title(&fetched.title);
                    self.store.title_put(&job.video_key, &fetched.title);
                    let prep_start = Instant::now();
                    let ready = media::prepare(&self.cfg, fetched, &job.stage).await;
                    let prep_secs = prep_start.elapsed().as_secs_f64();
                    drop(dl_slot.take());

                    if ready.size > self.cfg.upload_limit_bytes() {
                        return Err(JobError::TooBigToSend(ready.size));
                    }
                    let _up_slot = self
                        .upload_slots
                        .acquire()
                        .await
                        .map_err(|_| JobError::Dl(DlError::Internal("shutting down".into())))?;
                    let up_start = Instant::now();
                    let msg =
                        self.upload(job, &ready).await.map_err(|err| JobError::Upload { size: ready.size, err })?;
                    let up_secs = up_start.elapsed().as_secs_f64();
                    log::info!(
                        "job {} timing: size={} dl={dl_secs:.1}s prep={prep_secs:.1}s upload={up_secs:.1}s",
                        job.id,
                        util::fmt_size(ready.size)
                    );
                    if let Some(entry) = cache_entry(&msg, &ready) {
                        self.store.cache_put(&store_keys(job, &ready.probed), entry);
                    }
                    return Ok(());
                }
            }
        }
        Err(JobError::Dl(DlError::Internal("cached file could not be re-sent".into())))
    }
}

async fn run_job(app: Arc<App>, job: Arc<Job>) {
    let dir = app.cfg.temp_dir.join(format!("job-{}", job.id));
    let _guard = JobGuard { app: app.clone(), id: job.id.clone(), user_id: job.user_id, dir: dir.clone() };
    let started = Instant::now();

    let mut initial_keys = vec![job.key.clone()];
    match job.quality {
        Quality::Audio => initial_keys.push(cachekey::delivered_key(&job.video_key, Kind::Audio, None)),
        Quality::Voice => initial_keys.push(cachekey::delivered_key(&job.video_key, Kind::Voice, None)),
        Quality::Hd => initial_keys.push(cachekey::delivered_key(&job.video_key, Kind::Video, Some(app.cfg.hd_height))),
        Quality::Max => {}
    }
    if let Some(entry) = app.store.cache_find(&initial_keys) {
        job.set_title(&entry.title);
        app.store.title_put(&job.video_key, &entry.title);
        if app.send_cached(&job, &entry, None).await {
            log::info!("job {} served from cache in {:.1?}", job.id, started.elapsed());
            if let Some(msg) = app.status_msg(&job.id) {
                let _ = app.bot.delete_message(job.chat_id, msg).await;
            }
            return;
        }
    }

    let Ok(_turn) = app.user_slot(job.user_id).acquire_owned().await else { return };

    let mut status_msg = app.status_msg(&job.id);
    if status_msg.is_none() {
        let markup = cancel_markup(&job.id);
        status_msg = app.deliver_status(&job, Some(markup)).await;
        if let Some(id) = status_msg {
            app.set_status_msg(&job.id, id);
        }
    }

    let status_fut = async {
        if let Some(msg) = status_msg {
            app.status_loop(&job, msg).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    let result = tokio::select! {
        r = app.pipeline(&job, &dir) => r,
        _ = status_fut => unreachable!("status loop never ends"),
        _ = app.chat_action_loop(&job) => unreachable!("chat action loop never ends"),
    };

    match result {
        Ok(()) => {
            log::info!("job {} done in {:.1}s", job.id, started.elapsed().as_secs_f64());
            let to_delete = app.status_msg(&job.id).or(status_msg);
            if let Some(msg) = to_delete {
                let _ = app.bot.delete_message(job.chat_id, msg).await;
            }
        }
        Err(err) => {
            match &err {
                JobError::Dl(DlError::Internal(e)) => log::error!("job {} internal error: {e}", job.id),
                JobError::Upload { err, .. } => log::error!("job {} upload failed: {err}", job.id),
                JobError::Dl(e) => log::info!("job {} failed: {e:?}", job.id),
                JobError::NoSpace | JobError::TooBigToSend(_) => log::warn!("job {} refused", job.id),
            }
            let to_delete = app.status_msg(&job.id).or(status_msg);
            if let Some(msg) = to_delete {
                let _ = app.bot.delete_message(job.chat_id, msg).await;
            }
            let text = error_text(i18n::t(), &app.cfg, &err, &job.url);
            app.deliver(&job, None, &text, None, job.user_msg_id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Env;

    fn test_app() -> Arc<App> {
        let dir = std::env::temp_dir().join(format!("tgmb-app-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = Env::from_pairs(&[
            ("BOT_TOKEN", "123:abc"),
            ("DATA_DIR", &dir.display().to_string()),
            ("ADMIN_USERS", "1"),
        ]);
        let cfg = Config::from_env(&env).unwrap();
        let bot = Bot::new(&cfg).unwrap();
        let store = Store::load(&cfg.data_dir);
        Arc::new(App::new(cfg, bot, store, Plugins::none()))
    }

    #[test]
    fn peek_urls_is_non_destructive_and_enforces_owner() {
        let app = test_app();
        let tok = app.stash_urls(42, vec!["https://example.com/v".into()], Some(99));
        assert_eq!(app.peek_urls(&tok, 7), Err(true));
        let first = app.peek_urls(&tok, 42).unwrap();
        let second = app.peek_urls(&tok, 42).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.1, Some(99));
    }

    #[test]
    fn required_channel_override_controls_effective_channel() {
        let app = test_app();
        assert!(app.effective_required_channel().is_none());
        app.store.set_required_channel("@mychan".into(), None, Some("My Chan".into()));
        let (ch, url, name) = app.effective_required_channel().unwrap();
        assert_eq!(ch, "@mychan");
        assert_eq!(url, "https://t.me/mychan");
        assert_eq!(name, "My Chan");
        app.store.clear_required_channel();
        assert!(app.effective_required_channel().is_none());
    }

    #[test]
    fn local_upload_status_never_shows_stuck_zero_percent() {
        let (stage, _) = watch::channel(Stage::Uploading { total: 350 * 1_048_576 });
        let job = Job {
            id: "abc".into(),
            seq: 1,
            user_id: 1,
            chat_id: 1,
            thread_id: None,
            url: "https://example.com/v".into(),
            quality: Quality::Hd,
            user_msg_id: None,
            video_key: "url:x".into(),
            key: "url:x|v@hd".into(),
            stage,
            sent: Arc::new(AtomicU64::new(0)),
            title: Mutex::new(Some("Clip".into())),
            thumb_url: Mutex::new(None),
            is_photo_status: AtomicBool::new(false),
        };
        let rendered = render_status(&job, true);
        assert!(!rendered.contains("0%"));
        assert!(rendered.contains("350 MB"));
        assert!(rendered.contains("𝑨𝒕𝒉𝒆𝒆𝒓"));
    }

    #[test]
    fn fill_helper_replaces_placeholders() {
        assert_eq!(i18n::fill("a {x}", &[("x", "1")]), "a 1");
    }
}
