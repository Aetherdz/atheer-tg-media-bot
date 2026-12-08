#!/usr/bin/env bash
set -euo pipefail

REPO_URL="${REPO_URL:-https://github.com/Aetherdz/atheer-tg-media-bot.git}"
INSTALL_DIR="${INSTALL_DIR:-$HOME/atheer-tg-media-bot}"
MODE="auto"

for arg in "$@"; do
  case "$arg" in
    --docker) MODE="docker" ;;
    --native) MODE="native" ;;
    --dir=*) INSTALL_DIR="${arg#*=}" ;;
    -h|--help)
      cat <<'USAGE'
Atheer TG Media Bot — One-Line Installer

Usage:
  curl -fsSL https://raw.githubusercontent.com/Aetherdz/atheer-tg-media-bot/main/install.sh | bash
  bash install.sh [--docker | --native] [--dir=/path/to/install]

Options:
  --docker   Force Docker Compose setup (recommended, supports 2 GB Local Bot API)
  --native   Force bare-metal / container panel setup (standard Telegram API upload limit)
  --dir=PATH Custom installation directory (default: ~/atheer-tg-media-bot)
USAGE
      exit 0
      ;;
  esac
done

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[1;36m[Atheer]\033[0m %s\n' "$*"; }
ok()   { printf '\033[1;32m[OK]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[WARN]\033[0m %s\n' "$*"; }
err()  { printf '\033[1;31m[ERR]\033[0m %s\n' "$*" >&2; }

need_cmd() { command -v "$1" >/dev/null 2>&1; }

prompt_val() {
  local var_name="$1" prompt_text="$2" default_val="${3:-}" secret="${4:-0}"
  local current="${!var_name:-}"
  if [ -n "$current" ]; then
    return 0
  fi
  if [ -r /dev/tty ]; then
    local input=""
    if [ "$secret" = "1" ]; then
      printf "%s" "$prompt_text" > /dev/tty
      IFS= read -r -s input < /dev/tty || true
      printf "\n" > /dev/tty
    else
      if [ -n "$default_val" ]; then
        printf "%s [%s]: " "$prompt_text" "$default_val" > /dev/tty
      else
        printf "%s: " "$prompt_text" > /dev/tty
      fi
      IFS= read -r input < /dev/tty || true
    fi
    input="${input:-$default_val}"
    printf -v "$var_name" '%s' "$input"
  else
    printf -v "$var_name" '%s' "$default_val"
  fi
}

bold "===================================================="
bold "  Atheer TG Media Bot — Automated Installer (Rust)"
bold "===================================================="

if ! need_cmd git; then
  err "git is required. Install git first (e.g. apt-get update && apt-get install -y git)."
  exit 1
fi

if [ -d "$INSTALL_DIR/.git" ]; then
  info "Updating existing checkout in $INSTALL_DIR ..."
  git -C "$INSTALL_DIR" pull --ff-only
else
  info "Cloning repository into $INSTALL_DIR ..."
  git clone --depth 1 "$REPO_URL" "$INSTALL_DIR"
fi

cd "$INSTALL_DIR"
mkdir -p cookies plugins data data/tmp

# Detect execution mode
if [ "$MODE" = "auto" ]; then
  if need_cmd docker && docker compose version >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
    MODE="docker"
  else
    MODE="native"
  fi
fi
info "Selected install mode: $MODE"

# Configure .env if missing
if [ ! -f .env ]; then
  info "Configuring .env (leave optional values empty to skip)..."
  BOT_TOKEN="${BOT_TOKEN:-}"
  ADMIN_USERS="${ADMIN_USERS:-}"
  TELEGRAM_API_ID="${TELEGRAM_API_ID:-}"
  TELEGRAM_API_HASH="${TELEGRAM_API_HASH:-}"
  REQUIRED_CHANNEL="${REQUIRED_CHANNEL:-}"
  REQUIRED_CHANNEL_NAME="${REQUIRED_CHANNEL_NAME:-}"
  REQUIRED_CHANNEL_URL="${REQUIRED_CHANNEL_URL:-}"
  HD_HEIGHT="${HD_HEIGHT:-}"

  prompt_val BOT_TOKEN "Bot Token (@BotFather): " "" 1
  prompt_val ADMIN_USERS "Admin Telegram User ID (e.g. from @userinfobot)" "" 0
  if [ "$MODE" = "docker" ]; then
    prompt_val TELEGRAM_API_ID "TELEGRAM_API_ID (for 2 GB Local Bot API, optional)" "" 0
    if [ -n "$TELEGRAM_API_ID" ]; then
      prompt_val TELEGRAM_API_HASH "TELEGRAM_API_HASH: " "" 1
    fi
  fi
  prompt_val REQUIRED_CHANNEL "Mandatory Channel (@username or -100id, optional)" "" 0
  if [ -n "$REQUIRED_CHANNEL" ]; then
    prompt_val REQUIRED_CHANNEL_NAME "Channel Button Name" "✦ القناة الرسمية ✦" 0
    prompt_val REQUIRED_CHANNEL_URL "Channel Join URL (auto if @username)" "" 0
  fi
  prompt_val HD_HEIGHT "Default HD height (720 or 1080)" "720" 0

  {
    printf "BOT_TOKEN=%s\n" "$BOT_TOKEN"
    printf "ALLOWED_USERS=\n"
    printf "ADMIN_USERS=%s\n" "$ADMIN_USERS"
    if [ -n "$TELEGRAM_API_ID" ] && [ -n "$TELEGRAM_API_HASH" ]; then
      printf "TELEGRAM_API_ID=%s\n" "$TELEGRAM_API_ID"
      printf "TELEGRAM_API_HASH=%s\n" "$TELEGRAM_API_HASH"
    fi
    if [ -n "$REQUIRED_CHANNEL" ]; then
      printf "REQUIRED_CHANNEL=%s\n" "$REQUIRED_CHANNEL"
      printf "REQUIRED_CHANNEL_NAME=%s\n" "$REQUIRED_CHANNEL_NAME"
      [ -n "$REQUIRED_CHANNEL_URL" ] && printf "REQUIRED_CHANNEL_URL=%s\n" "$REQUIRED_CHANNEL_URL"
    else
      printf "# REQUIRED_CHANNEL=@your_channel\n"
      printf "# REQUIRED_CHANNEL_NAME=✦ القناة الرسمية ✦\n"
      printf "# REQUIRED_CHANNEL_URL=https://t.me/your_channel\n"
    fi
    printf "HD_HEIGHT=%s\n" "${HD_HEIGHT:-720}"
    printf "MAX_HEIGHT=2160\n"
    printf "MAX_PARALLEL_DOWNLOADS=2\n"
    printf "CONCURRENT_FRAGMENTS=16\n"
    printf "USE_ARIA2=true\n"
    printf "ARIA2_CONNECTIONS=16\n"
    printf "TRANSCODE=never\n"
    printf "FFMPEG_THREADS=0\n"
    printf "CHILD_NICE=0\n"
    printf "PROGRESS_INTERVAL=3\n"
    if [ "$MODE" = "native" ]; then
      printf "DATA_DIR=%s/data\n" "$INSTALL_DIR"
      printf "TEMP_DIR=%s/data/tmp\n" "$INSTALL_DIR"
      printf "COOKIES_FILE=%s/cookies/cookies.txt\n" "$INSTALL_DIR"
      printf "PLUGIN_DIR=%s/plugins\n" "$INSTALL_DIR"
    fi
  } > .env
  chmod 600 .env
  ok "Saved .env with restricted permissions (600)."
else
  ok "Existing .env preserved."
fi

if [ "$MODE" = "docker" ]; then
  if grep -qE '^TELEGRAM_API_ID=.+' .env && grep -qE '^TELEGRAM_API_HASH=.+' .env; then
    info "Building & starting Bot + Local Telegram Bot API (2 GB mode)..."
    docker compose up -d --build
  else
    warn "TELEGRAM_API_ID/HASH not set — starting bot in standard Telegram API mode (50 MB limit)."
    docker compose up -d --build --no-deps bot
  fi
  ok "Atheer TG Media Bot is running!"
  echo ""
  echo "Useful commands:"
  echo "  cd $INSTALL_DIR && docker compose logs -f bot"
  echo "  cd $INSTALL_DIR && docker compose restart bot"
  echo "  cd $INSTALL_DIR && docker compose down"
  exit 0
fi

# ---- Native / Panel Mode (e.g. atlair.gg / Pterodactyl / bare-metal Linux) ---
info "Setting up native runtime dependencies (Python venv + yt-dlp + gallery-dl + Rust build)..."

if need_cmd apt-get && [ "$(id -u)" -eq 0 ]; then
  # A mirror rollover can leave package indexes pointing at files already
  # removed (404). Refresh once after a failed install, and never hide update
  # errors or continue with a partially installed runtime.
  apt_update() {
    apt-get update -qq || {
      warn "apt-get update failed; retrying once after a short delay..."
      sleep 3
      apt-get update -qq
    }
  }
  apt_install() {
    local attempt
    for attempt in 1 2; do
      if apt-get install -y -qq --no-install-recommends "$@"; then return 0; fi
      [ "$attempt" -eq 2 ] || {
        warn "apt package install failed (possibly stale mirror indexes); refreshing indexes before retry..."
        apt_update || return 1
      }
    done
    return 1
  }
  apt_update || { err "apt-get update failed after retry; check Ubuntu mirrors/network and rerun."; exit 1; }
  apt_install curl ca-certificates ffmpeg aria2 python3 python3-pip build-essential pkg-config || {
    err "Could not install required native packages. Check apt sources/network and rerun."
    exit 1
  }
  # Ubuntu's python3-venv package is versioned on some releases (for example
  # python3.12-venv). Install the package matching the discovered interpreter.
  PYTHON_MINOR="$(python3 -c 'import sys; print(\"{}.{}\".format(sys.version_info.major, sys.version_info.minor))' 2>/dev/null)" || {
    err "python3 is installed but could not report its version."; exit 1;
  }
  if ! python3 -m venv --help >/dev/null 2>&1 || ! python3 -c 'import ensurepip' >/dev/null 2>&1; then
    apt_install "python${PYTHON_MINOR}-venv" python3-venv || {
      err "Could not install the venv/ensurepip package for Python $PYTHON_MINOR."; exit 1;
    }
  fi
fi

if ! need_cmd python3; then
  err "python3 is required for yt-dlp & gallery-dl."
  exit 1
fi

if [ -d "$INSTALL_DIR/.venv" ] && [ ! -x "$INSTALL_DIR/.venv/bin/python" ]; then
  warn "Existing .venv is incomplete; recreating this installer-managed environment."
  rm -rf -- "$INSTALL_DIR/.venv"
fi
if [ ! -d "$INSTALL_DIR/.venv" ]; then
  python3 -m venv "$INSTALL_DIR/.venv" || {
    err "Could not create Python virtual environment. Install the matching python3-venv package and rerun."; exit 1;
  }
fi
"$INSTALL_DIR/.venv/bin/python" -m ensurepip --upgrade >/dev/null 2>&1 || {
  err "The Python virtual environment has no working ensurepip. Install python3-venv matching your Python interpreter, remove $INSTALL_DIR/.venv, and rerun."; exit 1;
}
"$INSTALL_DIR/.venv/bin/python" -m pip install --quiet --upgrade pip || {
  err "Could not install/upgrade pip in $INSTALL_DIR/.venv."; exit 1;
}
"$INSTALL_DIR/.venv/bin/python" -m pip install --quiet --upgrade "yt-dlp[default]" gallery-dl || {
  err "Could not install yt-dlp/gallery-dl. Check Python package index access and rerun."; exit 1;
}
ok "Installed yt-dlp + gallery-dl in $INSTALL_DIR/.venv"

if ! need_cmd cargo; then
  info "Rust toolchain not found — installing rustup (minimal profile)..."
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
  # shellcheck disable=SC1091
  [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
fi

info "Compiling tg-media-bot (release)..."
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/atheer-tg-target}" cargo build --release --locked
cp "${CARGO_TARGET_DIR:-/tmp/atheer-tg-target}/release/tg-media-bot" "$INSTALL_DIR/tg-media-bot"
chmod +x "$INSTALL_DIR/tg-media-bot"
ok "Compiled binary: $INSTALL_DIR/tg-media-bot"

for tool in ffmpeg ffprobe aria2c; do
  if ! need_cmd "$tool"; then
    warn "'$tool' is not on PATH. Install it for full speed/media support."
  fi
done

cat > "$INSTALL_DIR/start.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export PATH="$DIR/.venv/bin:$PATH"
cd "$DIR"
exec "$DIR/tg-media-bot"
EOF
chmod +x "$INSTALL_DIR/start.sh"

ok "Setup complete! Start the bot anytime with:"
echo "  $INSTALL_DIR/start.sh"
echo ""
echo "Tip (systemd / tmux / screen / atlair.gg startup command):"
echo "  bash $INSTALL_DIR/start.sh"
