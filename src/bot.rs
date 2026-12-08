//! Update routing: access control, mandatory channel gate, YouTube preview card,
//! instant HD download, commands, and callback actions.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::app::{stage_label, App, Cancel, Refusal, Request};
use crate::cachekey;
use crate::i18n::{self, fill};
use crate::meta;
use crate::sys;
use crate::telegram::{CallbackQuery, Message, Update, User};
use crate::types::{Quality, Stage};
use crate::ui;
use crate::util;
use crate::ytdlp;

const MAX_LINKS_PER_MESSAGE: usize = 50;
const STATUS_LINES: usize = 15;

/// Minimal Telegram command menu (matching user's screenshot: only `/start`).
pub fn command_list() -> Vec<(&'static str, &'static str)> {
    vec![("start", i18n::t().c_start)]
}

fn quality_default_keyboard() -> Value {
    let t = i18n::t();
    json!({
        "inline_keyboard": [
            [ui::btn(t.btn_hd, "d:hd", Some("primary"))],
            [ui::btn(t.btn_max, "d:max", Some("success"))],
        ]
    })
}

fn youtube_keyboard(token: &str) -> Value {
    let t = i18n::t();
    json!({
        "inline_keyboard": [
            [ui::btn(t.btn_video, &format!("yt:{token}:hd"), Some("primary"))],
            [
                ui::btn(t.btn_audio, &format!("yt:{token}:audio"), None),
                ui::btn(t.btn_voice, &format!("yt:{token}:voice"), None),
            ],
        ]
    })
}

fn status_menu(app: &App, user_id: i64) -> (String, Value) {
    let t = i18n::t();
    let jobs = app.user_jobs(user_id);
    let mut body = format!("◈ ↷ <b>{}</b> ({}/{})", t.status_header, jobs.len(), app.cfg.user_queue);
    let mut ordered: Vec<_> = jobs.iter().collect();
    ordered.sort_by_key(|j| (*j.stage.borrow() == Stage::Queued, j.seq));

    let mut buttons: Vec<Value> = Vec::new();
    for job in ordered.iter().take(STATUS_LINES) {
        let stage = job.stage.borrow().clone();
        let title_line = match job.title() {
            Some(title) if !title.trim().is_empty() => {
                format!("🎞️ <b>{}</b>", util::html_escape(util::truncate_chars(&title, 60)))
            }
            _ => format!("🎞️ <i>{}</i>", t.st_title_pending),
        };
        body.push_str(&format!(
            "\n\n• <code>{}</code> · {} · {}\n{}",
            job.id,
            stage_label(t, &stage),
            job.quality.label(t),
            title_line
        ));
        let btn_label = match job.title() {
            Some(title) if !title.trim().is_empty() => {
                format!("✖ {} · {}", job.id, util::truncate_chars(&title, 18))
            }
            _ => format!("✖ {}", job.id),
        };
        buttons.push(ui::btn(&btn_label, &format!("c:{}", job.id), Some("danger")));
    }

    if jobs.len() > STATUS_LINES {
        body.push_str(&format!("\n\n{} (+{})", t.status_more, jobs.len() - STATUS_LINES));
    }

    let mut rows: Vec<Vec<Value>> = buttons.into_iter().map(|b| vec![b]).collect();
    if jobs.len() > 1 {
        rows.push(vec![ui::btn(t.btn_cancel_all, "c:all", Some("danger"))]);
    }
    (ui::frame(&body), json!({ "inline_keyboard": rows }))
}

enum Access {
    Granted,
    Denied,
}

fn check_access(app: &App, msg: &Message, user: Option<&User>) -> Access {
    if app.cfg.allowed_users.is_empty() {
        return Access::Granted;
    }
    if user.is_some_and(|u| app.cfg.allowed_users.contains(&u.id) || app.is_admin(u.id)) {
        if msg.chat.is_group() && !app.store.is_active(msg.chat.id) {
            app.store.activate(msg.chat.id);
        }
        return Access::Granted;
    }
    if msg.chat.is_group() && app.store.is_active(msg.chat.id) {
        return Access::Granted;
    }
    Access::Denied
}

