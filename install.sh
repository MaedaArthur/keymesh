#!/usr/bin/env bash
# keymesh installer for macOS and Linux.
#
#   curl -fsSL https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.sh | bash -s -- --yes
#
# Downloads one file from the GitHub release and installs it the way the
# platform expects: keymesh.app on macOS, the .deb through apt on
# Debian/Ubuntu, the .rpm through dnf on Fedora, the AppImage anywhere else.
# Then it writes `start_at_login` to ~/.config/keymesh/config.toml (keymesh
# registers or removes its login item from that on launch) and starts keymesh.
#
# Everything runs from main(), called on the last line, so a download that
# stops halfway runs nothing.

set -euo pipefail

REPO="MaedaArthur/keymesh"

usage() {
  cat <<'EOF'
Install keymesh: mechanical keyboard sounds as you type.

Usage: install.sh [options]
  -y, --yes             don't ask questions; accept the defaults
      --no-autostart    don't start keymesh at login
      --version vX.Y.Z  install that release instead of the latest
                        (or set KEYMESH_VERSION)
      --no-launch       don't start keymesh after installing
      --dry-run         show what would happen; change nothing
      --uninstall       remove keymesh and its login item (keeps your settings)
  -h, --help            show this help

Through curl, pass options after `bash -s --`:
  curl -fsSL https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.sh | bash -s -- --yes

KEYMESH_PACKAGE=/path/to/file installs a local .app.tar.gz, .dmg, .deb, .rpm
or .AppImage instead of downloading one.
EOF
}

# --- output ------------------------------------------------------------------

setup_colors() {
  if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    BOLD=$'\033[1m' RED=$'\033[31m' RESET=$'\033[0m'
  else
    BOLD="" RED="" RESET=""
  fi
}

say() { printf '%s\n' "$*"; }
step() { printf '%s==>%s %s\n' "$BOLD" "$RESET" "$*"; }
warn() { printf '%swarning:%s %s\n' "$BOLD" "$RESET" "$*" >&2; }
die() {
  printf '%serror:%s %s\n' "$RED" "$RESET" "$*" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || die "$1 is required but wasn't found. Install it and run this again."
}

# Runs a command that changes the system, or prints it under --dry-run.
run() {
  if [ "$DRY_RUN" = 1 ]; then
    printf '    would run:'
    printf ' %q' "$@"
    printf '\n'
  else
    "$@"
  fi
}

as_root() {
  if [ "$(id -u)" = 0 ]; then
    run "$@"
  else
    need sudo
    run sudo "$@"
  fi
}

has_tty() { (: </dev/tty) 2>/dev/null; }

# ask QUESTION DEFAULT: succeeds for yes. With --yes, or when there's no
# terminal to ask on (the script is piped, so read from /dev/tty), the
# answer is DEFAULT (y or n).
ask() {
  local reply=""
  if [ "$ASSUME_YES" = 1 ] || ! has_tty; then
    [ "$2" = y ]
    return
  fi
  if [ "$2" = y ]; then
    printf '%s [Y/n] ' "$1" >/dev/tty
  else
    printf '%s [y/N] ' "$1" >/dev/tty
  fi
  IFS= read -r reply </dev/tty || reply=""
  case "$reply" in
    [Yy]*) return 0 ;;
    [Nn]*) return 1 ;;
    *) [ "$2" = y ] ;;
  esac
}

# --- options and platform ----------------------------------------------------

parse_args() {
  while [ $# -gt 0 ]; do
    case "$1" in
      -y | --yes) ASSUME_YES=1 ;;
      --no-autostart) AUTOSTART=0 ;;
      --version)
        [ $# -ge 2 ] || die "--version needs a value, like --version v0.1.0"
        VERSION=$2
        shift
        ;;
      --version=*) VERSION=${1#*=} ;;
      --no-launch) LAUNCH=0 ;;
      --dry-run) DRY_RUN=1 ;;
      --uninstall) UNINSTALL=1 ;;
      -h | --help)
        usage
        exit 0
        ;;
      *) die "unknown option: $1 (see --help)" ;;
    esac
    shift
  done
  case "$VERSION" in
    "" | v*) ;;
    *) VERSION="v$VERSION" ;;
  esac
}

