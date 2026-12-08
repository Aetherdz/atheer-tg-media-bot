# 𝑨𝒕𝒉𝒆𝒆𝒓 — Telegram Media Downloader Bot (Rust)

بوت تيليجرام مفتوح المصدر مكتوب بلغة **Rust** لتحميل الفيديوهات والصوتيات والصور والسلايدشو بأقصى سرعة ممكنة على السيرفرات السحابية (حتى **2 GB** للملف الواحد عبر Telegram Local Bot API)، بواجهة عربية كاملة مزخرفة بهوية **`𝑨𝒕𝒉𝒆𝒆𝒓`** ودعم ألوان أزرار **Telegram Bot API 9.4**.

- **الموقع الرسمي والتوثيق التفاعلي:** [aetherdz.github.io/atheer-tg-media-bot](https://aetherdz.github.io/atheer-tg-media-bot/)
- **مبني ومطور على أساس:** [`antlis/tg-media-bot`](https://github.com/antlis/tg-media-bot)

---

## المميزات الأساسية

### 1) محرك السرعة القصوى
- **تحميل متعدد الاتصالات بـ `aria2c`:** 16 اتصال متوازي (`-x 16 -s 16 -k 1M --file-allocation=none --enable-http-pipelining=true`) مع رجوع تلقائي آمن إلى المحرك الأصلي عند أي فشل.
- **تسريع `yt-dlp` وDeno:** تفعيل `--concurrent-fragments 16` و`--http-chunk-size 10M` و`--buffer-size 4M` مع كاش دائم (`--cache-dir`) وإزالة `--jitless` من Deno لتسريع فحص روابط يوتيوب.
- **بدون إعادة ترميز بطيئة:** `TRANSCODE=never` افتراضيا مع تفضيل `H.264 + AAC` و`FFMPEG_THREADS=0` (استخدام كل أنوية المعالج) وتوليد الصور المصغرة بالتوازي (`tokio::join!`).
- **رفع سريع حتى 2 GB:** عبر `telegram-bot-api` المحلي ومشاركة الملفات مباشرة (`LOCAL_API_SHARED_FILES=true`) بدون نسخ HTTP إضافي، مع تسجيل زمن كل مرحلة (`dl` / `prep` / `upload` / `total`) في السجلات.

### 2) تدفق تحميل ذكي حسب المنصة
- **يوتيوب:** يعرض بطاقة معاينة بالصورة المصغرة + العنوان + القناة + المدة + المشاهدات مع 3 أزرار:
  - `Video.` (تحميل فيديو HD)
  - `Audio.` (ملف صوتي)
  - `Voice.` (تحويل حقيقي إلى رسالة صوتية `OGG/Opus` عبر `sendVoice`)
- **باقي المنصات (تيك توك، إنستغرام، إكس، بينتريست، ريدت، فيميو وغيرها):** تحميل فوري بجودة **HD** مع إبقاء رسالة الرابط للمستخدم، وأزرار مباشرة أسفل الفيديو:
  - `تحميل كملف صوتي.`
  - `تحميل باعلى دقه HD.` (حتى 4K / 2160p)
- **دعم منشورات الصور والسلايدشو:**
  - **سلايدشو تيك توك:** استخراج عبر `tikwm.com/api` وتحميل الصور بالتوازي وإرسالها في ألبومات سريعة (كل 10 صور بألبوم مع الترقيم) + إرسال الصوت المرافق للمنشور تلقائيا.
  - **صور وكاروسيل إنستغرام وإكس وبينتريست وغيرها:** دمج `gallery-dl` مع تحويل تلقائي لصور `webp` إلى `jpg` وإرسالها في ألبومات سريعة.

### 3) واجهة عربية احترافية + اشتراك إجباري
- عربي بالكامل بدون قوائم لغات مزدحمة، وبقائمة أوامر نظيفة (`/start` فقط للمستخدمين).
- ألوان أزرار Telegram Bot API 9.4 (`primary` / `success` / `danger`) مع رجوع تلقائي بدون الألوان لو رفضها سيرفر قديم.
- نظام **اشتراك إجباري في قناة** مع كاش تحقق لمدة 120 ثانية وإدارة فورية عبر `.env` أو الأمر `/channel`.

---

## التنصيب التلقائي بأمر واحد (سيرفرات VPS و`atlair.gg`)

يعمل المثبّت تلقائيا على كل من **سيرفرات Docker** (مع Local Bot API حتى 2 GB) و**لوحات الاستضافة بدون Docker** مثل **`atlair.gg`** (يجهز البيئة و`yt-dlp` و`gallery-dl` ويبني البوت ويضبط `.env` و`start.sh` بالكامل):

> **مهم بشأن حد الرفع:** وضع `--native` يستخدم Telegram Bot API العام، وحده المعتاد 50 MB للملف. رفع الملفات الكبيرة، حتى حد 2000 MB المعلن لـ Telegram Local Bot API، يتطلب Docker Compose مع خدمة `telegram-bot-api` عاملة وتعبئة `TELEGRAM_API_ID` و`TELEGRAM_API_HASH`؛ هذا غير متاح في تثبيت `--native`/لوحات الاستضافة. يعتمد الحجم الفعلي أيضا على حدود Telegram والمساحة الحرة وإعدادات الخادم.
### YouTube: sign-in / bot challenge

YouTube may reject server-side yt-dlp requests with `Sign in to confirm you're not a bot`. This is a YouTube-side restriction, not a guaranteed bypass: retry later, update yt-dlp, or configure a valid `cookies.txt` exported from a YouTube session you control. On a native install, put it at `~/atheer-tg-media-bot/cookies/cookies.txt` (or set `COOKIES_FILE` in `.env` to its absolute path). With the provided Docker Compose setup, put it at `cookies/cookies.txt` beside `docker-compose.yml`; Compose mounts that folder and sets the in-container path to `/cookies/cookies.txt`. Restart the bot after adding/changing the file. Keep it private (`chmod 600`), never commit or send it to anyone, and rotate/revoke the session if it is exposed. Cookies can expire and may not resolve every restriction. Do not use another person's session.

```bash
curl -fsSL https://raw.githubusercontent.com/Aetherdz/atheer-tg-media-bot/main/install.sh | bash
```

خيارات إضافية للمثبّت:
- فرض وضع Docker: `curl -fsSL https://raw.githubusercontent.com/Aetherdz/atheer-tg-media-bot/main/install.sh | bash -s -- --docker`
- فرض وضع اللوحات المباشر (`atlair.gg` / بدون Docker): `curl -fsSL https://raw.githubusercontent.com/Aetherdz/atheer-tg-media-bot/main/install.sh | bash -s -- --native`

---

## التشغيل اليدوي عبر Docker Compose

```bash
git clone https://github.com/Aetherdz/atheer-tg-media-bot.git
cd atheer-tg-media-bot
cp .env.example .env
nano .env
docker compose up -d --build
```

لمتابعة السجلات وسرعة كل مرحلة:

```bash
docker compose logs -f bot
```

---

## أهم متغيرات ملف `.env`

| المتغير | الافتراضي | الوصف |
|---|---|---|
| `BOT_TOKEN` | مطلوب | توكن البوت من `@BotFather` |
| `TELEGRAM_API_ID` | مطلوب | رقم التطبيق من `my.telegram.org/apps` للسيرفر المحلي (2 GB) |
| `TELEGRAM_API_HASH` | مطلوب | هاش التطبيق من `my.telegram.org/apps` |
| `ADMIN_USERS` | فارغ | معرّفات الأدمن (مفصولة بفاصلة) لأوامر الإدارة وتجاوز القناة |
| `ALLOWED_USERS` | فارغ | اتركه فارغا للوضع العام (مع حماية القناة الإجبارية) |
| `REQUIRED_CHANNEL` | فارغ | يوزر القناة (`@channel`) أو ID (`-100...`) للاشتراك الإجباري |
| `REQUIRED_CHANNEL_NAME` | `✦ القناة الرسمية ✦` | الاسم الظاهر على زر الاشتراك |
| `REQUIRED_CHANNEL_URL` | تلقائي | رابط القناة أو رابط الدعوة الخاصة |
| `HD_HEIGHT` | `720` | دقة التحميل الفوري الافتراضية (`720` أو `1080`) |
| `MAX_HEIGHT` | `2160` | الحد الأعلى عند الضغط على زر أعلى دقة |
| `USE_ARIA2` | `true` | تفعيل التحميل متعدد الاتصالات عبر `aria2c` |
| `ARIA2_CONNECTIONS` | `16` | عدد الاتصالات المتوازية لكل ملف |
| `CONCURRENT_FRAGMENTS` | `16` | عدد الأجزاء المتوازية لتدفقات HLS/DASH |

---

## أوامر الإدارة (للمشرفين في `ADMIN_USERS`)

- `/channel` — عرض حالة الاشتراك الإجباري الحالية
- `/channel @username https://t.me/username اسم القناة` — تفعيل أو تحديث القناة الإجبارية فورا بدون إعادة تشغيل
- `/channel off` — تعطيل الاشتراك الإجباري
- `/stats` — عرض إحصائيات السيرفر والذاكرة والمساحة والمهام النشطة
- `/cleancache` — تنظيف كاش `file_id`
- `/broadcast الرسالة` — إرسال إشعار لجميع المحادثات المسجلة

> ملاحظة: لتعمل ميزة الاشتراك الإجباري يجب ترقية البوت كمشرف داخل القناة.

---

## البناء والاختبار محليا (للمطورين)

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo check --release
```

## الترخيص

موزع تحت رخصة **MIT** — راجع ملف [`LICENSE`](LICENSE).