pub async fn handle(app: Arc<App>, update: Update) {
    if let Some(msg) = update.message {
        handle_message(&app, msg).await;
    } else if let Some(cb) = update.callback_query {
        handle_callback(&app, cb).await;
    }
}

fn parse_command<'a>(text: &'a str, bot_username: &str) -> Option<(String, &'a str)> {
    let rest = text.strip_prefix('/')?;
    let (head, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let (name, target) = head.split_once('@').unwrap_or((head, ""));
    if !target.is_empty() && !target.eq_ignore_ascii_case(bot_username) {
        return None;
    }
    Some((name.to_ascii_lowercase(), args.trim()))
}

fn urls_of(msg: &Message, text: &str) -> Vec<String> {
    let mut urls = util::extract_urls(text, MAX_LINKS_PER_MESSAGE);
    for e in msg.entities.iter().chain(&msg.caption_entities) {
        if let Some(u) = e.url.as_deref().filter(|_| e.kind == "text_link") {
            if urls.len() < MAX_LINKS_PER_MESSAGE && util::is_valid_url(u) && !urls.iter().any(|x| x == u) {
                urls.push(u.to_string());
            }
        }
    }
    urls
}

struct Ctx {
    chat: i64,
    thread: Option<i64>,
    user: i64,
}

async fn send_subscribe_gate(app: &App, chat: i64, thread: Option<i64>) {
    if let Some((_, url, name)) = app.effective_required_channel() {
        let (text, markup) = ui::subscribe_card(&name, &url);
        app.say(chat, thread, &text, Some(markup)).await;
    }
}

async fn send_youtube_preview(app: &Arc<App>, ctx: &Ctx, url: String, user_msg_id: Option<i64>) {
    let _ = app.bot.send_chat_action(ctx.chat, "typing", ctx.thread).await;
    let probe_dir = app.cfg.temp_dir.join(format!("ytprev-{}-{}", ctx.user, crate::state::now_secs()));
    let _ = tokio::fs::create_dir_all(&probe_dir).await;
    let info_res = ytdlp::probe_preview(&app.cfg, &url, &probe_dir).await;
    let _ = tokio::fs::remove_dir_all(&probe_dir).await;

    match info_res {
        Ok(info) => {
            let title = info.track.or(info.title).unwrap_or_else(|| url.clone());
            let uploader = info.artist.or(info.uploader).unwrap_or_else(|| "YouTube".to_string());
            let duration = info.duration.unwrap_or(0.0).max(0.0) as u64;
            let views = info.view_count.unwrap_or(0.0).max(0.0) as u64;
            let thumb = info.thumbnail.or_else(|| meta::quick_thumb(&url));
            let caption = ui::youtube_preview_caption(&title, &uploader, duration, views);
            let token = app.stash_urls(ctx.user, vec![url], user_msg_id);
            let markup = youtube_keyboard(&token);

            if let Some(photo_url) = thumb {
                if app.bot.send_photo(ctx.chat, ctx.thread, &photo_url, &caption, Some(markup.clone()), user_msg_id).await.is_ok() {
                    return;
                }
            }
            let _ = app.bot.send_message(ctx.chat, ctx.thread, &caption, Some(markup), user_msg_id).await;
        }
        Err(e) => {
            log::debug!("youtube preview probe failed ({e:?}), falling back to instant HD download");
            let quality = app.store.default_quality(ctx.user).unwrap_or(Quality::Hd);
            enqueue_all(app, ctx, vec![url], quality, user_msg_id).await;
        }
    }
}

async fn enqueue_all(app: &Arc<App>, ctx: &Ctx, urls: Vec<String>, quality: Quality, user_msg_id: Option<i64>) {
    let t = i18n::t();
    let single = urls.len() == 1;
    let (mut added, mut skipped) = (0usize, 0usize);
    let mut problems: Vec<String> = Vec::new();

    for url in urls {
        let req = Request {
            chat_id: ctx.chat,
            thread_id: ctx.thread,
            user_id: ctx.user,
            url,
            quality,
            status_msg: None,
            user_msg_id,
        };
        match app.enqueue(req) {
            Ok(_) => added += 1,
            Err(Refusal::UserQueueFull) => skipped += 1,
            Err(r) => {
                let text = r.text(t);
                if !problems.contains(&text) {
                    problems.push(text);
                }
            }
        }
    }

    if single && added == 1 {
        return;
    }

    let mut lines = Vec::new();
    if added > 0 && !single && skipped == 0 {
        lines.push(fill(t.queued_n, &[("count", &added.to_string())]));
    }
    if skipped > 0 {
        if added == 0 {
            lines.push(t.user_queue_full.to_string());
        } else {
            lines.push(fill(
                t.queue_partial,
                &[("added", &added.to_string()), ("total", &(added + skipped).to_string())],
            ));
        }
    }
    lines.extend(problems);
    if lines.is_empty() {
        return;
    }
    let text = ui::frame(&lines.join("\n"));
    let summary_msg = app.bot.send_message(ctx.chat, ctx.thread, &text, None, user_msg_id).await.ok().map(|m| m.message_id);
    if skipped == 0 && added > 0 {
        if let Some(msg_id) = summary_msg {
            let bot = app.bot.clone();
            let chat_id = ctx.chat;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                let _ = bot.delete_message(chat_id, msg_id).await;
            });
        }
    }
}