detect_platform() {
  case "$(uname -s)" in
    Darwin) OS=macos ;;
    Linux) OS=linux ;;
    *) die "this installer is for macOS and Linux. On Windows, use install.ps1 (see the README)." ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) ARCH=x86_64 ;;
    arm64 | aarch64) ARCH=aarch64 ;;
    *) die "there's no keymesh build for $(uname -m) yet." ;;
  esac
  if [ "$OS" = macos ]; then
    local version
    version=$(sw_vers -productVersion)
    [ "${version%%.*}" -ge 13 ] || die "keymesh needs macOS 13 or later; this Mac has $version."
    FORMAT=app
  else
    FORMAT=$(linux_format)
  fi
}

# deb on Debian/Ubuntu and their derivatives, rpm on Fedora/RHEL and theirs
# (ID_LIKE covers Mint, Pop!_OS, Rocky, ...), the AppImage everywhere else.
linux_format() {
  local ids="" id
  if [ -r /etc/os-release ]; then
    ids=$(
      # shellcheck source=/dev/null
      . /etc/os-release
      printf '%s %s' "${ID:-}" "${ID_LIKE:-}"
    )
  fi
  for id in $ids; do
    case "$id" in
      debian | ubuntu)
        if command -v apt-get >/dev/null 2>&1; then
          echo deb
          return
        fi
        ;;
      fedora | rhel | centos)
        if command -v dnf >/dev/null 2>&1; then
          echo rpm
          return
        fi
        ;;
    esac
  done
  echo appimage
}

# Release asset names are fixed (no version in them; see release.yml), so
# releases/latest/download/<name> always points at the newest release.
asset_name() {
  case "$FORMAT" in
    app) echo keymesh_macos_universal.app.tar.gz ;;
    deb)
      case "$ARCH" in
        x86_64) echo keymesh_linux_amd64.deb ;;
        *) echo keymesh_linux_arm64.deb ;;
      esac
      ;;
    rpm) echo "keymesh_linux_$ARCH.rpm" ;;
    appimage)
      case "$ARCH" in
        x86_64) echo keymesh_linux_amd64.AppImage ;;
        *) echo keymesh_linux_aarch64.AppImage ;;
      esac
      ;;
  esac
}

format_of() {
  case "$1" in
    *.tar.gz) echo app ;;
    *.dmg) echo dmg ;;
    *.deb) echo deb ;;
    *.rpm) echo rpm ;;
    *.AppImage) echo appimage ;;
    *) die "KEYMESH_PACKAGE must be a .app.tar.gz, .dmg, .deb, .rpm or .AppImage file: $1" ;;
  esac
}

# --- getting the package -----------------------------------------------------

download() {
  local name url
  name=$(asset_name)
  if [ -n "$VERSION" ]; then
    url="https://github.com/$REPO/releases/download/$VERSION/$name"
  else
    url="https://github.com/$REPO/releases/latest/download/$name"
  fi
  PACKAGE="$WORK/$name"
  step "Downloading keymesh ${VERSION:-(latest)}"
  if [ "$DRY_RUN" = 1 ]; then
    say "    would download $url"
    return
  fi
  need curl
  local progress=(-sS)
  if [ -t 2 ]; then progress=(--progress-bar); fi
  curl -fL --proto '=https' --tlsv1.2 --retry 3 "${progress[@]}" -o "$PACKAGE" "$url" ||
    die "couldn't download $url${VERSION:+ (is $VERSION a keymesh release?)}"
}

use_local_package() {
  [ -e "$PACKAGE" ] || die "KEYMESH_PACKAGE doesn't exist: $PACKAGE"
  PACKAGE="$(cd "$(dirname "$PACKAGE")" && pwd)/$(basename "$PACKAGE")"
  FORMAT=$(format_of "$PACKAGE")
  case "$OS:$FORMAT" in
    macos:app | macos:dmg | linux:deb | linux:rpm | linux:appimage) ;;
    *) die "$(basename "$PACKAGE") isn't a $OS package." ;;
  esac
  step "Using local package $PACKAGE"
}

# --- installing --------------------------------------------------------------

quit_running() {
  pgrep -x -u "$(id -u)" keymesh >/dev/null 2>&1 || return 0
  step "Quitting the running keymesh"
  run pkill -x -u "$(id -u)" keymesh || true
  if [ "$DRY_RUN" = 1 ]; then return 0; fi
  local _
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    pgrep -x -u "$(id -u)" keymesh >/dev/null 2>&1 || return 0
    sleep 0.3
  done
  pkill -9 -x -u "$(id -u)" keymesh || true
}