async fn handle_message(app: &Arc<App>, msg: Message) {
    let Some(user) = msg.from.clone() else { return };
    if user.is_bot {
        return;
    }
    let text = msg.text.as_deref().or(msg.caption.as_deref()).unwrap_or("").to_string();
    let command = parse_command(&text, &app.bot.username);
    if text.starts_with('/') && command.is_none() {
        return;
    }

    let t = i18n::t();
    let ctx = Ctx { chat: msg.chat.id, thread: msg.thread(), user: user.id };

    if matches!(check_access(app, &msg, Some(&user)), Access::Denied) {
        log::warn!("denied user {} in chat {}", user.id, ctx.chat);
        if !msg.chat.is_group() || command.is_some() {
            app.say(ctx.chat, ctx.thread, &ui::frame(t.not_authorized), None).await;
        }
        return;
    }

    if !app.check_subscription(user.id, false).await {
        send_subscribe_gate(app, ctx.chat, ctx.thread).await;
        return;
    }

    if let Some((cmd, args)) = command {
        run_command(app, &msg, &ctx, &cmd, args).await;
        return;
    }

    let urls = urls_of(&msg, &text);
    if urls.is_empty() {
        let addressed = !msg.chat.is_group()
            || msg.reply_to_message.as_ref().and_then(|r| r.from.as_ref()).is_some_and(|f| f.id == app.bot.id)
            || (!app.bot.username.is_empty()
                && text.to_lowercase().contains(&format!("@{}", app.bot.username.to_lowercase())));
        if addressed && msg.text.is_some() {
            app.say(ctx.chat, ctx.thread, &ui::frame(t.nudge), None).await;
        }
        return;
    }

    if app.user_room(user.id) == 0 {
        app.say(ctx.chat, ctx.thread, &ui::frame(t.user_queue_full), None).await;
        return;
    }

    if urls.len() == 1 && cachekey::is_youtube_url(&urls[0]) {
        send_youtube_preview(app, &ctx, urls.into_iter().next().unwrap(), Some(msg.message_id)).await;
        return;
    }

    let quality = app.store.default_quality(user.id).unwrap_or(Quality::Hd);
    enqueue_all(app, &ctx, urls, quality, Some(msg.message_id)).await;
}

async fn run_command(app: &Arc<App>, msg: &Message, ctx: &Ctx, cmd: &str, args: &str) {
    let t = i18n::t();
    let (chat, thread) = (ctx.chat, ctx.thread);
    let mut words = args.split_whitespace();
    let first = words.next().map(str::to_ascii_lowercase);

    match cmd {
        "start" => app.say(chat, thread, &ui::frame(&format!("◈ ↷ <b>{}</b>", t.welcome)), None).await,
        "help" => {
            let mut limits = fill(t.help_limits, &[("size", &util::fmt_size(app.cfg.max_file_bytes))]);
            if app.cfg.max_duration > 0 {
                limits.push('\n');
                limits.push_str(&fill(
                    t.help_limit_duration,
                    &[("duration", &util::fmt_duration(app.cfg.max_duration))],
                ));
            }
            let body = format!(
                "◈ ↷ <b>{}</b>\n\n\
                 • أرسل أي رابط من تيك توك، إنستغرام، إكس، بينتريست أو غيرها للتحميل الفوري بجودة HD (مع دعم منشورات الصور والسلايدشو).\n\
                 • روابط يوتيوب تعرض بطاقة اختيار (فيديو / صوت / فويس).\n\
                 • الأوامر: <code>/quality</code> · <code>/status</code> · <code>/cancel</code> · <code>/clear</code>\n\n\
                 <b>الحدود:</b>\n{limits}",
                t.help
            );
            app.say(chat, thread, &ui::frame(&body), None).await;
        }
        "quality" => {
            let current = app.store.default_quality(ctx.user).unwrap_or(Quality::Hd).label(t);
            let text = ui::frame(&format!("◈ ↷ <b>{}</b>", fill(t.quality_current, &[("quality", current)])));
            app.say(chat, thread, &text, Some(quality_default_keyboard())).await;
        }
        "status" => {
            if app.user_jobs(ctx.user).is_empty() {
                app.say(chat, thread, &ui::frame(t.status_empty), None).await;
                return;
            }
            let (text, markup) = status_menu(app, ctx.user);
            app.say(chat, thread, &text, Some(markup)).await;
        }
        "cancel" => {
            let id = match first.as_deref() {
                Some("all") => {
                    let n = app.cancel_all(ctx.user).await;
                    let text = ui::frame(&fill(t.cancelled_n, &[("count", &n.to_string())]));
                    app.say(chat, thread, &text, None).await;
                    return;
                }
                Some(id) => id.to_string(),
                None => {
                    let jobs = app.user_jobs(ctx.user);
                    if jobs.len() != 1 {
                        app.say(chat, thread, &ui::frame(t.cancel_usage), None).await;
                        return;
                    }
                    jobs[0].id.clone()
                }
            };
            match app.cancel(&id, ctx.user).await {
                Cancel::Done => {}
                Cancel::Denied => app.say(chat, thread, &ui::frame(t.cancel_denied), None).await,
                Cancel::NotFound => app.say(chat, thread, &ui::frame(t.cancel_fail), None).await,
            }
        }
        "clear" | "clean" => {
            if msg.chat.is_group() && !app.is_admin(ctx.user) {
                app.say(chat, thread, &ui::frame(t.not_authorized), None).await;
                return;
            }
            let count: usize = first.as_deref().and_then(|s| s.parse().ok()).unwrap_or(100).clamp(1, 500);
            let mut remaining = count;
            let mut current_id = msg.message_id;
            while remaining > 0 && current_id > 0 {
                let batch_size = remaining.min(100);
                let start_id = current_id.saturating_sub(batch_size as i64 - 1).max(1);
                let ids: Vec<i64> = (start_id..=current_id).rev().collect();
                if ids.is_empty() {
                    break;
                }
                let _ = app.bot.delete_messages(chat, &ids).await;
                if start_id <= 1 {
                    break;
                }
                current_id = start_id - 1;
                remaining -= ids.len();
            }
            if let Ok(confirm_msg) = app.bot.send_message(chat, thread, &ui::frame(t.cleared), None, None).await {
                let bot = app.bot.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    let _ = bot.delete_message(chat, confirm_msg.message_id).await;
                });
            }
        }
        "channel" => {
            if !app.is_admin(ctx.user) {
                app.say(chat, thread, &ui::frame(t.not_authorized), None).await;
                return;
            }
            let raw = args.trim();
            if raw.is_empty() {
                let body = match app.effective_required_channel() {
                    Some((ch, url, name)) => format!(
                        "◈ ↷ <b>الاشتراك الإجباري مفعّل</b>\n\n\
                         • القناة: <code>{}</code>\n\
                         • الاسم: <b>{}</b>\n\
                         • الرابط: <code>{}</code>\n\n\
                         للتعطيل: <code>/channel off</code>",
                        util::html_escape(&ch),
                        util::html_escape(&name),
                        util::html_escape(&url)
                    ),
                    None => "◈ ↷ <b>الاشتراك الإجباري معطّل حالياً.</b>\n\nللتفعيل:\n<code>/channel @username [url] [الاسم]</code>".to_string(),
                };
                app.say(chat, thread, &ui::frame(&body), None).await;
                return;
            }
            if raw.eq_ignore_ascii_case("off") || raw.eq_ignore_ascii_case("clear") {
                app.store.clear_required_channel();
                app.clear_all_membership_cache();
                app.say(chat, thread, &ui::frame("◈ ↷ <b>تم تعطيل الاشتراك الإجباري بنجاح.</b>"), None).await;
                return;
            }
            let parts: Vec<&str> = raw.split_whitespace().collect();
            let channel = parts[0].to_string();
            let (url, name) = if let Some(second) = parts.get(1) {
                if second.starts_with("http://") || second.starts_with("https://") {
                    let rest_name = (parts.len() > 2).then(|| parts[2..].join(" "));
                    (Some((*second).to_string()), rest_name)
                } else {
                    (None, Some(parts[1..].join(" ")))
                }
            } else {
                (None, None)
            };
            app.store.set_required_channel(channel.clone(), url, name);
            app.clear_all_membership_cache();
            let body = format!(
                "◈ ↷ <b>تم ضبط القناة الإجبارية بنجاح</b>\n\n\
                 • القناة: <code>{}</code>\n\
                 • تأكد أن البوت مشرف داخل القناة حتى يعمل التحقق.",
                util::html_escape(&channel)
            );
            app.say(chat, thread, &ui::frame(&body), None).await;
        }
        "stats" | "admin" => {
            if !app.is_admin(ctx.user) {
                app.say(chat, thread, &ui::frame(t.not_authorized), None).await;
                return;
            }
            let uptime = util::fmt_duration(app.uptime().as_secs());
            let active = app.active_jobs();
            let cache_entries = app.store.cache_count();
            let mem = sys::process_memory_mb().map(|m| format!("{m} MB")).unwrap_or_else(|| "غير متاح".to_string());
            let disk = sys::free_space_mb(&app.cfg.temp_dir)
                .map(|d| format!("{d} MB"))
                .unwrap_or_else(|| "غير متاح".to_string());
            let chan = app
                .effective_required_channel()
                .map(|(c, _, _)| util::html_escape(&c))
                .unwrap_or_else(|| "معطّل".to_string());

            let body = format!(
                "◈ ↷ <b>لوحة حالة النظام والبوت</b>\n\n\
                 • <b>الإصدار:</b> <code>tg-media-bot {}</code>\n\
                 • <b>مدة التشغيل:</b> <code>{uptime}</code>\n\
                 • <b>المهام النشطة:</b> <code>{active}</code>\n\
                 • <b>الكاش:</b> <code>{cache_entries}</code>\n\
                 • <b>الذاكرة (RAM):</b> <code>{mem}</code>\n\
                 • <b>المساحة الحرة:</b> <code>{disk}</code>\n\
                 • <b>القناة الإجبارية:</b> <code>{chan}</code>\n\
                 • <b>التحميل المتوازي:</b> <code>{}</code> · <b>aria2:</b> <code>{}</code>",
                env!("CARGO_PKG_VERSION"),
                app.cfg.max_parallel,
                if app.cfg.use_aria2 { "مفعّل" } else { "معطّل" }
            );
            app.say(chat, thread, &ui::frame(&body), None).await;
        }
        "clean_cache" | "cleancache" => {
            if !app.is_admin(ctx.user) {
                app.say(chat, thread, &ui::frame(t.not_authorized), None).await;
                return;
            }
            let count = app.store.clear_cache();
            let body = format!("◈ ↷ <b>تم تنظيف الكاش:</b> حذف <code>{count}</code> عنصر.");
            app.say(chat, thread, &ui::frame(&body), None).await;
        }
        "broadcast" => {
            if !app.is_admin(ctx.user) {
                app.say(chat, thread, &ui::frame(t.not_authorized), None).await;
                return;
            }
            if args.trim().is_empty() {
                app.say(chat, thread, &ui::frame("الاستخدام: <code>/broadcast الرسالة</code>"), None).await;
                return;
            }
            let chats = app.store.known_chats();
            let mut sent = 0usize;
            let mut failed = 0usize;
            for target_chat in chats {
                match app.bot.send_message(target_chat, None, &ui::frame(args), None, None).await {
                    Ok(_) => sent += 1,
                    Err(_) => failed += 1,
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            let body = format!("◈ ↷ <b>اكتمل البث:</b> تم إرسال <code>{sent}</code> · فشل <code>{failed}</code>.");
            app.say(chat, thread, &ui::frame(&body), None).await;
        }
        _ => {
            if !msg.chat.is_group() {
                app.say(chat, thread, &ui::frame(t.nudge), None).await;
            }
        }
    }
}