install_macos() {
  local dir src
  if [ -w /Applications ]; then dir=/Applications; else dir="$HOME/Applications"; fi
  step "Installing keymesh.app into $dir"
  need ditto
  if [ "$FORMAT" = dmg ]; then
    need hdiutil
    MOUNT="$WORK/mnt"
    run mkdir -p "$MOUNT"
    run hdiutil attach -nobrowse -readonly -noautoopen -quiet -mountpoint "$MOUNT" "$PACKAGE"
    src="$MOUNT/keymesh.app"
  else
    need tar
    run mkdir -p "$WORK/app"
    run tar -xzf "$PACKAGE" -C "$WORK/app"
    src="$WORK/app/keymesh.app"
  fi
  if [ "$DRY_RUN" = 0 ] && [ ! -d "$src" ]; then
    die "$(basename "$PACKAGE") doesn't contain keymesh.app."
  fi
  quit_running
  run mkdir -p "$dir"
  run rm -rf "$dir/keymesh.app"
  run ditto "$src" "$dir/keymesh.app"
  if [ -n "$MOUNT" ]; then
    run hdiutil detach -quiet "$MOUNT"
    MOUNT=""
  fi
  APP="$dir/keymesh.app"
}

install_deb() {
  step "Installing the .deb with apt (uses sudo)"
  quit_running
  # apt reads the file as its own user; let it, instead of printing a notice.
  run chmod a+rx "$(dirname "$PACKAGE")"
  # The dependencies come from the package lists; refresh them if that fails.
  if ! as_root apt-get install -y "$PACKAGE"; then
    step "Refreshing the package lists and trying again"
    as_root apt-get update
    as_root apt-get install -y "$PACKAGE"
  fi
  APP=/usr/bin/keymesh
}

install_rpm() {
  step "Installing the .rpm with dnf (uses sudo)"
  quit_running
  as_root dnf install -y "$PACKAGE"
  APP=/usr/bin/keymesh
}

install_appimage() {
  local bin="$HOME/.local/bin/keymesh"
  local apps="$HOME/.local/share/applications"
  step "Installing the AppImage to $bin"
  quit_running
  run mkdir -p "$HOME/.local/bin" "$apps" "$HOME/.local/share/icons"
  run install -m 755 "$PACKAGE" "$bin"
  # The icons are inside the AppImage; extracting doesn't need FUSE.
  if [ "$DRY_RUN" = 1 ]; then
    say "    would copy the icons from the AppImage to ~/.local/share/icons"
  elif (cd "$WORK" && "$bin" --appimage-extract 'usr/share/icons/*' >/dev/null 2>&1) &&
    [ -d "$WORK/squashfs-root/usr/share/icons/hicolor" ]; then
    cp -R "$WORK/squashfs-root/usr/share/icons/hicolor" "$HOME/.local/share/icons/"
  else
    warn "couldn't copy keymesh's icon; the launcher entry will use a generic one."
  fi
  if [ "$DRY_RUN" = 1 ]; then
    say "    would write $apps/keymesh.desktop"
  else
    cat >"$apps/keymesh.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=keymesh
Comment=Mechanical keyboard sounds as you type
Exec=$bin
Icon=keymesh
Categories=Utility;
Terminal=false
EOF
    if command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database "$apps" >/dev/null 2>&1 || true
    fi
  fi
  if ! command -v fusermount >/dev/null 2>&1 && ! command -v fusermount3 >/dev/null 2>&1; then
    warn "AppImages need FUSE to run. Install your distro's fuse package (fuse3 or fuse2)."
  fi
  case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) say "    ~/.local/bin isn't on your PATH; start keymesh from your app menu, or add it." ;;
  esac
  APP="$bin"
}

# in_input_group [USER]: USER's groups in the database, or with no argument,
# this session's groups (which only change at login).
in_input_group() {
  case " $(id -nG "$@" 2>/dev/null) " in
    *" input "*) return 0 ;;
    *) return 1 ;;
  esac
}