async fn handle_callback(app: &Arc<App>, cb: CallbackQuery) {
    let data = cb.data.clone().unwrap_or_default();
    let Some(msg) = cb.message.as_ref() else {
        app.bot.answer_callback(&cb.id, None, false).await;
        return;
    };
    let t = i18n::t();

    if matches!(check_access(app, msg, Some(&cb.from)), Access::Denied) {
        app.bot.answer_callback(&cb.id, Some(t.not_authorized), true).await;
        return;
    }

    let (prefix, rest) = data.split_once(':').unwrap_or((data.as_str(), ""));

    if prefix == "sub" {
        if app.check_subscription(cb.from.id, true).await {
            app.bot.answer_callback(&cb.id, Some(t.subscribe_verified), false).await;
            let _ = app
                .bot
                .edit_message(msg.chat.id, msg.message_id, &ui::frame(&format!("◈ ↷ <b>{}</b>", t.welcome)), None)
                .await;
        } else {
            app.bot.answer_callback(&cb.id, Some(t.subscribe_missing), true).await;
        }
        return;
    }

    if !app.check_subscription(cb.from.id, false).await {
        app.bot.answer_callback(&cb.id, Some(t.subscribe_missing), true).await;
        send_subscribe_gate(app, msg.chat.id, msg.thread()).await;
        return;
    }

    let ctx = Ctx { chat: msg.chat.id, thread: msg.thread(), user: cb.from.id };

    match prefix {
        "yt" => {
            let (token, code) = rest.split_once(':').unwrap_or((rest, ""));
            let Some(quality) = Quality::parse(code) else {
                app.bot.answer_callback(&cb.id, None, false).await;
                return;
            };
            match app.peek_urls(token, cb.from.id) {
                Ok((urls, user_msg_id)) => {
                    app.bot.answer_callback(&cb.id, Some(quality.label(t)), false).await;
                    enqueue_all(app, &ctx, urls, quality, user_msg_id).await;
                }
                Err(true) => app.bot.answer_callback(&cb.id, Some(t.not_yours), true).await,
                Err(false) => app.bot.answer_callback(&cb.id, Some(t.picker_expired), true).await,
            }
        }
        "aud" => match app.peek_urls(rest, cb.from.id) {
            Ok((urls, user_msg_id)) => {
                app.bot.answer_callback(&cb.id, Some(t.btn_audio), false).await;
                enqueue_all(app, &ctx, urls, Quality::Audio, user_msg_id).await;
            }
            Err(true) => app.bot.answer_callback(&cb.id, Some(t.not_yours), true).await,
            Err(false) => app.bot.answer_callback(&cb.id, Some(t.picker_expired), true).await,
        },
        "hq" => match app.peek_urls(rest, cb.from.id) {
            Ok((urls, user_msg_id)) => {
                app.bot.answer_callback(&cb.id, Some(t.btn_max), false).await;
                enqueue_all(app, &ctx, urls, Quality::Max, user_msg_id).await;
            }
            Err(true) => app.bot.answer_callback(&cb.id, Some(t.not_yours), true).await,
            Err(false) => app.bot.answer_callback(&cb.id, Some(t.picker_expired), true).await,
        },
        "d" => {
            let Some(choice) = Quality::parse(rest).filter(|q| matches!(q, Quality::Hd | Quality::Max)) else {
                app.bot.answer_callback(&cb.id, None, false).await;
                return;
            };
            app.store.set_default_quality(cb.from.id, Some(choice));
            app.bot.answer_callback(&cb.id, Some(choice.label(t)), false).await;
            let text = ui::frame(&format!("◈ ↷ <b>{}</b>", fill(t.quality_set, &[("quality", choice.label(t))])));
            let _ = app.bot.edit_message(msg.chat.id, msg.message_id, &text, None).await;
        }
        "c" => {
            let is_status_list = msg.text.as_deref().is_some_and(|txt| txt.contains(t.status_header));
            if rest == "all" {
                let n = app.cancel_all(cb.from.id).await;
                let text = fill(t.cancelled_n, &[("count", &n.to_string())]);
                app.bot.answer_callback(&cb.id, Some(&text), false).await;
                if is_status_list {
                    let _ = app.bot.edit_message(msg.chat.id, msg.message_id, &ui::frame(t.status_empty), None).await;
                }
                return;
            }
            match app.cancel(rest, cb.from.id).await {
                Cancel::Done => {
                    app.bot.answer_callback(&cb.id, Some(t.cancelled), false).await;
                    if is_status_list {
                        let remaining = app.user_jobs(cb.from.id);
                        if remaining.is_empty() {
                            let _ = app
                                .bot
                                .edit_message(msg.chat.id, msg.message_id, &ui::frame(t.status_empty), None)
                                .await;
                        } else {
                            let (text, markup) = status_menu(app, cb.from.id);
                            let _ = app.bot.edit_message(msg.chat.id, msg.message_id, &text, Some(markup)).await;
                        }
                    }
                }
                Cancel::Denied => app.bot.answer_callback(&cb.id, Some(t.cancel_denied), true).await,
                Cancel::NotFound => {
                    app.bot.answer_callback(&cb.id, None, false).await;
                    let _ = app.bot.clear_reply_markup(msg.chat.id, msg.message_id).await;
                }
            }
        }
        _ => app.bot.answer_callback(&cb.id, None, false).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_keyboards() {
        assert_eq!(parse_command("/start", "mybot"), Some(("start".to_string(), "")));
        assert_eq!(parse_command("/channel@MyBot @ch", "mybot"), Some(("channel".to_string(), "@ch")));
        assert_eq!(parse_command("/start@otherbot", "mybot"), None);
        assert_eq!(parse_command("hello", "mybot"), None);

        assert_eq!(command_list().len(), 1);
        assert_eq!(command_list()[0].0, "start");

        for kb in [quality_default_keyboard(), youtube_keyboard("tok123")] {
            for row in kb["inline_keyboard"].as_array().unwrap() {
                for b in row.as_array().unwrap() {
                    assert!(b["callback_data"].as_str().unwrap().len() <= 64);
                }
            }
        }
        let yt = youtube_keyboard("tok").to_string();
        assert!(yt.contains("yt:tok:hd") && yt.contains("yt:tok:audio") && yt.contains("yt:tok:voice"));
        assert!(yt.contains("\"style\":\"primary\""));
    }

    #[tokio::test]
    async fn status_menu_renders_in_arabic_atheer_frame() {
        let dir = std::env::temp_dir().join(format!("tgmb-bot-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = crate::config::Env::from_pairs(&[
            ("BOT_TOKEN", "123:abc"),
            ("DATA_DIR", &dir.display().to_string()),
        ]);
        let cfg = crate::config::Config::from_env(&env).unwrap();
        let bot = crate::telegram::Bot::new(&cfg).unwrap();
        let store = crate::state::Store::load(&cfg.data_dir);
        let plugins = crate::plugins::Plugins::none();
        let app = Arc::new(App::new(cfg, bot, store, plugins));

        let req = Request {
            chat_id: 10,
            thread_id: None,
            user_id: 42,
            url: "https://www.tiktok.com/@user/video/7300000000000000001".into(),
            quality: Quality::Hd,
            status_msg: None,
            user_msg_id: None,
        };
        let job = app.enqueue(req).unwrap();
        job.set_title("Test Clip");

        let (text, kb) = status_menu(&app, 42);
        assert!(text.contains("Test Clip"));
        assert!(text.contains("𝑨𝒕𝒉𝒆𝒆𝒓"));
        assert!(text.contains(&job.id));

        for row in kb["inline_keyboard"].as_array().unwrap() {
            for b in row.as_array().unwrap() {
                assert!(b["callback_data"].as_str().unwrap().starts_with("c:"));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