# keymesh reads key presses from /dev/input, which needs the `input` group.
ensure_input_group() {
  [ "$(id -u)" != 0 ] || return 0
  local user="${USER:-$(id -un)}"
  if in_input_group "$user"; then
    # In the group database but not in this session: added, not yet re-logged.
    if ! in_input_group; then RELOGIN=1; fi
    return 0
  fi
  if ! getent group input >/dev/null 2>&1; then
    warn "this system has no 'input' group; keymesh may not be able to hear the keyboard."
    return 0
  fi
  say ""
  say "keymesh hears your typing through /dev/input, which only members of the"
  say "'input' group can read. (Members can read all keyboard and mouse events.)"
  if ask "Add $user to the input group now? (uses sudo)" y; then
    as_root usermod -aG input "$user"
    RELOGIN=1
    GROUP_ADDED=1
  else
    say "    Skipped. To do it later: sudo usermod -aG input $user, then log out and back in."
    RELOGIN=1
  fi
}

# --- config, launch ----------------------------------------------------------

# Sets the top-level `start_at_login` key in ~/.config/keymesh/config.toml
# (the same path on macOS and Linux), keeping everything else in the file.
write_config() {
  local dir="$HOME/.config/keymesh"
  local file="$dir/config.toml"
  local line="start_at_login = $1"
  if [ "$DRY_RUN" = 1 ]; then
    say "    would set '$line' in $file"
    return
  fi
  mkdir -p "$dir"
  if [ ! -f "$file" ]; then
    printf '# Written by the keymesh installer.\n%s\n' "$line" >"$file"
    return
  fi
  local tmp="$WORK/config.toml"
  # A key before the first [table] is top-level; one inside a table isn't ours.
  if awk '/^[[:space:]]*\[/ { exit }
          /^[[:space:]]*start_at_login[[:space:]]*=/ { found = 1; exit }
          END { exit !found }' "$file"; then
    awk -v line="$line" '
      /^[[:space:]]*\[/ { table = 1 }
      !table && /^[[:space:]]*start_at_login[[:space:]]*=/ { print line; next }
      { print }' "$file" >"$tmp"
  else
    { printf '%s\n' "$line"; cat "$file"; } >"$tmp"
  fi
  # Overwrite in place so a symlinked or specially-permissioned file stays so.
  cat "$tmp" >"$file"
}

launch() {
  step "Starting keymesh"
  if [ "$OS" = macos ]; then
    run open "$APP"
    return
  fi
  if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
    say "    No desktop session here; keymesh will start from your app menu or at login."
    return
  fi
  local cmd=("$APP")
  # Just added to `input`: sg gives this one launch the new group right away.
  if [ "$GROUP_ADDED" = 1 ] && command -v sg >/dev/null 2>&1; then
    cmd=(sg input -c "exec $(printf '%q' "$APP")")
  fi
  # A new session with no terminal, so closing this one doesn't stop keymesh.
  if command -v setsid >/dev/null 2>&1; then
    cmd=(setsid -f "${cmd[@]}")
  else
    cmd=(nohup "${cmd[@]}")
  fi
  if [ "$DRY_RUN" = 1 ]; then
    run "${cmd[@]}"
  else
    "${cmd[@]}" </dev/null >/dev/null 2>&1 &
  fi
}

next_steps() {
  say ""
  if [ "$DRY_RUN" = 1 ]; then
    say "${BOLD}Dry run: nothing was changed.${RESET}"
    return
  fi
  say "${BOLD}keymesh is installed.${RESET}"
  if [ "$OS" = macos ]; then
    if [ "$LAUNCH" = 1 ]; then
      say "It lives in the menu bar (top right), not in the Dock."
    else
      say "Open it from Applications; it lives in the menu bar, not in the Dock."
    fi
    say ""
    say "The first time it runs, macOS asks to let keymesh monitor input:"
    say "  1. Click \"Open System Settings\" in that prompt (or open System Settings >"
    say "     Privacy & Security > Input Monitoring)."
    say "  2. Turn on keymesh. If macOS offers to \"Quit & Reopen\" it, accept."
    say "Then type: you should hear it."
  else
    say "It lives in the system tray. (On GNOME, tray icons need the AppIndicator"
    say "extension; Ubuntu has it already.)"
    if [ "$RELOGIN" = 1 ]; then
      say ""
      if [ "$GROUP_ADDED" = 1 ] && [ "$LAUNCH" = 1 ] && command -v sg >/dev/null 2>&1; then
        say "Log out and back in once, so the 'input' group applies everywhere."
        say "(This first run already has it.)"
      else
        say "Log out and back in once, so the 'input' group applies; keymesh can't hear"
        say "the keyboard until you do."
      fi
    fi
  fi
  if [ "$AUTOSTART" = 1 ]; then
    say "It starts at login; turn that off from its menu (Start at login)."
  fi
  say "Uninstall: curl -fsSL https://raw.githubusercontent.com/$REPO/main/install.sh | bash -s -- --uninstall"
}

# --- uninstall ---------------------------------------------------------------

done_msg() {
  if [ "$DRY_RUN" = 0 ]; then say "    $*"; fi
}

uninstall() {
  local found=0 dir
  step "Uninstalling keymesh"
  quit_running
  if [ "$OS" = macos ]; then
    for dir in /Applications "$HOME/Applications"; do
      if [ -d "$dir/keymesh.app" ]; then
        if [ -w "$dir" ]; then run rm -rf "$dir/keymesh.app"; else as_root rm -rf "$dir/keymesh.app"; fi
        done_msg "removed $dir/keymesh.app"
        found=1
      fi
    done
    local agent="$HOME/Library/LaunchAgents/keymesh.plist"
    if [ -f "$agent" ]; then
      if [ "$DRY_RUN" = 0 ]; then launchctl bootout "gui/$(id -u)" "$agent" >/dev/null 2>&1 || true; fi
      run rm -f "$agent"
      done_msg "removed the login item"
    fi
  else
    if command -v dpkg >/dev/null 2>&1 && dpkg -s keymesh >/dev/null 2>&1; then
      as_root apt-get remove -y keymesh
      found=1
    elif command -v dnf >/dev/null 2>&1 && rpm -q keymesh >/dev/null 2>&1; then
      as_root dnf remove -y keymesh
      found=1
    fi
    if [ -f "$HOME/.local/bin/keymesh" ]; then
      run rm -f "$HOME/.local/bin/keymesh" "$HOME/.local/share/applications/keymesh.desktop"
      if [ "$DRY_RUN" = 0 ]; then
        find "$HOME/.local/share/icons/hicolor" -path '*/apps/keymesh.png' -delete 2>/dev/null || true
      fi
      done_msg "removed ~/.local/bin/keymesh and its launcher entry"
      found=1
    fi
    local entry="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/keymesh.desktop"
    if [ -f "$entry" ]; then
      run rm -f "$entry"
      done_msg "removed the login item"
    fi
  fi
  if [ "$found" = 0 ]; then
    say "    keymesh wasn't installed by this script; nothing to remove."
  fi
  say ""
  say "Your settings are still in ~/.config/keymesh; delete that folder to remove them too."
  if [ "$OS" = linux ] && in_input_group "${USER:-$(id -un)}"; then
    say "You're still in the 'input' group: sudo gpasswd -d ${USER:-$(id -un)} input"
  fi
}

cleanup() {
  if [ -n "${MOUNT:-}" ]; then hdiutil detach -quiet "$MOUNT" 2>/dev/null || true; fi
  if [ -n "${WORK:-}" ]; then rm -rf "$WORK"; fi
}

main() {
  ASSUME_YES=0 AUTOSTART="" LAUNCH=1 DRY_RUN=0 UNINSTALL=0
  VERSION="${KEYMESH_VERSION:-}"
  PACKAGE="${KEYMESH_PACKAGE:-}"
  OS="" ARCH="" FORMAT="" APP="" MOUNT="" WORK=""
  RELOGIN=0 GROUP_ADDED=0
  setup_colors
  parse_args "$@"
  detect_platform

  need awk
  need mktemp
  WORK=$(mktemp -d "${TMPDIR:-/tmp}/keymesh-install.XXXXXX")
  trap cleanup EXIT

  if [ "$UNINSTALL" = 1 ]; then
    uninstall
    return
  fi

  if [ -n "$PACKAGE" ]; then use_local_package; else download; fi
  case "$FORMAT" in
    app | dmg) install_macos ;;
    deb) install_deb ;;
    rpm) install_rpm ;;
    appimage) install_appimage ;;
  esac
  if [ "$OS" = linux ]; then ensure_input_group; fi

  if [ -z "$AUTOSTART" ]; then
    if ask "Start keymesh at login?" y; then AUTOSTART=1; else AUTOSTART=0; fi
  fi
  if [ "$AUTOSTART" = 1 ]; then write_config true; else write_config false; fi

  if [ "$LAUNCH" = 1 ]; then launch; fi
  next_steps
}

main "$@"
